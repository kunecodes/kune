mod cache;
mod fetch;
mod html;
mod icon;

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

use futures::{FutureExt, channel::oneshot, future::Shared};
use gpui::{App, BorrowAppContext, Global, SharedString, Task};

use cache::Cache;
use fetch::Fetcher;
pub use icon::LinkIcon;

const WORKERS: usize = 4;

// Both are `None` while it loads, for a link that's never fetched, and for a page without them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkPreview {
    pub title: Option<SharedString>,
    pub icon: Option<LinkIcon>,
}

pub type Loading = Shared<Task<LinkPreview>>;

#[derive(Default)]
struct LinkPreviews {
    // `None` in tests, which never fetch.
    jobs: Option<Sender<Job>>,
    loaded: HashMap<SharedString, Loading>,
}

impl Global for LinkPreviews {}

struct Job {
    url: SharedString,
    // `None` when the site couldn't be reached.
    reply: oneshot::Sender<Option<LinkPreview>>,
}

pub fn init(cx: &mut App) {
    let (jobs, queue) = mpsc::channel();
    let queue = Arc::new(Mutex::new(queue));
    let fetcher = Arc::new(Fetcher::new());
    for number in 0..WORKERS {
        let (queue, fetcher) = (queue.clone(), fetcher.clone());
        let spawned = thread::Builder::new()
            .name(format!("link-preview-{number}"))
            .spawn(move || {
                let cache = Cache::new(paths::link_previews_dir());
                if number == 0 {
                    cache.prune();
                }
                work(&queue, &fetcher, &cache);
            });
        if let Err(err) = spawned {
            tracing::error!("couldn't start a link preview thread: {err}");
        }
    }
    cx.set_global(LinkPreviews {
        jobs: Some(jobs),
        loaded: HashMap::new(),
    });
}

#[cfg(any(test, feature = "test-support"))]
pub fn preload(url: impl Into<SharedString>, preview: LinkPreview, cx: &mut App) {
    cx.default_global::<LinkPreviews>()
        .loaded
        .insert(url.into(), Task::ready(preview).shared());
}

// Once per URL while the app runs, unless the site couldn't be reached. `None` without `init`.
pub fn load(url: &SharedString, cx: &mut App) -> Option<Loading> {
    let previews = cx.try_global::<LinkPreviews>()?;
    if let Some(loading) = previews.loaded.get(url) {
        return Some(loading.clone());
    }
    let jobs = previews.jobs.clone()?;
    let loading = if fetch::target(url).is_some() {
        let (reply, answer) = oneshot::channel();
        let url = url.clone();
        let job = Job {
            url: url.clone(),
            reply,
        };
        jobs.send(job).ok()?;
        cx.spawn(async move |cx| {
            let preview = answer.await.ok().flatten();
            if preview.is_none() {
                cx.update(|cx| {
                    cx.update_global(|previews: &mut LinkPreviews, _| {
                        previews.loaded.remove(&url);
                    });
                });
            }
            preview.unwrap_or_default()
        })
    } else {
        Task::ready(LinkPreview::default())
    };
    let loading = loading.shared();
    cx.update_global(|previews: &mut LinkPreviews, _| {
        previews.loaded.insert(url.clone(), loading.clone());
    });
    Some(loading)
}

// What's there already, so a link seen before doesn't flash its address first.
pub fn loaded(loading: &Loading) -> Option<LinkPreview> {
    loading.clone().now_or_never()
}

fn work(queue: &Mutex<Receiver<Job>>, fetcher: &Fetcher, cache: &Cache) {
    loop {
        let job = queue.lock().unwrap_or_else(|e| e.into_inner()).recv();
        let Ok(Job { url, reply }) = job else {
            return;
        };
        let _ = reply.send(find(&url, fetcher, cache));
    }
}

fn find(url: &str, fetcher: &Fetcher, cache: &Cache) -> Option<LinkPreview> {
    let cached = cache.read(url);
    if let Some((preview, true)) = cached {
        return Some(preview);
    }
    match fetcher.fetch(url) {
        Ok(page) => {
            cache.write(url, &page);
            Some(page.preview())
        }
        Err(err) => {
            // Without the URL: logs get shared.
            tracing::debug!("couldn't fetch a link's preview: {err}");
            cached.map(|(preview, _)| preview)
        }
    }
}
