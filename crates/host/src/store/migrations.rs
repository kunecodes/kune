// Only ever append: `PRAGMA user_version` counts the entries applied, so shipped ones must
// never change.
pub(super) const MIGRATIONS: &[&str] = &[r#"
    CREATE TABLE projects (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL CHECK (json_valid(json))
    ) STRICT;
"#];
