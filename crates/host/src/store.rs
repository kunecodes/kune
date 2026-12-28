mod migrations;

use std::{path::Path, time::Duration};

use protocol::{
    Gap, HarnessId, HostPath, Project, ProjectIcon, ProjectId, Seq, Thread, ThreadEvent, ThreadId,
    ThreadState, Timestamp,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

use self::migrations::MIGRATIONS;

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("stored JSON is invalid")]
    Json(#[from] serde_json::Error),
    #[error("database schema version {found} is newer than this build supports ({supported})")]
    TooNew { found: usize, supported: usize },
    #[error("stored events of thread {thread_id} skip a seq: {gap}")]
    Gap { thread_id: ThreadId, gap: Gap },
}

// How much of a harness's limit was used, per mille, at some time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct UsageSample {
    pub at: Timestamp,
    pub used: u32,
}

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
        schema_version(&self.conn)
    }

    pub fn projects(&self) -> Result<Vec<Project>, StoreError> {
        self.json_rows(
            "SELECT json FROM projects WHERE NOT hidden ORDER BY rowid",
            [],
        )
    }

    pub fn hidden_project(&self, root: &HostPath) -> Result<Option<Project>, StoreError> {
        let hidden: Vec<Project> = self.json_rows("SELECT json FROM projects WHERE hidden", [])?;
        Ok(hidden.into_iter().find(|project| project.root == *root))
    }

    pub fn hide_project(&self, id: ProjectId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE projects SET hidden = 1 WHERE id = ?1",
            [id.to_string()],
        )?;
        Ok(())
    }

    // Listed last, like a new one.
    pub fn show_project(&self, id: ProjectId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE projects SET hidden = 0, rowid = (SELECT MAX(rowid) + 1 FROM projects)
             WHERE id = ?1",
            [id.to_string()],
        )?;
        Ok(())
    }

    pub fn project(&self, id: ProjectId) -> Result<Option<Project>, StoreError> {
        self.json_row("SELECT json FROM projects WHERE id = ?1", [id.to_string()])
    }

    pub fn put_project(&self, project: &Project) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO projects (id, json) VALUES (?1, ?2)
             ON CONFLICT (id) DO UPDATE SET json = excluded.json",
            params![project.id.to_string(), to_json(project)?],
        )?;
        Ok(())
    }

    pub fn project_icon(&self, id: ProjectId) -> Result<Option<ProjectIcon>, StoreError> {
        self.json_row(
            "SELECT icon FROM projects WHERE id = ?1 AND icon IS NOT NULL",
            [id.to_string()],
        )
    }

    // With the project, which says whether it has one.
    pub fn put_project_icon(
        &self,
        project: &Project,
        icon: Option<&ProjectIcon>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE projects SET json = ?2, icon = ?3 WHERE id = ?1",
            params![
                project.id.to_string(),
                to_json(project)?,
                icon.map(to_json).transpose()?
            ],
        )?;
        Ok(())
    }

    pub fn delete_project(&self, id: ProjectId) -> Result<bool, StoreError> {
        let deleted = self
            .conn
            .execute("DELETE FROM projects WHERE id = ?1", [id.to_string()])?;
        Ok(deleted > 0)
    }

    pub fn threads(&self) -> Result<Vec<Thread>, StoreError> {
        self.threads_where_hidden(false)
    }

    pub fn hidden_threads(&self) -> Result<Vec<Thread>, StoreError> {
        self.threads_where_hidden(true)
    }

    fn threads_where_hidden(&self, hidden: bool) -> Result<Vec<Thread>, StoreError> {
        self.json_rows(
            "SELECT threads.json FROM threads JOIN projects ON projects.id = threads.project_id
             WHERE projects.hidden = ?1 ORDER BY threads.rowid",
            [hidden],
        )
    }

    pub fn thread(&self, id: ThreadId) -> Result<Option<Thread>, StoreError> {
        self.json_row("SELECT json FROM threads WHERE id = ?1", [id.to_string()])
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

    pub fn append_thread_event(
        &self,
        thread_id: ThreadId,
        seq: Seq,
        event: &ThreadEvent,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO thread_events (thread_id, seq, json) VALUES (?1, ?2, ?3)",
            params![thread_id.to_string(), seq.0 as i64, to_json(event)?],
        )?;
        Ok(())
    }

    pub fn thread_events(
        &self,
        thread_id: ThreadId,
        after: Seq,
    ) -> Result<Vec<(Seq, ThreadEvent)>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT seq, json FROM thread_events WHERE thread_id = ?1 AND seq > ?2 ORDER BY seq",
        )?;
        let rows = stmt.query_map(params![thread_id.to_string(), after.0 as i64], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (seq, json) = row?;
            Ok((Seq(seq as u64), from_json(&json)?))
        })
        .collect()
    }

    pub fn thread_state(&self, thread_id: ThreadId) -> Result<ThreadState, StoreError> {
        let mut state = ThreadState::new(thread_id);
        for (seq, event) in self.thread_events(thread_id, Seq::ZERO)? {
            state
                .apply(seq, &event)
                .map_err(|gap| StoreError::Gap { thread_id, gap })?;
        }
        Ok(state)
    }

    pub fn add_usage_sample(
        &self,
        harness: &HarnessId,
        limit: &str,
        sample: UsageSample,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO usage_samples (harness, limit_id, at, used)
             VALUES (?1, ?2, ?3, ?4)",
            params![harness.as_str(), limit, sample.at.0, sample.used],
        )?;
        Ok(())
    }

    // Oldest first.
    pub fn usage_samples(
        &self,
        harness: &HarnessId,
        limit: &str,
    ) -> Result<Vec<UsageSample>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT at, used FROM usage_samples WHERE harness = ?1 AND limit_id = ?2 ORDER BY at",
        )?;
        let rows = stmt.query_map(params![harness.as_str(), limit], |row| {
            Ok(UsageSample {
                at: Timestamp(row.get(0)?),
                used: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn delete_usage_samples(&self, harness: &HarnessId) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM usage_samples WHERE harness = ?1",
            [harness.as_str()],
        )?;
        Ok(())
    }

    pub fn delete_usage_samples_before(&self, at: Timestamp) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM usage_samples WHERE at < ?1", [at.0])?;
        Ok(())
    }

    pub fn checkpoint(&self) -> Result<(), StoreError> {
        self.conn
            .pragma_update(None, "wal_checkpoint", "TRUNCATE")?;
        Ok(())
    }

    fn json_rows<T: DeserializeOwned>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<T>, StoreError> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map(params, |row| row.get::<_, String>(0))?;
        rows.map(|json| from_json(&json?)).collect()
    }

    fn json_row<T: DeserializeOwned>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Option<T>, StoreError> {
        self.conn
            .prepare_cached(sql)?
            .query_row(params, |row| row.get::<_, String>(0))
            .optional()?
            .map(|json| from_json(&json))
            .transpose()
    }

    fn init(mut conn: Connection) -> Result<Self, StoreError> {
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut conn, MIGRATIONS)?;
        Ok(Self { conn })
    }
}

fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<(), StoreError> {
    let found = schema_version(conn)?;
    if found > migrations.len() {
        return Err(StoreError::TooNew {
            found,
            supported: migrations.len(),
        });
    }
    for (version, sql) in migrations.iter().enumerate().skip(found) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", version as i64 + 1)?;
        tx.commit()?;
    }
    Ok(())
}

fn schema_version(conn: &Connection) -> Result<usize, StoreError> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    Ok(version as usize)
}

fn to_json(value: &impl Serialize) -> Result<String, StoreError> {
    Ok(serde_json::to_string(value)?)
}

fn from_json<T: DeserializeOwned>(json: &str) -> Result<T, StoreError> {
    Ok(serde_json::from_str(json)?)
}

#[cfg(test)]
mod tests {
    use protocol::{EndReason, Session, SessionId, ThreadStatus, TurnId};

    use super::*;
    use crate::{harness::ENDED_BY_WINDOWS, shared::set_idle};

    fn project(name: &str) -> Project {
        Project {
            id: ProjectId::generate(),
            name: name.into(),
            root: format!("/src/{name}").into(),
            created_at: Timestamp(1),
            custom_icon: false,
            secrets: Vec::new(),
        }
    }

    fn thread(project_id: ProjectId, title: &str) -> Thread {
        Thread {
            id: ThreadId::generate(),
            project_id,
            title: title.into(),
            harness: HarnessId::CLAUDE_CODE,
            worktree: None,
            status: ThreadStatus::Idle,
            archived: false,
            pinned_at: None,
            parent: None,
            unread: false,
            muted: false,
            forked_from: None,
            hidden: None,
            config: Default::default(),
            created_at: Timestamp(1),
            updated_at: Timestamp(1),
        }
    }

    #[test]
    fn threads_round_trip_and_upsert_in_place() {
        let store = Store::open_in_memory().unwrap();
        let p = project("p");
        store.put_project(&p).unwrap();
        let (mut a, b) = (thread(p.id, "a"), thread(p.id, "b"));
        store.put_thread(&a).unwrap();
        store.put_thread(&b).unwrap();
        a.title = "renamed".into();
        a.archived = true;
        store.put_thread(&a).unwrap();
        assert_eq!(store.threads().unwrap(), [a.clone(), b]);
        assert_eq!(store.thread(a.id).unwrap(), Some(a));
        assert_eq!(store.thread(ThreadId::generate()).unwrap(), None);
    }

    #[test]
    fn deleting_a_project_deletes_its_threads() {
        let store = Store::open_in_memory().unwrap();
        let (p, q) = (project("p"), project("q"));
        store.put_project(&p).unwrap();
        store.put_project(&q).unwrap();
        store.put_thread(&thread(p.id, "a")).unwrap();
        let kept = thread(q.id, "b");
        store.put_thread(&kept).unwrap();
        store.delete_project(p.id).unwrap();
        assert_eq!(store.threads().unwrap(), [kept]);
    }

    fn turn_started(at: i64) -> ThreadEvent {
        ThreadEvent::TurnStarted {
            turn_id: TurnId::generate(),
            session_id: SessionId::generate(),
            at: Timestamp(at),
        }
    }

    #[test]
    fn thread_events_append_in_order_and_read_after_a_seq() {
        let store = Store::open_in_memory().unwrap();
        let p = project("p");
        store.put_project(&p).unwrap();
        let (a, b) = (thread(p.id, "a"), thread(p.id, "b"));
        store.put_thread(&a).unwrap();
        store.put_thread(&b).unwrap();
        let events: Vec<_> = (1..=3).map(turn_started).collect();
        for (ix, event) in events.iter().enumerate() {
            store
                .append_thread_event(a.id, Seq(ix as u64 + 1), event)
                .unwrap();
        }
        store
            .append_thread_event(b.id, Seq(1), &turn_started(9))
            .unwrap();

        let all = store.thread_events(a.id, Seq::ZERO).unwrap();
        assert_eq!(
            all,
            [
                (Seq(1), events[0].clone()),
                (Seq(2), events[1].clone()),
                (Seq(3), events[2].clone()),
            ]
        );
        assert_eq!(
            store.thread_events(a.id, Seq(2)).unwrap(),
            [(Seq(3), events[2].clone())]
        );
        assert_eq!(store.thread_events(a.id, Seq(3)).unwrap(), []);
        assert!(matches!(
            store.append_thread_event(a.id, Seq(2), &turn_started(4)),
            Err(StoreError::Sqlite(_))
        ));
    }

    #[test]
    fn thread_state_replays_the_events_and_refuses_a_gap() {
        let store = Store::open_in_memory().unwrap();
        let p = project("p");
        store.put_project(&p).unwrap();
        let t = thread(p.id, "t");
        store.put_thread(&t).unwrap();
        assert_eq!(store.thread_state(t.id).unwrap(), ThreadState::new(t.id));

        let started = turn_started(1);
        store.append_thread_event(t.id, Seq(1), &started).unwrap();
        let state = store.thread_state(t.id).unwrap();
        assert_eq!(state.seq, Seq(1));
        assert!(state.active_turn.is_some());

        store
            .append_thread_event(t.id, Seq(3), &turn_started(2))
            .unwrap();
        assert!(matches!(
            store.thread_state(t.id),
            Err(StoreError::Gap { thread_id, .. }) if thread_id == t.id
        ));
    }

    #[test]
    fn only_a_crash_that_was_a_windows_shutdown_becomes_idle() {
        let store = Store::open_in_memory().unwrap();
        let p = project("p");
        store.put_project(&p).unwrap();
        for (code, expected) in [
            (ENDED_BY_WINDOWS, ThreadStatus::Idle),
            (1, ThreadStatus::Errored),
        ] {
            let mut t = thread(p.id, "t");
            t.status = ThreadStatus::Errored;
            store.put_thread(&t).unwrap();
            let session_id = SessionId::generate();
            let events = [
                ThreadEvent::SessionStarted(Session {
                    id: session_id,
                    thread_id: t.id,
                    harness: HarnessId::CLAUDE_CODE,
                    harness_session_id: None,
                    model: None,
                    picked_model: None,
                    started_at: Timestamp(1),
                    ended_at: None,
                    end_reason: None,
                }),
                ThreadEvent::SessionEnded {
                    session_id,
                    reason: EndReason::Crashed {
                        code: Some(code),
                        message: None,
                    },
                    at: Timestamp(2),
                },
            ];
            for (seq, event) in (1..).map(Seq).zip(&events) {
                store.append_thread_event(t.id, seq, event).unwrap();
            }
            let mut threads = [t];
            set_idle(&store, &mut threads).unwrap();
            assert_eq!(threads[0].status, expected);
        }
    }

    #[test]
    fn opens_and_migrates_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.db");
        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
        store.put_project(&project("kune")).unwrap();
        drop(store);

        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
        assert_eq!(store.projects().unwrap().len(), 1);
    }

    #[test]
    fn rejects_a_newer_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.db");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(matches!(
            Store::open(&path),
            Err(StoreError::TooNew {
                found: 99,
                supported
            }) if supported == MIGRATIONS.len()
        ));
    }

    #[test]
    fn a_failed_migration_keeps_the_last_good_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        let migrations = [
            "CREATE TABLE a (x INTEGER) STRICT;",
            "CREATE TABLE b (; nonsense",
        ];
        assert!(migrate(&mut conn, &migrations).is_err());
        assert_eq!(schema_version(&conn).unwrap(), 1);
        let b_exists: bool = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'b')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!b_exists);

        let fixed = [
            "CREATE TABLE a (x INTEGER) STRICT;",
            "CREATE TABLE b (y INTEGER) STRICT;",
        ];
        migrate(&mut conn, &fixed).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), 2);
    }
}
