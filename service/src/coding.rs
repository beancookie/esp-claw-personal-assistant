//! Read-only local OpenCode monitor for the device "coding" overview.
//!
//! The monitor talks exclusively to a loopback OpenCode server
//! (`127.0.0.1` / `::1`) using HTTP Basic auth (`opencode:<password>`). The
//! password is read on demand from `OPENCODE_PASSWORD` or the OpenCode user
//! config (`~/.config/opencode/service.json`) and kept in memory only; it is
//! never persisted, logged or returned by any API.
//!
//! Snapshots are bounded summaries kept in memory only: project branch and
//! changed-file statistics, the latest session status, recent tool names, a
//! short progress snippet and the latest user prompt while it is newer than
//! the assistant progress. Full conversations, diffs, source code and command
//! lines are never stored or exposed.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::api::speech::ApiError;
use crate::config::{self, RuntimeSettings};
use crate::platform::logging;
use crate::state::SharedState;

const REST_TIMEOUT: Duration = Duration::from_secs(5);
/// A snapshot older than this is reported as stale even if the SSE stream
/// still appears open.
const STALE_AFTER_MS: u64 = 20_000;
/// Sessions untouched for this long are shown as "no activity".
const NO_ACTIVITY_MS: u64 = 30 * 60 * 1000;
/// Baseline re-collection period while the SSE stream is connected.
const REFRESH_INTERVAL: Duration = Duration::from_secs(8);
const MAX_FILES: usize = 12;
const MAX_TOOLS: usize = 6;
const MAX_PROGRESS_CHARS: usize = 160;
const MAX_SUMMARY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize)]
pub struct FileChange {
    pub file: String,
    pub additions: u64,
    pub deletions: u64,
    pub status: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ProjectSnapshot {
    pub name: String,
    pub directory: String,
    pub branch: String,
    pub default_branch: String,
    pub branches: Vec<String>,
    pub changed_files: u64,
    pub additions: u64,
    pub deletions: u64,
    pub files: Vec<FileChange>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ToolSnapshot {
    pub name: String,
    pub status: String,
    pub target: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionSnapshot {
    pub id: String,
    pub title: String,
    pub status: String,
    pub status_label: String,
    pub agent: String,
    pub model: String,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub progress: String,
    pub user_input: String,
    pub current_tool: String,
    pub current_tool_status: String,
    pub current_file: String,
    pub tools: Vec<ToolSnapshot>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PermissionSnapshot {
    pub pending: bool,
    pub count: u64,
    pub action: String,
    pub resources: Vec<String>,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
struct SnapshotData {
    opencode_version: String,
    project: ProjectSnapshot,
    session: SessionSnapshot,
    permission: PermissionSnapshot,
}

struct Inner {
    enabled: bool,
    opencode_url: String,
    project_dir: String,
    connected: bool,
    has_data: bool,
    last_error: String,
    /// Last successful collection time (drives stale detection).
    checked_at_ms: u64,
    data: SnapshotData,
}

#[derive(Clone, Debug)]
struct CodingConfig {
    enabled: bool,
    opencode_url: String,
    project_dir: String,
}

pub struct CodingMonitor {
    inner: RwLock<Inner>,
    notify: Notify,
    generation: AtomicU64,
    client: reqwest::Client,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn lock_inner(monitor: &CodingMonitor) -> std::sync::RwLockWriteGuard<'_, Inner> {
    monitor
        .inner
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl CodingMonitor {
    pub fn new(settings: &RuntimeSettings) -> Arc<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Arc::new(Self {
            inner: RwLock::new(Inner {
                enabled: settings.coding_enabled,
                opencode_url: settings.coding_opencode_url.clone(),
                project_dir: settings.coding_project_dir.clone(),
                connected: false,
                has_data: false,
                last_error: String::new(),
                checked_at_ms: 0,
                data: SnapshotData::default(),
            }),
            notify: Notify::new(),
            generation: AtomicU64::new(0),
            client,
        })
    }

    /// Apply new runtime settings; wakes the monitor when the target changes.
    pub fn update_config(&self, settings: &RuntimeSettings) {
        let mut inner = lock_inner(self);
        let changed = inner.enabled != settings.coding_enabled
            || inner.opencode_url != settings.coding_opencode_url
            || inner.project_dir != settings.coding_project_dir;
        if !changed {
            return;
        }
        inner.enabled = settings.coding_enabled;
        inner.opencode_url = settings.coding_opencode_url.clone();
        inner.project_dir = settings.coding_project_dir.clone();
        inner.connected = false;
        inner.has_data = false;
        inner.last_error.clear();
        inner.checked_at_ms = 0;
        inner.data = SnapshotData::default();
        drop(inner);
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    fn config(&self) -> CodingConfig {
        let inner = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        CodingConfig {
            enabled: inner.enabled,
            opencode_url: inner.opencode_url.clone(),
            project_dir: inner.project_dir.clone(),
        }
    }

    fn mark_disabled(&self, generation: u64) {
        if self.generation() != generation {
            return;
        }
        let mut inner = lock_inner(self);
        if inner.enabled {
            return;
        }
        inner.connected = false;
        inner.has_data = false;
        inner.last_error.clear();
        inner.checked_at_ms = 0;
        inner.data = SnapshotData::default();
    }

    fn record_success(&self, generation: u64, data: SnapshotData) {
        if self.generation() != generation {
            return;
        }
        let mut inner = lock_inner(self);
        if !inner.enabled {
            return;
        }
        let newly_connected = !inner.connected || !inner.last_error.is_empty();
        let version = data.opencode_version.clone();
        inner.data = data;
        inner.has_data = true;
        inner.connected = true;
        inner.last_error.clear();
        inner.checked_at_ms = now_ms();
        drop(inner);
        if newly_connected {
            logging::log(
                "INFO",
                &format!(
                    "开发监控已连接本机 OpenCode（版本 {}）",
                    empty_dash(&version)
                ),
            );
        }
    }

    fn record_failure(&self, generation: u64, error: &str) {
        let changed = {
            let mut inner = lock_inner(self);
            if !inner.enabled {
                return;
            }
            let changed = inner.last_error != error;
            inner.connected = false;
            inner.last_error = error.to_string();
            changed
        };
        if changed && self.generation() == generation {
            logging::log("WARN", &format!("开发监控离线：{error}"));
        }
    }

    /// Build the public `GET /v1/coding/status` payload from the latest
    /// in-memory snapshot. No network access happens here.
    pub fn snapshot(&self) -> Value {
        let inner = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = now_ms();
        let elapsed = now.saturating_sub(inner.checked_at_ms);
        let stale =
            inner.enabled && (!inner.connected || (inner.has_data && elapsed > STALE_AFTER_MS));
        let state = if !inner.enabled {
            "disabled"
        } else if !inner.connected {
            if inner.has_data {
                "disconnected"
            } else if inner.last_error.is_empty() {
                "starting"
            } else {
                "error"
            }
        } else if stale {
            "stale"
        } else {
            "connected"
        };
        let updated_at_ms = if inner.has_data {
            inner.checked_at_ms
        } else {
            0
        };
        let data = &inner.data;
        json!({
            "status": "ok",
            "enabled": inner.enabled,
            "server_time_ms": now,
            "monitor": {
                "state": state,
                "connected": inner.connected,
                "stale": stale,
                "updated_at_ms": updated_at_ms,
                "age_ms": if inner.has_data { elapsed } else { 0 },
                "last_error": inner.last_error,
                "opencode_version": data.opencode_version,
                "opencode_url": inner.opencode_url,
                "project_dir": inner.project_dir,
            },
            "project": data.project,
            "session": data.session,
            "permission": data.permission,
        })
    }
}

impl Default for SessionSnapshot {
    fn default() -> Self {
        Self {
            status: "no_activity".into(),
            status_label: "无活动".into(),
            ..Self::default_inner()
        }
    }
}

impl SessionSnapshot {
    fn default_inner() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            status: String::new(),
            status_label: String::new(),
            agent: String::new(),
            model: String::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
            progress: String::new(),
            user_input: String::new(),
            current_tool: String::new(),
            current_tool_status: String::new(),
            current_file: String::new(),
            tools: Vec::new(),
        }
    }
}

fn empty_dash(value: &str) -> &str {
    if value.is_empty() { "-" } else { value }
}

/// Resolve the OpenCode password in memory only. `OPENCODE_PASSWORD` takes
/// precedence, then `~/.config/opencode/service.json` (`password` field).
pub fn resolve_opencode_password() -> Option<String> {
    if let Ok(value) = std::env::var("OPENCODE_PASSWORD") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))?;
    let path = home.join(".config").join("opencode").join("service.json");
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > 64 * 1024 {
        return None;
    }
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    let password = value.get("password")?.as_str()?.trim();
    if password.is_empty() {
        None
    } else {
        Some(password.to_string())
    }
}

fn data_of(value: Value) -> Value {
    match value {
        Value::Object(mut map) => map.remove("data").unwrap_or(Value::Null),
        other => other,
    }
}

fn value_str(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn value_u64(value: Option<&Value>) -> u64 {
    match value {
        Some(Value::Number(number)) => number
            .as_u64()
            .or_else(|| number.as_f64().filter(|n| *n >= 0.0).map(|n| n as u64))
            .unwrap_or(0),
        _ => 0,
    }
}

/// OpenCode records the start of the latest busy period in `time.busy` and
/// the last idle transition in `time.idle`; `busy > idle` means the session
/// is currently executing (including model thinking/streaming before tools).
fn session_time_busy(session: &Value) -> bool {
    let time = session.get("time");
    let busy = value_u64(time.and_then(|value| value.get("busy")));
    let idle = value_u64(time.and_then(|value| value.get("idle")));
    busy > 0 && busy > idle
}

fn choose_session(sessions: &[Value], active_ids: &[String]) -> Option<Value> {
    let active = sessions.iter().find(|session| {
        session
            .get("id")
            .and_then(Value::as_str)
            .map(|id| active_ids.iter().any(|active| active == id))
            .unwrap_or(false)
    });
    if let Some(session) = active {
        return Some(session.clone());
    }
    if let Some(session) = sessions.iter().find(|session| session_time_busy(session)) {
        return Some(session.clone());
    }
    sessions.first().cloned()
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    let mut out: String = value.chars().take(max_chars).collect();
    if value.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn single_line(value: &str, max_chars: usize) -> String {
    let cleaned: String = value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, max_chars)
}

fn clean_progress(text: &str) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut last_space = true;
    let mut truncated = false;
    for ch in text.chars() {
        let next =
            if ch.is_whitespace() || matches!(ch, '#' | '*' | '`' | '>' | '~') || ch.is_control() {
                ' '
            } else {
                ch
            };
        if count >= MAX_PROGRESS_CHARS {
            truncated = true;
            break;
        }
        if next == ' ' {
            if !last_space && !out.is_empty() {
                out.push(' ');
                count += 1;
                last_space = true;
            }
        } else {
            out.push(next);
            count += 1;
            last_space = false;
        }
    }
    let trimmed = out.trim().to_string();
    if truncated && !trimmed.is_empty() {
        format!("{trimmed}…")
    } else {
        trimmed
    }
}

fn tool_target(input: Option<&Value>) -> String {
    let Some(map) = input.and_then(Value::as_object) else {
        return String::new();
    };
    for key in [
        "filePath",
        "file_path",
        "path",
        "file",
        "filename",
        "pattern",
        "url",
    ] {
        if let Some(text) = map.get(key).and_then(Value::as_str) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return single_line(&trimmed.replace('\\', "/"), 100);
            }
        }
    }
    String::new()
}

fn message_created_at(message: &Value) -> u64 {
    value_u64(message.get("time").and_then(|time| time.get("created")))
}

fn assistant_progress_from_messages(messages: &[Value]) -> (String, u64, Vec<ToolSnapshot>, bool) {
    let mut progress = String::new();
    let mut progress_at_ms = 0;
    let mut tools = Vec::new();
    let mut latest_tool_error = false;
    for message in messages {
        if message.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(content) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for item in content {
            match item.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if progress.is_empty()
                        && let Some(text) = item.get("text").and_then(Value::as_str)
                    {
                        let cleaned = clean_progress(text);
                        if !cleaned.is_empty() {
                            progress = cleaned;
                            progress_at_ms = message_created_at(message);
                        }
                    }
                }
                Some("tool") => {
                    if tools.len() >= MAX_TOOLS {
                        continue;
                    }
                    let name = single_line(&value_str(item, "name"), 40);
                    let state = item.get("state");
                    let status = state
                        .and_then(|s| s.get("status"))
                        .and_then(Value::as_str)
                        .map(|s| single_line(s, 20))
                        .unwrap_or_default();
                    let target = tool_target(state.and_then(|s| s.get("input")));
                    if tools.is_empty() {
                        latest_tool_error = status == "error";
                    }
                    tools.push(ToolSnapshot {
                        name,
                        status,
                        target,
                    });
                }
                _ => {}
            }
        }
        if !progress.is_empty() && tools.len() >= MAX_TOOLS {
            break;
        }
    }
    (progress, progress_at_ms, tools, latest_tool_error)
}

fn user_input_from_messages(messages: &[Value]) -> (String, u64) {
    let mut latest: Option<(String, u64)> = None;
    for message in messages {
        if message.get("type").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let Some(text) = message.get("text").and_then(Value::as_str) else {
            continue;
        };
        let cleaned = clean_progress(text);
        if cleaned.is_empty() {
            continue;
        }
        let created_at_ms = message_created_at(message);
        if latest
            .as_ref()
            .map(|(_, previous)| created_at_ms >= *previous)
            .unwrap_or(true)
        {
            latest = Some((cleaned, created_at_ms));
        }
    }
    latest.unwrap_or_default()
}

/// A user prompt hides older assistant progress until a newer assistant text
/// arrives. Tool-only assistant turns do not restore the previous progress.
fn select_session_summary(
    progress: String,
    progress_at_ms: u64,
    input: String,
    input_at_ms: u64,
) -> (String, String) {
    if !input.is_empty() && (progress.is_empty() || input_at_ms > progress_at_ms) {
        (String::new(), input)
    } else {
        (progress, String::new())
    }
}

async fn get_json(
    client: &reqwest::Client,
    url: &str,
    password: Option<&str>,
    query: &[(&str, &str)],
) -> Result<Value, String> {
    let mut request = client.get(url).timeout(REST_TIMEOUT);
    if let Some(password) = password {
        request = request.basic_auth("opencode", Some(password));
    }
    if !query.is_empty() {
        request = request.query(query);
    }
    let response = request
        .send()
        .await
        .map_err(|error| format!("连接 OpenCode 失败：{}", error.without_url()))?;
    let status = response.status();
    if status.as_u16() == 401 {
        return Err("OpenCode 认证失败（401）".into());
    }
    if !status.is_success() {
        return Err(format!("OpenCode 返回 HTTP {}", status.as_u16()));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|error| format!("读取 OpenCode 响应失败：{}", error.without_url()))?;
    if bytes.len() > MAX_SUMMARY_BYTES {
        return Err("OpenCode 响应过大".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "OpenCode 返回了无效 JSON".to_string())
}

fn active_session_ids(active: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    match active {
        Value::Object(map) => {
            for (id, status) in map {
                let kind = status.get("type").and_then(Value::as_str).unwrap_or("");
                if matches!(kind, "running" | "busy" | "retry") {
                    ids.push(id.clone());
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                if let Some(id) = item
                    .get("sessionID")
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str)
                {
                    ids.push(id.to_string());
                }
            }
        }
        _ => {}
    }
    ids
}

async fn collect_snapshot(
    client: &reqwest::Client,
    base: &str,
    project_dir: &str,
    password: Option<&str>,
) -> Result<SnapshotData, String> {
    let info = get_json(client, &format!("{base}/api/info"), password, &[]).await?;
    let version = single_line(&value_str(&info, "version"), 40);

    let directory = project_dir.to_string();
    let location: &[(&str, &str)] = &[("location[directory]", directory.as_str())];

    // Project VCS overview (experimental endpoints: failures are tolerated).
    let vcs = get_json(client, &format!("{base}/api/vcs"), password, location)
        .await
        .map(data_of)
        .unwrap_or(Value::Null);
    let branch = value_str(vcs.get("branch").unwrap_or(&Value::Null), "current");
    let default_branch = value_str(vcs.get("branch").unwrap_or(&Value::Null), "default");
    let mut branches = Vec::new();
    if let Ok(value) = get_json(
        client,
        &format!("{base}/api/vcs/branch"),
        password,
        location,
    )
    .await
        && let Some(items) = data_of(value).as_array()
    {
        for item in items.iter().take(32) {
            if let Some(name) = item.as_str() {
                let name = single_line(name, 100);
                if !name.is_empty() && !branches.contains(&name) {
                    branches.push(name);
                }
            }
        }
    }
    let mut changed_files = 0u64;
    let mut additions = 0u64;
    let mut deletions = 0u64;
    let mut files = Vec::new();
    if let Ok(value) = get_json(
        client,
        &format!("{base}/api/vcs/status"),
        password,
        location,
    )
    .await
        && let Some(items) = data_of(value).as_array()
    {
        changed_files = items.len() as u64;
        for item in items {
            let added = value_u64(item.get("additions"));
            let deleted = value_u64(item.get("deletions"));
            additions = additions.saturating_add(added);
            deletions = deletions.saturating_add(deleted);
            if files.len() < MAX_FILES {
                let file = single_line(&value_str(item, "file").replace('\\', "/"), 120);
                let status = value_str(item, "status");
                if !file.is_empty() {
                    files.push(FileChange {
                        file,
                        additions: added,
                        deletions: deleted,
                        status: single_line(&status, 20),
                    });
                }
            }
        }
    }
    let project_name = std::path::Path::new(project_dir)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| project_dir.to_string());
    let project = ProjectSnapshot {
        name: project_name,
        directory: directory.clone(),
        branch,
        default_branch,
        branches,
        changed_files,
        additions,
        deletions,
        files,
    };

    // Sessions: prefer a running active session, otherwise the newest one.
    let sessions_query = [
        ("directory", directory.as_str()),
        ("limit", "8"),
        ("order", "desc"),
    ];
    let sessions_value = get_json(
        client,
        &format!("{base}/api/session"),
        password,
        &sessions_query,
    )
    .await?;
    let sessions = data_of(sessions_value)
        .as_array()
        .cloned()
        .unwrap_or_default();
    let active_value = get_json(client, &format!("{base}/api/session/active"), password, &[])
        .await
        .map(data_of)
        .unwrap_or(Value::Null);
    let active_ids = active_session_ids(&active_value);
    let mut chosen = choose_session(&sessions, &active_ids);
    if let Some(active_id) = active_ids.first()
        && !chosen
            .as_ref()
            .and_then(|session| session.get("id"))
            .and_then(Value::as_str)
            .map(|id| id == active_id)
            .unwrap_or(false)
        && active_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        && let Ok(value) = get_json(
            client,
            &format!("{base}/api/session/{active_id}"),
            password,
            &[],
        )
        .await
    {
        let session = data_of(value);
        if session.is_object() {
            chosen = Some(session);
        }
    }

    // Pending permission requests for the project.
    let mut permission = PermissionSnapshot::default();
    if let Ok(value) = get_json(
        client,
        &format!("{base}/api/permission/request"),
        password,
        location,
    )
    .await
    {
        let requests = data_of(value);
        if let Some(items) = requests.as_array() {
            permission.count = items.len() as u64;
            if let Some(first) = items.first() {
                permission.pending = true;
                permission.action = single_line(&value_str(first, "action"), 60);
                permission.message = single_line(&value_str(first, "message"), 120);
                if let Some(resources) = first.get("resources").and_then(Value::as_array) {
                    for resource in resources.iter().take(4) {
                        let text = match resource {
                            Value::String(text) => text.clone(),
                            Value::Object(map) => map
                                .get("path")
                                .or_else(|| map.get("url"))
                                .or_else(|| map.get("value"))
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_default(),
                            _ => String::new(),
                        };
                        let text = single_line(&text.replace('\\', "/"), 90);
                        if !text.is_empty() {
                            permission.resources.push(text);
                        }
                    }
                }
            }
        }
    }

    let now = now_ms();
    let mut session = SessionSnapshot::default();
    if let Some(info_session) = chosen.as_ref() {
        let id = value_str(info_session, "id");
        let title = single_line(&value_str(info_session, "title"), 80);
        let agent = single_line(&value_str(info_session, "agent"), 40);
        let model = match info_session.get("model") {
            Some(Value::String(text)) => single_line(text, 60),
            Some(model) => {
                let provider = value_str(model, "providerID");
                let name = value_str(model, "id");
                match (provider.is_empty(), name.is_empty()) {
                    (false, false) => format!("{provider}/{name}"),
                    (_, false) => name,
                    (false, true) => provider,
                    _ => String::new(),
                }
            }
            None => String::new(),
        };
        let time = info_session.get("time").cloned().unwrap_or(Value::Null);
        let created_at_ms = value_u64(time.get("created"));
        let updated_at_ms = value_u64(time.get("updated"));
        let outcome = value_str(info_session, "outcome");

        let mut progress = String::new();
        let mut user_input = String::new();
        let mut tools = Vec::new();
        let mut tool_error = false;
        if !id.is_empty()
            && id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        {
            let message_query = [("limit", "6"), ("order", "desc"), ("type", "assistant")];
            let assistant_messages = get_json(
                client,
                &format!("{base}/api/session/{id}/message"),
                password,
                &message_query,
            )
            .await
            .ok()
            .map(data_of);
            let mut progress_at_ms = 0;
            if let Some(messages) = assistant_messages.as_ref().and_then(Value::as_array) {
                let (text, at_ms, parsed_tools, error) = assistant_progress_from_messages(messages);
                progress = text;
                progress_at_ms = at_ms;
                tools = parsed_tools;
                tool_error = error;
            }
            let mut input = String::new();
            let mut input_at_ms = 0;
            let user_query = [("limit", "4"), ("order", "desc"), ("type", "user")];
            if let Ok(value) = get_json(
                client,
                &format!("{base}/api/session/{id}/message"),
                password,
                &user_query,
            )
            .await
                && let Some(messages) = data_of(value).as_array()
            {
                (input, input_at_ms) = user_input_from_messages(messages);
            }
            let (selected_progress, selected_input) =
                select_session_summary(progress, progress_at_ms, input, input_at_ms);
            progress = selected_progress;
            user_input = selected_input;
        }
        let running_tool = tools
            .iter()
            .find(|tool| matches!(tool.status.as_str(), "running" | "streaming"));
        let current_tool = running_tool
            .or_else(|| tools.first())
            .map(|tool| tool.name.clone())
            .unwrap_or_default();
        let current_tool_status = running_tool
            .map(|tool| tool.status.clone())
            .unwrap_or_default();
        let current_file = tools
            .iter()
            .find(|tool| !tool.target.is_empty())
            .map(|tool| tool.target.clone())
            .unwrap_or_default();
        let active_running = (!id.is_empty() && active_ids.iter().any(|active| active == &id))
            || session_time_busy(info_session);
        let tool_running = running_tool.is_some();
        let session_error = matches!(outcome.as_str(), "failed" | "error") || tool_error;
        let (status, label) = if permission.pending {
            ("waiting_permission", "等待权限")
        } else if active_running || tool_running {
            ("running", "运行中")
        } else if session_error {
            ("error", "出错")
        } else if updated_at_ms > 0 && now.saturating_sub(updated_at_ms) > NO_ACTIVITY_MS {
            ("no_activity", "无活动")
        } else {
            ("idle", "空闲")
        };
        session = SessionSnapshot {
            id,
            title,
            status: status.into(),
            status_label: label.into(),
            agent,
            model,
            created_at_ms,
            updated_at_ms,
            progress,
            user_input,
            current_tool,
            current_tool_status,
            current_file,
            tools,
        };
    } else if permission.pending {
        session.status = "waiting_permission".into();
        session.status_label = "等待权限".into();
    }

    Ok(SnapshotData {
        opencode_version: version,
        project,
        session,
        permission,
    })
}

fn event_relevant(event_type: &str) -> bool {
    if event_type == "server.connected" {
        return true;
    }
    if event_type.starts_with("permission.")
        || event_type.starts_with("vcs.")
        || event_type.starts_with("filesystem.")
    {
        return true;
    }
    if !event_type.starts_with("session.") {
        return false;
    }
    !(event_type.contains(".delta")
        || event_type.ends_with(".streamed")
        || event_type.ends_with(".first-token")
        || event_type == "session.message.content.updated"
        || event_type == "session.usage.updated"
        || event_type == "session.usage.recorded"
        || event_type == "session.text.started")
}

enum Outcome {
    Quit,
    ConfigChanged,
    Disconnected(String),
}

async fn run_connected(
    monitor: &Arc<CodingMonitor>,
    config: &CodingConfig,
    quit: &Arc<Notify>,
    generation: u64,
) -> Outcome {
    let password = resolve_opencode_password();
    let collected = collect_snapshot(
        &monitor.client,
        &config.opencode_url,
        &config.project_dir,
        password.as_deref(),
    )
    .await;
    if monitor.generation() != generation {
        return Outcome::ConfigChanged;
    }
    match collected {
        Ok(data) => monitor.record_success(generation, data),
        Err(error) => return Outcome::Disconnected(error),
    }

    let mut request = monitor
        .client
        .get(format!("{}/api/event", config.opencode_url))
        .header("Accept", "text/event-stream");
    if let Some(password) = password.as_deref() {
        request = request.basic_auth("opencode", Some(password));
    }
    let response = match request.send().await {
        Ok(response) if response.status().is_success() => response,
        Ok(response) if response.status().as_u16() == 401 => {
            return Outcome::Disconnected("OpenCode 认证失败（401）".into());
        }
        Ok(response) => {
            return Outcome::Disconnected(format!(
                "OpenCode 事件流返回 HTTP {}",
                response.status().as_u16()
            ));
        }
        Err(error) => {
            return Outcome::Disconnected(format!(
                "连接 OpenCode 事件流失败：{}",
                error.without_url()
            ));
        }
    };

    let mut stream = response.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    let mut refresh_due = false;
    let mut ticker = tokio::time::interval(REFRESH_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await;

    loop {
        if monitor.generation() != generation {
            return Outcome::ConfigChanged;
        }
        tokio::select! {
            _ = quit.notified() => return Outcome::Quit,
            _ = monitor.notify.notified() => {
                if monitor.generation() != generation {
                    return Outcome::ConfigChanged;
                }
            }
            _ = ticker.tick() => {
                refresh_due = true;
            }
            _ = tokio::time::sleep(Duration::from_millis(300)), if refresh_due => {
                refresh_due = false;
                if monitor.generation() != generation {
                    return Outcome::ConfigChanged;
                }
                match collect_snapshot(
                    &monitor.client,
                    &config.opencode_url,
                    &config.project_dir,
                    password.as_deref(),
                ).await {
                    Ok(data) => monitor.record_success(generation, data),
                    Err(error) => {
                        if monitor.generation() != generation {
                            return Outcome::ConfigChanged;
                        }
                        return Outcome::Disconnected(error);
                    }
                }
            }
            chunk = stream.next() => {
                match chunk {
                    Some(Ok(bytes)) => {
                        buffer.extend_from_slice(&bytes);
                        if buffer.len() > 512 * 1024 {
                            buffer.clear();
                        }
                        let mut consumed = 0usize;
                        while let Some(offset) = buffer[consumed..].iter().position(|&b| b == b'\n') {
                            let end = consumed + offset;
                            let line_bytes = &buffer[consumed..end];
                            consumed = end + 1;
                            let line = std::str::from_utf8(line_bytes).unwrap_or("").trim();
                            if let Some(payload) = line.strip_prefix("data:")
                                && let Ok(event) = serde_json::from_str::<Value>(payload.trim())
                                && let Some(event_type) = event.get("type").and_then(Value::as_str)
                                && event_relevant(event_type)
                            {
                                refresh_due = true;
                            }
                        }
                        if consumed > 0 {
                            buffer.drain(..consumed);
                        }
                    }
                    Some(Err(error)) => {
                        return Outcome::Disconnected(format!(
                            "OpenCode 事件流中断：{}",
                            error.without_url()
                        ));
                    }
                    None => return Outcome::Disconnected("OpenCode 事件流已结束".into()),
                }
            }
        }
    }
}

async fn run_loop(monitor: Arc<CodingMonitor>, quit: Arc<Notify>) {
    loop {
        let generation = monitor.generation();
        let config = monitor.config();
        if !config.enabled {
            monitor.mark_disabled(generation);
            tokio::select! {
                _ = quit.notified() => return,
                _ = monitor.notify.notified() => {}
            }
            continue;
        }
        match run_connected(&monitor, &config, &quit, generation).await {
            Outcome::Quit => return,
            Outcome::ConfigChanged => continue,
            Outcome::Disconnected(error) => {
                monitor.record_failure(generation, &error);
                if monitor.generation() != generation {
                    continue;
                }
                tokio::select! {
                    _ = quit.notified() => return,
                    _ = monitor.notify.notified() => continue,
                    _ = tokio::time::sleep(Duration::from_secs(2)) => continue,
                }
            }
        }
    }
}

/// Start the background monitor loop on the current Tokio runtime.
pub fn spawn(monitor: Arc<CodingMonitor>, quit: Arc<Notify>) {
    tokio::spawn(run_loop(monitor, quit));
}

/// `GET /v1/coding/status`: latest in-memory snapshot, never calls OpenCode.
pub async fn status_handler(State(state): State<SharedState>) -> Json<Value> {
    Json(state.coding.snapshot())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CodingTestPayload {
    opencode_url: Option<String>,
    project_dir: Option<String>,
}

/// `POST /api/coding/test`: read-only connectivity check of the OpenCode
/// server and project directory using the current (or supplied) settings.
pub async fn test_handler(
    State(state): State<SharedState>,
    payload: Result<Json<CodingTestPayload>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let payload = match payload {
        Ok(Json(payload)) => payload,
        Err(rejection) => return Err(crate::api::json_rejection(rejection)),
    };
    let settings = state.settings();
    let opencode_url = match payload.opencode_url.as_deref() {
        Some(raw) => config::normalize_coding_opencode_url(raw).map_err(ApiError::bad_request)?,
        None => settings.coding_opencode_url.clone(),
    };
    let project_dir = match payload.project_dir.as_deref() {
        Some(raw) => config::normalize_coding_project_dir(raw),
        None => settings.coding_project_dir.clone(),
    };
    let password = resolve_opencode_password();
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .no_proxy()
        .build()
        .map_err(|_| ApiError::new(500, "初始化 OpenCode 客户端失败"))?;
    let info = get_json(
        &client,
        &format!("{opencode_url}/api/info"),
        password.as_deref(),
        &[],
    )
    .await
    .map_err(|error| ApiError::new(502, format!("连接 OpenCode 失败：{error}")))?;
    let version = single_line(&value_str(&info, "version"), 40);
    let location = [("location[directory]", project_dir.as_str())];
    let vcs = get_json(
        &client,
        &format!("{opencode_url}/api/vcs"),
        password.as_deref(),
        &location,
    )
    .await
    .map(data_of)
    .unwrap_or(Value::Null);
    let branch = value_str(vcs.get("branch").unwrap_or(&Value::Null), "current");
    let changed_files = get_json(
        &client,
        &format!("{opencode_url}/api/vcs/status"),
        password.as_deref(),
        &location,
    )
    .await
    .ok()
    .map(data_of)
    .and_then(|value| value.as_array().map(Vec::len))
    .unwrap_or(0);
    let directory_exists = std::path::Path::new(&project_dir).is_dir();
    let auth = password.is_some();
    Ok(Json(json!({
        "ok": true,
        "opencode_version": version,
        "opencode_url": opencode_url,
        "project_dir": project_dir,
        "project_exists": directory_exists,
        "branch": branch,
        "changed_files": changed_files,
        "auth_configured": auth,
        "message": format!(
            "已连接本机 OpenCode {}，项目 {}{}，{} 个改动文件",
            empty_dash(&version),
            if directory_exists { "存在" } else { "目录不存在" },
            if branch.is_empty() { String::new() } else { format!("（分支 {branch}）") },
            changed_files
        ),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_cleaning_truncates_and_strips_markdown() {
        let text = "# 标题\n\n- 完成了 **`功能`** 的实现\t并继续验证……";
        let cleaned = clean_progress(text);
        assert!(!cleaned.contains('#'));
        assert!(!cleaned.contains('*'));
        assert!(!cleaned.contains('`'));
        assert!(!cleaned.contains('\n'));
        assert!(cleaned.starts_with("标题"));

        let long = "内容".repeat(200);
        let clipped = clean_progress(&long);
        assert!(clipped.chars().count() <= MAX_PROGRESS_CHARS + 1);
        assert!(clipped.ends_with('…'));
    }

    #[test]
    fn user_input_supersedes_older_progress_until_new_assistant_text() {
        let old_assistant = json!([{
            "type": "assistant",
            "time": {"created": 100},
            "content": [{"type": "text", "text": "旧的进展摘要"}]
        }]);
        let tool_only_turn = json!([
            {
                "type": "assistant",
                "time": {"created": 200},
                "content": [{"type": "tool", "name": "bash", "state": {"status": "running"}}]
            },
            {
                "type": "assistant",
                "time": {"created": 100},
                "content": [{"type": "text", "text": "旧的进展摘要"}]
            }
        ]);
        let new_assistant = json!([{
            "type": "assistant",
            "time": {"created": 300},
            "content": [{"type": "text", "text": "新的进展摘要"}]
        }]);
        let user = json!([{
            "type": "user",
            "time": {"created": 250},
            "text": "请实现 **新功能**"
        }]);

        let (progress, progress_at, _, _) =
            assistant_progress_from_messages(old_assistant.as_array().unwrap());
        assert_eq!(progress, "旧的进展摘要");
        assert_eq!(progress_at, 100);
        let (input, input_at) = user_input_from_messages(user.as_array().unwrap());
        assert_eq!(input, "请实现 新功能");
        assert_eq!(input_at, 250);
        assert_eq!(
            select_session_summary(progress, progress_at, input.clone(), input_at),
            (String::new(), input.clone())
        );

        let (tool_progress, tool_at, tools, _) =
            assistant_progress_from_messages(tool_only_turn.as_array().unwrap());
        assert_eq!(tools.len(), 1);
        assert_eq!(
            select_session_summary(tool_progress, tool_at, input.clone(), input_at),
            (String::new(), input.clone())
        );

        let (new_progress, new_at, _, _) =
            assistant_progress_from_messages(new_assistant.as_array().unwrap());
        assert_eq!(new_progress, "新的进展摘要");
        assert_eq!(new_at, 300);
        assert_eq!(
            select_session_summary(new_progress, new_at, input, input_at),
            ("新的进展摘要".to_string(), String::new())
        );
    }

    #[test]
    fn user_input_is_bounded_and_ignores_empty_or_other_messages() {
        let long = "输入".repeat(200);
        let messages = json!([
            {"type": "assistant", "text": "不是用户输入"},
            {"type": "user", "time": {"created": 1}, "text": "   "},
            {"type": "user", "time": {"created": 2}, "text": long}
        ]);
        let (input, created_at) = user_input_from_messages(messages.as_array().unwrap());
        assert!(input.chars().count() <= MAX_PROGRESS_CHARS + 1);
        assert!(input.ends_with('…'));
        assert_eq!(created_at, 2);
        assert_eq!(
            user_input_from_messages(&[json!({"type": "user", "text": " "})]),
            (String::new(), 0)
        );
    }

    #[test]
    fn tool_target_uses_known_path_fields_only() {
        let input = json!({"command": "curl -u opencode:secret", "filePath": "src\\main.rs"});
        assert_eq!(tool_target(Some(&input)), "src/main.rs");
        let shell = json!({"command": "echo secret"});
        assert_eq!(tool_target(Some(&shell)), "");
        assert_eq!(tool_target(None), "");
    }

    #[test]
    fn active_ids_parse_map_and_array() {
        let map = json!({"ses_a": {"type": "running"}, "ses_b": {"type": "idle"}});
        assert_eq!(active_session_ids(&map), vec!["ses_a".to_string()]);
        let arr = json!([{"sessionID": "ses_c"}]);
        assert_eq!(active_session_ids(&arr), vec!["ses_c".to_string()]);
        assert!(active_session_ids(&json!({})).is_empty());
    }

    #[test]
    fn session_busy_uses_timestamps_and_active_selection() {
        let busy =
            json!({"id": "ses_busy", "time": {"created": 1, "updated": 5, "busy": 4, "idle": 3}});
        let idle =
            json!({"id": "ses_idle", "time": {"created": 1, "updated": 9, "busy": 2, "idle": 6}});
        let fresh = json!({"id": "ses_fresh", "time": {"created": 1, "updated": 10}});
        assert!(session_time_busy(&busy));
        assert!(!session_time_busy(&idle));
        assert!(!session_time_busy(&fresh));
        assert!(!session_time_busy(&json!({})));
        let sessions = vec![idle.clone(), fresh.clone(), busy.clone()];
        assert_eq!(choose_session(&sessions, &[]).unwrap()["id"], "ses_busy");
        assert_eq!(
            choose_session(&sessions, &["ses_idle".into()]).unwrap()["id"],
            "ses_idle"
        );
        assert_eq!(
            choose_session(&[idle.clone(), fresh.clone()], &[]).unwrap()["id"],
            "ses_idle"
        );
        assert!(choose_session(&[], &[]).is_none());
    }

    #[test]
    fn event_filter_ignores_streaming_deltas() {
        assert!(event_relevant("server.connected"));
        assert!(event_relevant("session.execution.started"));
        assert!(event_relevant("session.status"));
        assert!(event_relevant("session.idle"));
        assert!(event_relevant("session.tool.called"));
        assert!(event_relevant("session.tool.success"));
        assert!(event_relevant("permission.asked"));
        assert!(event_relevant("vcs.branch.updated"));
        assert!(!event_relevant("session.text.delta"));
        assert!(!event_relevant("session.reasoning.delta"));
        assert!(!event_relevant("session.step.first-token"));
        assert!(!event_relevant("session.step.streamed"));
        assert!(!event_relevant("tui.session.select"));
    }

    #[test]
    fn disabled_snapshot_reports_disabled() {
        let mut settings = RuntimeSettings::defaults_from_env().normalized();
        settings.coding_enabled = false;
        let monitor = CodingMonitor::new(&settings);
        let snapshot = monitor.snapshot();
        assert_eq!(snapshot["enabled"], false);
        assert_eq!(snapshot["monitor"]["state"], "disabled");
        assert_eq!(snapshot["monitor"]["stale"], false);
        assert_eq!(snapshot["session"]["status"], "no_activity");
        assert_eq!(snapshot["session"]["status_label"], "无活动");
    }

    #[test]
    fn config_update_resets_state_and_bumps_generation() {
        let settings = RuntimeSettings::defaults_from_env().normalized();
        let monitor = CodingMonitor::new(&settings);
        let before = monitor.generation();
        monitor.update_config(&settings);
        assert_eq!(monitor.generation(), before);
        let mut changed = settings;
        changed.coding_enabled = !changed.coding_enabled;
        monitor.update_config(&changed);
        assert_eq!(monitor.generation(), before + 1);
    }

    #[test]
    fn opencode_url_and_project_dir_validation() {
        assert_eq!(
            config::normalize_coding_opencode_url(" http://127.0.0.1:4096/ ").unwrap(),
            "http://127.0.0.1:4096"
        );
        assert!(config::normalize_coding_opencode_url("http://[::1]:4096").is_ok());
        assert!(config::normalize_coding_opencode_url("http://192.168.1.2:4096").is_err());
        assert!(config::normalize_coding_opencode_url("http://user:pw@127.0.0.1:4096").is_err());
        assert!(config::normalize_coding_opencode_url("http://127.0.0.1:4096/api").is_err());
        assert!(config::normalize_coding_opencode_url("http://127.0.0.1:4096?x=1").is_err());
        assert!(config::normalize_coding_opencode_url("ftp://127.0.0.1:4096").is_err());
        assert!(!config::normalize_coding_project_dir("   ").is_empty());
        assert_eq!(
            config::normalize_coding_project_dir("  /tmp/demo  "),
            "/tmp/demo"
        );
    }

    #[derive(Default)]
    struct MockOpencode {
        pending_permission: std::sync::atomic::AtomicBool,
    }

    fn mock_authorized(headers: &axum::http::HeaderMap) -> bool {
        headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            == Some("Basic b3BlbmNvZGU6dGVzdHBhc3M=")
    }

    async fn mock_info(headers: axum::http::HeaderMap) -> axum::response::Response {
        use axum::response::IntoResponse;
        if !mock_authorized(&headers) {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        Json(json!({"version": "2.6.7"})).into_response()
    }

    async fn mock_vcs(
        headers: axum::http::HeaderMap,
        axum::extract::Query(query): axum::extract::Query<
            std::collections::HashMap<String, String>,
        >,
    ) -> axum::response::Response {
        use axum::response::IntoResponse;
        if !mock_authorized(&headers) {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        if query.get("location[directory]").map(String::as_str) != Some("/work/demo-project") {
            return axum::http::StatusCode::BAD_REQUEST.into_response();
        }
        Json(json!({"data": {"branch": {"current": "main", "default": "main"}}})).into_response()
    }

    async fn mock_vcs_branch(headers: axum::http::HeaderMap) -> axum::response::Response {
        use axum::response::IntoResponse;
        if !mock_authorized(&headers) {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        Json(json!({"data": ["main", "origin/main"]})).into_response()
    }

    async fn mock_vcs_status(headers: axum::http::HeaderMap) -> axum::response::Response {
        use axum::response::IntoResponse;
        if !mock_authorized(&headers) {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        Json(json!({"data": [{
            "file": "src\\main.rs",
            "additions": 3,
            "deletions": 1,
            "status": "modified"
        }]}))
        .into_response()
    }

    async fn mock_sessions(headers: axum::http::HeaderMap) -> axum::response::Response {
        use axum::response::IntoResponse;
        if !mock_authorized(&headers) {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        Json(json!({"data": [{
            "id": "ses_1",
            "title": "Fix build",
            "agent": "build",
            "model": {"providerID": "openai", "id": "gpt"},
            "outcome": "completed",
            "time": {"created": 1, "updated": now_ms()}
        }]}))
        .into_response()
    }

    async fn mock_active(headers: axum::http::HeaderMap) -> axum::response::Response {
        use axum::response::IntoResponse;
        if !mock_authorized(&headers) {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        Json(json!({"data": {"ses_1": {"type": "running"}}})).into_response()
    }

    async fn mock_messages(headers: axum::http::HeaderMap) -> axum::response::Response {
        use axum::response::IntoResponse;
        if !mock_authorized(&headers) {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        Json(json!({"data": [{
            "type": "assistant",
            "content": [
                {
                    "type": "tool",
                    "name": "bash",
                    "state": {"status": "completed", "input": {"command": "echo TOP_SECRET"}}
                },
                {"type": "text", "text": "# Done **feature**"},
                {
                    "type": "tool",
                    "name": "edit",
                    "state": {"status": "running", "input": {"filePath": "src\\lib.rs"}}
                }
            ]
        }]}))
        .into_response()
    }

    async fn mock_permission(
        axum::extract::State(state): axum::extract::State<Arc<MockOpencode>>,
        headers: axum::http::HeaderMap,
    ) -> axum::response::Response {
        use axum::response::IntoResponse;
        if !mock_authorized(&headers) {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        if state
            .pending_permission
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            Json(json!({"data": [{
                "action": "bash",
                "message": "Run command",
                "resources": ["src/main.rs", {"path": "tests\\lib.rs"}]
            }]}))
            .into_response()
        } else {
            Json(json!({"data": []})).into_response()
        }
    }

    async fn start_mock_opencode() -> (Arc<MockOpencode>, String, tokio::task::JoinHandle<()>) {
        use axum::routing::get;
        let state = Arc::new(MockOpencode::default());
        let router = axum::Router::new()
            .route("/api/info", get(mock_info))
            .route("/api/vcs", get(mock_vcs))
            .route("/api/vcs/branch", get(mock_vcs_branch))
            .route("/api/vcs/status", get(mock_vcs_status))
            .route("/api/session", get(mock_sessions))
            .route("/api/session/active", get(mock_active))
            .route("/api/session/ses_1/message", get(mock_messages))
            .route("/api/permission/request", get(mock_permission))
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        (state, format!("http://{addr}"), server)
    }

    #[tokio::test]
    async fn monitor_collects_bounded_snapshot_and_reports_permission_and_auth_errors() {
        let (mock, base, server) = start_mock_opencode().await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let data = collect_snapshot(&client, &base, "/work/demo-project", Some("testpass"))
            .await
            .expect("snapshot collection should succeed");
        assert_eq!(data.opencode_version, "2.6.7");
        assert_eq!(data.project.name, "demo-project");
        assert_eq!(data.project.branch, "main");
        assert_eq!(data.project.changed_files, 1);
        assert_eq!(data.project.additions, 3);
        assert_eq!(data.project.deletions, 1);
        assert_eq!(data.project.files[0].file, "src/main.rs");
        assert_eq!(data.project.files[0].status, "modified");
        assert_eq!(data.project.branches, vec!["main", "origin/main"]);
        assert_eq!(data.session.id, "ses_1");
        assert_eq!(data.session.title, "Fix build");
        assert_eq!(data.session.model, "openai/gpt");
        assert_eq!(data.session.status, "running");
        assert_eq!(data.session.progress, "Done feature");
        assert!(data.session.user_input.is_empty());
        assert_eq!(data.session.current_tool, "edit");
        assert_eq!(data.session.current_tool_status, "running");
        assert_eq!(data.session.current_file, "src/lib.rs");
        assert_eq!(data.session.tools.len(), 2);
        assert_eq!(data.session.tools[0].target, "");
        assert!(!data.permission.pending);

        let mut settings = RuntimeSettings::defaults_from_env().normalized();
        settings.coding_enabled = true;
        settings.coding_opencode_url = base.clone();
        settings.coding_project_dir = "/work/demo-project".into();
        let monitor = CodingMonitor::new(&settings);
        let generation = monitor.generation();
        monitor.record_success(generation, data);
        let snapshot = monitor.snapshot();
        assert_eq!(snapshot["monitor"]["state"], "connected");
        assert_eq!(snapshot["monitor"]["connected"], true);
        assert_eq!(snapshot["project"]["branch"], "main");
        assert_eq!(snapshot["session"]["status"], "running");
        let serialized = snapshot.to_string();
        assert!(!serialized.contains("TOP_SECRET"));
        assert!(!serialized.contains("echo"));
        assert!(!serialized.contains("testpass"));

        mock.pending_permission
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let pending = collect_snapshot(&client, &base, "/work/demo-project", Some("testpass"))
            .await
            .expect("pending permission snapshot should succeed");
        assert!(pending.permission.pending);
        assert_eq!(pending.permission.count, 1);
        assert_eq!(pending.permission.action, "bash");
        assert_eq!(
            pending.permission.resources,
            vec!["src/main.rs", "tests/lib.rs"]
        );
        assert_eq!(pending.session.status, "waiting_permission");

        let error = collect_snapshot(&client, &base, "/work/demo-project", Some("wrongpass"))
            .await
            .expect_err("bad credentials should fail");
        assert!(error.contains("401"), "unexpected error: {error}");
        assert!(!error.contains("wrongpass"));

        server.abort();
    }
}
