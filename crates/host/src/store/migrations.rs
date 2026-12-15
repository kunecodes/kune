// Only ever append: `PRAGMA user_version` counts the entries applied, so shipped ones must
// never change.
pub(super) const MIGRATIONS: &[&str] = &[
    r#"
    CREATE TABLE projects (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL CHECK (json_valid(json))
    ) STRICT;
    "#,
    r#"
    CREATE TABLE threads (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
        json TEXT NOT NULL CHECK (json_valid(json))
    ) STRICT;
    CREATE INDEX threads_project_id ON threads (project_id);
    "#,
    r#"
    CREATE TABLE thread_events (
        thread_id TEXT NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        json TEXT NOT NULL CHECK (json_valid(json)),
        PRIMARY KEY (thread_id, seq)
    ) STRICT, WITHOUT ROWID;
    "#,
    r#"
    CREATE TABLE paired_devices (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL CHECK (json_valid(json))
    ) STRICT;
    "#,
];
