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
    use protocol::{SessionId, ThreadStatus, TurnId};

    use super::*;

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
    fn a_thread_needs_its_project() {
        let store = Store::open_in_memory().unwrap();
        let orphan = thread(ProjectId::generate(), "orphan");
        assert!(matches!(
            store.put_thread(&orphan),
            Err(StoreError::Sqlite(_))
        ));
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

    #[test]
    fn a_hidden_project_and_its_threads_come_back_last() {
        let store = Store::open_in_memory().unwrap();
        let (p, q) = (project("p"), project("q"));
        store.put_project(&p).unwrap();
        store.put_project(&q).unwrap();
        let (a, b) = (thread(p.id, "a"), thread(q.id, "b"));
        store.put_thread(&a).unwrap();
        store.put_thread(&b).unwrap();

        store.hide_project(p.id).unwrap();
        assert_eq!(store.projects().unwrap(), std::slice::from_ref(&q));
        assert_eq!(store.threads().unwrap(), std::slice::from_ref(&b));
        assert_eq!(store.hidden_threads().unwrap(), std::slice::from_ref(&a));
        assert_eq!(store.hidden_project(&p.root).unwrap(), Some(p.clone()));
        assert_eq!(store.hidden_project(&q.root).unwrap(), None);

        store.show_project(p.id).unwrap();
        assert_eq!(store.projects().unwrap(), [q, p]);
        assert_eq!(store.threads().unwrap(), [a, b]);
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
    fn thread_events_need_their_thread_and_go_with_it() {
        let store = Store::open_in_memory().unwrap();
        assert!(
            store
                .append_thread_event(ThreadId::generate(), Seq(1), &turn_started(1))
                .is_err()
        );
        let p = project("p");
        store.put_project(&p).unwrap();
        let t = thread(p.id, "t");
        store.put_thread(&t).unwrap();
        store
            .append_thread_event(t.id, Seq(1), &turn_started(1))
            .unwrap();
        store.delete_project(p.id).unwrap();
        assert_eq!(store.thread_events(t.id, Seq::ZERO).unwrap(), []);
    }

    #[test]
    fn usage_samples_are_kept_by_limit_and_pruned() {
        let store = Store::open_in_memory().unwrap();
        let (claude, codex) = (HarnessId::CLAUDE_CODE, HarnessId::CODEX);
        let sample = |at, used| UsageSample {
            at: Timestamp(at),
            used,
        };
        for (harness, limit, at, used) in [
            (&claude, "session", 2, 20),
            (&claude, "session", 1, 10),
            (&claude, "weekly", 1, 5),
            (&codex, "session", 1, 7),
        ] {
            (store.add_usage_sample(harness, limit, sample(at, used))).unwrap();
        }
        assert_eq!(
            store.usage_samples(&claude, "session").unwrap(),
            [sample(1, 10), sample(2, 20)]
        );
        store.delete_usage_samples_before(Timestamp(2)).unwrap();
        assert_eq!(
            store.usage_samples(&claude, "session").unwrap(),
            [sample(2, 20)]
        );
        assert_eq!(store.usage_samples(&codex, "session").unwrap(), []);
        store.delete_usage_samples(&claude).unwrap();
        assert_eq!(store.usage_samples(&claude, "session").unwrap(), []);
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

    #[test]
    fn projects_round_trip_in_insertion_order() {
        let store = Store::open_in_memory().unwrap();
        let (a, b, c) = (project("a"), project("b"), project("c"));
        for p in [&b, &a, &c] {
            store.put_project(p).unwrap();
        }
        assert_eq!(store.projects().unwrap(), [b.clone(), a.clone(), c]);
        assert_eq!(store.project(a.id).unwrap(), Some(a));
        assert_eq!(store.project(ProjectId::generate()).unwrap(), None);
    }

    #[test]
    fn put_replaces_in_place() {
        let store = Store::open_in_memory().unwrap();
        let (mut a, b) = (project("a"), project("b"));
        store.put_project(&a).unwrap();
        store.put_project(&b).unwrap();
        a.name = "renamed".into();
        store.put_project(&a).unwrap();
        assert_eq!(store.projects().unwrap(), [a, b]);
    }

    #[test]
    fn a_projects_icon_outlives_other_changes() {
        let store = Store::open_in_memory().unwrap();
        let mut p = project("p");
        store.put_project(&p).unwrap();
        assert_eq!(store.project_icon(p.id).unwrap(), None);

        let icon = ProjectIcon {
            media_type: "image/png".into(),
            data: "AA==".into(),
        };
        p.custom_icon = true;
        store.put_project_icon(&p, Some(&icon)).unwrap();
        p.name = "renamed".into();
        store.put_project(&p).unwrap();
        assert_eq!(store.project_icon(p.id).unwrap(), Some(icon));
        assert_eq!(store.projects().unwrap(), std::slice::from_ref(&p));

        store.put_project_icon(&p, None).unwrap();
        assert_eq!(store.project_icon(p.id).unwrap(), None);
    }

    #[test]
    fn deletes_projects() {
        let store = Store::open_in_memory().unwrap();
        let (a, b) = (project("a"), project("b"));
        store.put_project(&a).unwrap();
        store.put_project(&b).unwrap();
        assert!(store.delete_project(a.id).unwrap());
        assert!(!store.delete_project(a.id).unwrap());
        assert_eq!(store.projects().unwrap(), [b]);
    }

    #[test]
    fn rejects_invalid_json() {
        let store = Store::open_in_memory().unwrap();
        let insert = store.conn.execute(
            "INSERT INTO projects (id, json) VALUES ('x', 'not json')",
            [],
        );
        assert!(insert.is_err());
    }

    #[test]
    fn unreadable_rows_are_json_errors() {
        let store = Store::open_in_memory().unwrap();
        store
            .conn
            .execute("INSERT INTO projects (id, json) VALUES ('x', '{}')", [])
            .unwrap();
        assert!(matches!(store.projects(), Err(StoreError::Json(_))));
    }

    #[test]
    fn checkpoint_truncates_the_wal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.db");
        let store = Store::open(&path).unwrap();
        store.put_project(&project("kune")).unwrap();
        let wal = dir.path().join("host.db-wal");
        assert!(std::fs::metadata(&wal).unwrap().len() > 0);
        store.checkpoint().unwrap();
        assert_eq!(std::fs::metadata(&wal).unwrap().len(), 0);
        assert_eq!(store.projects().unwrap().len(), 1);
    }
}
