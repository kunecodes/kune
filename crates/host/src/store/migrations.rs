/// Each entry moves the schema up one version; `PRAGMA user_version` is the number applied.
/// Only ever append.
pub(super) const MIGRATIONS: &[&str] = &[r#"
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
