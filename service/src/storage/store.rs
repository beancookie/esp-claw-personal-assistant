//! SQLite persistence for settings and recent request records.
//!
//! Runtime settings are stored under `tts.*`, and the latest 100 request
//! records keep request metadata, the raw input text and the synthesized audio
//! bytes returned to the caller. If the database cannot be opened, the service
//! degrades to an in-memory database and logs a warning.

use std::cmp::Ordering as CmpOrdering;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::config::{self, RuntimeSettings};

const SCHEMA_VERSION: i64 = 7;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS recent_requests (
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  created_at    INTEGER NOT NULL,
  voice         TEXT NOT NULL,
  format        TEXT NOT NULL,
  engine        TEXT NOT NULL,
  speed         REAL NOT NULL,
  input_chars   INTEGER NOT NULL,
  spoken_chars  INTEGER NOT NULL,
  bytes         INTEGER NOT NULL,
  status        INTEGER NOT NULL,
  elapsed_ms    INTEGER NOT NULL,
  segment_index INTEGER,
  segment_count INTEGER,
  total_chars   INTEGER,
  error         TEXT NOT NULL DEFAULT '',
  input_text    TEXT NOT NULL DEFAULT '',
  input_label   TEXT NOT NULL DEFAULT '',
  spoken_text   TEXT NOT NULL DEFAULT '',
  audio         BLOB NOT NULL DEFAULT X'',
  summary_strategy TEXT NOT NULL DEFAULT '',
  preset        TEXT NOT NULL DEFAULT '',
  cache_hit     INTEGER NOT NULL DEFAULT 0,
  synth_text    TEXT NOT NULL DEFAULT '',
  segments_json TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS label_profiles (
  id               INTEGER PRIMARY KEY AUTOINCREMENT,
  name             TEXT NOT NULL DEFAULT '',
  match_kind       TEXT NOT NULL DEFAULT 'contains',
  pattern          TEXT NOT NULL DEFAULT '',
  enabled          INTEGER NOT NULL DEFAULT 1,
  voice            TEXT NOT NULL DEFAULT '',
  speed            REAL,
  max_chars        INTEGER,
  summary_strategy TEXT NOT NULL DEFAULT '',
  priority         TEXT NOT NULL DEFAULT 'normal',
  interrupt_policy TEXT NOT NULL DEFAULT 'interrupt',
  sort_order       INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS coding_configs (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  name         TEXT NOT NULL,
  enabled      INTEGER NOT NULL DEFAULT 1,
  monitored    INTEGER NOT NULL DEFAULT 1,
  opencode_url TEXT NOT NULL,
  project_dir  TEXT NOT NULL,
  created_at   INTEGER NOT NULL,
  updated_at   INTEGER NOT NULL
);
"#;

const INDEX_STATEMENTS: &[&str] = &[
    "CREATE INDEX IF NOT EXISTS idx_recent_requests_created_at ON recent_requests(created_at)",
    "CREATE INDEX IF NOT EXISTS idx_recent_requests_format ON recent_requests(format)",
    "CREATE INDEX IF NOT EXISTS idx_recent_requests_status ON recent_requests(status)",
    "CREATE INDEX IF NOT EXISTS idx_recent_requests_label ON recent_requests(input_label)",
];

const RECORD_COLUMNS: &[(&str, &str)] = &[
    ("input_text", "TEXT NOT NULL DEFAULT ''"),
    ("input_label", "TEXT NOT NULL DEFAULT ''"),
    ("spoken_text", "TEXT NOT NULL DEFAULT ''"),
    ("audio", "BLOB NOT NULL DEFAULT X''"),
    ("summary_strategy", "TEXT NOT NULL DEFAULT ''"),
    ("preset", "TEXT NOT NULL DEFAULT ''"),
    ("cache_hit", "INTEGER NOT NULL DEFAULT 0"),
    ("synth_text", "TEXT NOT NULL DEFAULT ''"),
    ("segments_json", "TEXT NOT NULL DEFAULT ''"),
];

const CODING_CONFIG_COLUMNS: &[(&str, &str)] = &[("monitored", "INTEGER NOT NULL DEFAULT 1")];

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub struct NewRecentRequest {
    pub created_at: u64,
    pub voice: String,
    pub format: String,
    pub engine: String,
    pub speed: f64,
    pub input_chars: usize,
    pub spoken_chars: usize,
    pub bytes: usize,
    pub status: u16,
    pub elapsed_ms: u64,
    pub segment_index: Option<usize>,
    pub segment_count: Option<usize>,
    pub total_chars: Option<usize>,
    pub error: String,
    pub input_text: String,
    pub input_label: String,
    pub spoken_text: String,
    pub synth_text: String,
    pub segments: Option<Vec<String>>,
    pub summary_strategy: String,
    pub preset: String,
    pub cache_hit: bool,
    pub audio: Vec<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecentRequest {
    pub id: i64,
    pub created_at: u64,
    pub voice: String,
    pub format: String,
    pub engine: String,
    pub speed: f64,
    pub input_chars: usize,
    pub spoken_chars: usize,
    pub bytes: usize,
    pub status: u16,
    pub elapsed_ms: u64,
    pub segment_index: Option<usize>,
    pub segment_count: Option<usize>,
    pub total_chars: Option<usize>,
    pub error: String,
    pub input_text: String,
    pub input_label: String,
    pub spoken_text: String,
    pub synth_text: String,
    pub summary_strategy: String,
    pub preset: String,
    pub cache_hit: bool,
    pub has_audio: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequestDetail {
    #[serde(flatten)]
    pub request: RecentRequest,
    /// Saved segment list. `None` means the record predates segment-detail
    /// persistence and cannot be reconstructed exactly; `Some(vec![])` means
    /// the request was synthesized as one unsegmented utterance.
    pub segments: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct RequestAudio {
    pub format: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequestGroupMember {
    pub id: i64,
    pub created_at: u64,
    pub segment_index: Option<usize>,
    pub status: u16,
    pub bytes: usize,
    pub elapsed_ms: u64,
    pub spoken_chars: usize,
    pub cache_hit: bool,
    pub has_audio: bool,
    pub error: String,
    pub synth_text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequestGroup {
    pub id: i64,
    pub detail_id: i64,
    pub created_at: u64,
    pub started_at: u64,
    pub voice: String,
    pub format: String,
    pub engine: String,
    pub speed: f64,
    pub input_chars: usize,
    pub spoken_chars: usize,
    pub bytes: usize,
    pub status: u16,
    pub elapsed_ms: u64,
    pub segment_index: Option<usize>,
    pub segment_count: Option<usize>,
    pub successful_segments: usize,
    pub received_segments: usize,
    pub complete: bool,
    pub total_chars: Option<usize>,
    pub error: String,
    pub input_text: String,
    pub input_label: String,
    pub spoken_text: String,
    pub synth_text: String,
    pub summary_strategy: String,
    pub preset: String,
    pub cache_hit: bool,
    pub cache_hits: usize,
    pub has_audio: bool,
    pub has_full_audio: bool,
    pub segment_ids: Vec<i64>,
    pub members: Vec<RequestGroupMember>,
}

#[derive(Debug, Clone)]
struct StoredRequestRow {
    request: RecentRequest,
    segments_json: String,
}

const GROUP_MAX_GAP_MS: u64 = 30 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LabelProfile {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_match_kind")]
    pub match_kind: String,
    #[serde(default)]
    pub pattern: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub voice: String,
    #[serde(default)]
    pub speed: Option<f64>,
    #[serde(default)]
    pub max_chars: Option<u32>,
    #[serde(default)]
    pub summary_strategy: String,
    #[serde(default = "default_priority")]
    pub priority: String,
    #[serde(default = "default_interrupt_policy")]
    pub interrupt_policy: String,
    #[serde(default)]
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CodingConfig {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Whether this project participates in multi-project monitoring. Rows
    /// created before multi-project support default to monitored via the
    /// column migration.
    #[serde(default)]
    pub monitored: bool,
    #[serde(default)]
    pub opencode_url: String,
    #[serde(default)]
    pub project_dir: String,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

fn default_match_kind() -> String {
    "contains".to_string()
}

fn default_enabled() -> bool {
    true
}

fn default_priority() -> String {
    "normal".to_string()
}

fn default_interrupt_policy() -> String {
    "interrupt".to_string()
}

impl LabelProfile {
    pub fn matches(&self, label: &str) -> bool {
        if !self.enabled || self.pattern.trim().is_empty() {
            return false;
        }
        let label_lower = label.to_lowercase();
        let pattern_lower = self.pattern.to_lowercase();
        if self.match_kind.eq_ignore_ascii_case("exact") {
            label_lower == pattern_lower
        } else {
            label_lower.contains(&pattern_lower)
        }
    }

    pub fn match_rank(&self) -> (u8, usize, i64, i64) {
        let exact = if self.match_kind.eq_ignore_ascii_case("exact") {
            0
        } else {
            1
        };
        (
            exact,
            usize::MAX - self.pattern.chars().count(),
            self.sort_order,
            self.id,
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct RequestFilter {
    pub q: Option<String>,
    pub label: Option<String>,
    pub format: Option<String>,
    pub status: Option<StatusFilter>,
    pub from_ms: Option<u64>,
    pub to_ms: Option<u64>,
    pub sort: Option<String>,
    pub order: Option<String>,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Copy)]
pub enum StatusFilter {
    Success,
    Failed,
    Exact(u16),
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RequestMetrics {
    pub total: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub failure_rate: f64,
    pub avg_elapsed_ms: f64,
    pub max_elapsed_ms: u64,
    pub cache_hits: u64,
    pub cache_hit_rate: f64,
}

pub struct Store {
    conn: Mutex<Connection>,
    degraded: bool,
    path: PathBuf,
    retention_max_count: AtomicU64,
    retention_max_bytes: AtomicU64,
}

impl Store {
    /// Open (or create) the database. On failure rename the file to `.bak`
    /// and retry, falling back to an in-memory database if that also fails.
    pub fn open(path: &Path) -> Self {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(parent);
        }

        let mut degraded = false;
        let conn = match open_conn(path) {
            Ok(conn) => conn,
            Err(_) => {
                let backup = PathBuf::from(format!("{}.bak", path.display()));
                let _ = std::fs::remove_file(&backup);
                let _ = std::fs::rename(path, &backup);
                match open_conn(path) {
                    Ok(conn) => conn,
                    Err(error) => {
                        degraded = true;
                        crate::platform::logging::log(
                            "WARN",
                            &format!(
                                "数据库不可用（{error}），本次使用内存存储，设置与最近请求不会保留: {}",
                                path.display()
                            ),
                        );
                        open_memory().expect("in-memory SQLite should always open")
                    }
                }
            }
        };

        Self {
            conn: Mutex::new(conn),
            degraded,
            path: path.to_path_buf(),
            retention_max_count: AtomicU64::new(config::DEFAULT_REQUESTS_MAX_COUNT),
            retention_max_bytes: AtomicU64::new(config::DEFAULT_REQUESTS_MAX_BYTES),
        }
    }

    pub fn set_retention(&self, max_count: u64, max_bytes: u64) {
        self.retention_max_count.store(
            max_count.clamp(
                config::MIN_REQUESTS_MAX_COUNT,
                config::MAX_REQUESTS_MAX_COUNT,
            ),
            Ordering::Relaxed,
        );
        self.retention_max_bytes.store(
            max_bytes.clamp(
                config::MIN_REQUESTS_MAX_BYTES,
                config::MAX_REQUESTS_MAX_BYTES,
            ),
            Ordering::Relaxed,
        );
        self.prune_requests();
    }

    pub fn degraded(&self) -> bool {
        self.degraded
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn get_setting(&self, key: &str) -> Option<String> {
        let conn = self.lock();
        conn.query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![key],
            |row| row.get::<_, String>(0),
        )
        .ok()
    }

    pub fn set_setting(&self, key: &str, value: &str) {
        let conn = self.lock();
        let _ = conn.execute(
            "INSERT INTO settings(key, value) VALUES(?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        );
    }

    pub fn settings_with_prefix(&self, prefix: &str) -> HashMap<String, String> {
        let conn = self.lock();
        let pattern = format!("{prefix}%");
        let mut values = HashMap::new();
        if let Ok(mut statement) = conn.prepare("SELECT key, value FROM settings WHERE key LIKE ?1")
            && let Ok(rows) = statement.query_map(params![pattern], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
        {
            for row in rows.flatten() {
                values.insert(row.0, row.1);
            }
        }
        values
    }

    /// Load runtime settings from environment defaults overlaid with stored
    /// `tts.*` and `coding.*` overrides.
    pub fn load_runtime_settings(&self, defaults: RuntimeSettings) -> RuntimeSettings {
        let mut settings = defaults;
        let mut stored = self.settings_with_prefix("tts.");
        stored.extend(self.settings_with_prefix("coding."));
        settings.apply_stored(&stored);
        settings
    }

    /// Persist the complete runtime settings set.
    pub fn save_runtime_settings(&self, settings: &RuntimeSettings) {
        self.set_setting(config::SETTING_DEFAULT_ENGINE, &settings.default_engine);
        self.set_setting(config::SETTING_DEFAULT_VOICE, &settings.default_voice);
        self.set_setting(
            config::SETTING_MILI_DEFAULT_VOICE,
            &settings.mili_default_voice,
        );
        self.set_setting(
            config::SETTING_MILI_CONCURRENCY,
            &settings.mili_concurrency.to_string(),
        );
        self.set_setting(
            config::SETTING_MILI_DEFAULT_SPEED,
            &settings.mili_default_speed.to_string(),
        );
        self.set_setting(
            config::SETTING_EDGE_DEFAULT_SPEED,
            &settings.edge_default_speed.to_string(),
        );
        self.set_setting(
            config::SETTING_EDGE_PITCH_HZ,
            &settings.edge_pitch_hz.to_string(),
        );
        self.set_setting(
            config::SETTING_EDGE_VOLUME_PERCENT,
            &settings.edge_volume_percent.to_string(),
        );
        self.set_setting(
            config::SETTING_DEFAULT_MAX_CHARS,
            &settings.default_max_chars.to_string(),
        );
        self.set_setting(
            config::SETTING_DEFAULT_SUMMARY_STRATEGY,
            &settings.default_summary_strategy,
        );
        self.set_setting(
            config::SETTING_DEFAULT_RESPONSE_FORMAT,
            &settings.default_response_format,
        );
        self.set_setting(
            config::SETTING_FIRST_SEGMENT_CHARS,
            &settings.first_segment_chars.to_string(),
        );
        self.set_setting(
            config::SETTING_SEGMENT_CHARS,
            &settings.segment_chars.to_string(),
        );
        self.set_setting(
            config::SETTING_EDGE_CONCURRENCY,
            &settings.edge_concurrency.to_string(),
        );
        self.set_setting(
            config::SETTING_CACHE_TTL_S,
            &settings.cache_ttl_s.to_string(),
        );
        self.set_setting(
            config::SETTING_CACHE_MAX_BYTES,
            &settings.cache_max_bytes.to_string(),
        );
        self.set_setting(
            config::SETTING_REQUESTS_MAX_COUNT,
            &settings.requests_max_count.to_string(),
        );
        self.set_setting(
            config::SETTING_REQUESTS_MAX_BYTES,
            &settings.requests_max_bytes.to_string(),
        );
        self.set_setting(
            config::SETTING_PERSISTENT_CACHE_ENABLED,
            if settings.persistent_cache_enabled {
                "true"
            } else {
                "false"
            },
        );
        self.set_setting(
            config::SETTING_PERSISTENT_CACHE_TTL_S,
            &settings.persistent_cache_ttl_s.to_string(),
        );
        self.set_setting(
            config::SETTING_PERSISTENT_CACHE_MAX_BYTES,
            &settings.persistent_cache_max_bytes.to_string(),
        );
        self.set_setting(
            config::SETTING_CODING_ENABLED,
            if settings.coding_enabled {
                "true"
            } else {
                "false"
            },
        );
        self.set_setting(
            config::SETTING_CODING_OPENCODE_URL,
            &settings.coding_opencode_url,
        );
        self.set_setting(
            config::SETTING_CODING_PROJECT_DIR,
            &settings.coding_project_dir,
        );
    }

    pub fn record_request(&self, record: &NewRecentRequest) {
        let conn = self.lock();
        let segments_json = record
            .segments
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .ok()
            .flatten()
            .unwrap_or_default();
        let inserted = conn.execute(
            "INSERT INTO recent_requests(
                created_at, voice, format, engine, speed, input_chars, spoken_chars,
                bytes, status, elapsed_ms, segment_index, segment_count, total_chars, error,
                input_text, input_label, spoken_text, synth_text, summary_strategy, preset,
                cache_hit, segments_json, audio
             ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                      ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
            params![
                record.created_at as i64,
                record.voice,
                record.format,
                record.engine,
                record.speed,
                record.input_chars as i64,
                record.spoken_chars as i64,
                record.bytes as i64,
                record.status as i64,
                record.elapsed_ms as i64,
                record.segment_index.map(|value| value as i64),
                record.segment_count.map(|value| value as i64),
                record.total_chars.map(|value| value as i64),
                record.error,
                record.input_text,
                record.input_label,
                record.spoken_text,
                record.synth_text,
                record.summary_strategy,
                record.preset,
                if record.cache_hit { 1i64 } else { 0i64 },
                segments_json,
                record.audio,
            ],
        );
        if inserted.is_ok() {
            self.trim_locked(&conn);
        }
    }

    fn trim_locked(&self, conn: &Connection) -> usize {
        let max_count = self.retention_max_count.load(Ordering::Relaxed) as i64;
        let max_bytes = self.retention_max_bytes.load(Ordering::Relaxed);
        let mut removed = 0usize;
        if let Ok(deleted) = conn.execute(
            "DELETE FROM recent_requests WHERE id NOT IN (
                SELECT id FROM recent_requests ORDER BY id DESC LIMIT ?1
             )",
            params![max_count],
        ) {
            removed += deleted;
        }
        let mut rows: Vec<(i64, i64)> = Vec::new();
        if let Ok(mut statement) = conn.prepare(
            "SELECT id, length(audio) + length(input_text) + length(input_label)
                    + length(spoken_text) + length(synth_text) + length(segments_json)
                    + length(error) + 96
             FROM recent_requests ORDER BY id ASC",
        ) && let Ok(mapped) =
            statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        {
            for row in mapped.flatten() {
                rows.push(row);
            }
        }
        let mut total: u64 = rows.iter().map(|(_, size)| (*size).max(0) as u64).sum();
        let mut count = rows.len();
        for (id, size) in rows {
            if count <= 1 || total <= max_bytes {
                break;
            }
            if conn
                .execute("DELETE FROM recent_requests WHERE id = ?1", params![id])
                .is_ok()
            {
                total = total.saturating_sub(size.max(0) as u64);
                count -= 1;
                removed += 1;
            }
        }
        if removed > 0 {
            Self::reclaim(conn, false);
        }
        removed
    }

    fn reclaim(conn: &Connection, aggressive: bool) {
        let _ = conn.execute_batch("PRAGMA incremental_vacuum;");
        if aggressive {
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        } else {
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
        }
    }

    pub fn prune_requests(&self) -> usize {
        let conn = self.lock();
        self.trim_locked(&conn)
    }

    fn where_clause(filter: &RequestFilter) -> (String, Vec<SqlValue>) {
        let mut clauses: Vec<String> = Vec::new();
        let mut values: Vec<SqlValue> = Vec::new();
        if let Some(q) = filter.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            clauses.push(
                "(instr(lower(input_text), lower(?)) > 0 OR instr(lower(spoken_text), lower(?)) > 0 OR instr(lower(input_label), lower(?)) > 0)"
                    .to_string(),
            );
            values.push(SqlValue::Text(q.to_string()));
            values.push(SqlValue::Text(q.to_string()));
            values.push(SqlValue::Text(q.to_string()));
        }
        if let Some(label) = filter
            .label
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            clauses.push("instr(lower(input_label), lower(?)) > 0".to_string());
            values.push(SqlValue::Text(label.to_string()));
        }
        if let Some(format) = filter
            .format
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            clauses.push("lower(format) = lower(?)".to_string());
            values.push(SqlValue::Text(format.to_string()));
        }
        match filter.status {
            Some(StatusFilter::Success) => {
                clauses.push("status >= 200 AND status < 300".to_string())
            }
            Some(StatusFilter::Failed) => {
                clauses.push("(status < 200 OR status >= 300)".to_string())
            }
            Some(StatusFilter::Exact(code)) => {
                clauses.push("status = ?".to_string());
                values.push(SqlValue::Integer(code as i64));
            }
            None => {}
        }
        if let Some(from) = filter.from_ms {
            clauses.push("created_at >= ?".to_string());
            values.push(SqlValue::Integer(from as i64));
        }
        if let Some(to) = filter.to_ms {
            clauses.push("created_at <= ?".to_string());
            values.push(SqlValue::Integer(to as i64));
        }
        if clauses.is_empty() {
            (String::new(), values)
        } else {
            (format!(" WHERE {}", clauses.join(" AND ")), values)
        }
    }

    pub fn query_requests(&self, filter: &RequestFilter) -> (Vec<RecentRequest>, usize) {
        let conn = self.lock();
        let (where_sql, values) = Self::where_clause(filter);
        let total = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM recent_requests{where_sql}"),
                rusqlite::params_from_iter(values.iter()),
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize;
        let limit = filter.limit.clamp(1, 500) as i64;
        let offset = filter.offset as i64;
        let order_sql = Self::order_clause(filter);
        let mut list_values = values;
        list_values.push(SqlValue::Integer(limit));
        list_values.push(SqlValue::Integer(offset));
        let mut results = Vec::new();
        let Ok(mut statement) = conn.prepare(&format!(
            "SELECT {}, length(audio) > 0
             FROM recent_requests{where_sql} ORDER BY {order_sql} LIMIT ? OFFSET ?",
            Self::request_columns()
        )) else {
            return (results, total);
        };
        let Ok(rows) = statement.query_map(rusqlite::params_from_iter(list_values.iter()), |row| {
            map_recent_request(row)
        }) else {
            return (results, total);
        };
        for row in rows.flatten() {
            results.push(row);
        }
        (results, total)
    }

    pub fn query_request_groups(&self, filter: &RequestFilter) -> (Vec<RequestGroup>, usize) {
        let conn = self.lock();
        let mut groups = build_request_groups(Self::load_request_rows(&conn));
        groups.retain(|group| group_matches_filter(group, filter));
        groups.sort_by(|left, right| compare_request_groups(left, right, filter));
        let total = groups.len();
        let offset = filter.offset.min(total);
        let limit = filter.limit.clamp(1, 500);
        let page = groups.into_iter().skip(offset).take(limit).collect();
        (page, total)
    }

    pub fn clear_request_groups(&self, filter: &RequestFilter) -> (usize, usize) {
        let (groups_count, ids) = {
            let conn = self.lock();
            let mut groups = build_request_groups(Self::load_request_rows(&conn));
            groups.retain(|group| group_matches_filter(group, filter));
            let groups_count = groups.len();
            let ids: Vec<i64> = groups
                .iter()
                .flat_map(|group| group.segment_ids.iter().copied())
                .collect();
            (groups_count, ids)
        };
        if ids.is_empty() {
            return (0, groups_count);
        }
        (self.delete_requests(&ids), groups_count)
    }

    pub fn request_group_audio(&self, leader_id: i64) -> Result<Option<RequestAudio>, String> {
        let conn = self.lock();
        let Some(group) = build_request_groups(Self::load_request_rows(&conn))
            .into_iter()
            .find(|group| group.id == leader_id)
        else {
            return Ok(None);
        };
        if !group.complete || !group.has_full_audio {
            return Err("group audio incomplete".to_string());
        }
        let member_ids = final_group_member_ids(&group);
        if member_ids.is_empty() {
            return Err("group audio incomplete".to_string());
        }
        let mut format = String::new();
        let mut parts = Vec::with_capacity(member_ids.len());
        for id in member_ids {
            let audio = conn
                .query_row(
                    "SELECT format, audio FROM recent_requests WHERE id = ?1",
                    params![id],
                    |row| {
                        Ok(RequestAudio {
                            format: row.get(0)?,
                            data: row.get(1)?,
                        })
                    },
                )
                .ok()
                .filter(|audio: &RequestAudio| !audio.data.is_empty())
                .ok_or_else(|| "audio not found".to_string())?;
            if format.is_empty() {
                format = audio.format.clone();
            } else if !format.eq_ignore_ascii_case(&audio.format) {
                return Err("segment audio formats differ".to_string());
            }
            parts.push(audio.data);
        }
        let data = merge_audio_segments(&format, &parts)?;
        Ok(Some(RequestAudio { format, data }))
    }

    fn load_request_rows(conn: &Connection) -> Vec<StoredRequestRow> {
        let sql = format!(
            "SELECT {}, length(audio) > 0, segments_json
             FROM recent_requests ORDER BY id ASC",
            Self::request_columns()
        );
        let Ok(mut statement) = conn.prepare(&sql) else {
            return Vec::new();
        };
        let Ok(rows) = statement.query_map([], |row| {
            Ok(StoredRequestRow {
                request: map_recent_request(row)?,
                segments_json: row.get(23)?,
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    fn request_columns() -> &'static str {
        "id, created_at, voice, format, engine, speed, input_chars, spoken_chars,
         bytes, status, elapsed_ms, segment_index, segment_count, total_chars, error,
         input_text, input_label, spoken_text, synth_text, summary_strategy, preset,
         cache_hit"
    }

    pub fn request_detail(&self, id: i64) -> Option<RequestDetail> {
        let conn = self.lock();
        conn.query_row(
            &format!(
                "SELECT {}, length(audio) > 0, segments_json
                 FROM recent_requests WHERE id = ?1",
                Self::request_columns()
            ),
            params![id],
            |row| {
                let request = map_recent_request(row)?;
                let raw_segments: String = row.get(23)?;
                let segments = if raw_segments.trim().is_empty() {
                    request.segment_count.is_none().then(Vec::new)
                } else {
                    serde_json::from_str::<Vec<String>>(&raw_segments).ok()
                };
                Ok(RequestDetail { request, segments })
            },
        )
        .ok()
    }

    fn order_clause(filter: &RequestFilter) -> String {
        let column = match filter
            .sort
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "created_at" | "time" => "created_at",
            "elapsed_ms" | "elapsed" => "elapsed_ms",
            "bytes" => "bytes",
            "status" => "status",
            "id" => "id",
            _ => "id",
        };
        let direction = if filter
            .order
            .as_deref()
            .map(str::trim)
            .is_some_and(|order| order.eq_ignore_ascii_case("asc"))
        {
            "ASC"
        } else {
            "DESC"
        };
        if column == "id" {
            format!("id {direction}")
        } else {
            format!("{column} {direction}, id DESC")
        }
    }

    pub fn recent_requests(&self, limit: usize) -> Vec<RecentRequest> {
        let (requests, _) = self.query_requests(&RequestFilter {
            limit,
            ..RequestFilter::default()
        });
        requests
    }

    pub fn delete_request(&self, id: i64) -> bool {
        let conn = self.lock();
        let deleted = conn
            .execute("DELETE FROM recent_requests WHERE id = ?1", params![id])
            .unwrap_or(0)
            > 0;
        if deleted {
            Self::reclaim(&conn, false);
        }
        deleted
    }

    pub fn delete_requests(&self, ids: &[i64]) -> usize {
        let conn = self.lock();
        let mut removed = 0usize;
        for id in ids {
            removed += conn
                .execute("DELETE FROM recent_requests WHERE id = ?1", params![id])
                .unwrap_or(0);
        }
        if removed > 0 {
            Self::reclaim(&conn, true);
        }
        removed
    }

    pub fn delete_request_group(&self, leader_id: i64) -> Option<usize> {
        let ids = {
            let conn = self.lock();
            build_request_groups(Self::load_request_rows(&conn))
                .into_iter()
                .find(|group| group.id == leader_id)
                .map(|group| group.segment_ids)
        }?;
        Some(self.delete_requests(&ids))
    }

    pub fn clear_requests(&self, filter: &RequestFilter) -> usize {
        let conn = self.lock();
        let (where_sql, values) = Self::where_clause(filter);
        let removed = conn
            .execute(
                &format!("DELETE FROM recent_requests{where_sql}"),
                rusqlite::params_from_iter(values.iter()),
            )
            .unwrap_or(0);
        Self::reclaim(&conn, true);
        removed
    }

    pub fn request_metrics(&self) -> RequestMetrics {
        let conn = self.lock();
        let (total, succeeded, avg, max_elapsed, hits): (i64, i64, Option<f64>, Option<i64>, i64) = conn
            .query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(CASE WHEN status >= 200 AND status < 300 THEN 1 ELSE 0 END), 0),
                        AVG(CASE WHEN status >= 200 AND status < 300 THEN elapsed_ms END),
                        COALESCE(MAX(elapsed_ms), 0),
                        COALESCE(SUM(CASE WHEN cache_hit != 0 THEN 1 ELSE 0 END), 0)
                 FROM recent_requests",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            )
            .unwrap_or((0, 0, None, Some(0), 0));
        let total_u = total.max(0) as u64;
        let succeeded_u = succeeded.max(0) as u64;
        let failed_u = total_u.saturating_sub(succeeded_u);
        let hits_u = hits.max(0) as u64;
        RequestMetrics {
            total: total_u,
            succeeded: succeeded_u,
            failed: failed_u,
            failure_rate: if total_u > 0 {
                failed_u as f64 / total_u as f64
            } else {
                0.0
            },
            avg_elapsed_ms: avg.unwrap_or(0.0),
            max_elapsed_ms: max_elapsed.unwrap_or(0).max(0) as u64,
            cache_hits: hits_u,
            cache_hit_rate: if total_u > 0 {
                hits_u as f64 / total_u as f64
            } else {
                0.0
            },
        }
    }

    pub fn list_profiles(&self) -> Vec<LabelProfile> {
        let conn = self.lock();
        let mut profiles = Vec::new();
        let Ok(mut statement) = conn.prepare(
            "SELECT id, name, match_kind, pattern, enabled, voice, speed, max_chars,
                    summary_strategy, priority, interrupt_policy, sort_order
             FROM label_profiles ORDER BY id ASC",
        ) else {
            return profiles;
        };
        let Ok(rows) = statement.query_map([], |row| {
            Ok(LabelProfile {
                id: row.get(0)?,
                name: row.get(1)?,
                match_kind: row.get(2)?,
                pattern: row.get(3)?,
                enabled: row.get::<_, i64>(4)? != 0,
                voice: row.get(5)?,
                speed: row.get(6)?,
                max_chars: row.get::<_, Option<i64>>(7)?.map(|v| v.max(0) as u32),
                summary_strategy: row.get(8)?,
                priority: row.get(9)?,
                interrupt_policy: row.get(10)?,
                sort_order: row.get(11)?,
            })
        }) else {
            return profiles;
        };
        for row in rows.flatten() {
            profiles.push(row);
        }
        profiles
    }

    pub fn match_profile(&self, label: &str) -> Option<LabelProfile> {
        self.list_profiles()
            .into_iter()
            .filter(|profile| profile.matches(label))
            .min_by_key(LabelProfile::match_rank)
    }

    pub fn save_profile(&self, profile: &LabelProfile) -> Result<i64, rusqlite::Error> {
        let conn = self.lock();
        if profile.id > 0 {
            conn.execute(
                "UPDATE label_profiles SET name = ?1, match_kind = ?2, pattern = ?3,
                    enabled = ?4, voice = ?5, speed = ?6, max_chars = ?7,
                    summary_strategy = ?8, priority = ?9, interrupt_policy = ?10,
                    sort_order = ?11 WHERE id = ?12",
                params![
                    profile.name,
                    profile.match_kind,
                    profile.pattern,
                    if profile.enabled { 1i64 } else { 0i64 },
                    profile.voice,
                    profile.speed,
                    profile.max_chars.map(|v| v as i64),
                    profile.summary_strategy,
                    profile.priority,
                    profile.interrupt_policy,
                    profile.sort_order,
                    profile.id,
                ],
            )?;
            Ok(profile.id)
        } else {
            conn.execute(
                "INSERT INTO label_profiles(name, match_kind, pattern, enabled, voice, speed,
                    max_chars, summary_strategy, priority, interrupt_policy, sort_order)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    profile.name,
                    profile.match_kind,
                    profile.pattern,
                    if profile.enabled { 1i64 } else { 0i64 },
                    profile.voice,
                    profile.speed,
                    profile.max_chars.map(|v| v as i64),
                    profile.summary_strategy,
                    profile.priority,
                    profile.interrupt_policy,
                    profile.sort_order,
                ],
            )?;
            Ok(conn.last_insert_rowid())
        }
    }

    pub fn delete_profile(&self, id: i64) -> bool {
        let conn = self.lock();
        conn.execute("DELETE FROM label_profiles WHERE id = ?1", params![id])
            .unwrap_or(0)
            > 0
    }

    pub fn list_coding_configs(&self) -> Vec<CodingConfig> {
        let conn = self.lock();
        let mut configs = Vec::new();
        let Ok(mut statement) = conn.prepare(
            "SELECT id, name, enabled, monitored, opencode_url, project_dir, created_at, updated_at
             FROM coding_configs ORDER BY updated_at DESC, id DESC",
        ) else {
            return configs;
        };
        if let Ok(rows) = statement.query_map([], |row| {
            Ok(CodingConfig {
                id: row.get(0)?,
                name: row.get(1)?,
                enabled: row.get::<_, i64>(2)? != 0,
                monitored: row.get::<_, i64>(3)? != 0,
                opencode_url: row.get(4)?,
                project_dir: row.get(5)?,
                created_at: row.get::<_, i64>(6)?.max(0) as u64,
                updated_at: row.get::<_, i64>(7)?.max(0) as u64,
            })
        }) {
            for row in rows.flatten() {
                configs.push(row);
            }
        }
        configs
    }

    pub fn get_coding_config(&self, id: i64) -> Option<CodingConfig> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id, name, enabled, monitored, opencode_url, project_dir, created_at, updated_at
             FROM coding_configs WHERE id = ?1",
            params![id],
            |row| {
                Ok(CodingConfig {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    enabled: row.get::<_, i64>(2)? != 0,
                    monitored: row.get::<_, i64>(3)? != 0,
                    opencode_url: row.get(4)?,
                    project_dir: row.get(5)?,
                    created_at: row.get::<_, i64>(6)?.max(0) as u64,
                    updated_at: row.get::<_, i64>(7)?.max(0) as u64,
                })
            },
        )
        .ok()
    }

    pub fn count_coding_configs(&self) -> usize {
        let conn = self.lock();
        conn.query_row("SELECT COUNT(*) FROM coding_configs", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap_or(0)
        .max(0) as usize
    }

    pub fn count_monitored_coding_configs(&self) -> usize {
        let conn = self.lock();
        conn.query_row(
            "SELECT COUNT(*) FROM coding_configs WHERE monitored != 0",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0)
        .max(0) as usize
    }

    /// Insert a new named coding config (`id <= 0`) or update an existing one.
    /// Returns `None` when updating an id that does not exist.
    pub fn save_coding_config(
        &self,
        config: &CodingConfig,
    ) -> Result<Option<i64>, rusqlite::Error> {
        let conn = self.lock();
        let now = now_ms() as i64;
        if config.id > 0 {
            let changed = conn.execute(
                "UPDATE coding_configs SET name = ?1, enabled = ?2, monitored = ?3,
                    opencode_url = ?4, project_dir = ?5, updated_at = ?6 WHERE id = ?7",
                params![
                    config.name,
                    if config.enabled { 1i64 } else { 0i64 },
                    if config.monitored { 1i64 } else { 0i64 },
                    config.opencode_url,
                    config.project_dir,
                    now,
                    config.id,
                ],
            )?;
            Ok((changed > 0).then_some(config.id))
        } else {
            conn.execute(
                "INSERT INTO coding_configs(name, enabled, monitored, opencode_url, project_dir,
                    created_at, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    config.name,
                    if config.enabled { 1i64 } else { 0i64 },
                    if config.monitored { 1i64 } else { 0i64 },
                    config.opencode_url,
                    config.project_dir,
                    now,
                    now,
                ],
            )?;
            Ok(Some(conn.last_insert_rowid()))
        }
    }

    pub fn set_coding_config_monitored(&self, id: i64, monitored: bool) -> bool {
        let conn = self.lock();
        let now = now_ms() as i64;
        conn.execute(
            "UPDATE coding_configs SET monitored = ?1, updated_at = ?2 WHERE id = ?3",
            params![if monitored { 1i64 } else { 0i64 }, now, id],
        )
        .unwrap_or(0)
            > 0
    }

    pub fn delete_coding_config(&self, id: i64) -> bool {
        let conn = self.lock();
        conn.execute("DELETE FROM coding_configs WHERE id = ?1", params![id])
            .unwrap_or(0)
            > 0
    }

    pub fn request_audio(&self, id: i64) -> Option<RequestAudio> {
        let conn = self.lock();
        let audio = conn
            .query_row(
                "SELECT format, audio FROM recent_requests WHERE id = ?1",
                params![id],
                |row| {
                    Ok(RequestAudio {
                        format: row.get(0)?,
                        data: row.get(1)?,
                    })
                },
            )
            .ok()?;
        (!audio.data.is_empty()).then_some(audio)
    }
}

fn is_success_status(status: u16) -> bool {
    (200..300).contains(&status)
}

fn is_groupable_segment(row: &StoredRequestRow) -> bool {
    row.request.segment_index.is_some() && row.request.segment_count.is_some()
}

fn same_group_signature(left: &StoredRequestRow, right: &StoredRequestRow) -> bool {
    let a = &left.request;
    let b = &right.request;
    a.voice == b.voice
        && a.format.eq_ignore_ascii_case(&b.format)
        && a.engine.eq_ignore_ascii_case(&b.engine)
        && a.speed.to_bits() == b.speed.to_bits()
        && a.input_chars == b.input_chars
        && a.segment_count == b.segment_count
        && a.total_chars == b.total_chars
        && a.input_text == b.input_text
        && a.input_label == b.input_label
        && a.spoken_text == b.spoken_text
        && a.summary_strategy == b.summary_strategy
        && a.preset == b.preset
        && left.segments_json == right.segments_json
}

fn build_request_groups(rows: Vec<StoredRequestRow>) -> Vec<RequestGroup> {
    let mut groups: Vec<Vec<StoredRequestRow>> = Vec::new();
    for row in rows {
        if !is_groupable_segment(&row) {
            groups.push(vec![row]);
            continue;
        }
        let index = row.request.segment_index.unwrap_or(0);
        let candidate = groups.iter().rposition(|group| {
            let first = &group[0];
            if !is_groupable_segment(first) || !same_group_signature(first, &row) {
                return false;
            }
            let last_created = group
                .iter()
                .map(|entry| entry.request.created_at)
                .max()
                .unwrap_or(0);
            if row.request.created_at.abs_diff(last_created) > GROUP_MAX_GAP_MS {
                return false;
            }
            let same_index: Vec<&StoredRequestRow> = group
                .iter()
                .filter(|entry| entry.request.segment_index == Some(index))
                .collect();
            if index == 0 && same_index.is_empty() {
                // A fresh playback starts at segment 0; never merge it into a
                // partial group that has no failed segment-0 attempt yet.
                return false;
            }
            same_index.is_empty()
                || same_index
                    .iter()
                    .all(|entry| !is_success_status(entry.request.status))
        });
        if let Some(group_index) = candidate {
            groups[group_index].push(row);
        } else {
            groups.push(vec![row]);
        }
    }
    groups.into_iter().map(build_request_group).collect()
}

fn pick_final_members(members: &[RequestGroupMember]) -> BTreeMap<usize, &RequestGroupMember> {
    let mut by_index: BTreeMap<usize, &RequestGroupMember> = BTreeMap::new();
    for member in members {
        let index = member.segment_index.unwrap_or(0);
        let replace = match by_index.get(&index) {
            None => true,
            Some(existing) => {
                let existing_ok = is_success_status(existing.status);
                let member_ok = is_success_status(member.status);
                (!existing_ok && member_ok) || (existing_ok == member_ok && member.id > existing.id)
            }
        };
        if replace {
            by_index.insert(index, member);
        }
    }
    by_index
}

fn build_request_group(mut rows: Vec<StoredRequestRow>) -> RequestGroup {
    rows.sort_by_key(|row| row.request.id);
    let leader = rows[0].request.clone();
    let segmented = is_groupable_segment(&rows[0]);
    let members: Vec<RequestGroupMember> = rows
        .iter()
        .map(|row| {
            let request = &row.request;
            RequestGroupMember {
                id: request.id,
                created_at: request.created_at,
                segment_index: request.segment_index,
                status: request.status,
                bytes: request.bytes,
                elapsed_ms: request.elapsed_ms,
                spoken_chars: request.spoken_chars,
                cache_hit: request.cache_hit,
                has_audio: request.has_audio,
                error: request.error.clone(),
                synth_text: request.synth_text.clone(),
            }
        })
        .collect();
    let final_members = if segmented {
        pick_final_members(&members)
    } else {
        BTreeMap::new()
    };

    let (successful_segments, received_segments, complete, cache_hits, synth_text) = if segmented {
        let received_segments = final_members.len();
        let successful_segments = final_members
            .values()
            .filter(|member| is_success_status(member.status))
            .count();
        let complete = match leader.segment_count {
            Some(count) => (0..count).all(|index| {
                final_members
                    .get(&index)
                    .is_some_and(|member| is_success_status(member.status))
            }),
            None => true,
        };
        let cache_hits = final_members
            .values()
            .filter(|member| is_success_status(member.status) && member.cache_hit)
            .count();
        let synth_text = if complete && leader.segment_count.unwrap_or(0) > 0 {
            if !leader.spoken_text.is_empty() {
                leader.spoken_text.clone()
            } else {
                final_members
                    .values()
                    .map(|member| member.synth_text.as_str())
                    .collect::<String>()
            }
        } else {
            let joined: String = final_members
                .values()
                .filter(|member| is_success_status(member.status))
                .map(|member| member.synth_text.as_str())
                .collect();
            if joined.is_empty() {
                leader.synth_text.clone()
            } else {
                joined
            }
        };
        (
            successful_segments,
            received_segments,
            complete,
            cache_hits,
            synth_text,
        )
    } else {
        let member = &members[0];
        let ok = is_success_status(member.status);
        (
            usize::from(ok),
            1usize,
            true,
            usize::from(ok && member.cache_hit),
            member.synth_text.clone(),
        )
    };

    let has_audio = if segmented {
        final_members.values().any(|member| member.has_audio)
            || rows.iter().any(|row| row.request.has_audio)
    } else {
        members[0].has_audio
    };
    let has_full_audio = if segmented {
        complete
            && !final_members.is_empty()
            && final_members
                .values()
                .all(|member| is_success_status(member.status) && member.has_audio)
    } else {
        members[0].has_audio
    };
    let bytes = if segmented {
        final_members
            .values()
            .map(|member| member.bytes)
            .fold(0usize, usize::saturating_add)
    } else {
        leader.bytes
    };
    let elapsed_ms = rows
        .iter()
        .map(|row| row.request.elapsed_ms)
        .fold(0u64, u64::saturating_add);
    let error = if segmented {
        final_members
            .values()
            .find(|member| !is_success_status(member.status) && !member.error.is_empty())
            .map(|member| member.error.clone())
            .unwrap_or_default()
    } else {
        leader.error.clone()
    };
    let status = if segmented {
        final_members
            .values()
            .find(|member| !is_success_status(member.status))
            .map(|member| member.status)
            .or_else(|| final_members.values().last().map(|member| member.status))
            .unwrap_or(leader.status)
    } else {
        leader.status
    };
    let created_at = rows
        .iter()
        .map(|row| row.request.created_at)
        .max()
        .unwrap_or(leader.created_at);
    let started_at = rows
        .iter()
        .map(|row| {
            row.request
                .created_at
                .saturating_sub(row.request.elapsed_ms)
        })
        .min()
        .unwrap_or(created_at);
    let spoken_chars = if segmented {
        leader
            .total_chars
            .unwrap_or_else(|| leader.spoken_text.chars().count())
    } else {
        leader.spoken_chars
    };
    let cache_hit = if segmented {
        successful_segments > 0 && cache_hits == successful_segments
    } else {
        cache_hits == 1
    };
    let detail_id = if segmented {
        final_members
            .values()
            .find(|member| is_success_status(member.status))
            .map(|member| member.id)
            .unwrap_or(leader.id)
    } else {
        leader.id
    };
    let segment_index = if rows.len() == 1 {
        leader.segment_index
    } else {
        None
    };

    RequestGroup {
        id: leader.id,
        detail_id,
        created_at,
        started_at,
        voice: leader.voice,
        format: leader.format,
        engine: leader.engine,
        speed: leader.speed,
        input_chars: leader.input_chars,
        spoken_chars,
        bytes,
        status,
        elapsed_ms,
        segment_index,
        segment_count: leader.segment_count,
        successful_segments,
        received_segments,
        complete,
        total_chars: leader.total_chars,
        error,
        input_text: leader.input_text,
        input_label: leader.input_label,
        spoken_text: leader.spoken_text,
        synth_text,
        summary_strategy: leader.summary_strategy,
        preset: leader.preset,
        cache_hit,
        cache_hits,
        has_audio,
        has_full_audio,
        segment_ids: rows.iter().map(|row| row.request.id).collect(),
        members,
    }
}

fn final_group_member_ids(group: &RequestGroup) -> Vec<i64> {
    if group.segment_count.is_none() {
        return group
            .members
            .last()
            .map(|member| member.id)
            .into_iter()
            .collect();
    }
    pick_final_members(&group.members)
        .into_values()
        .map(|member| member.id)
        .collect()
}

fn group_matches_filter(group: &RequestGroup, filter: &RequestFilter) -> bool {
    if let Some(q) = filter
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let needle = q.to_lowercase();
        let matched = group.input_text.to_lowercase().contains(&needle)
            || group.spoken_text.to_lowercase().contains(&needle)
            || group.input_label.to_lowercase().contains(&needle)
            || group.synth_text.to_lowercase().contains(&needle)
            || group
                .members
                .iter()
                .any(|member| member.synth_text.to_lowercase().contains(&needle));
        if !matched {
            return false;
        }
    }
    if let Some(label) = filter
        .label
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        && !group
            .input_label
            .to_lowercase()
            .contains(&label.to_lowercase())
    {
        return false;
    }
    if let Some(format) = filter
        .format
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        && !group.format.eq_ignore_ascii_case(format)
    {
        return false;
    }
    if let Some(status) = filter.status {
        let matched = match status {
            StatusFilter::Success => is_success_status(group.status),
            StatusFilter::Failed => !is_success_status(group.status),
            StatusFilter::Exact(code) => group.status == code,
        };
        if !matched {
            return false;
        }
    }
    if filter.from_ms.is_some() || filter.to_ms.is_some() {
        let matched = group.members.iter().any(|member| {
            filter.from_ms.is_none_or(|from| member.created_at >= from)
                && filter.to_ms.is_none_or(|to| member.created_at <= to)
        });
        if !matched {
            return false;
        }
    }
    true
}

fn compare_request_groups(
    left: &RequestGroup,
    right: &RequestGroup,
    filter: &RequestFilter,
) -> CmpOrdering {
    let column = filter
        .sort
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    let descending = !filter
        .order
        .as_deref()
        .map(str::trim)
        .is_some_and(|order| order.eq_ignore_ascii_case("asc"));
    let ordering = match column.as_str() {
        "created_at" | "time" => left.created_at.cmp(&right.created_at),
        "elapsed_ms" | "elapsed" => left.elapsed_ms.cmp(&right.elapsed_ms),
        "bytes" => left.bytes.cmp(&right.bytes),
        "status" => left.status.cmp(&right.status),
        _ => left.id.cmp(&right.id),
    };
    let ordering = if descending {
        ordering.reverse()
    } else {
        ordering
    };
    if ordering != CmpOrdering::Equal
        || !matches!(
            column.as_str(),
            "created_at" | "time" | "elapsed_ms" | "elapsed" | "bytes" | "status"
        )
    {
        ordering
    } else {
        right.id.cmp(&left.id)
    }
}

fn strip_mp3_tags(mut part: &[u8]) -> &[u8] {
    loop {
        if part.len() >= 10 && &part[0..3] == b"ID3" {
            let size = ((part[6] as usize & 0x7f) << 21)
                | ((part[7] as usize & 0x7f) << 14)
                | ((part[8] as usize & 0x7f) << 7)
                | (part[9] as usize & 0x7f);
            let footer = if part[5] & 0x10 != 0 { 10 } else { 0 };
            let total = 10usize.saturating_add(size).saturating_add(footer);
            if total <= part.len() {
                part = &part[total..];
                continue;
            }
        }
        break;
    }
    if part.len() >= 128 && &part[part.len() - 128..part.len() - 125] == b"TAG" {
        part = &part[..part.len() - 128];
    }
    part
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WavFormat {
    audio_format: u16,
    channels: u16,
    sample_rate: u32,
    byte_rate: u32,
    block_align: u16,
    bits_per_sample: u16,
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn parse_wav_part(bytes: &[u8]) -> Result<(WavFormat, Vec<u8>), String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("invalid WAV header".to_string());
    }
    let mut format: Option<WavFormat> = None;
    let mut data = Vec::new();
    let mut found_data = false;
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = read_u32_le(bytes, offset + 4)
            .ok_or_else(|| "invalid WAV chunk size".to_string())? as usize;
        let data_start = offset + 8;
        let data_end = data_start
            .checked_add(chunk_size)
            .ok_or_else(|| "invalid WAV chunk size".to_string())?;
        if data_end > bytes.len() {
            return Err("truncated WAV chunk".to_string());
        }
        if chunk_id == b"fmt " {
            if chunk_size < 16 {
                return Err("invalid WAV fmt chunk".to_string());
            }
            format = Some(WavFormat {
                audio_format: read_u16_le(bytes, data_start).unwrap_or(0),
                channels: read_u16_le(bytes, data_start + 2).unwrap_or(0),
                sample_rate: read_u32_le(bytes, data_start + 4).unwrap_or(0),
                byte_rate: read_u32_le(bytes, data_start + 8).unwrap_or(0),
                block_align: read_u16_le(bytes, data_start + 12).unwrap_or(0),
                bits_per_sample: read_u16_le(bytes, data_start + 14).unwrap_or(0),
            });
        } else if chunk_id == b"data" {
            found_data = true;
            data.extend_from_slice(&bytes[data_start..data_end]);
        }
        offset = data_end + (chunk_size & 1);
    }
    let format = format.ok_or_else(|| "WAV missing fmt chunk".to_string())?;
    if !found_data || data.is_empty() {
        return Err("WAV missing data chunk".to_string());
    }
    if format.audio_format != 1 {
        return Err("WAV must be PCM".to_string());
    }
    if format.channels == 0
        || format.sample_rate == 0
        || format.block_align == 0
        || format.bits_per_sample == 0
    {
        return Err("invalid WAV format".to_string());
    }
    if data.len() % usize::from(format.block_align) != 0 {
        return Err("WAV data is not sample aligned".to_string());
    }
    Ok((format, data))
}

fn merge_wav_segments(parts: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    if parts.is_empty() {
        return Err("no audio segments".to_string());
    }
    let mut expected: Option<WavFormat> = None;
    let mut parsed: Vec<Vec<u8>> = Vec::with_capacity(parts.len());
    let mut total_data_len = 0usize;
    for part in parts {
        let (format, data) = parse_wav_part(part)?;
        if let Some(expected) = &expected {
            if *expected != format {
                return Err("segment audio formats differ".to_string());
            }
        } else {
            expected = Some(format);
        }
        total_data_len = total_data_len
            .checked_add(data.len())
            .ok_or_else(|| "WAV data too large".to_string())?;
        parsed.push(data);
    }
    let format = expected.ok_or_else(|| "no audio segments".to_string())?;
    let data_len_u32 =
        u32::try_from(total_data_len).map_err(|_| "WAV data too large".to_string())?;
    let riff_size = 36u32
        .checked_add(data_len_u32)
        .ok_or_else(|| "WAV data too large".to_string())?;
    let mut out = Vec::with_capacity(44 + total_data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&format.audio_format.to_le_bytes());
    out.extend_from_slice(&format.channels.to_le_bytes());
    out.extend_from_slice(&format.sample_rate.to_le_bytes());
    out.extend_from_slice(&format.byte_rate.to_le_bytes());
    out.extend_from_slice(&format.block_align.to_le_bytes());
    out.extend_from_slice(&format.bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len_u32.to_le_bytes());
    for data in parsed {
        out.extend_from_slice(&data);
    }
    Ok(out)
}

fn merge_audio_segments(format: &str, parts: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    if parts.is_empty() {
        return Err("no audio segments".to_string());
    }
    if format.eq_ignore_ascii_case("wav") {
        return merge_wav_segments(parts);
    }
    if format.eq_ignore_ascii_case("mp3") {
        let mut out = Vec::new();
        for part in parts {
            if part.is_empty() {
                return Err("empty audio segment".to_string());
            }
            let frames = strip_mp3_tags(part);
            if frames.is_empty() {
                return Err("empty audio segment".to_string());
            }
            out.extend_from_slice(frames);
        }
        if out.is_empty() {
            return Err("empty audio output".to_string());
        }
        return Ok(out);
    }
    Err(format!("unsupported audio format: {format}"))
}

fn map_recent_request(row: &rusqlite::Row<'_>) -> rusqlite::Result<RecentRequest> {
    Ok(RecentRequest {
        id: row.get(0)?,
        created_at: row.get::<_, i64>(1)? as u64,
        voice: row.get(2)?,
        format: row.get(3)?,
        engine: row.get(4)?,
        speed: row.get(5)?,
        input_chars: row.get::<_, i64>(6)? as usize,
        spoken_chars: row.get::<_, i64>(7)? as usize,
        bytes: row.get::<_, i64>(8)? as usize,
        status: row.get::<_, i64>(9)? as u16,
        elapsed_ms: row.get::<_, i64>(10)? as u64,
        segment_index: row.get::<_, Option<i64>>(11)?.map(|value| value as usize),
        segment_count: row.get::<_, Option<i64>>(12)?.map(|value| value as usize),
        total_chars: row.get::<_, Option<i64>>(13)?.map(|value| value as usize),
        error: row.get(14)?,
        input_text: row.get(15)?,
        input_label: row.get(16)?,
        spoken_text: row.get(17)?,
        synth_text: row.get(18)?,
        summary_strategy: row.get(19)?,
        preset: row.get(20)?,
        cache_hit: row.get::<_, i64>(21)? != 0,
        has_audio: row.get::<_, i64>(22)? != 0,
    })
}

fn open_conn(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    init_conn(&conn)?;
    Ok(conn)
}

fn open_memory() -> rusqlite::Result<Connection> {
    let conn = Connection::open_in_memory()?;
    init_conn(&conn)?;
    Ok(conn)
}

fn init_conn(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
    let auto_vacuum: i64 = conn
        .query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
        .unwrap_or(0);
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    conn.execute_batch(SCHEMA)?;
    for (name, definition) in RECORD_COLUMNS {
        ensure_column(conn, "recent_requests", name, definition)?;
    }
    for (name, definition) in CODING_CONFIG_COLUMNS {
        ensure_column(conn, "coding_configs", name, definition)?;
    }
    // Enforce the simultaneous-monitoring cap for migrated databases that may
    // contain more than 16 previously saved configurations.
    let _ = conn.execute(
        "UPDATE coding_configs SET monitored = 0
         WHERE monitored != 0 AND id NOT IN (
             SELECT id FROM coding_configs WHERE monitored != 0
             ORDER BY updated_at DESC, id DESC LIMIT 16
         )",
        [],
    );
    for statement in INDEX_STATEMENTS {
        let _ = conn.execute_batch(statement);
    }
    if version < SCHEMA_VERSION {
        conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
    }
    if auto_vacuum != 1 {
        let _ = conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;");
    }
    Ok(())
}

fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> rusqlite::Result<()> {
    let mut statement = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut exists = false;
    let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
    for row in rows {
        if row? == column {
            exists = true;
            break;
        }
    }
    drop(statement);
    if !exists {
        conn.execute_batch(&format!(
            "ALTER TABLE {table} ADD COLUMN {column} {definition}"
        ))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_recent_cap() {
        let store = Store::open(Path::new(":memory:"));
        assert!(!store.degraded());

        let mut settings = RuntimeSettings::defaults_from_env().normalized();
        settings.default_engine = "edge".into();
        settings.default_voice = "en-US-EmmaMultilingualNeural".into();
        settings.mili_default_voice = "linxi".into();
        settings.mili_concurrency = 2;
        settings.default_max_chars = 500;
        store.save_runtime_settings(&settings);
        let loaded = store.load_runtime_settings(RuntimeSettings::defaults_from_env());
        assert_eq!(loaded.default_engine, "edge");
        assert_eq!(loaded.default_voice, "en-US-EmmaMultilingualNeural");
        assert_eq!(loaded.mili_default_voice, "linxi");
        assert_eq!(loaded.mili_concurrency, 2);
        assert_eq!(loaded.default_max_chars, 500);

        for index in 0..120 {
            store.record_request(&NewRecentRequest {
                created_at: index,
                voice: "v".into(),
                format: "wav".into(),
                engine: "edge".into(),
                speed: 1.0,
                input_chars: 1,
                spoken_chars: 1,
                bytes: 10,
                status: 200,
                elapsed_ms: 5,
                segment_index: None,
                segment_count: None,
                total_chars: None,
                error: String::new(),
                input_text: format!("原文 {index}"),
                input_label: "标签".into(),
                spoken_text: format!("播报 {index}"),
                synth_text: format!("合成 {index}"),
                segments: None,
                summary_strategy: "truncate".into(),
                preset: String::new(),
                cache_hit: false,
                audio: format!("音频 {index}").into_bytes(),
            });
        }
        let recent = store.recent_requests(200);
        assert_eq!(recent.len(), 100);
        assert_eq!(recent[0].created_at, 119);
        assert_eq!(recent[0].input_text, "原文 119");
        assert_eq!(recent[0].input_label, "标签");
        assert_eq!(recent[0].spoken_text, "播报 119");
        assert_eq!(recent[0].synth_text, "合成 119");
        assert!(recent[0].has_audio);
        let detail = store.request_detail(recent[0].id).unwrap();
        assert_eq!(detail.segments, Some(Vec::new()));
        let audio = store.request_audio(recent[0].id).unwrap();
        assert_eq!(audio.format, "wav");
        assert_eq!(audio.data, "音频 119".as_bytes());
        assert_eq!(recent[99].created_at, 20);
    }

    #[test]
    fn migrates_v2_recent_requests_and_keeps_existing_rows() {
        let path = std::env::temp_dir().join(format!(
            "esp-claw-hub-store-test-{}-{}.db",
            std::process::id(),
            now_ms()
        ));
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                CREATE TABLE recent_requests (
                  id INTEGER PRIMARY KEY AUTOINCREMENT,
                  created_at INTEGER NOT NULL,
                  voice TEXT NOT NULL,
                  format TEXT NOT NULL,
                  engine TEXT NOT NULL,
                  speed REAL NOT NULL,
                  input_chars INTEGER NOT NULL,
                  spoken_chars INTEGER NOT NULL,
                  bytes INTEGER NOT NULL,
                  status INTEGER NOT NULL,
                  elapsed_ms INTEGER NOT NULL,
                  segment_index INTEGER,
                  segment_count INTEGER,
                  total_chars INTEGER,
                  error TEXT NOT NULL DEFAULT '',
                  input_text TEXT NOT NULL DEFAULT '',
                  input_label TEXT NOT NULL DEFAULT '',
                  spoken_text TEXT NOT NULL DEFAULT '',
                  synth_text TEXT NOT NULL DEFAULT ''
                );
                INSERT INTO recent_requests(
                  created_at, voice, format, engine, speed, input_chars, spoken_chars,
                  bytes, status, elapsed_ms, error, input_text, spoken_text, synth_text
                ) VALUES (7, 'v', 'wav', 'edge', 1.0, 2, 2, 8, 200, 3, '',
                  '旧原文', '旧播报', '旧合成');
                PRAGMA user_version = 2;
                "#,
            )
            .unwrap();
        }

        let store = Store::open(&path);
        assert!(!store.degraded());
        let recent = store.recent_requests(10);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].created_at, 7);
        assert_eq!(recent[0].input_text, "旧原文");
        assert_eq!(recent[0].input_label, "");
        assert_eq!(recent[0].spoken_text, "旧播报");
        assert_eq!(recent[0].synth_text, "旧合成");
        assert_eq!(
            store.request_detail(recent[0].id).unwrap().segments,
            Some(Vec::new())
        );
        assert!(!recent[0].has_audio);
        assert!(store.request_audio(recent[0].id).is_none());

        store.record_request(&NewRecentRequest {
            created_at: 8,
            voice: "v".into(),
            format: "wav".into(),
            engine: "edge".into(),
            speed: 1.0,
            input_chars: 4,
            spoken_chars: 6,
            bytes: 12,
            status: 200,
            elapsed_ms: 4,
            segment_index: None,
            segment_count: None,
            total_chars: None,
            error: String::new(),
            input_text: "**原文**".into(),
            input_label: "提问".into(),
            spoken_text: "提问，原文".into(),
            synth_text: "提问，原文".into(),
            segments: None,
            summary_strategy: "truncate".into(),
            preset: String::new(),
            cache_hit: false,
            audio: b"RIFF-audio".to_vec(),
        });
        let recent = store.recent_requests(10);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].input_text, "**原文**");
        assert_eq!(recent[0].input_label, "提问");
        assert_eq!(recent[0].spoken_text, "提问，原文");
        assert_eq!(recent[0].synth_text, "提问，原文");
        assert!(recent[0].has_audio);
        assert_eq!(
            store.request_audio(recent[0].id).unwrap().data,
            b"RIFF-audio"
        );

        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }

    #[test]
    fn records_segment_details_and_marks_legacy_segment_rows_unavailable() {
        let path = std::env::temp_dir().join(format!(
            "esp-claw-hub-store-segments-{}-{}.db",
            std::process::id(),
            now_ms()
        ));
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                CREATE TABLE recent_requests (
                  id INTEGER PRIMARY KEY AUTOINCREMENT,
                  created_at INTEGER NOT NULL,
                  voice TEXT NOT NULL,
                  format TEXT NOT NULL,
                  engine TEXT NOT NULL,
                  speed REAL NOT NULL,
                  input_chars INTEGER NOT NULL,
                  spoken_chars INTEGER NOT NULL,
                  bytes INTEGER NOT NULL,
                  status INTEGER NOT NULL,
                  elapsed_ms INTEGER NOT NULL,
                  segment_index INTEGER,
                  segment_count INTEGER,
                  total_chars INTEGER,
                  error TEXT NOT NULL DEFAULT '',
                  input_text TEXT NOT NULL DEFAULT '',
                  input_label TEXT NOT NULL DEFAULT '',
                  spoken_text TEXT NOT NULL DEFAULT '',
                  audio BLOB NOT NULL DEFAULT X'',
                  summary_strategy TEXT NOT NULL DEFAULT '',
                  preset TEXT NOT NULL DEFAULT '',
                  cache_hit INTEGER NOT NULL DEFAULT 0
                );
                INSERT INTO recent_requests(
                  created_at, voice, format, engine, speed, input_chars, spoken_chars,
                  bytes, status, elapsed_ms, segment_index, segment_count, total_chars,
                  error, input_text, spoken_text
                ) VALUES (1, 'v', 'wav', 'edge', 1.0, 8, 3, 0, 200, 5, 0, 2, 6, '',
                  '旧原文', '第一段第二段');
                PRAGMA user_version = 4;
                "#,
            )
            .unwrap();
        }

        let store = Store::open(&path);
        let legacy = store.recent_requests(10);
        assert_eq!(legacy.len(), 1);
        assert_eq!(legacy[0].synth_text, "");
        assert!(
            store
                .request_detail(legacy[0].id)
                .unwrap()
                .segments
                .is_none()
        );

        store.record_request(&NewRecentRequest {
            created_at: 2,
            voice: "v".into(),
            format: "wav".into(),
            engine: "edge".into(),
            speed: 1.0,
            input_chars: 8,
            spoken_chars: 3,
            bytes: 9,
            status: 200,
            elapsed_ms: 6,
            segment_index: Some(1),
            segment_count: Some(2),
            total_chars: Some(6),
            error: String::new(),
            input_text: "新原文".into(),
            input_label: String::new(),
            spoken_text: "第一段第二段".into(),
            synth_text: "第二段".into(),
            segments: Some(vec!["第一段".into(), "第二段".into()]),
            summary_strategy: "truncate".into(),
            preset: String::new(),
            cache_hit: false,
            audio: b"audio".to_vec(),
        });
        let recent = store.recent_requests(10);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].synth_text, "第二段");
        let detail = store.request_detail(recent[0].id).unwrap();
        assert_eq!(
            detail.segments,
            Some(vec!["第一段".to_string(), "第二段".to_string()])
        );
        assert_eq!(detail.request.synth_text, "第二段");

        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }

    #[allow(clippy::too_many_arguments)]
    fn segmented_record(
        created_at: u64,
        segment_index: usize,
        segment_count: usize,
        segments: &[&str],
        spoken: &str,
        synth: &str,
        status: u16,
        error: &str,
        audio: Vec<u8>,
        cache_hit: bool,
    ) -> NewRecentRequest {
        NewRecentRequest {
            created_at,
            voice: "v".into(),
            format: "wav".into(),
            engine: "edge".into(),
            speed: 1.0,
            input_chars: spoken.chars().count(),
            spoken_chars: synth.chars().count(),
            bytes: audio.len(),
            status,
            elapsed_ms: 5,
            segment_index: Some(segment_index),
            segment_count: Some(segment_count),
            total_chars: Some(spoken.chars().count()),
            error: error.into(),
            input_text: "原文".into(),
            input_label: "标签".into(),
            spoken_text: spoken.into(),
            synth_text: synth.into(),
            segments: Some(segments.iter().map(|value| (*value).to_string()).collect()),
            summary_strategy: "truncate".into(),
            preset: String::new(),
            cache_hit,
            audio,
        }
    }

    fn wav_part(sample: f32) -> Vec<u8> {
        crate::tts::audio::samples_to_wav(&[sample; 24], 24_000).unwrap()
    }

    #[test]
    fn groups_segmented_rows_and_merges_full_text_and_audio() {
        let store = Store::open(Path::new(":memory:"));
        let segments = ["第一段。", "第二段。"];
        store.record_request(&segmented_record(
            100,
            0,
            2,
            &segments,
            "第一段。第二段。",
            "第一段。",
            200,
            "",
            wav_part(0.5),
            false,
        ));
        store.record_request(&segmented_record(
            110,
            1,
            2,
            &segments,
            "第一段。第二段。",
            "第二段。",
            200,
            "",
            wav_part(-0.5),
            true,
        ));

        let (groups, total) = store.query_request_groups(&RequestFilter {
            limit: 20,
            ..RequestFilter::default()
        });
        assert_eq!(total, 1);
        assert_eq!(groups.len(), 1);
        let group = &groups[0];
        assert_eq!(group.id, 1);
        assert_eq!(group.detail_id, 1);
        assert_eq!(group.segment_ids, vec![1, 2]);
        assert_eq!(group.members.len(), 2);
        assert!(group.complete);
        assert!(group.has_full_audio);
        assert_eq!(group.successful_segments, 2);
        assert_eq!(group.received_segments, 2);
        assert_eq!(group.synth_text, "第一段。第二段。");
        assert_eq!(group.spoken_chars, 8);
        assert_eq!(group.cache_hits, 1);
        assert!(!group.cache_hit);
        assert_eq!(group.status, 200);

        let merged = store.request_group_audio(1).unwrap().unwrap();
        assert_eq!(merged.format, "wav");
        let info = crate::tts::audio::inspect_wav(&merged.data).unwrap();
        assert_eq!(info.frames, 48);

        // Legacy per-segment API remains row-based.
        let (rows, row_total) = store.query_requests(&RequestFilter {
            limit: 20,
            ..RequestFilter::default()
        });
        assert_eq!(row_total, 2);
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn repeated_playback_starts_new_group_and_retry_stays_in_group() {
        let store = Store::open(Path::new(":memory:"));
        let segments = ["甲。", "乙。", "丙。"];
        for (offset, synth) in [(0u64, "甲。"), (10, "乙。")] {
            store.record_request(&segmented_record(
                offset,
                offset as usize / 10,
                3,
                &segments,
                "甲。乙。丙。",
                synth,
                200,
                "",
                wav_part(0.25),
                false,
            ));
        }
        // Retry of failed segment 2 stays in the first group.
        store.record_request(&segmented_record(
            20,
            2,
            3,
            &segments,
            "甲。乙。丙。",
            "丙。",
            500,
            "boom",
            Vec::new(),
            false,
        ));
        store.record_request(&segmented_record(
            25,
            2,
            3,
            &segments,
            "甲。乙。丙。",
            "丙。",
            200,
            "",
            wav_part(0.5),
            true,
        ));
        // Same reply played again starts a new group at the next segment 0.
        for (index, synth) in [(0usize, "甲。"), (1, "乙。"), (2, "丙。")] {
            store.record_request(&segmented_record(
                100 + index as u64 * 10,
                index,
                3,
                &segments,
                "甲。乙。丙。",
                synth,
                200,
                "",
                wav_part(0.75),
                false,
            ));
        }

        let (groups, total) = store.query_request_groups(&RequestFilter {
            limit: 20,
            ..RequestFilter::default()
        });
        assert_eq!(total, 2);
        assert_eq!(groups.len(), 2);
        let older = groups.iter().find(|group| group.id == 1).unwrap();
        assert_eq!(older.segment_ids, vec![1, 2, 3, 4]);
        assert_eq!(older.members.len(), 4);
        assert!(older.complete);
        assert_eq!(older.error, "");
        assert_eq!(older.status, 200);
        assert_eq!(older.detail_id, 1);
        let newer = groups.iter().find(|group| group.id == 5).unwrap();
        assert_eq!(newer.segment_ids, vec![5, 6, 7]);
        assert!(newer.complete);
    }

    #[test]
    fn incomplete_and_unsegmented_groups_are_reported_safely() {
        let store = Store::open(Path::new(":memory:"));
        let segments = ["一。", "二。", "三。"];
        store.record_request(&segmented_record(
            10,
            0,
            3,
            &segments,
            "一。二。三。",
            "一。",
            200,
            "",
            wav_part(0.5),
            false,
        ));
        store.record_request(&segmented_record(
            20,
            2,
            3,
            &segments,
            "一。二。三。",
            "三。",
            200,
            "",
            wav_part(0.5),
            false,
        ));
        for index in 0..2 {
            let mut record = segmented_record(
                200 + index as u64,
                0,
                0,
                &[],
                "",
                "",
                200,
                "",
                wav_part(0.25),
                false,
            );
            record.segment_index = None;
            record.segment_count = None;
            record.total_chars = None;
            record.input_text = format!("整段 {index}");
            record.spoken_text = "整段文本".into();
            record.synth_text = "整段文本".into();
            record.segments = Some(Vec::new());
            record.spoken_chars = 4;
            store.record_request(&record);
        }

        let (groups, total) = store.query_request_groups(&RequestFilter {
            limit: 20,
            ..RequestFilter::default()
        });
        assert_eq!(total, 3);
        let partial = groups.iter().find(|group| group.id == 1).unwrap();
        assert!(!partial.complete);
        assert!(!partial.has_full_audio);
        assert_eq!(partial.successful_segments, 2);
        assert_eq!(partial.received_segments, 2);
        assert_eq!(partial.segment_ids, vec![1, 2]);
        assert!(matches!(
            store.request_group_audio(1),
            Err(message) if message == "group audio incomplete"
        ));
        let singles: Vec<&RequestGroup> = groups.iter().filter(|group| group.id > 2).collect();
        assert_eq!(singles.len(), 2);
        assert!(
            singles
                .iter()
                .all(|group| group.complete && group.has_full_audio)
        );
    }

    #[test]
    fn grouped_filters_pagination_and_clear_operate_on_whole_groups() {
        let store = Store::open(Path::new(":memory:"));
        let segments = ["甲。", "乙。"];
        for round in 0..2u64 {
            for index in 0..2usize {
                let mut record = segmented_record(
                    round * 100 + index as u64,
                    index,
                    2,
                    &segments,
                    "甲。乙。",
                    segments[index],
                    200,
                    "",
                    wav_part(0.5),
                    false,
                );
                record.input_text = format!("round-{round}");
                store.record_request(&record);
            }
        }

        let (first_page, total) = store.query_request_groups(&RequestFilter {
            limit: 1,
            offset: 0,
            ..RequestFilter::default()
        });
        assert_eq!(total, 2);
        assert_eq!(first_page.len(), 1);
        assert_eq!(first_page[0].segment_ids.len(), 2);

        let (filtered, filtered_total) = store.query_request_groups(&RequestFilter {
            q: Some("round-1".into()),
            limit: 20,
            ..RequestFilter::default()
        });
        assert_eq!(filtered_total, 1);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].segment_ids, vec![3, 4]);

        let (removed_segments, removed_groups) = store.clear_request_groups(&RequestFilter {
            q: Some("round-0".into()),
            ..RequestFilter::default()
        });
        assert_eq!(removed_groups, 1);
        assert_eq!(removed_segments, 2);
        let (rows, row_total) = store.query_requests(&RequestFilter {
            limit: 20,
            ..RequestFilter::default()
        });
        assert_eq!(row_total, 2);
        let mut ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
        ids.sort();
        assert_eq!(ids, vec![3, 4]);
    }

    #[test]
    fn merges_mp3_segments_ignoring_id3_tags() {
        let mut first = b"ID3\x04\x00\x00\x00\x00\x00\x00".to_vec();
        first.extend_from_slice(b"\xff\xf3frame-one");
        first.extend_from_slice(&[0u8; 128]);
        let tail = first.len() - 128;
        first[tail..tail + 3].copy_from_slice(b"TAG");
        let second = b"\xff\xf3frame-two".to_vec();
        let merged = merge_audio_segments("mp3", &[first, second]).unwrap();
        assert_eq!(merged, b"\xff\xf3frame-one\xff\xf3frame-two");
        assert!(merge_audio_segments("ogg", &[b"x".to_vec()]).is_err());
    }

    #[test]
    fn coding_configs_crud_and_ordering() {
        let store = Store::open(Path::new(":memory:"));
        assert_eq!(store.count_coding_configs(), 0);
        let first = CodingConfig {
            name: "alpha".into(),
            enabled: true,
            opencode_url: "http://127.0.0.1:4096".into(),
            project_dir: "C:\\alpha".into(),
            ..CodingConfig::default()
        };
        let first_id = store.save_coding_config(&first).unwrap().unwrap();
        assert!(first_id > 0);
        let second = CodingConfig {
            name: "beta".into(),
            enabled: false,
            opencode_url: "http://[::1]:4096".into(),
            project_dir: "C:\\beta".into(),
            ..CodingConfig::default()
        };
        let second_id = store.save_coding_config(&second).unwrap().unwrap();
        assert_eq!(store.count_coding_configs(), 2);

        let listed = store.list_coding_configs();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, second_id);
        assert!(!listed[0].enabled);
        assert_eq!(listed[0].opencode_url, "http://[::1]:4096");
        assert_eq!(listed[0].project_dir, "C:\\beta");
        assert!(listed[0].created_at > 0);
        assert!(listed[0].updated_at > 0);

        let mut updated = store.get_coding_config(first_id).unwrap();
        updated.name = "alpha-updated".into();
        updated.project_dir = "C:\\alpha2".into();
        assert_eq!(store.save_coding_config(&updated).unwrap(), Some(first_id));
        let loaded = store.get_coding_config(first_id).unwrap();
        assert_eq!(loaded.name, "alpha-updated");
        assert_eq!(loaded.project_dir, "C:\\alpha2");
        assert_eq!(loaded.created_at, loaded.created_at.max(1));

        let missing = CodingConfig {
            id: 9999,
            name: "missing".into(),
            enabled: true,
            opencode_url: "http://127.0.0.1:4096".into(),
            project_dir: "C:\\missing".into(),
            ..CodingConfig::default()
        };
        assert_eq!(store.save_coding_config(&missing).unwrap(), None);

        assert!(store.delete_coding_config(second_id));
        assert!(!store.delete_coding_config(second_id));
        assert_eq!(store.count_coding_configs(), 1);
        assert!(store.get_coding_config(second_id).is_none());
    }

    #[test]
    fn coding_config_monitored_flag_round_trip_and_move() {
        let store = Store::open(Path::new(":memory:"));
        let first_id = store
            .save_coding_config(&CodingConfig {
                name: "alpha".into(),
                enabled: true,
                monitored: true,
                opencode_url: "http://127.0.0.1:4096".into(),
                project_dir: "C:\\alpha".into(),
                ..CodingConfig::default()
            })
            .unwrap()
            .unwrap();
        let second_id = store
            .save_coding_config(&CodingConfig {
                name: "beta".into(),
                enabled: true,
                monitored: false,
                opencode_url: "http://127.0.0.1:4096".into(),
                project_dir: "C:\\beta".into(),
                ..CodingConfig::default()
            })
            .unwrap()
            .unwrap();
        assert_eq!(store.count_monitored_coding_configs(), 1);
        assert!(store.get_coding_config(first_id).unwrap().monitored);
        assert!(!store.get_coding_config(second_id).unwrap().monitored);

        assert!(store.set_coding_config_monitored(first_id, false));
        assert_eq!(store.count_monitored_coding_configs(), 0);
        assert!(!store.get_coding_config(first_id).unwrap().monitored);
        assert!(store.set_coding_config_monitored(second_id, true));
        assert_eq!(store.count_monitored_coding_configs(), 1);
        assert!(store.get_coding_config(second_id).unwrap().monitored);
        assert!(!store.set_coding_config_monitored(9999, true));
    }

    #[test]
    fn migrates_coding_configs_monitored_and_keeps_latest_sixteen() {
        let path = std::env::temp_dir().join(format!(
            "esp-claw-hub-store-coding-monitored-{}-{}.db",
            std::process::id(),
            now_ms()
        ));
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE coding_configs (
                  id           INTEGER PRIMARY KEY AUTOINCREMENT,
                  name         TEXT NOT NULL,
                  enabled      INTEGER NOT NULL DEFAULT 1,
                  opencode_url TEXT NOT NULL,
                  project_dir  TEXT NOT NULL,
                  created_at   INTEGER NOT NULL,
                  updated_at   INTEGER NOT NULL
                );
                PRAGMA user_version = 6;
                "#,
            )
            .unwrap();
            for index in 1..=18 {
                conn.execute(
                    "INSERT INTO coding_configs(name, enabled, opencode_url, project_dir,
                        created_at, updated_at) VALUES(?1, 1, ?2, ?3, ?4, ?5)",
                    params![
                        format!("project-{index}"),
                        "http://127.0.0.1:4096",
                        format!("C:\\work\\project-{index}"),
                        index,
                        index,
                    ],
                )
                .unwrap();
            }
        }

        let store = Store::open(&path);
        let configs = store.list_coding_configs();
        assert_eq!(configs.len(), 18);
        assert_eq!(store.count_monitored_coding_configs(), 16);
        for config in &configs {
            let expected = config.id >= 3;
            assert_eq!(config.monitored, expected, "config id {}", config.id);
        }
        // Store keeps the connection private; verify the migrated schema
        // version on a fresh connection after dropping the store.
        drop(store);
        let conn = Connection::open(&path).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        drop(conn);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }
}
