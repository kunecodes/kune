use std::{
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use kune_proto::{AgentEvent, ModelChoice, PermissionMode, Thread, ThreadEvent};
use rusqlite::{Connection, OptionalExtension, Row, params};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, StoreError>;

const MIGRATIONS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS threads (
        id TEXT PRIMARY KEY,
        project_path TEXT NOT NULL,
        harness TEXT NOT NULL,
        title TEXT,
        created_at INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS events (
        thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        event TEXT NOT NULL,
        PRIMARY KEY (thread_id, seq)
    );",
    "ALTER TABLE threads ADD COLUMN session_id TEXT;",
    "ALTER TABLE events ADD COLUMN at INTEGER NOT NULL DEFAULT 0;",
    "ALTER TABLE threads ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;",
    "ALTER TABLE threads ADD COLUMN model TEXT; ALTER TABLE threads ADD COLUMN effort TEXT;",
    "ALTER TABLE threads ADD COLUMN fast INTEGER NOT NULL DEFAULT 0;",
    "ALTER TABLE threads ADD COLUMN permission_mode TEXT NOT NULL DEFAULT 'default';",
    "ALTER TABLE threads ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;",
];

const THREAD_COLUMNS: &str = "id, project_path, harness, title, created_at, pinned, archived, model, effort, fast, permission_mode,
    (SELECT COALESCE(MAX(seq), 0) FROM events WHERE events.thread_id = threads.id) AS last_seq,
    MAX(created_at, (SELECT COALESCE(MAX(at), 0) FROM events WHERE events.thread_id = threads.id)) AS last_at";

pub struct Store {
    db: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(db: Connection) -> Result<Self> {
        db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
        let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        for (index, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            db.execute_batch(sql)?;
            db.pragma_update(None, "user_version", (index + 1) as i64)?;
        }
        Ok(Self { db: Mutex::new(db) })
    }

    pub fn insert_thread(&self, thread: &Thread) -> Result<()> {
        self.db.lock().unwrap().execute(
            "INSERT INTO threads (id, project_path, harness, title, created_at, model, effort, fast, permission_mode)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                thread.id,
                thread.project_path,
                thread.harness,
                thread.title,
                thread.created_at,
                thread.choice.model,
                thread.choice.effort,
                thread.choice.fast,
                thread.permission_mode.as_str()
            ],
        )?;
        Ok(())
    }

    pub fn threads(&self) -> Result<Vec<Thread>> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare(&format!(
            "SELECT {THREAD_COLUMNS} FROM threads ORDER BY created_at DESC"
        ))?;
        let threads: Vec<Thread> = stmt
            .query_map([], thread_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(threads)
    }

    pub fn thread(&self, id: &str) -> Result<Option<Thread>> {
        let db = self.db.lock().unwrap();
        let thread = db
            .query_row(
                &format!("SELECT {THREAD_COLUMNS} FROM threads WHERE id = ?1"),
                [id],
                thread_row,
            )
            .optional()?;
        Ok(thread)
    }

    pub fn set_title(&self, thread_id: &str, title: &str) -> Result<()> {
        self.db.lock().unwrap().execute(
            "UPDATE threads SET title = ?2 WHERE id = ?1",
            params![thread_id, title],
        )?;
        Ok(())
    }

    pub fn set_pinned(&self, thread_id: &str, pinned: bool) -> Result<()> {
        self.db.lock().unwrap().execute(
            "UPDATE threads SET pinned = ?2 WHERE id = ?1",
            params![thread_id, pinned],
        )?;
        Ok(())
    }

    pub fn set_archived(&self, thread_id: &str, archived: bool) -> Result<()> {
        self.db.lock().unwrap().execute(
            "UPDATE threads SET archived = ?2 WHERE id = ?1",
            params![thread_id, archived],
        )?;
        Ok(())
    }

    // Its events go with it (ON DELETE CASCADE).
    pub fn delete_thread(&self, thread_id: &str) -> Result<()> {
        self.db
            .lock()
            .unwrap()
            .execute("DELETE FROM threads WHERE id = ?1", [thread_id])?;
        Ok(())
    }

    pub fn set_choice(&self, thread_id: &str, choice: &ModelChoice) -> Result<()> {
        self.db.lock().unwrap().execute(
            "UPDATE threads SET model = ?2, effort = ?3, fast = ?4 WHERE id = ?1",
            params![thread_id, choice.model, choice.effort, choice.fast],
        )?;
        Ok(())
    }

    pub fn set_permission_mode(&self, thread_id: &str, mode: PermissionMode) -> Result<()> {
        self.db.lock().unwrap().execute(
            "UPDATE threads SET permission_mode = ?2 WHERE id = ?1",
            params![thread_id, mode.as_str()],
        )?;
        Ok(())
    }

    pub fn session_id(&self, thread_id: &str) -> Result<Option<String>> {
        let db = self.db.lock().unwrap();
        let session = db
            .query_row(
                "SELECT session_id FROM threads WHERE id = ?1",
                [thread_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(session.flatten())
    }

    pub fn set_session_id(&self, thread_id: &str, session_id: &str) -> Result<()> {
        self.db.lock().unwrap().execute(
            "UPDATE threads SET session_id = ?2 WHERE id = ?1",
            params![thread_id, session_id],
        )?;
        Ok(())
    }

    // Numbers the event after the thread's last one.
    pub fn append(&self, thread_id: &str, event: AgentEvent) -> Result<ThreadEvent> {
        let json = serde_json::to_string(&event)?;
        let at = now_ms();
        let seq: i64 = self.db.lock().unwrap().query_row(
            "INSERT INTO events (thread_id, seq, event, at)
             VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM events WHERE thread_id = ?1), ?2, ?3)
             RETURNING seq",
            params![thread_id, json, at],
            |row| row.get(0),
        )?;
        Ok(ThreadEvent {
            thread_id: thread_id.to_owned(),
            seq: seq as u64,
            at,
            event,
        })
    }

    pub fn events_after(&self, thread_id: &str, after: u64) -> Result<Vec<ThreadEvent>> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare(
            "SELECT seq, at, event FROM events WHERE thread_id = ?1 AND seq > ?2 ORDER BY seq",
        )?;
        let rows: Vec<(i64, i64, String)> = stmt
            .query_map(params![thread_id, after as i64], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;

        rows.into_iter()
            .map(|(seq, at, json)| {
                Ok(ThreadEvent {
                    thread_id: thread_id.to_owned(),
                    seq: seq as u64,
                    at,
                    event: serde_json::from_str(&json)?,
                })
            })
            .collect()
    }

    // Threads whose last event isn't `done`: a turn the app quit or crashed during.
    pub fn open_turns(&self) -> Result<Vec<String>> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare(
            "SELECT e.thread_id, e.event FROM events e
             JOIN (SELECT thread_id, MAX(seq) AS seq FROM events GROUP BY thread_id) last
               ON last.thread_id = e.thread_id AND last.seq = e.seq",
        )?;
        let rows: Vec<(String, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;

        let mut open = Vec::new();
        for (thread_id, json) in rows {
            let event: AgentEvent = serde_json::from_str(&json)?;
            if !matches!(event, AgentEvent::Done { .. }) {
                open.push(thread_id);
            }
        }
        Ok(open)
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn thread_row(row: &Row) -> rusqlite::Result<Thread> {
    Ok(Thread {
        id: row.get("id")?,
        project_path: row.get("project_path")?,
        harness: row.get("harness")?,
        title: row.get("title")?,
        created_at: row.get("created_at")?,
        last_seq: row.get::<_, i64>("last_seq")? as u64,
        last_at: row.get("last_at")?,
        pinned: row.get("pinned")?,
        archived: row.get("archived")?,
        choice: ModelChoice {
            model: row.get("model")?,
            effort: row.get("effort")?,
            fast: row.get("fast")?,
        },
        permission_mode: PermissionMode::parse(&row.get::<_, String>("permission_mode")?),
    })
}
