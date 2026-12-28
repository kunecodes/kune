use std::{
    sync::{Arc, atomic::Ordering, mpsc::Sender},
    thread,
    time::{Duration, Instant},
};

use futures::channel::{mpsc::UnboundedReceiver, oneshot};
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use settings::{Microphone, Settings as _};

use crate::{
    Heard, Levels, Microphones, VoiceError,
    microphone::{self, Control},
    model::{Progress, Store},
    recognizer::{self, Job},
};

const PROGRESS_EVERY: Duration = Duration::from_millis(100);
const STALLED: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model {
    Missing,
    Downloading { received: u64 },
    Removing,
    Ready,
}

struct GlobalVoice(Entity<Voice>);

impl Global for GlobalVoice {}

// This device's speech model and microphone. All of it stays on the device.
pub struct Voice {
    store: Store,
    model: Model,
    error: Option<VoiceError>,
    progress: Arc<Progress>,
    // The download, or the removal.
    task: Option<Task<()>>,
    // The recognizer's thread, once something was dictated.
    jobs: Option<Sender<Job>>,
    sessions: u64,
    // The chosen microphone was missing, and the user knows.
    told: Option<Microphone>,
    microphones: Microphones,
    #[cfg(feature = "test-support")]
    fake: Option<Fake>,
}

pub fn init(cx: &mut App) {
    let voice = cx.new(|_| Voice::new(Store::new()));
    cx.set_global(GlobalVoice(voice));
}

impl Voice {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalVoice>().0.clone()
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        Some(cx.try_global::<GlobalVoice>()?.0.clone())
    }

    fn new(store: Store) -> Self {
        Self {
            model: match store.is_installed() {
                true => Model::Ready,
                false => Model::Missing,
            },
            store,
            error: None,
            progress: Arc::default(),
            task: None,
            jobs: None,
            sessions: 0,
            told: None,
            microphones: Microphones::default(),
            #[cfg(feature = "test-support")]
            fake: None,
        }
    }

    pub fn model(&self) -> Model {
        self.model
    }

    // Why the last download or removal failed.
    pub fn error(&self) -> Option<&VoiceError> {
        self.error.as_ref()
    }

    // As of the last `find_microphones`.
    pub fn microphones(&self) -> &Microphones {
        &self.microphones
    }

    pub fn find_microphones(&self, cx: &mut Context<Self>) -> Task<()> {
        let (send, found) = oneshot::channel();
        let spawned = thread::Builder::new()
            .name("kune-microphones".into())
            .spawn(move || send.send(Microphones::find()));
        if let Err(error) = spawned {
            tracing::warn!("couldn't look for microphones: {error}");
        }
        cx.spawn(async move |this, cx| {
            let Ok(found) = found.await else {
                return;
            };
            this.update(cx, |this, cx| {
                if this.microphones != found {
                    this.microphones = found;
                    cx.notify();
                }
            })
            .ok();
        })
    }

    pub fn download(&mut self, cx: &mut Context<Self>) {
        if self.model != Model::Missing {
            return;
        }
        self.error = None;
        self.model = Model::Downloading { received: 0 };
        cx.notify();
        let progress = Arc::new(Progress::default());
        self.progress = progress.clone();
        let (done, mut result) = oneshot::channel();
        let store = self.store.clone();
        // A thread of its own: a slow download would hold up a background executor's.
        let spawned = thread::Builder::new()
            .name("kune-speech-download".into())
            .spawn({
                let progress = progress.clone();
                move || {
                    let result = store.download(&progress);
                    if progress.unwanted.load(Ordering::Relaxed) {
                        let _ = store.remove();
                    }
                    let _ = done.send(result);
                }
            });
        if let Err(error) = spawned {
            return self.settle(Err(VoiceError::Disk(error.to_string())), cx);
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            let mut last = (0, Instant::now());
            let result = loop {
                match result.try_recv() {
                    Ok(Some(result)) => break result,
                    Ok(None) => {}
                    Err(_) => break Err(VoiceError::Network("it ended early".into())),
                }
                let received = progress.received.load(Ordering::Relaxed);
                if received != last.0 {
                    last = (received, Instant::now());
                } else if last.1.elapsed() > STALLED {
                    progress.cancelled.store(true, Ordering::Relaxed);
                    break match progress.unwanted.load(Ordering::Relaxed) {
                        true => Err(VoiceError::Cancelled),
                        false => Err(VoiceError::Network("it stood still".into())),
                    };
                }
                let told = this.update(cx, |this, cx| {
                    let model = Model::Downloading { received };
                    if this.model != model && this.model != Model::Removing {
                        this.model = model;
                        cx.notify();
                    }
                });
                if told.is_err() {
                    return;
                }
                cx.background_executor().timer(PROGRESS_EVERY).await;
            };
            this.update(cx, |this, cx| this.settle(result, cx)).ok();
        }));
    }

    // What was downloaded goes too, once the thread that writes it has stopped.
    pub fn cancel_download(&mut self, cx: &mut Context<Self>) {
        if matches!(self.model, Model::Downloading { .. }) {
            self.progress.unwanted.store(true, Ordering::Relaxed);
            self.progress.cancelled.store(true, Ordering::Relaxed);
            self.model = Model::Removing;
            cx.notify();
        }
    }

    pub fn remove(&mut self, cx: &mut Context<Self>) {
        if self.model != Model::Ready {
            return;
        }
        self.error = None;
        self.model = Model::Removing;
        cx.notify();
        let unloaded = self.jobs.as_ref().and_then(|jobs| {
            let (done, unloaded) = oneshot::channel();
            jobs.send(Job::Unload(done)).ok()?;
            Some(unloaded)
        });
        let store = self.store.clone();
        let removed = cx.background_spawn(async move {
            // Windows keeps files that are in use.
            if let Some(unloaded) = unloaded {
                let _ = unloaded.await;
            }
            store.remove()
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let removed = removed.await;
            this.update(cx, |this, cx| this.settle(removed, cx)).ok();
        }));
    }

    fn settle(&mut self, result: Result<(), VoiceError>, cx: &mut Context<Self>) {
        self.error = result
            .err()
            .filter(|error| *error != VoiceError::Cancelled)
            .inspect(|error| tracing::warn!("speech model: {error}"));
        self.model = match self.store.is_installed() {
            true => Model::Ready,
            false => Model::Missing,
        };
        cx.notify();
    }

    // Opens the microphone and tells what it hears, until `Listening` is finished or dropped.
    // `None` without the model.
    pub fn listen(&mut self, cx: &App) -> Option<(Listening, UnboundedReceiver<Heard>)> {
        if self.model != Model::Ready {
            return None;
        }
        self.sessions += 1;
        let session = self.sessions;
        let (heard, events) = futures::channel::mpsc::unbounded();
        let levels = Levels::default();
        #[cfg(feature = "test-support")]
        if let Some(fake) = &self.fake {
            let (control, controls) = std::sync::mpsc::channel();
            *fake.0.lock().unwrap() = Some(FakeSession {
                heard,
                controls,
                on: true,
                splits: false,
                cuts: 0,
            });
            return Some((Listening::new(control, levels), events));
        }
        let jobs = self
            .jobs
            .get_or_insert_with(|| recognizer::spawn(self.store.dir().to_owned()));
        // First, so what's heard while the model loads is behind it.
        let started = jobs.send(Job::Start {
            session,
            heard: heard.clone(),
        });
        if started.is_err() {
            self.jobs = None;
            let _ = heard.unbounded_send(Heard::Failed(VoiceError::Model));
        }
        let jobs = self.jobs.clone()?;
        let chosen = cx.device_settings().microphone.clone();
        let control = microphone::open(session, chosen, jobs, levels.clone(), heard);
        Some((Listening::new(control, levels), events))
    }

    // Whether to say that the chosen microphone is missing: once, until it's back or another is
    // chosen.
    pub fn tell_fallback(&mut self, cx: &App) -> bool {
        let chosen = cx.device_settings().microphone.clone();
        let tell = self.told != chosen;
        self.told = chosen;
        tell
    }

    pub fn chosen_is_back(&mut self) {
        self.told = None;
    }
}

// The open microphone.
pub struct Listening {
    control: Sender<Control>,
    levels: Levels,
}

impl Listening {
    fn new(control: Sender<Control>, levels: Levels) -> Self {
        Self { control, levels }
    }

    // Closes the microphone. The rest comes as `Heard::Done`.
    pub fn finish(&self) {
        let _ = self.control.send(Control::Finish);
    }

    // Goes on until it's finished, with `Heard::Said` at each pause.
    pub fn split(&self) {
        let _ = self.control.send(Control::Split);
    }

    // `Heard::Said` now, without waiting for a pause.
    pub fn cut(&self) {
        let _ = self.control.send(Control::Cut);
    }

    pub fn levels(&self) -> &Levels {
        &self.levels
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        let _ = self.control.send(Control::Cancel);
    }
}

#[cfg(feature = "test-support")]
struct FakeSession {
    heard: futures::channel::mpsc::UnboundedSender<Heard>,
    controls: std::sync::mpsc::Receiver<Control>,
    on: bool,
    splits: bool,
    cuts: usize,
}

// Stands in for the microphone and the model.
#[cfg(feature = "test-support")]
#[derive(Clone, Default)]
pub struct Fake(Arc<std::sync::Mutex<Option<FakeSession>>>);

#[cfg(feature = "test-support")]
impl Fake {
    pub fn hear(&self, heard: Heard) {
        let session = self.0.lock().unwrap();
        let session = session.as_ref().expect("nothing listens");
        let _ = session.heard.unbounded_send(heard);
    }

    // Whether the microphone is on.
    pub fn is_listening(&self) -> bool {
        self.sync();
        self.0.lock().unwrap().as_ref().is_some_and(|s| s.on)
    }

    // Whether it says when there's a pause.
    pub fn splits(&self) -> bool {
        self.sync();
        self.0.lock().unwrap().as_ref().is_some_and(|s| s.splits)
    }

    // How often it was told there's a pause.
    pub fn cuts(&self) -> usize {
        self.sync();
        self.0.lock().unwrap().as_ref().map_or(0, |s| s.cuts)
    }

    fn sync(&self) {
        let mut session = self.0.lock().unwrap();
        let Some(session) = session.as_mut() else {
            return;
        };
        while let Ok(control) = session.controls.try_recv() {
            match control {
                Control::Split => session.splits = true,
                Control::Cut => session.cuts += 1,
                Control::Finish | Control::Cancel => session.on = false,
                Control::Lost(_) => {}
            }
        }
    }
}

#[cfg(feature = "test-support")]
pub fn init_fake(model: Model, cx: &mut App) -> Fake {
    let fake = Fake::default();
    let voice = cx.new(|_| Voice {
        model,
        fake: Some(fake.clone()),
        ..Voice::new(Store::new())
    });
    cx.set_global(GlobalVoice(voice));
    fake
}
