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
    "ALTER TABLE projects ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;",
    r#"
    CREATE TABLE usage_samples (
        harness TEXT NOT NULL,
        limit_id TEXT NOT NULL,
        at INTEGER NOT NULL,
        used INTEGER NOT NULL,
        PRIMARY KEY (harness, limit_id, at)
    ) STRICT, WITHOUT ROWID;
    "#,
    "ALTER TABLE projects ADD COLUMN icon TEXT CHECK (icon IS NULL OR json_valid(icon));",
];
