use std::{
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant, SystemTime},
};

use client::Client;
use futures::channel::oneshot;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Global, SharedString, Subscription, Task,
};
use protocol::{ThreadId, ThreadStatus};
use semver::Version;
use settings::{DeviceSettings, Settings as _, UpdateChannel};

use crate::{
    Release, Swapped, UpdateError,
    install::{Installation, Staging},
    source::{Progress, Source, release_page},
};

const FIRST_CHECK: Duration = Duration::from_secs(5);
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
const STALLED: Duration = Duration::from_secs(45);
// A thread between two turns, e.g. with a queued message, looks done for a moment.
const SETTLE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum When {
    ThreadsDone,
    Now,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Job {
    // `total` is 0 until it's known.
    Downloading { received: u64, total: u64 },
    Verifying,
    // Downloaded; threads are still working.
    Waiting,
    Restarting,
}

#[derive(Clone, PartialEq, Debug)]
pub enum UpdaterEvent {
    Failed {
        version: Version,
        error: UpdateError,
    },
    // The new version is in place: `take_swapped` and start it.
    Restart,
}

struct GlobalUpdater(Entity<Updater>);

impl Global for GlobalUpdater {}

// Looks for new versions, and installs one when the user says so; never by itself.
pub struct Updater {
    source: Source,
    installation: Result<Installation, UpdateError>,
    current: Version,
    channel: UpdateChannel,
    automatic: bool,
    checking: Option<Task<()>>,
    checked: Option<SystemTime>,
    check_error: Option<UpdateError>,
    // The channel's newest, also when that's older than this one.
    newest: Option<Release>,
    job: Option<Job>,
    when: When,
    // Pressed before it was known what's new: goes on once that is.
    wanted: bool,
    progress: Arc<Progress>,
    staged: Option<(Version, Staging)>,
    swapped: Option<Swapped>,
    // The download, or the wait for the threads.
    task: Option<Task<()>>,
    _hourly: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<UpdaterEvent> for Updater {}

// A debug build isn't what's released: it doesn't look for updates.
pub fn init(version: &str, cx: &mut App) {
    let current = Version::parse(version).expect("the app's version is semver");
    let installation = match cfg!(debug_assertions) {
        true => Err(UpdateError::Unsupported),
        false => Installation::find(),
    };
    let updater = cx.new(|cx| Updater::new(Source::github(), installation, current, cx));
    cx.set_global(GlobalUpdater(updater));
}

// This device's threads an update would stop.
pub fn working(cx: &App) -> Vec<(ThreadId, SharedString)> {
    let store = Client::local(cx).host_store().read(cx);
    (store.all_threads().iter())
        .filter(|thread| {
            matches!(
                thread.status,
                ThreadStatus::Running | ThreadStatus::AwaitingApproval
            )
        })
        .map(|thread| (thread.id, thread.title.clone().into()))
        .collect()
}

impl Updater {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalUpdater>().0.clone()
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        Some(cx.try_global::<GlobalUpdater>()?.0.clone())
    }

    fn new(
        source: Source,
        installation: Result<Installation, UpdateError>,
        current: Version,
        cx: &mut Context<Self>,
    ) -> Self {
        let hourly = cx.spawn(async move |this, cx| {
            let mut wait = FIRST_CHECK;
            loop {
                cx.background_executor().timer(wait).await;
                wait = CHECK_EVERY;
                let checked = this.update(cx, |this, cx| {
                    if this.automatic {
                        this.check(cx);
                    }
                });
                if checked.is_err() {
                    return;
                }
            }
        });
        let store = Client::local(cx).host_store();
        let subscriptions = vec![
            cx.observe_global::<DeviceSettings>(Self::settings_changed),
            cx.observe(&store, |this, _, cx| {
                if this.job == Some(Job::Waiting) {
                    cx.notify();
                }
            }),
        ];
        let device = cx.device_settings();
        Self {
            source,
            installation,
            current,
            channel: device.update_channel,
            automatic: device.check_for_updates,
            checking: None,
            checked: None,
            check_error: None,
            newest: None,
            job: None,
            when: When::ThreadsDone,
            wanted: false,
            progress: Arc::default(),
            staged: None,
            swapped: None,
            task: None,
            _hourly: hourly,
            _subscriptions: subscriptions,
        }
    }

    // Whether this build updates itself at all.
    pub fn is_supported(&self) -> bool {
        self.installation != Err(UpdateError::Unsupported)
    }

    pub fn current(&self) -> &Version {
        &self.current
    }

    pub fn available(&self) -> Option<&Release> {
        (self.newest.as_ref()).filter(|release| release.version > self.current)
    }

    // Whether Stable still has to catch up with a version from Preview.
    pub fn is_ahead(&self) -> bool {
        self.channel == UpdateChannel::Stable
            && self.checked.is_some()
            && self.available().is_none()
            && (!self.current.pre.is_empty()
                || (self.newest.as_ref()).is_some_and(|newest| newest.version < self.current))
    }

    pub fn is_checking(&self) -> bool {
        self.checking.is_some()
    }

    // When it last got an answer.
    pub fn checked(&self) -> Option<SystemTime> {
        self.checked
    }

    pub fn check_error(&self) -> Option<&UpdateError> {
        self.check_error.as_ref()
    }

    pub fn job(&self) -> Option<Job> {
        self.job
    }

    // What happens once it's downloaded.
    pub fn when(&self) -> When {
        self.when
    }

    pub fn take_swapped(&mut self) -> Option<Swapped> {
        self.swapped.take()
    }

    // What a new version left beside it; blocks, until the old one is gone.
    pub fn clean_up(&self) -> impl FnOnce() + Send + use<> {
        let installation = self.installation.clone();
        move || {
            if let Ok(installation) = installation {
                installation.clean_up();
            }
        }
    }

    pub fn page(version: &Version) -> String {
        release_page(version)
    }

    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let device = cx.device_settings();
        let (channel, automatic) = (device.update_channel, device.check_for_updates);
        let switched_on = automatic && !self.automatic;
        self.automatic = automatic;
        if channel != self.channel {
            self.channel = channel;
            self.newest = None;
            self.checked = None;
            self.checking = None;
            self.cancel(cx);
            self.check(cx);
        } else if switched_on {
            self.check(cx);
        }
        cx.notify();
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        if !self.is_supported() || self.job.is_some() || self.checking.is_some() {
            return;
        }
        let source = self.source.clone();
        let channel = self.channel;
        let answer = cx.background_spawn(async move { source.newest(channel) });
        self.checking = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, cx| {
                this.checking = None;
                match answer {
                    Ok(newest) => {
                        this.check_error = None;
                        this.checked = Some(SystemTime::now());
                        // Whatever was pressed meanwhile goes on with the version it was for.
                        if this.job.is_none() {
                            this.newest = newest;
                        }
                        if std::mem::take(&mut this.wanted) {
                            this.update(this.when, cx);
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "couldn't check for updates");
                        this.check_error = Some(error);
                        this.wanted = false;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    // Downloads the new version and restarts into it. While it's on its way, only changes when
    // it restarts.
    pub fn update(&mut self, when: When, cx: &mut Context<Self>) {
        self.when = when;
        cx.notify();
        match self.job {
            Some(Job::Waiting) if when == When::Now => return self.restart(cx),
            Some(_) => return,
            None => {}
        }
        let Some(release) = self.available().cloned() else {
            self.wanted = self.checked.is_none();
            if self.wanted {
                self.check(cx);
            }
            return;
        };
        if self
            .staged
            .as_ref()
            .is_some_and(|(version, _)| *version == release.version)
        {
            return self.downloaded(cx);
        }
        self.staged = None;
        let staging = (self.installation.clone()).and_then(|installation| installation.stage());
        let staging = match staging {
            Ok(staging) => staging,
            Err(error) => return self.failed(release.version, error, cx),
        };
        let progress = Arc::new(Progress::default());
        self.progress = progress.clone();
        self.job = Some(Job::Downloading {
            received: 0,
            total: 0,
        });
        let version = release.version.clone();
        let (tx, mut rx) = oneshot::channel();
        let source = self.source.clone();
        // A thread of its own: a slow download would hold up a background executor's.
        let spawned = thread::Builder::new().name("kune-update".into()).spawn({
            let progress = progress.clone();
            move || {
                let staged = (source.download(&release, &staging.archive(), &progress))
                    .and_then(|()| staging.unpack())
                    .and_then(|()| progress.check())
                    .map(|()| staging);
                let _ = tx.send(staged);
            }
        });
        if let Err(error) = spawned {
            self.job = None;
            return self.failed(version, UpdateError::install(error), cx);
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            let mut last = (0, Instant::now());
            let staged = loop {
                match rx.try_recv() {
                    Ok(Some(staged)) => break staged,
                    Ok(None) => {}
                    Err(_) => break Err(UpdateError::Install("the download ended early".into())),
                }
                let received = progress.received.load(Ordering::Relaxed);
                let verifying = progress.verifying.load(Ordering::Relaxed);
                if received != last.0 || verifying {
                    last = (received, Instant::now());
                } else if last.1.elapsed() > STALLED {
                    progress.cancelled.store(true, Ordering::Relaxed);
                    break Err(UpdateError::Network("the download stood still".into()));
                }
                let job = match verifying {
                    true => Job::Verifying,
                    false => Job::Downloading {
                        received,
                        total: progress.total.load(Ordering::Relaxed),
                    },
                };
                let told = this.update(cx, |this, cx| {
                    if this.job != Some(job) {
                        this.job = Some(job);
                        cx.notify();
                    }
                });
                if told.is_err() {
                    return;
                }
                cx.background_executor().timer(PROGRESS_EVERY).await;
            };
            this.update(cx, |this, cx| match staged {
                Ok(staging) => {
                    this.staged = Some((version, staging));
                    this.downloaded(cx);
                }
                Err(error) => {
                    this.job = None;
                    this.failed(version, error, cx);
                }
            })
            .ok();
        }));
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.job == Some(Job::Restarting) {
            return;
        }
        self.progress.cancelled.store(true, Ordering::Relaxed);
        self.task = None;
        self.job = None;
        cx.notify();
    }

    fn downloaded(&mut self, cx: &mut Context<Self>) {
        if self.when == When::Now || working(cx).is_empty() {
            return self.restart(cx);
        }
        self.job = Some(Job::Waiting);
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let mut idle: Option<Instant> = None;
            loop {
                cx.background_executor().timer(SETTLE / 4).await;
                let waited = this.update(cx, |this, cx| {
                    if !working(cx).is_empty() {
                        idle = None;
                    } else if idle.get_or_insert_with(Instant::now).elapsed() >= SETTLE {
                        this.restart(cx);
                        return false;
                    }
                    true
                });
                if !matches!(waited, Ok(true)) {
                    return;
                }
            }
        }));
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        let Some((version, staging)) = self.staged.take() else {
            return;
        };
        match staging.swap() {
            Ok(swapped) => {
                tracing::info!(%version, "restarting into the new version");
                self.swapped = Some(swapped);
                self.job = Some(Job::Restarting);
                cx.emit(UpdaterEvent::Restart);
                cx.notify();
            }
            Err(error) => {
                self.job = None;
                self.failed(version, error, cx);
            }
        }
    }

    fn failed(&mut self, version: Version, error: UpdateError, cx: &mut Context<Self>) {
        tracing::warn!(%error, %version, "couldn't update");
        cx.emit(UpdaterEvent::Failed { version, error });
        cx.notify();
    }
}
