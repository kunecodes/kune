mod migrations;

use std::{path::Path, time::Duration};

use protocol::{Project, ProjectId};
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
        let mut stmt = self
            .conn
            .prepare_cached("SELECT json FROM projects ORDER BY rowid")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|json| from_json(&json?)).collect()
    }

    pub fn project(&self, id: ProjectId) -> Result<Option<Project>, StoreError> {
        self.conn
            .prepare_cached("SELECT json FROM projects WHERE id = ?1")?
            .query_row([id.to_string()], |row| row.get::<_, String>(0))
            .optional()?
            .map(|json| from_json(&json))
            .transpose()
    }

    pub fn put_project(&self, project: &Project) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO projects (id, json) VALUES (?1, ?2)
             ON CONFLICT (id) DO UPDATE SET json = excluded.json",
            params![project.id.to_string(), to_json(project)?],
        )?;
        Ok(())
    }

    pub fn delete_project(&self, id: ProjectId) -> Result<bool, StoreError> {
        let deleted = self
            .conn
            .execute("DELETE FROM projects WHERE id = ?1", [id.to_string()])?;
        Ok(deleted > 0)
    }

    pub fn close(self) -> Result<(), StoreError> {
        self.conn
            .pragma_update(None, "wal_checkpoint", "TRUNCATE")?;
        self.conn.close().map_err(|(_, error)| error)?;
        Ok(())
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
    use protocol::Timestamp;

    use super::*;

    fn project(name: &str) -> Project {
        Project {
            id: ProjectId::generate(),
            name: name.into(),
            root: format!("/src/{name}").into(),
            created_at: Timestamp(1),
        }
    }

    #[test]
    fn opens_and_migrates_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.db");
        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
        store.put_project(&project("kune")).unwrap();
        store.close().unwrap();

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
    fn closing_checkpoints_the_wal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.db");
        let store = Store::open(&path).unwrap();
        store.put_project(&project("kune")).unwrap();
        let wal = dir.path().join("host.db-wal");
        assert!(std::fs::metadata(&wal).unwrap().len() > 0);
        store.close().unwrap();
        assert!(std::fs::metadata(&wal).map_or(true, |m| m.len() == 0));
    }
}
