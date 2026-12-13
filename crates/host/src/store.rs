use std::{io, path::Path, sync::mpsc, time::Duration};

use protocol::{
    EndReason, Project, ProjectId, Seq, Session, Thread, ThreadEvent, ThreadId, ThreadState,
    Timestamp,
};
use rusqlite::{Connection, params};
use serde::{Serialize, de::DeserializeOwned};
use tokio::sync::oneshot;

/// Each entry moves the schema up one version; `PRAGMA user_version` is the number applied.
/// Only ever append.
const MIGRATIONS: &[&str] = &[r#"
    CREATE TABLE projects (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL
    ) STRICT;

    CREATE TABLE threads (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
        json TEXT NOT NULL
    ) STRICT;
    CREATE INDEX threads_project_id ON threads (project_id);

    CREATE TABLE sessions (
        id TEXT PRIMARY KEY,
        thread_id TEXT NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
        json TEXT NOT NULL
    ) STRICT;
    CREATE INDEX sessions_thread_id ON sessions (thread_id);

    CREATE TABLE thread_events (
        thread_id TEXT NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        json TEXT NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (thread_id, seq)
    ) STRICT, WITHOUT ROWID;
"#];

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("stored JSON is invalid")]
    Json(#[from] serde_json::Error),
    #[error("database schema version {found} is newer than this build supports ({supported})")]
    TooNew { found: usize, supported: usize },
    #[error("events of thread {thread_id} are not contiguous: {reason}")]
    Corrupt { thread_id: ThreadId, reason: String },
    #[error("the store thread has stopped")]
    Closed,
}

/// The host's SQLite database. Blocking: the host uses it through a `StoreHandle`, which runs
/// it on a dedicated thread.
pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    pub fn schema_version(&self) -> Result<usize, StoreError> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        Ok(version as usize)
    }

    pub fn projects(&self) -> Result<Vec<Project>, StoreError> {
        self.json_rows("SELECT json FROM projects ORDER BY rowid", [])
    }

    pub fn put_project(&self, project: &Project) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO projects (id, json) VALUES (?1, ?2)
             ON CONFLICT (id) DO UPDATE SET json = excluded.json",
            params![project.id.to_string(), to_json(project)?],
        )?;
        Ok(())
    }

    /// Also deletes the project's threads, sessions and events.
    pub fn delete_project(&self, project_id: ProjectId) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM projects WHERE id = ?1",
            [project_id.to_string()],
        )?;
        Ok(())
    }

    pub fn threads(&self) -> Result<Vec<Thread>, StoreError> {
        self.json_rows("SELECT json FROM threads ORDER BY rowid", [])
    }

    pub fn put_thread(&self, thread: &Thread) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO threads (id, project_id, json) VALUES (?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET project_id = excluded.project_id, json = excluded.json",
            params![
                thread.id.to_string(),
                thread.project_id.to_string(),
                to_json(thread)?
            ],
        )?;
        Ok(())
    }

    pub fn sessions(&self, thread_id: ThreadId) -> Result<Vec<Session>, StoreError> {
        self.json_rows(
            "SELECT json FROM sessions WHERE thread_id = ?1 ORDER BY rowid",
            [thread_id.to_string()],
        )
    }

    pub fn put_session(&self, session: &Session) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO sessions (id, thread_id, json) VALUES (?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET json = excluded.json",
            params![
                session.id.to_string(),
                session.thread_id.to_string(),
                to_json(session)?
            ],
        )?;
        Ok(())
    }

    /// Fails if `seq` is already taken: events are never overwritten.
    pub fn append_event(
        &self,
        thread_id: ThreadId,
        seq: Seq,
        event: &ThreadEvent,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO thread_events (thread_id, seq, json, at) VALUES (?1, ?2, ?3, ?4)",
            params![
                thread_id.to_string(),
                seq_to_sql(seq),
                to_json(event)?,
                at.0
            ],
        )?;
        Ok(())
    }

    /// Ends every session still open, which only a host that didn't stop cleanly leaves
    /// behind: saves it as `Stopped` and appends its `SessionEnded` to the thread's log, in one
    /// transaction. Returns the threads it touched.
    pub fn end_open_sessions(&self, at: Timestamp) -> Result<Vec<ThreadId>, StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let sessions: Vec<Session> =
            self.json_rows("SELECT json FROM sessions ORDER BY rowid", [])?;
        let mut touched = Vec::new();
        for mut session in sessions.into_iter().filter(|s| s.ended_at.is_none()) {
            let last: i64 = self.conn.query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM thread_events WHERE thread_id = ?1",
                [session.thread_id.to_string()],
                |row| row.get(0),
            )?;
            let event = ThreadEvent::SessionEnded {
                session_id: session.id,
                reason: EndReason::Stopped,
                at,
            };
            self.append_event(session.thread_id, Seq(last as u64).next(), &event, at)?;
            session.ended_at = Some(at);
            session.end_reason = Some(EndReason::Stopped);
            self.put_session(&session)?;
            if !touched.contains(&session.thread_id) {
                touched.push(session.thread_id);
            }
        }
        tx.commit()?;
        Ok(touched)
    }

    /// Checkpoints the WAL into the database file and closes it.
    pub fn close(self) -> Result<(), StoreError> {
        self.conn
            .pragma_update(None, "wal_checkpoint", "TRUNCATE")?;
        self.conn.close().map_err(|(_, error)| error)?;
        Ok(())
    }

    /// The thread's events after `since`, in order.
    pub fn events_after(
        &self,
        thread_id: ThreadId,
        since: Seq,
    ) -> Result<Vec<(Seq, ThreadEvent)>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT seq, json FROM thread_events WHERE thread_id = ?1 AND seq > ?2 ORDER BY seq",
        )?;
        let rows = stmt.query_map(params![thread_id.to_string(), seq_to_sql(since)], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (seq, json) = row?;
            Ok((Seq(seq as u64), serde_json::from_str(&json)?))
        })
        .collect()
    }

    /// Rebuilds the thread's state by replaying all its events through the shared reducer.
    pub fn load_thread(&self, thread_id: ThreadId) -> Result<ThreadState, StoreError> {
        let mut state = ThreadState::new(thread_id);
        for (seq, event) in self.events_after(thread_id, Seq::ZERO)? {
            state
                .apply(seq, &event)
                .map_err(|gap| StoreError::Corrupt {
                    thread_id,
                    reason: gap.to_string(),
                })?;
        }
        Ok(state)
    }

    fn json_rows<T: DeserializeOwned>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<T>, StoreError> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map(params, |row| row.get::<_, String>(0))?;
        rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
    }

    fn init(conn: Connection) -> Result<Self, StoreError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&mut self) -> Result<(), StoreError> {
        let found = self.schema_version()?;
        if found > MIGRATIONS.len() {
            return Err(StoreError::TooNew {
                found,
                supported: MIGRATIONS.len(),
            });
        }
        for (version, sql) in MIGRATIONS.iter().enumerate().skip(found) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", version as i64 + 1)?;
            tx.commit()?;
        }
        Ok(())
    }
}

fn to_json(value: &impl Serialize) -> Result<String, StoreError> {
    Ok(serde_json::to_string(value)?)
}

fn seq_to_sql(seq: Seq) -> i64 {
    i64::try_from(seq.0).expect("seq fits in i64")
}

type Job = Box<dyn FnOnce(&mut Store) + Send>;

/// Async access to a `Store` running on its own thread. Cheap to clone; jobs run one at a
/// time, in the order they were sent. The thread exits once every handle is dropped.
#[derive(Clone)]
pub struct StoreHandle {
    tx: mpsc::Sender<Job>,
}

impl StoreHandle {
    pub fn spawn(mut store: Store) -> io::Result<(Self, std::thread::JoinHandle<()>)> {
        let (tx, rx) = mpsc::channel::<Job>();
        let thread = std::thread::Builder::new()
            .name("kune-store".into())
            .spawn(move || {
                for job in rx {
                    job(&mut store);
                }
                if let Err(error) = store.close() {
                    tracing::error!(%error, "failed to close the store");
                }
            })?;
        Ok((Self { tx }, thread))
    }

    /// Runs `f` on the store thread. Works on any executor.
    pub async fn call<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Store) -> Result<R, StoreError> + Send + 'static,
    ) -> Result<R, StoreError> {
        let (reply, rx) = oneshot::channel();
        let job: Job = Box::new(move |store| {
            let _ = reply.send(f(store));
        });
        self.tx.send(job).map_err(|_| StoreError::Closed)?;
        rx.await.map_err(|_| StoreError::Closed)?
    }
}

#[cfg(test)]
mod tests {
    use protocol::{HarnessId, Item, ItemKind, ItemStatus, SessionId, ThreadStatus};

    use super::*;

    fn project() -> Project {
        Project {
            id: ProjectId::generate(),
            name: "kune".into(),
            root: "/src/kune".into(),
            created_at: Timestamp(1),
        }
    }

    fn thread(project_id: ProjectId) -> Thread {
        Thread {
            id: ThreadId::generate(),
            project_id,
            title: "New thread".into(),
            harness: HarnessId::CLAUDE_CODE,
            worktree: None,
            status: ThreadStatus::Idle,
            archived: false,
            created_at: Timestamp(1),
            updated_at: Timestamp(1),
        }
    }

    fn message(session_id: SessionId, text: &str) -> ThreadEvent {
        ThreadEvent::ItemCompleted(Item {
            id: protocol::ItemId::generate(),
            session_id,
            turn_id: None,
            status: ItemStatus::Completed,
            created_at: Timestamp(1),
            kind: ItemKind::AssistantMessage { text: text.into() },
        })
    }

    #[test]
    fn opens_and_migrates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.db");
        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
        drop(store);
        Store::open(&path).unwrap();
    }

    #[test]
    fn rejects_newer_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.db");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(matches!(
            Store::open(&path),
            Err(StoreError::TooNew { found: 99, .. })
        ));
    }

    #[test]
    fn upserts_projects_and_threads() {
        let store = Store::open_in_memory().unwrap();
        let mut project = project();
        store.put_project(&project).unwrap();
        project.name = "renamed".into();
        store.put_project(&project).unwrap();
        assert_eq!(store.projects().unwrap(), vec![project.clone()]);

        let thread = thread(project.id);
        store.put_thread(&thread).unwrap();
        assert_eq!(store.threads().unwrap(), vec![thread]);
    }

    #[test]
    fn deleting_a_project_cascades() {
        let store = Store::open_in_memory().unwrap();
        let project = project();
        let thread = thread(project.id);
        store.put_project(&project).unwrap();
        store.put_thread(&thread).unwrap();
        store
            .append_event(
                thread.id,
                Seq(1),
                &message(SessionId::generate(), "hi"),
                Timestamp(2),
            )
            .unwrap();

        store.delete_project(project.id).unwrap();
        assert!(store.projects().unwrap().is_empty());
        assert!(store.threads().unwrap().is_empty());
        assert!(store.events_after(thread.id, Seq::ZERO).unwrap().is_empty());
    }

    #[test]
    fn events_replay_into_state() {
        let store = Store::open_in_memory().unwrap();
        let project = project();
        let thread = thread(project.id);
        store.put_project(&project).unwrap();
        store.put_thread(&thread).unwrap();

        let session_id = SessionId::generate();
        let events = [message(session_id, "one"), message(session_id, "two")];
        for (i, event) in events.iter().enumerate() {
            store
                .append_event(thread.id, Seq(i as u64 + 1), event, Timestamp(2))
                .unwrap();
        }

        let state = store.load_thread(thread.id).unwrap();
        assert_eq!(state.seq, Seq(2));
        assert_eq!(state.items.len(), 2);

        let after = store.events_after(thread.id, Seq(1)).unwrap();
        assert_eq!(after, vec![(Seq(2), events[1].clone())]);

        assert!(
            store
                .append_event(thread.id, Seq(2), &events[0], Timestamp(3))
                .is_err()
        );
    }

    #[test]
    fn events_come_back_in_seq_order_per_thread() {
        let store = Store::open_in_memory().unwrap();
        let project = project();
        let (a, b) = (thread(project.id), thread(project.id));
        store.put_project(&project).unwrap();
        store.put_thread(&a).unwrap();
        store.put_thread(&b).unwrap();
        let session_id = SessionId::generate();
        for seq in [10, 2, 9, 1, 3] {
            let event = message(session_id, &seq.to_string());
            store
                .append_event(a.id, Seq(seq), &event, Timestamp(1))
                .unwrap();
        }
        store
            .append_event(b.id, Seq(1), &message(session_id, "b"), Timestamp(1))
            .unwrap();

        let seqs = |since| -> Vec<u64> {
            store
                .events_after(a.id, Seq(since))
                .unwrap()
                .into_iter()
                .map(|(seq, _)| seq.0)
                .collect()
        };
        assert_eq!(seqs(0), [1, 2, 3, 9, 10]);
        assert_eq!(seqs(3), [9, 10]);
        assert_eq!(seqs(10), Vec::<u64>::new());
        assert_eq!(store.events_after(b.id, Seq::ZERO).unwrap().len(), 1);
        assert!(matches!(
            store.load_thread(a.id),
            Err(StoreError::Corrupt { .. })
        ));
    }

    #[test]
    fn gaps_are_corrupt() {
        let store = Store::open_in_memory().unwrap();
        let project = project();
        let thread = thread(project.id);
        store.put_project(&project).unwrap();
        store.put_thread(&thread).unwrap();
        store
            .append_event(
                thread.id,
                Seq(2),
                &message(SessionId::generate(), "x"),
                Timestamp(2),
            )
            .unwrap();
        assert!(matches!(
            store.load_thread(thread.id),
            Err(StoreError::Corrupt { .. })
        ));
    }

    #[test]
    fn stores_sessions() {
        let store = Store::open_in_memory().unwrap();
        let project = project();
        let thread = thread(project.id);
        store.put_project(&project).unwrap();
        store.put_thread(&thread).unwrap();
        let mut session = Session {
            id: SessionId::generate(),
            thread_id: thread.id,
            harness: HarnessId::CLAUDE_CODE,
            harness_session_id: None,
            model: None,
            started_at: Timestamp(1),
            ended_at: None,
            end_reason: None,
        };
        store.put_session(&session).unwrap();
        session.harness_session_id = Some("abc".into());
        store.put_session(&session).unwrap();
        assert_eq!(store.sessions(thread.id).unwrap(), vec![session]);
    }

    fn open_session(thread_id: ThreadId, ended: bool) -> Session {
        Session {
            id: SessionId::generate(),
            thread_id,
            harness: HarnessId::CLAUDE_CODE,
            harness_session_id: None,
            model: None,
            started_at: Timestamp(1),
            ended_at: ended.then_some(Timestamp(2)),
            end_reason: ended.then_some(EndReason::Completed),
        }
    }

    #[test]
    fn open_sessions_end_as_stopped() {
        let store = Store::open_in_memory().unwrap();
        let project = project();
        let (busy, quiet) = (thread(project.id), thread(project.id));
        store.put_project(&project).unwrap();
        store.put_thread(&busy).unwrap();
        store.put_thread(&quiet).unwrap();
        let done = open_session(busy.id, true);
        let open = open_session(busy.id, false);
        for (seq, session) in [(1, &done), (2, &open)] {
            store.put_session(session).unwrap();
            let started = ThreadEvent::SessionStarted(session.clone());
            store
                .append_event(busy.id, Seq(seq), &started, Timestamp(1))
                .unwrap();
        }
        store
            .append_event(busy.id, Seq(3), &message(open.id, "hi"), Timestamp(1))
            .unwrap();
        store.put_session(&open_session(quiet.id, true)).unwrap();

        assert_eq!(store.end_open_sessions(Timestamp(9)).unwrap(), [busy.id]);
        let state = store.load_thread(busy.id).unwrap();
        assert_eq!(state.seq, Seq(4));
        assert_eq!(state.sessions[1].end_reason, Some(EndReason::Stopped));
        assert_eq!(state.sessions[1].ended_at, Some(Timestamp(9)));
        let saved = store.sessions(busy.id).unwrap();
        assert_eq!(saved[0], done);
        assert_eq!(saved[1].end_reason, Some(EndReason::Stopped));
        assert!(store.end_open_sessions(Timestamp(10)).unwrap().is_empty());
    }

    #[test]
    fn closing_checkpoints_the_wal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.db");
        let store = Store::open(&path).unwrap();
        store.put_project(&project()).unwrap();
        let wal = dir.path().join("host.db-wal");
        assert!(std::fs::metadata(&wal).unwrap().len() > 0);
        store.close().unwrap();
        assert!(std::fs::metadata(&wal).map_or(true, |m| m.len() == 0));
        assert_eq!(Store::open(&path).unwrap().projects().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn handle_runs_jobs_on_the_store_thread() {
        let (store, thread) = StoreHandle::spawn(Store::open_in_memory().unwrap()).unwrap();
        let project = project();
        let put = project.clone();
        store.call(move |s| s.put_project(&put)).await.unwrap();
        let projects = store.call(|s| s.projects()).await.unwrap();
        assert_eq!(projects, vec![project]);
        drop(store);
        thread.join().unwrap();
    }
}
