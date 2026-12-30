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

/// Maximum Unicode character length allowed for a saved query folder name.
pub const MAX_FOLDER_CHARS: usize = 64;

/// Maximum number of tags stored on a single saved query.
pub const MAX_TAGS_PER_QUERY: usize = 16;

/// Maximum Unicode character length allowed for a single tag.
pub const MAX_TAG_CHARS: usize = 32;

/// Maximum Unicode character length allowed for a saved query display name.
pub const MAX_SAVED_QUERY_NAME_CHARS: usize = 120;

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
    /// Optional folder used to organize saved queries.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lossy_folder"
    )]
    pub folder: Option<String>,
    /// Free-form tags for searching and filtering.
    #[serde(default, deserialize_with = "deserialize_lossy_tags")]
    pub tags: Vec<String>,
    /// Last updated timestamp in Unix epoch milliseconds.
    pub updated_at_epoch_ms: u64,
}

/// Filter criteria applied to saved queries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedQueryFilter {
    /// Optional exact folder match (case-insensitive).
    pub folder: Option<String>,
    /// Optional exact tag match (case-insensitive).
    pub tag: Option<String>,
    /// Free-text search matched across name, SQL, folder, and tags.
    pub text: String,
}

fn clean_metadata_text(raw: &str, max_chars: usize) -> String {
    let mut collapsed = String::with_capacity(raw.len().min(max_chars.saturating_mul(4)));
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(ch);
            prev_space = false;
        }
    }
    collapsed
        .trim()
        .chars()
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Normalizes an optional folder name (trims, collapses control/whitespace chars, caps length).
///
/// Empty or control-only inputs become `None`.
pub fn normalize_folder(raw: Option<&str>) -> Option<String> {
    let text = raw?;
    let cleaned = clean_metadata_text(text, MAX_FOLDER_CHARS);
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Reuses an existing folder's display casing when a case-insensitive match already exists.
pub fn canonicalize_folder_against_existing(
    raw: Option<&str>,
    existing: &[SavedQuery],
) -> Option<String> {
    let normalized = normalize_folder(raw)?;
    let key = normalized.to_ascii_lowercase();
    existing
        .iter()
        .filter_map(|item| item.folder.as_deref())
        .find(|folder| folder.to_ascii_lowercase() == key)
        .map(str::to_string)
        .or(Some(normalized))
}

/// Trims, strips leading `#`, removes control chars, deduplicates case-insensitively, and caps tags.
///
/// Preserves the first readable display casing of each unique tag.
pub fn normalize_tags<I, S>(tags: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for raw in tags {
        if out.len() >= MAX_TAGS_PER_QUERY {
            break;
        }
        let stripped = raw.as_ref().trim().trim_start_matches('#');
        let cleaned = clean_metadata_text(stripped, MAX_TAG_CHARS);
        if cleaned.is_empty() {
            continue;
        }
        let key = cleaned.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(cleaned);
        }
    }
    out
}

/// Splits a comma-separated tag input string and applies [`normalize_tags`].
pub fn parse_tags_input(raw: &str) -> Vec<String> {
    normalize_tags(raw.split(','))
}

/// Returns distinct saved-query folder names sorted case-insensitively.
pub fn collect_folders(queries: &[SavedQuery]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for folder in queries.iter().filter_map(|q| q.folder.as_deref()) {
        let Some(cleaned) = normalize_folder(Some(folder)) else {
            continue;
        };
        if seen.insert(cleaned.to_ascii_lowercase()) {
            out.push(cleaned);
        }
    }
    out.sort_by_key(|folder| folder.to_ascii_lowercase());
    out
}

/// Returns distinct saved-query tags sorted case-insensitively.
pub fn collect_tags(queries: &[SavedQuery]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for tag in queries.iter().flat_map(|q| q.tags.iter()) {
        let Some(cleaned) = normalize_tags([tag.as_str()]).into_iter().next() else {
            continue;
        };
        if seen.insert(cleaned.to_ascii_lowercase()) {
            out.push(cleaned);
        }
    }
    out.sort_by_key(|tag| tag.to_ascii_lowercase());
    out
}

/// Filters saved queries by optional folder, optional tag, and free-text query.
pub fn filter_saved_queries<'a>(
    queries: &'a [SavedQuery],
    filter: &SavedQueryFilter,
) -> Vec<&'a SavedQuery> {
    let folder_needle = filter
        .folder
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let tag_needle = filter
        .tag
        .as_deref()
        .map(str::trim)
        .map(|s| s.trim_start_matches('#'))
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let text_needle = filter.text.trim().to_ascii_lowercase();

    queries
        .iter()
        .filter(|query| {
            if let Some(target_folder) = &folder_needle {
                let matches = query
                    .folder
                    .as_deref()
                    .is_some_and(|folder| folder.to_ascii_lowercase() == *target_folder);
                if !matches {
                    return false;
                }
            }
            if let Some(target_tag) = &tag_needle {
                let matches = query
                    .tags
                    .iter()
                    .any(|tag| tag.to_ascii_lowercase() == *target_tag);
                if !matches {
                    return false;
                }
            }
            if text_needle.is_empty() {
                return true;
            }
            query.name.to_ascii_lowercase().contains(&text_needle)
                || query.sql.to_ascii_lowercase().contains(&text_needle)
                || query
                    .folder
                    .as_deref()
                    .is_some_and(|f| f.to_ascii_lowercase().contains(&text_needle))
                || query
                    .tags
                    .iter()
                    .any(|tag| tag.to_ascii_lowercase().contains(&text_needle))
        })
        .collect()
}

fn deserialize_lossy_folder<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(raw)) => Ok(normalize_folder(Some(&raw))),
        Some(_) => {
            tracing::warn!("ignoring malformed saved query folder metadata");
            Ok(None)
        }
    }
}

fn deserialize_lossy_tags<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(Vec::new()),
        Some(serde_json::Value::Array(items)) => {
            let mut strings = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    serde_json::Value::String(tag) => strings.push(tag),
                    _ => tracing::warn!("ignoring non-string saved query tag metadata"),
                }
            }
            Ok(normalize_tags(strings))
        }
        Some(_) => {
            tracing::warn!("ignoring malformed saved query tags metadata");
            Ok(Vec::new())
        }
    }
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
        query.name = clean_metadata_text(&query.name, MAX_SAVED_QUERY_NAME_CHARS);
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
        query.tags = normalize_tags(query.tags);
        if query.updated_at_epoch_ms == 0 {
            query.updated_at_epoch_ms = now_epoch_ms();
        }

        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut data = self.load_unlocked()?;
        query.folder = canonicalize_folder_against_existing(query.folder.as_deref(), &data.saved);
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
            folder: Some("  Analytics  ".to_string()),
            tags: vec!["users".to_string(), "#Users".to_string()],
            updated_at_epoch_ms: now_epoch_ms(),
        };
        let saved_id = saved.id;
        store.save_query(saved).unwrap();

        let loaded = store.saved_queries().unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(!loaded[0].sql.contains("secret-token-xyz"));
        assert_eq!(loaded[0].folder.as_deref(), Some("Analytics"));
        assert_eq!(loaded[0].tags, vec!["users".to_string()]);

        store.delete_saved(saved_id).unwrap();
        assert!(store.saved_queries().unwrap().is_empty());
    }

    #[test]
    fn folder_and_tag_normalization_enforces_limits_and_deduplicates() {
        assert_eq!(normalize_folder(None), None);
        assert_eq!(normalize_folder(Some("   \t\n  ")), None);
        assert_eq!(
            normalize_folder(Some("  Billing\n\tReports  ")),
            Some("Billing Reports".to_string())
        );
        let long_folder = "f".repeat(MAX_FOLDER_CHARS + 20);
        assert_eq!(
            normalize_folder(Some(&long_folder))
                .unwrap()
                .chars()
                .count(),
            MAX_FOLDER_CHARS
        );

        let tags = parse_tags_input(" #Prod , prod, , Billing\nOps, #billing ops, ok ");
        assert_eq!(
            tags,
            vec![
                "Prod".to_string(),
                "Billing Ops".to_string(),
                "ok".to_string()
            ]
        );

        let many: Vec<String> = (0..(MAX_TAGS_PER_QUERY + 8))
            .map(|i| format!("tag-{i}-{}", "x".repeat(MAX_TAG_CHARS)))
            .collect();
        let normalized = normalize_tags(many);
        assert_eq!(normalized.len(), MAX_TAGS_PER_QUERY);
        assert!(
            normalized
                .iter()
                .all(|tag| tag.chars().count() <= MAX_TAG_CHARS)
        );
    }

    #[test]
    fn legacy_and_malformed_saved_query_metadata_loads_safely() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("query_history.json");
        let legacy_id = Uuid::new_v4();
        let bad_id = Uuid::new_v4();
        let raw = serde_json::json!({
            "version": HISTORY_SCHEMA_VERSION,
            "enabled": true,
            "entries": [],
            "saved": [
                {
                    "id": legacy_id,
                    "name": "Legacy",
                    "sql": "SELECT 1",
                    "service_kind": "Postgres",
                    "tags": ["ops"],
                    "updated_at_epoch_ms": 10
                },
                {
                    "id": bad_id,
                    "name": "Malformed meta",
                    "sql": "SELECT 2",
                    "service_kind": "Postgres",
                    "folder": 42,
                    "tags": ["keep", 99, null, "#Keep"],
                    "updated_at_epoch_ms": 20
                }
            ]
        })
        .to_string();
        fs::write(&path, raw).unwrap();

        let store = QueryHistoryStore::with_path(path);
        let saved = store.saved_queries().expect("library remains readable");
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].id, legacy_id);
        assert_eq!(saved[0].folder, None);
        assert_eq!(saved[0].tags, vec!["ops".to_string()]);
        assert_eq!(saved[1].id, bad_id);
        assert_eq!(saved[1].folder, None);
        assert_eq!(saved[1].tags, vec!["keep".to_string()]);

        // Canonical folder reuse avoids case-variant duplicate folders.
        let mut first = saved[0].clone();
        first.folder = Some("Ops".to_string());
        store.save_query(first).unwrap();

        let mut second = saved[1].clone();
        second.folder = Some("  ops  ".to_string());
        store.save_query(second).unwrap();

        let updated = store.saved_queries().unwrap();
        let folders = collect_folders(&updated);
        assert_eq!(folders, vec!["Ops".to_string()]);
    }

    #[test]
    fn saved_query_edit_delete_and_filtering_behave_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let store = QueryHistoryStore::with_path(dir.path().join("query_history.json"));

        let q1_id = Uuid::new_v4();
        let q2_id = Uuid::new_v4();
        store
            .save_query(SavedQuery {
                id: q1_id,
                name: "Daily revenue".to_string(),
                sql: "SELECT sum(amount) FROM orders".to_string(),
                service_kind: ServiceKind::Postgres,
                connection_id: None,
                folder: Some("Finance".to_string()),
                tags: vec!["revenue".to_string(), "daily".to_string()],
                updated_at_epoch_ms: 1,
            })
            .unwrap();
        store
            .save_query(SavedQuery {
                id: q2_id,
                name: "Slow queries".to_string(),
                sql: "SELECT * FROM pg_stat_activity".to_string(),
                service_kind: ServiceKind::Postgres,
                connection_id: None,
                folder: Some("Ops".to_string()),
                tags: vec!["diagnostics".to_string()],
                updated_at_epoch_ms: 2,
            })
            .unwrap();

        let all = store.saved_queries().unwrap();
        assert_eq!(collect_folders(&all), vec!["Finance", "Ops"]);
        assert_eq!(collect_tags(&all), vec!["daily", "diagnostics", "revenue"]);

        let by_folder = filter_saved_queries(
            &all,
            &SavedQueryFilter {
                folder: Some("finance".to_string()),
                ..SavedQueryFilter::default()
            },
        );
        assert_eq!(by_folder.len(), 1);
        assert_eq!(by_folder[0].id, q1_id);

        let by_tag = filter_saved_queries(
            &all,
            &SavedQueryFilter {
                tag: Some("#DIAGNOSTICS".to_string()),
                ..SavedQueryFilter::default()
            },
        );
        assert_eq!(by_tag.len(), 1);
        assert_eq!(by_tag[0].id, q2_id);

        let by_text = filter_saved_queries(
            &all,
            &SavedQueryFilter {
                text: "orders".to_string(),
                ..SavedQueryFilter::default()
            },
        );
        assert_eq!(by_text.len(), 1);
        assert_eq!(by_text[0].id, q1_id);

        // Editing q1 updates only q1.
        store
            .save_query(SavedQuery {
                id: q1_id,
                name: "Weekly revenue".to_string(),
                sql: "SELECT sum(amount) FROM weekly_orders".to_string(),
                service_kind: ServiceKind::Postgres,
                connection_id: None,
                folder: Some("Finance".to_string()),
                tags: vec!["revenue".to_string()],
                updated_at_epoch_ms: 3,
            })
            .unwrap();
        let after_edit = store.saved_queries().unwrap();
        assert_eq!(after_edit.len(), 2);
        assert_eq!(after_edit[0].id, q1_id);
        assert_eq!(after_edit[0].name, "Weekly revenue");
        assert_eq!(after_edit[1].id, q2_id);

        // Deleting q1 leaves q2 intact.
        store.delete_saved(q1_id).unwrap();
        let after_delete = store.saved_queries().unwrap();
        assert_eq!(after_delete.len(), 1);
        assert_eq!(after_delete[0].id, q2_id);
    }
}
