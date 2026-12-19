use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use directories::ProjectDirs;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use studio_core::{ThemePreference, WindowPlacementState};
use thiserror::Error;
use uuid::Uuid;

use crate::auth::{AuthConfig, AuthMode};

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Could not determine default Peti data directory")]
    NoDataDir,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Space {
    pub id: String,
    pub name: String,
    pub color: String,
    pub icon: Option<String>,
    pub is_protected: bool,
    pub auth_mode: AuthMode,
    pub auth_config: AuthConfig,
    pub manual_buckets: Vec<String>,
    pub sort_order: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Space {
    pub fn new(
        name: String,
        color: String,
        icon: Option<String>,
        is_protected: bool,
        auth_config: AuthConfig,
        sort_order: i64,
    ) -> Self {
        let now = Utc::now();
        let auth_mode = auth_config.mode();
        Self {
            id: Uuid::new_v4().to_string(),
            name,
            color,
            icon,
            is_protected,
            auth_mode,
            auth_config,
            manual_buckets: Vec::new(),
            sort_order,
            created_at: now,
            updated_at: now,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: String,
    pub space_id: String,
    pub label: String,
    pub bucket: String,
    pub prefix: String,
    pub sort_order: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowseTab {
    pub id: String,
    pub space_id: String,
    pub bucket: String,
    pub prefix: String,
    pub title: String,
    pub sort_order: i64,
    pub is_active: bool,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferHistoryRecord {
    pub id: String,
    pub space_id: String,
    pub direction: String,
    pub bucket: String,
    pub object_key: String,
    pub local_path: String,
    pub size_bytes: u64,
    pub status: String,
    pub error_message: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Clone)]
pub struct Storage {
    conn: Arc<Mutex<Connection>>,
    db_path: Option<PathBuf>,
}

impl Storage {
    pub fn default_db_path() -> Result<PathBuf, StorageError> {
        let dirs = ProjectDirs::from("", "peti", "Peti").ok_or(StorageError::NoDataDir)?;
        Ok(dirs.data_dir().join("peti.db"))
    }

    pub fn open_default() -> Result<Self, StorageError> {
        let path = Self::default_db_path()?;
        Self::open(path)
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(&path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: Some(path),
        })
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: None,
        })
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn dump_raw_spaces_auth_json(&self) -> Result<Vec<String>, StorageError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT auth_config_json FROM spaces")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // ---- Spaces ----

    pub fn list_spaces(&self) -> Result<Vec<Space>, StorageError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, color, icon, is_protected, auth_mode, auth_config_json,
                    manual_buckets_json, sort_order, created_at, updated_at
             FROM spaces
             ORDER BY sort_order ASC, created_at ASC",
        )?;
        let rows = stmt.query_map([], row_to_space)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_space(&self, id: &str) -> Result<Option<Space>, StorageError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, name, color, icon, is_protected, auth_mode, auth_config_json,
                    manual_buckets_json, sort_order, created_at, updated_at
             FROM spaces WHERE id = ?1",
            params![id],
            row_to_space,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn upsert_space(&self, space: &Space) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap();
        let auth_mode = space.auth_config.mode().as_str();
        let auth_json = serde_json::to_string(&space.auth_config)?;
        let manual_buckets_json = serde_json::to_string(&space.manual_buckets)?;
        conn.execute(
            "INSERT INTO spaces (
                id, name, color, icon, is_protected, auth_mode, auth_config_json,
                manual_buckets_json, sort_order, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                color = excluded.color,
                icon = excluded.icon,
                is_protected = excluded.is_protected,
                auth_mode = excluded.auth_mode,
                auth_config_json = excluded.auth_config_json,
                manual_buckets_json = excluded.manual_buckets_json,
                sort_order = excluded.sort_order,
                updated_at = excluded.updated_at",
            params![
                space.id,
                space.name,
                space.color,
                space.icon,
                i64::from(space.is_protected),
                auth_mode,
                auth_json,
                manual_buckets_json,
                space.sort_order,
                space.created_at.to_rfc3339(),
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_space(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM spaces WHERE id = ?1", params![id])?;
        Ok(())
    }

    // ---- Bookmarks ----

    pub fn list_bookmarks(&self, space_id: &str) -> Result<Vec<Bookmark>, StorageError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, space_id, label, bucket, prefix, sort_order, created_at
             FROM bookmarks
             WHERE space_id = ?1
             ORDER BY sort_order ASC, created_at ASC",
        )?;
        let rows = stmt.query_map(params![space_id], |r| {
            let created: String = r.get(6)?;
            Ok(Bookmark {
                id: r.get(0)?,
                space_id: r.get(1)?,
                label: r.get(2)?,
                bucket: r.get(3)?,
                prefix: r.get(4)?,
                sort_order: r.get(5)?,
                created_at: parse_dt(&created),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn upsert_bookmark(&self, bookmark: &Bookmark) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO bookmarks (id, space_id, label, bucket, prefix, sort_order, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                label = excluded.label,
                bucket = excluded.bucket,
                prefix = excluded.prefix,
                sort_order = excluded.sort_order",
            params![
                bookmark.id,
                bookmark.space_id,
                bookmark.label,
                bookmark.bucket,
                bookmark.prefix,
                bookmark.sort_order,
                bookmark.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_bookmark(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM bookmarks WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn rename_bookmark(&self, id: &str, new_label: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE bookmarks SET label = ?2 WHERE id = ?1",
            params![id, new_label.trim()],
        )?;
        Ok(())
    }

    // ---- Tabs ----

    pub fn list_tabs_for_space(&self, space_id: &str) -> Result<Vec<BrowseTab>, StorageError> {
        self.list_tabs(space_id)
    }

    pub fn list_tabs(&self, space_id: &str) -> Result<Vec<BrowseTab>, StorageError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, space_id, bucket, prefix, title, sort_order, is_active, updated_at
             FROM tabs
             WHERE space_id = ?1
             ORDER BY sort_order ASC, updated_at ASC",
        )?;
        let rows = stmt.query_map(params![space_id], |r| {
            let is_active: i64 = r.get(6)?;
            let updated: String = r.get(7)?;
            Ok(BrowseTab {
                id: r.get(0)?,
                space_id: r.get(1)?,
                bucket: r.get(2)?,
                prefix: r.get(3)?,
                title: r.get(4)?,
                sort_order: r.get(5)?,
                is_active: is_active != 0,
                updated_at: parse_dt(&updated),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn save_tabs_for_space(
        &self,
        space_id: &str,
        tabs: &[BrowseTab],
    ) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM tabs WHERE space_id = ?1", params![space_id])?;
        let now = Utc::now().to_rfc3339();
        for (idx, tab) in tabs.iter().enumerate() {
            tx.execute(
                "INSERT INTO tabs (id, space_id, bucket, prefix, title, sort_order, is_active, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    tab.id,
                    space_id,
                    tab.bucket,
                    tab.prefix,
                    tab.title,
                    idx as i64,
                    i64::from(tab.is_active),
                    now,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_active_tab(&self, space_id: &str, tab_id: &str) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE tabs SET is_active = 0 WHERE space_id = ?1",
            params![space_id],
        )?;
        tx.execute(
            "UPDATE tabs SET is_active = 1, updated_at = ?3 WHERE space_id = ?1 AND id = ?2",
            params![space_id, tab_id, Utc::now().to_rfc3339()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_tab(&self, tab: &BrowseTab) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO tabs (id, space_id, bucket, prefix, title, sort_order, is_active, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                bucket = excluded.bucket,
                prefix = excluded.prefix,
                title = excluded.title,
                sort_order = excluded.sort_order,
                is_active = excluded.is_active,
                updated_at = excluded.updated_at",
            params![
                tab.id,
                tab.space_id,
                tab.bucket,
                tab.prefix,
                tab.title,
                tab.sort_order,
                i64::from(tab.is_active),
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_tab(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM tabs WHERE id = ?1", params![id])?;
        Ok(())
    }

    // ---- Transfer History ----

    pub fn record_transfer(&self, record: &TransferHistoryRecord) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO transfer_history (
                id, space_id, direction, bucket, object_key, local_path,
                size_bytes, status, error_message, started_at, finished_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET
                size_bytes = excluded.size_bytes,
                status = excluded.status,
                error_message = excluded.error_message,
                finished_at = excluded.finished_at",
            params![
                record.id,
                record.space_id,
                record.direction,
                record.bucket,
                record.object_key,
                record.local_path,
                record.size_bytes as i64,
                record.status,
                record.error_message,
                record.started_at.to_rfc3339(),
                record.finished_at.map(|d| d.to_rfc3339()),
            ],
        )?;
        Ok(())
    }

    pub fn list_transfer_history(
        &self,
        limit: usize,
    ) -> Result<Vec<TransferHistoryRecord>, StorageError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, space_id, direction, bucket, object_key, local_path,
                    size_bytes, status, error_message, started_at, finished_at
             FROM transfer_history
             ORDER BY started_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            let size: i64 = r.get(6)?;
            let started: String = r.get(9)?;
            let finished: Option<String> = r.get(10)?;
            Ok(TransferHistoryRecord {
                id: r.get(0)?,
                space_id: r.get(1)?,
                direction: r.get(2)?,
                bucket: r.get(3)?,
                object_key: r.get(4)?,
                local_path: r.get(5)?,
                size_bytes: size.max(0) as u64,
                status: r.get(7)?,
                error_message: r.get(8)?,
                started_at: parse_dt(&started),
                finished_at: finished.as_deref().map(parse_dt),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // ---- App State ----

    pub fn get_state_json(&self, key: &str) -> Result<Option<String>, StorageError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT value_json FROM app_state WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn set_state_json(&self, key: &str, value_json: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO app_state (key, value_json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                value_json = excluded.value_json,
                updated_at = excluded.updated_at",
            params![key, value_json, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_state<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Option<T> {
        let raw = self.get_state_json(key).ok()??;
        serde_json::from_str(&raw).ok()
    }

    pub fn set_state<T: Serialize>(&self, key: &str, value: &T) -> Result<(), StorageError> {
        let json = serde_json::to_string(value)?;
        self.set_state_json(key, &json)
    }

    pub fn load_theme_preference(&self) -> ThemePreference {
        self.get_state("theme_preference").unwrap_or_default()
    }

    pub fn save_theme_preference(&self, pref: ThemePreference) -> Result<(), StorageError> {
        self.set_state("theme_preference", &pref)
    }

    pub fn load_window_placement(&self) -> Option<WindowPlacementState> {
        self.get_state("window_placement")
    }

    pub fn save_window_placement(
        &self,
        placement: &WindowPlacementState,
    ) -> Result<(), StorageError> {
        self.set_state("window_placement", placement)
    }

    pub fn load_active_space_id(&self) -> Option<String> {
        self.get_state("active_space_id")
    }

    pub fn save_active_space_id(&self, space_id: Option<&str>) -> Result<(), StorageError> {
        self.set_state("active_space_id", &space_id)
    }

    pub fn load_bool_state(&self, key: &str, default: bool) -> bool {
        self.get_state(key).unwrap_or(default)
    }

    pub fn save_bool_state(&self, key: &str, value: bool) -> Result<(), StorageError> {
        self.set_state(key, &value)
    }

    pub fn load_f32_state(&self, key: &str, default: f32) -> f32 {
        self.get_state(key).unwrap_or(default)
    }

    pub fn save_f32_state(&self, key: &str, value: f32) -> Result<(), StorageError> {
        self.set_state(key, &value)
    }
}

fn init_schema(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS spaces (
            id                  TEXT PRIMARY KEY,
            name                TEXT NOT NULL,
            color               TEXT NOT NULL,
            icon                TEXT,
            is_protected        INTEGER NOT NULL DEFAULT 0,
            auth_mode           TEXT NOT NULL,
            auth_config_json    TEXT NOT NULL,
            manual_buckets_json TEXT NOT NULL DEFAULT '[]',
            sort_order          INTEGER NOT NULL DEFAULT 0,
            created_at          TEXT NOT NULL,
            updated_at          TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS bookmarks (
            id         TEXT PRIMARY KEY,
            space_id   TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
            label      TEXT NOT NULL,
            bucket     TEXT NOT NULL,
            prefix     TEXT NOT NULL DEFAULT '',
            sort_order INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS tabs (
            id         TEXT PRIMARY KEY,
            space_id   TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
            bucket     TEXT NOT NULL,
            prefix     TEXT NOT NULL DEFAULT '',
            title      TEXT NOT NULL,
            sort_order INTEGER NOT NULL DEFAULT 0,
            is_active  INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS transfer_history (
            id            TEXT PRIMARY KEY,
            space_id      TEXT NOT NULL,
            direction     TEXT NOT NULL,
            bucket        TEXT NOT NULL,
            object_key    TEXT NOT NULL,
            local_path    TEXT NOT NULL,
            size_bytes    INTEGER NOT NULL DEFAULT 0,
            status        TEXT NOT NULL,
            error_message TEXT,
            started_at    TEXT NOT NULL,
            finished_at   TEXT
        );

        CREATE TABLE IF NOT EXISTS app_state (
            key        TEXT PRIMARY KEY,
            value_json TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );",
    )?;
    Ok(())
}

fn row_to_space(r: &rusqlite::Row<'_>) -> rusqlite::Result<Space> {
    let is_protected: i64 = r.get(4)?;
    let auth_mode_str: String = r.get(5)?;
    let auth_config_json: String = r.get(6)?;
    let manual_buckets_json: String = r.get(7)?;
    let created: String = r.get(9)?;
    let updated: String = r.get(10)?;

    let auth_config: AuthConfig = serde_json::from_str(&auth_config_json).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let auth_mode = AuthMode::from_str_lossy(&auth_mode_str).unwrap_or_else(|| auth_config.mode());
    let manual_buckets: Vec<String> =
        serde_json::from_str(&manual_buckets_json).unwrap_or_default();

    Ok(Space {
        id: r.get(0)?,
        name: r.get(1)?,
        color: r.get(2)?,
        icon: r.get(3)?,
        is_protected: is_protected != 0,
        auth_mode,
        auth_config,
        manual_buckets,
        sort_order: r.get(8)?,
        created_at: parse_dt(&created),
        updated_at: parse_dt(&updated),
    })
}

fn parse_dt(raw: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::{MemorySecretStore, SecretStore, space_secret_key};

    #[test]
    fn sqlite_crud_and_no_secrets_persisted() {
        let storage = Storage::open_in_memory().unwrap();
        let secrets = MemorySecretStore::new();

        let static_space = Space::new(
            "Cloudflare R2".to_string(),
            "#F59E0B".to_string(),
            Some("cloud".to_string()),
            true,
            AuthConfig::StaticKey {
                access_key_id: "AKIA_STATIC_ID".to_string(),
                region: "auto".to_string(),
                endpoint_url: Some("https://acct.r2.cloudflarestorage.com".to_string()),
                force_path_style: false,
                provider_preset: Some("cloudflare_r2".to_string()),
            },
            0,
        );
        secrets
            .set_secret(
                &space_secret_key(&static_space.id),
                "SUPER_SECRET_KEY_VALUE_DO_NOT_STORE_IN_DB",
            )
            .unwrap();
        storage.upsert_space(&static_space).unwrap();

        let temp_space = Space::new(
            "Incident Temp".to_string(),
            "#F43F5E".to_string(),
            Some("key".to_string()),
            false,
            AuthConfig::TempCredentials {
                region: "us-west-2".to_string(),
                endpoint_url: None,
                force_path_style: false,
            },
            1,
        );
        storage.upsert_space(&temp_space).unwrap();

        let raw_json = storage.dump_raw_spaces_auth_json().unwrap();
        for json in &raw_json {
            let lower = json.to_ascii_lowercase();
            assert!(!json.contains("SUPER_SECRET_KEY_VALUE_DO_NOT_STORE_IN_DB"));
            assert!(!lower.contains("secret_access_key"));
            assert!(!lower.contains("session_token"));
        }

        let spaces = storage.list_spaces().unwrap();
        assert_eq!(spaces.len(), 2);
        assert_eq!(spaces[0].name, "Cloudflare R2");
        assert!(spaces[0].is_protected);

        let bookmark = Bookmark {
            id: Uuid::new_v4().to_string(),
            space_id: static_space.id.clone(),
            label: "Logs".to_string(),
            bucket: "my-bucket".to_string(),
            prefix: "logs/2026/".to_string(),
            sort_order: 0,
            created_at: Utc::now(),
        };
        storage.upsert_bookmark(&bookmark).unwrap();
        assert_eq!(storage.list_bookmarks(&static_space.id).unwrap().len(), 1);
        storage.rename_bookmark(&bookmark.id, "Prod Logs").unwrap();
        assert_eq!(
            storage.list_bookmarks(&static_space.id).unwrap()[0].label,
            "Prod Logs"
        );
        let bm2 = Bookmark {
            id: Uuid::new_v4().to_string(),
            space_id: static_space.id.clone(),
            label: "Temp".to_string(),
            bucket: "my-bucket".to_string(),
            prefix: "tmp/".to_string(),
            sort_order: 1,
            created_at: Utc::now(),
        };
        storage.upsert_bookmark(&bm2).unwrap();
        assert_eq!(storage.list_bookmarks(&static_space.id).unwrap().len(), 2);
        storage.delete_bookmark(&bm2.id).unwrap();
        assert_eq!(storage.list_bookmarks(&static_space.id).unwrap().len(), 1);

        let tab1 = BrowseTab {
            id: Uuid::new_v4().to_string(),
            space_id: static_space.id.clone(),
            bucket: "my-bucket".to_string(),
            prefix: "assets/".to_string(),
            title: "my-bucket / assets".to_string(),
            sort_order: 0,
            is_active: true,
            updated_at: Utc::now(),
        };
        let tab2 = BrowseTab {
            id: Uuid::new_v4().to_string(),
            space_id: static_space.id.clone(),
            bucket: "logs-bucket".to_string(),
            prefix: "2026/".to_string(),
            title: "logs-bucket / 2026".to_string(),
            sort_order: 1,
            is_active: false,
            updated_at: Utc::now(),
        };
        storage
            .save_tabs_for_space(&static_space.id, &[tab1.clone(), tab2.clone()])
            .unwrap();
        let loaded_tabs = storage.list_tabs_for_space(&static_space.id).unwrap();
        assert_eq!(loaded_tabs.len(), 2);
        assert!(loaded_tabs[0].is_active);
        assert!(!loaded_tabs[1].is_active);

        storage.set_active_tab(&static_space.id, &tab2.id).unwrap();
        let after_switch = storage.list_tabs_for_space(&static_space.id).unwrap();
        assert!(!after_switch[0].is_active);
        assert!(after_switch[1].is_active);

        storage.delete_tab(&tab1.id).unwrap();
        assert_eq!(
            storage.list_tabs_for_space(&static_space.id).unwrap().len(),
            1
        );

        let history = TransferHistoryRecord {
            id: Uuid::new_v4().to_string(),
            space_id: static_space.id.clone(),
            direction: "download".to_string(),
            bucket: "my-bucket".to_string(),
            object_key: "report.pdf".to_string(),
            local_path: "C:\\tmp\\report.pdf".to_string(),
            size_bytes: 1024,
            status: "completed".to_string(),
            error_message: None,
            started_at: Utc::now(),
            finished_at: Some(Utc::now()),
        };
        storage.record_transfer(&history).unwrap();
        assert_eq!(storage.list_transfer_history(10).unwrap().len(), 1);

        storage
            .save_theme_preference(ThemePreference::Light)
            .unwrap();
        assert_eq!(storage.load_theme_preference(), ThemePreference::Light);

        // Deleting space cascades bookmarks & tabs.
        storage.delete_space(&static_space.id).unwrap();
        assert!(storage.list_bookmarks(&static_space.id).unwrap().is_empty());
        assert!(storage.list_tabs(&static_space.id).unwrap().is_empty());
    }
}
