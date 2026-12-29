//! Local query history and saved queries persistence with mandatory secret redaction.
//!
//! Every SQL statement is passed through [`crate::redact::redact_secrets`] and capped to
//! [`MAX_SQL_BYTES`] before being persisted atomically to `<config_dir>/query_history.json`.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{CoreError, CoreResult};
use crate::profile::{Environment, ServiceKind};
use crate::redact::redact_secrets;

/// Maximum number of non-pinned history entries retained on disk.
pub const MAX_HISTORY_ENTRIES: usize = 500;

/// Maximum byte length stored for a single SQL statement (`64 KiB`).
pub const MAX_SQL_BYTES: usize = 64 * 1024;

/// Current JSON schema version for query history.
pub const HISTORY_SCHEMA_VERSION: u32 = 1;

/// Execution outcome recorded alongside a query history item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "message", rename_all = "snake_case")]
pub enum QueryStatus {
    /// Completed successfully.
    Success,
    /// Failed with an error message (redacted).
    Error(String),
    /// Cancelled before completion.
    Cancelled,
}

/// One executed SQL query recorded in history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryHistoryEntry {
    /// Stable entry identifier.
    pub id: Uuid,
    /// Connection profile that ran the query.
    pub connection_id: Uuid,
    /// Display name of the connection at execution time.
    pub connection_name: String,
    /// SQL dialect / service kind.
    pub service_kind: ServiceKind,
    /// Environment of the connection (`Dev`, `Test`, `Prod`).
    pub environment: Environment,
    /// Database/schema active at execution time, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    /// Redacted SQL text (truncated at [`MAX_SQL_BYTES`]).
    pub sql: String,
    /// Unix epoch timestamp in milliseconds.
    pub ran_at_epoch_ms: u64,
    /// Execution duration in milliseconds.
    pub duration_ms: u64,
    /// Returned or affected row count, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_count: Option<u64>,
    /// Final execution status.
    pub status: QueryStatus,
    /// Pinned entries survive pruning and `clear_unpinned()`.
    #[serde(default)]
    pub pinned: bool,
}

/// User-named reusable SQL snippet saved locally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedQuery {
    /// Stable identifier.
    pub id: Uuid,
    /// User-chosen display name.
    pub name: String,
    /// Redacted SQL text.
    pub sql: String,
    /// Target service kind.
    pub service_kind: ServiceKind,
    /// Optional preferred connection profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<Uuid>,
    /// Free-form tags for searching.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Last updated timestamp in Unix epoch milliseconds.
    pub updated_at_epoch_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HistoryFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default = "default_enabled")]
    enabled: bool,
    #[serde(default)]
    entries: Vec<QueryHistoryEntry>,
    #[serde(default)]
    saved: Vec<SavedQuery>,
}

fn default_version() -> u32 {
    HISTORY_SCHEMA_VERSION
}

fn default_enabled() -> bool {
    true
}

impl Default for HistoryFile {
    fn default() -> Self {
        Self {
            version: HISTORY_SCHEMA_VERSION,
            enabled: true,
            entries: Vec::new(),
            saved: Vec::new(),
        }
    }
}

/// Returns the current Unix epoch time in milliseconds.
pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Redacts secrets and truncates `sql` cleanly at a UTF-8 char boundary up to [`MAX_SQL_BYTES`].
pub fn sanitize_sql(sql: &str) -> String {
    let redacted = redact_secrets(sql.trim());
    if redacted.len() <= MAX_SQL_BYTES {
        return redacted;
    }
    let mut end = MAX_SQL_BYTES;
    while end > 0 && !redacted.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = redacted[..end].to_string();
    out.push_str("\n-- [truncated]");
    out
}

/// Thread-safe, atomic JSON file store for query history and saved queries.
pub struct QueryHistoryStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl QueryHistoryStore {
    /// Opens `<config_dir>/query_history.json` in the platform configuration directory.
    pub fn open_default() -> CoreResult<Self> {
        let project_dirs = ProjectDirs::from("com", "neutron420", "prism")
            .ok_or(CoreError::ConfigDirUnavailable)?;
        Ok(Self::with_path(
            project_dirs.config_dir().join("query_history.json"),
        ))
    }

    /// Opens an explicit JSON path (used by tests).
    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Mutex::new(()),
        }
    }

    /// Returns the underlying JSON file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn load_unlocked(&self) -> CoreResult<HistoryFile> {
        if !self.path.exists() {
            return Ok(HistoryFile::default());
        }
        let raw = fs::read_to_string(&self.path)?;
        let parsed: HistoryFile = serde_json::from_str(&raw)?;
        Ok(parsed)
    }

    fn save_unlocked(&self, data: &HistoryFile) -> CoreResult<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file_name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("query_history.json");
        let tmp_path = self.path.with_file_name(format!("{file_name}.tmp"));
        let json = serde_json::to_string_pretty(data)?;

        let mut file = File::create(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, &self.path)?;
        Ok(())
    }

    /// Whether automatic query history recording is enabled.
    pub fn is_enabled(&self) -> CoreResult<bool> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(self.load_unlocked()?.enabled)
    }

    /// Enables or disables automatic query history recording.
    pub fn set_enabled(&self, enabled: bool) -> CoreResult<()> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut data = self.load_unlocked()?;
        data.enabled = enabled;
        self.save_unlocked(&data)
    }

    /// Lists recorded history entries newest first.
    pub fn list(&self) -> CoreResult<Vec<QueryHistoryEntry>> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(self.load_unlocked()?.entries)
    }

    /// Lists user-saved queries newest updated first.
    pub fn saved_queries(&self) -> CoreResult<Vec<SavedQuery>> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(self.load_unlocked()?.saved)
    }

    /// Records a new execution entry (redacting secrets and honoring opt-out + bounded cap).
    ///
    /// Returns `Ok(false)` when recording is disabled or the SQL is empty.
    pub fn record(&self, mut entry: QueryHistoryEntry) -> CoreResult<bool> {
        let sanitized = sanitize_sql(&entry.sql);
        if sanitized.is_empty() {
            return Ok(false);
        }
        entry.sql = sanitized;
        if let QueryStatus::Error(message) = entry.status {
            entry.status = QueryStatus::Error(redact_secrets(&message));
        }

        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut data = self.load_unlocked()?;
        if !data.enabled {
            return Ok(false);
        }
        data.entries.insert(0, entry);

        // Retain every pinned entry plus up to MAX_HISTORY_ENTRIES unpinned entries.
        let mut unpinned_kept = 0usize;
        data.entries.retain(|item| {
            if item.pinned {
                true
            } else if unpinned_kept < MAX_HISTORY_ENTRIES {
                unpinned_kept += 1;
                true
            } else {
                false
            }
        });
        self.save_unlocked(&data)?;
        Ok(true)
    }

    /// Toggles `pinned` on a history entry.
    pub fn toggle_pin(&self, id: Uuid) -> CoreResult<bool> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut data = self.load_unlocked()?;
        let Some(entry) = data.entries.iter_mut().find(|item| item.id == id) else {
            return Ok(false);
        };
        entry.pinned = !entry.pinned;
        let now_pinned = entry.pinned;
        self.save_unlocked(&data)?;
        Ok(now_pinned)
    }

    /// Removes one history entry by id.
    pub fn delete(&self, id: Uuid) -> CoreResult<()> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut data = self.load_unlocked()?;
        data.entries.retain(|item| item.id != id);
        self.save_unlocked(&data)
    }

    /// Clears all non-pinned history entries, preserving pinned ones and saved queries.
    pub fn clear_unpinned(&self) -> CoreResult<()> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut data = self.load_unlocked()?;
        data.entries.retain(|item| item.pinned);
        self.save_unlocked(&data)
    }

    /// Saves or updates a named reusable query (SQL is redacted and length-capped).
    pub fn save_query(&self, mut query: SavedQuery) -> CoreResult<()> {
        query.name = query.name.trim().to_string();
        if query.name.is_empty() {
            return Err(CoreError::InvalidConfig(
                "Saved query name must not be empty".to_string(),
            ));
        }
        query.sql = sanitize_sql(&query.sql);
        if query.sql.is_empty() {
            return Err(CoreError::InvalidConfig(
                "Saved query SQL must not be empty".to_string(),
            ));
        }

        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut data = self.load_unlocked()?;
        data.saved.retain(|item| item.id != query.id);
        data.saved.insert(0, query);
        self.save_unlocked(&data)
    }

    /// Deletes a saved query by id.
    pub fn delete_saved(&self, id: Uuid) -> CoreResult<()> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut data = self.load_unlocked()?;
        data.saved.retain(|item| item.id != id);
        self.save_unlocked(&data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sql: &str, pinned: bool) -> QueryHistoryEntry {
        QueryHistoryEntry {
            id: Uuid::new_v4(),
            connection_id: Uuid::new_v4(),
            connection_name: "dev".to_string(),
            service_kind: ServiceKind::Postgres,
            environment: Environment::Dev,
            database: Some("app".to_string()),
            sql: sql.to_string(),
            ran_at_epoch_ms: now_epoch_ms(),
            duration_ms: 12,
            row_count: Some(5),
            status: QueryStatus::Success,
            pinned,
        }
    }

    #[test]
    fn redacts_secrets_and_truncates_oversized_sql() {
        let dir = tempfile::tempdir().unwrap();
        let store = QueryHistoryStore::with_path(dir.path().join("query_history.json"));

        let secret_sql = "SELECT * FROM users WHERE password='super-secret-value' \
                          AND api_key='sk-1234567890abcdef123456'";
        assert!(store.record(entry(secret_sql, false)).unwrap());

        let disk = fs::read_to_string(store.path()).unwrap();
        assert!(!disk.contains("super-secret-value"));
        assert!(!disk.contains("sk-1234567890abcdef123456"));
        assert!(disk.contains("[REDACTED]"));

        let huge = format!("SELECT '{}'", "a".repeat(MAX_SQL_BYTES + 100));
        store.record(entry(&huge, false)).unwrap();
        let stored = store.list().unwrap();
        assert!(stored[0].sql.contains("-- [truncated]"));
        assert!(stored[0].sql.len() < huge.len());
    }

    #[test]
    fn caps_unpinned_entries_preserves_pinned_and_honors_opt_out() {
        let dir = tempfile::tempdir().unwrap();
        let store = QueryHistoryStore::with_path(dir.path().join("query_history.json"));

        let pinned = entry("SELECT 'keep-me'", true);
        let pinned_id = pinned.id;
        store.record(pinned).unwrap();

        for i in 0..(MAX_HISTORY_ENTRIES + 5) {
            store.record(entry(&format!("SELECT {i}"), false)).unwrap();
        }
        let items = store.list().unwrap();
        assert_eq!(items.len(), MAX_HISTORY_ENTRIES + 1);
        assert!(items.iter().any(|item| item.id == pinned_id));

        store.clear_unpinned().unwrap();
        let remaining = store.list().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, pinned_id);

        store.set_enabled(false).unwrap();
        assert!(!store.record(entry("SELECT 'ignored'", false)).unwrap());
        assert_eq!(store.list().unwrap().len(), 1);
    }

    #[test]
    fn saved_queries_roundtrip_and_redact() {
        let dir = tempfile::tempdir().unwrap();
        let store = QueryHistoryStore::with_path(dir.path().join("query_history.json"));

        let saved = SavedQuery {
            id: Uuid::new_v4(),
            name: "Active users".to_string(),
            sql: "SELECT * FROM users WHERE token='secret-token-xyz'".to_string(),
            service_kind: ServiceKind::Postgres,
            connection_id: None,
            tags: vec!["users".to_string()],
            updated_at_epoch_ms: now_epoch_ms(),
        };
        let saved_id = saved.id;
        store.save_query(saved).unwrap();

        let loaded = store.saved_queries().unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(!loaded[0].sql.contains("secret-token-xyz"));

        store.delete_saved(saved_id).unwrap();
        assert!(store.saved_queries().unwrap().is_empty());
    }
}
