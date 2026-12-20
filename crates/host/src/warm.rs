// Sessions started while their thread's next message is still being written. An agent takes
// seconds to come up (Claude Code and Codex connect every MCP server first), which the user
// would otherwise wait for after sending. They stay out of the thread's events until a message
// takes one, so one that's never used leaves no trace.

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use protocol::{HarnessId, NewSession, ProjectId, RunConfig, SessionId, ThreadId};
use tokio::{
    sync::mpsc::{self, error::TryRecvError},
    time::Instant,
};

use crate::{
    HostError,
    harness::{
        AutoCompact, Harness, HarnessError, HarnessInput, HarnessOutput, HarnessSession,
        StartOptions,
    },
    shared::Shared,
};

// Each is an agent with its MCP servers, so only a few wait, and not for long.
const KEEP: Duration = Duration::from_secs(5 * 60);
const MAX: usize = 3;

pub(crate) struct LaunchSpec {
    pub thread_id: ThreadId,
    pub project_id: ProjectId,
    pub harness_id: HarnessId,
    pub harness: Arc<dyn Harness>,
    pub cwd: PathBuf,
    pub attachments_dir: PathBuf,
    pub resume: Option<String>,
    pub fork: bool,
    // Fitted to the harness.
    pub config: RunConfig,
    pub mcp: Option<mcp::Server>,
    pub suggest: bool,
    pub auto_compact: AutoCompact,
}

pub(crate) struct Launched {
    pub session_id: SessionId,
    pub config: RunConfig,
    pub suggest: bool,
    pub auto_compact: AutoCompact,
    pub input: mpsc::Sender<HarnessInput>,
    pub output: mpsc::Receiver<HarnessOutput>,
    // What it said while it waited.
    pub said: Vec<HarnessOutput>,
    // The agent's way into Kune's MCP server, revoked with the session.
    pub grant: Option<mcp::Grant>,
    pub at: Instant,
}

impl LaunchSpec {
    // Must be called inside the host runtime.
    pub fn launch(&self) -> Result<Launched, HarnessError> {
        let session_id = SessionId::generate();
        let grant = (self.mcp.as_ref()).map(|server| {
            server.grant(mcp::Origin {
                thread_id: self.thread_id,
                session_id,
            })
        });
        let HarnessSession { input, output } = self.harness.start(StartOptions {
            session_id,
            thread_id: self.thread_id,
            cwd: self.cwd.clone(),
            add_dirs: vec![self.attachments_dir.clone()],
            resume: self.resume.clone(),
            fork: self.fork,
            config: self.config.clone(),
            mcp: grant.as_ref().map(|grant| grant.endpoint().clone()),
            suggest: self.suggest,
            auto_compact: self.auto_compact,
        })?;
        Ok(Launched {
            session_id,
            config: self.config.clone(),
            suggest: self.suggest,
            auto_compact: self.auto_compact,
            input,
            output,
            said: Vec::new(),
            grant,
            at: Instant::now(),
        })
    }

    fn wanted(&self) -> Wanted {
        Wanted {
            harness_id: self.harness_id.clone(),
            cwd: self.cwd.clone(),
            resume: self.resume.clone(),
            fork: self.fork,
            config: self.config.clone(),
            suggest: self.suggest,
            auto_compact: self.auto_compact,
        }
    }
}

impl Launched {
    // `None` if it ended while it waited.
    fn awake(mut self) -> Option<Self> {
        loop {
            match self.output.try_recv() {
                Ok(HarnessOutput::Exited(_)) | Err(TryRecvError::Disconnected) => return None,
                Ok(output) => self.said.push(output),
                Err(TryRecvError::Empty) => return Some(self),
            }
        }
    }
}

// What a message needs of a session; the access doesn't matter, since a live one can change it.
#[derive(Clone)]
struct Wanted {
    harness_id: HarnessId,
    cwd: PathBuf,
    resume: Option<String>,
    fork: bool,
    config: RunConfig,
    suggest: bool,
    auto_compact: AutoCompact,
}

impl Wanted {
    fn fits(&self, other: &Self) -> bool {
        self.harness_id == other.harness_id
            && self.cwd == other.cwd
            && self.resume == other.resume
            && self.fork == other.fork
            && self.suggest == other.suggest
            && self.auto_compact == other.auto_compact
            && !self.config.needs_restart(&other.config)
    }
}

struct Entry {
    project_id: ProjectId,
    started_as: Wanted,
    launched: Launched,
    deadline: Instant,
}

// Dropping an entry ends its agent.
#[derive(Default)]
pub(crate) struct Pool(HashMap<ThreadId, Entry>);

impl Pool {
    // Whether a fitting session is waiting already, which then waits a while longer.
    fn renew(&mut self, thread_id: ThreadId, wanted: &Wanted) -> bool {
        let Some(entry) = self.0.get_mut(&thread_id) else {
            return false;
        };
        let fits = entry.started_as.fits(wanted) && !entry.launched.input.is_closed();
        if fits {
            entry.deadline = Instant::now() + KEEP;
        }
        fits
    }

    fn put(&mut self, spec: &LaunchSpec, launched: Launched) {
        let entry = Entry {
            project_id: spec.project_id,
            started_as: spec.wanted(),
            launched,
            deadline: Instant::now() + KEEP,
        };
        self.0.insert(spec.thread_id, entry);
        while self.0.len() > MAX {
            let oldest = (self.0.iter()).min_by_key(|(_, entry)| entry.deadline);
            let Some(id) = oldest.map(|(id, _)| *id) else {
                break;
            };
            self.0.remove(&id);
        }
    }

    // One that doesn't fit, or has ended, is dropped.
    fn take(&mut self, thread_id: ThreadId, wanted: &Wanted) -> Option<Launched> {
        let entry = self.0.remove(&thread_id)?;
        (entry.started_as.fits(wanted))
            .then(|| entry.launched.awake())
            .flatten()
    }

    pub fn discard(&mut self, thread_id: ThreadId) {
        self.0.remove(&thread_id);
    }

    pub fn discard_project(&mut self, project_id: ProjectId) {
        self.0.retain(|_, entry| entry.project_id != project_id);
    }

    // When to look at `session_id` again; `None` once it's no longer waiting.
    fn expire(&mut self, thread_id: ThreadId, session_id: SessionId) -> Option<Instant> {
        let entry = (self.0.get(&thread_id)).filter(|e| e.launched.session_id == session_id)?;
        if entry.deadline > Instant::now() {
            return Some(entry.deadline);
        }
        tracing::info!(%thread_id, "ending an agent started early that no message came for");
        self.0.remove(&thread_id);
        None
    }
}

// For a thread that doesn't exist yet.
pub(crate) async fn prepare_new(
    shared: &Shared,
    thread_id: ThreadId,
    new: NewSession,
    suggest: bool,
) -> Result<(), HostError> {
    let spec = (shared.with(move |core| core.new_session(thread_id, new, suggest))).await??;
    prepare(shared, spec, true).await
}

// `new`: the thread had no owner yet. If it has one by the time the agent is started, its first
// message came first and has a session of its own.
pub(crate) async fn prepare(shared: &Shared, spec: LaunchSpec, new: bool) -> Result<(), HostError> {
    let (thread_id, wanted) = (spec.thread_id, spec.wanted());
    if (shared.with(move |core| core.warm.renew(thread_id, &wanted))).await? {
        return Ok(());
    }
    let launched = spec.launch()?;
    let session_id = launched.session_id;
    tracing::info!(%thread_id, harness = %spec.harness_id, "starting an agent early");
    shared
        .with(move |core| {
            if !(new && core.started_owner(thread_id).is_some()) {
                core.warm.put(&spec, launched);
            }
        })
        .await?;
    let shared = shared.clone();
    tokio::spawn(async move {
        let mut deadline = Instant::now() + KEEP;
        loop {
            tokio::time::sleep_until(deadline).await;
            match shared
                .with(move |core| core.warm.expire(thread_id, session_id))
                .await
            {
                Ok(Some(later)) => deadline = later,
                _ => break,
            }
        }
    });
    Ok(())
}

// The session waiting for this thread, or a new one. The second value is whether it waited.
pub(crate) async fn take_or_launch(
    shared: &Shared,
    spec: LaunchSpec,
) -> Result<(Launched, bool), HostError> {
    let (thread_id, wanted) = (spec.thread_id, spec.wanted());
    let waiting = (shared.with(move |core| core.warm.take(thread_id, &wanted))).await?;
    Ok(match waiting {
        Some(launched) => (launched, true),
        None => (spec.launch()?, false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FakeHarness;

    #[tokio::test]
    async fn one_nothing_came_for_expires_unless_renewed() {
        let spec = LaunchSpec {
            thread_id: ThreadId::generate(),
            project_id: ProjectId::generate(),
            harness_id: FakeHarness::id(),
            harness: Arc::new(FakeHarness::new()),
            cwd: PathBuf::new(),
            attachments_dir: PathBuf::new(),
            resume: None,
            fork: false,
            config: RunConfig::default(),
            mcp: None,
            suggest: false,
            auto_compact: AutoCompact::default(),
        };
        let id = spec.thread_id;
        let mut pool = Pool::default();
        let launched = spec.launch().unwrap();
        let session_id = launched.session_id;
        pool.put(&spec, launched);
        assert!(pool.expire(id, session_id).is_some(), "not due yet");

        pool.0.get_mut(&id).unwrap().deadline = Instant::now();
        assert!(pool.renew(id, &spec.wanted()));
        assert!(pool.expire(id, session_id).is_some(), "renewed");
        assert_eq!(pool.expire(id, SessionId::generate()), None);

        pool.0.get_mut(&id).unwrap().deadline = Instant::now();
        assert_eq!(pool.expire(id, session_id), None);
        assert!(pool.take(id, &spec.wanted()).is_none());
    }
}
