use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use block2::RcBlock;
use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSError, NSString, NSURL};

use super::{Worker, access, apps, apps::App, front, list, list::Handle};
use crate::{Access, Error, How, Open, Opened, Window};

const POLL: Duration = Duration::from_millis(40);
/// Agents' own tools give up after about a minute.
const OPEN_LIMIT: Duration = Duration::from_secs(25);
/// How long an app's windows must have stayed the same: many show a splash first.
const CALM: Duration = Duration::from_millis(700);
const RESTORE_LIMIT: Duration = Duration::from_secs(3);
const RESTORE_CALM: Duration = Duration::from_millis(400);

impl Worker {
    pub fn open(&mut self, what: Open) -> Result<Opened, Error> {
        access::check(Access::Accessibility)?;
        self.cursor.show();
        self.forget_closed();
        let open = list::all();
        let (app, own) = match what {
            Open::Window(id) => {
                let mut open = open;
                open.retain(|found| found.handle.id == id);
                let app = open.first().ok_or(Error::NoWindow(id))?.app.name.clone();
                (app, open)
            }
            Open::App(name) => match apps::find(&name) {
                Ok(app) => {
                    app.allowed()?;
                    let own: Vec<_> = (open.into_iter())
                        .filter(|found| app.owns(&found.app))
                        .collect();
                    if own.is_empty() {
                        return self.start(app);
                    }
                    (app.name, own)
                }
                Err(error) => {
                    // Not everything that runs is installed.
                    let named =
                        |found: &list::Found| found.app.name.eq_ignore_ascii_case(name.trim());
                    let own: Vec<_> = open.into_iter().filter(named).collect();
                    let app = own.first().ok_or(error)?.app.name.clone();
                    (app, own)
                }
            },
        };
        let how = match own.iter().all(|found| found.handle.minimized) {
            true => {
                self.restore(&own[0].handle)?;
                How::Restored
            }
            false => How::AlreadyOpen,
        };
        let ids: Vec<u32> = own.iter().map(|found| found.handle.id).collect();
        let windows = described(&ids)?;
        Ok(Opened {
            app,
            how,
            windows,
            outline: None,
        })
    }

    fn restore(&self, window: &Handle) -> Result<(), Error> {
        let mut front = Front::now();
        window.element.set_flag("AXMinimized", false)?;
        let start = Instant::now();
        while window.element.flag("AXMinimized") {
            self.going()?;
            if start.elapsed() >= RESTORE_LIMIT {
                return Err(Error::NotResponding);
            }
            thread::sleep(POLL);
        }
        let start = Instant::now();
        while start.elapsed() < RESTORE_CALM {
            self.going()?;
            front.keep_from(&|pid| pid == window.pid);
            thread::sleep(POLL);
        }
        Ok(())
    }

    fn start(&self, app: App) -> Result<Opened, Error> {
        if app.is_terminal() {
            return Err(Error::Terminal(app.name));
        }
        let mut front = Front::now();
        let mut launch = Some(launch(&app));
        let start = Instant::now();
        let mut found: Vec<u32> = Vec::new();
        let mut since = Instant::now();
        loop {
            self.going()?;
            if let Some(answer) = launch.as_ref().and_then(|launch| launch.try_recv().ok()) {
                answer?;
                launch = None;
            }
            front.keep_from(&|pid| list::running(pid).is_some_and(|other| app.owns(&other)));
            let now: Vec<u32> = (list::all().iter())
                .filter(|found| app.owns(&found.app))
                .map(|found| found.handle.id)
                .collect();
            if now != found {
                found = now;
                since = Instant::now();
            }
            let late = start.elapsed() >= OPEN_LIMIT;
            if !found.is_empty() && (since.elapsed() >= CALM || late) {
                return Ok(Opened {
                    app: app.name,
                    how: How::Started,
                    windows: described(&found)?,
                    outline: None,
                });
            }
            if late {
                return Err(Error::NoWindowYet(app.name));
            }
            thread::sleep(POLL);
        }
    }
}

/// One that runs already is only asked for a window.
fn launch(app: &App) -> mpsc::Receiver<Result<(), Error>> {
    let (answer, answered) = mpsc::channel();
    let config = NSWorkspaceOpenConfiguration::configuration();
    config.setActivates(false);
    config.setAddsToRecentItems(false);
    let done = RcBlock::new(move |_: *mut NSRunningApplication, error: *mut NSError| {
        let _ = answer.send(match unsafe { error.as_ref() } {
            Some(error) => Err(Error::Os(error.localizedDescription().to_string())),
            None => Ok(()),
        });
    });
    let url = NSURL::fileURLWithPath(&NSString::from_str(&app.path.to_string_lossy()));
    NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(
        &url,
        &config,
        Some(&done),
    );
    answered
}

fn described(ids: &[u32]) -> Result<Vec<Window>, Error> {
    let mut windows = list::windows()?;
    windows.retain(|window| ids.contains(&window.id));
    Ok(windows)
}

/// The app the person is in, which stays in front while another one opens.
struct Front {
    app: Option<i32>,
    presses: u32,
}

impl Front {
    fn now() -> Self {
        Self {
            app: front::app(),
            presses: front::presses(),
        }
    }

    /// `opens` tells whether an app is the one that's opening.
    fn keep_from(&mut self, opens: &dyn Fn(i32) -> bool) {
        let now = front::app();
        let presses = front::presses();
        if now != self.app && now.is_some() {
            // Whatever the person pressed just before is what brought it there.
            if presses != self.presses || !now.is_some_and(opens) {
                self.app = now;
            } else if let Some(app) = self.app {
                front::bring(app);
            }
        }
        self.presses = presses;
    }
}
