//! ESP-Claw device control-plane operations embedded in the Rust service.
//!
//! Two workflows are provided behind the admin API:
//! - Generic MCP/Skill configuration management: multiple named Skill
//!   configurations with arbitrary device config paths and read-only
//!   verification, plus the built-in ITHOT MCP, Assistant and Coding Monitor
//!   Skill presets.
//!   Status / deploy / verification use the same temporary automation-rule
//!   runner protocol as `deploy/skill_deploy_common.py`.
//! - Read-only device data backup (`GET /api/files`, `GET /files/...`,
//!   `GET /api/status`) packaged as a downloadable zip under
//!   `<data_dir>/backups/`. Device credential files
//!   (`/data/mcp/*/credentials.json`) and configured MCP config paths are
//!   always excluded.
//!
//! Secret config contents are only sent to the device during an explicit
//! deploy request; they are never logged, persisted, or returned in API
//! responses.

pub mod gif;
pub mod scan;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::body::{Body, Bytes};
use axum::http::{HeaderName, HeaderValue, header};
use axum::response::Response;
use futures_util::{Stream, StreamExt};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::api::speech::ApiError;
use crate::platform::logging;
use crate::state::SharedState;
use crate::storage::store::now_ms;

const ITHOT_CONFIG_ID: &str = "ithot_mcp";
const ITHOT_SKILL_ID: &str = "ithot_mcp";
const ITHOT_ENTRY_SCRIPT: &str = "scripts/ithot_call.lua";
const ITHOT_DOC_PATH: &str = "SKILL.md";
const ASSISTANT_CONFIG_ID: &str = "assistant_mcp";
const ASSISTANT_SKILL_ID: &str = "assistant_mcp";
const ASSISTANT_ENTRY_SCRIPT: &str = "scripts/assistant_call.lua";
const ASSISTANT_DOC_PATH: &str = "SKILL.md";
const CODING_CONFIG_ID: &str = "coding_mcp";
const CODING_SKILL_ID: &str = "coding_mcp";
const CODING_ENTRY_SCRIPT: &str = "scripts/coding_call.lua";
const CODING_DOC_PATH: &str = "SKILL.md";
const MAX_MCP_CONFIGS: usize = 32;
const MAX_MCP_PACKAGE_FILES: usize = 32;
const MAX_MCP_PACKAGE_BYTES: usize = 96 * 1024;
const MAX_MCP_CONFIG_PAYLOAD_BYTES: usize = 64 * 1024;
const MAX_MCP_VERIFY_ARGS_BYTES: usize = 16 * 1024;
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(30);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const UPLOAD_CHUNK_BYTES: usize = 32 * 1024;
const UPLOAD_ATTEMPTS: usize = 3;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const DOWNLOAD_ATTEMPTS: usize = 3;
const MANIFEST_SCHEMA: u32 = 1;
const MAX_BACKUP_FILES: usize = 5_000;
const MAX_BACKUP_DIRECTORIES: usize = 5_000;
const MAX_BACKUP_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_LIST_ENTRIES: usize = 200_000;

/// Device directory holding personal-assistant MP3 files.
pub const MUSIC_DIRECTORY: &str = "/music";
/// Matches the firmware `HTTP_SERVER_UPLOAD_MAX_SIZE` single-file limit.
pub const MAX_MUSIC_UPLOAD_BYTES: u64 = 64 * 1024 * 1024;
/// Device directory holding the single active animated GIF frame package.
pub const GIF_DIRECTORY: &str = "/gif";
/// Marker file naming the active frame-package directory under `/gif`.
pub const GIF_ACTIVE_MARKER: &str = "/gif/active";

const RUNNER_LUA: &str = include_str!("../../../deploy/device_runner.lua");
const SKILL_HELPER_LUA: &str = include_str!("../../../deploy/skill_helper.lua");
const ITHOT_SKILL_MD: &str = include_str!("../../../mcp/ithot_mcp/SKILL.md");
const ITHOT_CALL_LUA: &str = include_str!("../../../mcp/ithot_mcp/scripts/ithot_call.lua");
const ASSISTANT_SKILL_MD: &str = include_str!("../../../mcp/assistant_mcp/SKILL.md");
const ASSISTANT_CALL_LUA: &str =
    include_str!("../../../mcp/assistant_mcp/scripts/assistant_call.lua");
const CODING_SKILL_MD: &str = include_str!("../../../mcp/coding_mcp/SKILL.md");
const CODING_CALL_LUA: &str = include_str!("../../../mcp/coding_mcp/scripts/coding_call.lua");

/// Embedded ITHOT MCP package files, in upload order (matching the Python CLI).
const ITHOT_PACKAGE: &[(&str, &[u8])] = &[
    ("scripts/ithot_call.lua", ITHOT_CALL_LUA.as_bytes()),
    ("SKILL.md", ITHOT_SKILL_MD.as_bytes()),
];

/// Embedded Assistant Skill package files, in upload order (matching the Python CLI).
const ASSISTANT_PACKAGE: &[(&str, &[u8])] = &[
    ("scripts/assistant_call.lua", ASSISTANT_CALL_LUA.as_bytes()),
    ("SKILL.md", ASSISTANT_SKILL_MD.as_bytes()),
];

/// Embedded Coding monitor Skill package files, in upload order (matching the Python CLI).
const CODING_PACKAGE: &[(&str, &[u8])] = &[
    ("scripts/coding_call.lua", CODING_CALL_LUA.as_bytes()),
    ("SKILL.md", CODING_SKILL_MD.as_bytes()),
];

fn is_builtin_mcp_config_id(id: &str) -> bool {
    id == ITHOT_CONFIG_ID || id == ASSISTANT_CONFIG_ID || id == CODING_CONFIG_ID
}

static KEY_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct DeviceError {
    pub message: String,
    pub status: Option<u16>,
}

impl DeviceError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
        }
    }

    fn with_status(status: u16, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: Some(status),
        }
    }

    fn is_conflict(&self) -> bool {
        self.status == Some(409)
    }
}

impl std::fmt::Display for DeviceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for DeviceError {}

impl From<DeviceError> for ApiError {
    fn from(error: DeviceError) -> Self {
        ApiError::new(502, error.message)
    }
}

/// Normalize a device URL to its HTTP(S) origin, discarding path, query and
/// fragment (the admin page may pass `http://host/#status`).
pub fn normalize_device_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("设备地址不能为空".into());
    }
    let mut url = reqwest::Url::parse(trimmed)
        .map_err(|_| "设备地址无效，请输入 http:// 或 https:// 开头的设备地址".to_string())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("设备地址仅支持 http:// 或 https://".into());
    }
    if url.host_str().is_none() {
        return Err("设备地址缺少主机名".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("设备地址不能包含用户名或密码".into());
    }
    url.set_path("");
    url.set_query(None);
    url.set_fragment(None);
    let mut base = url.to_string();
    while base.ends_with('/') {
        base.pop();
    }
    Ok(base)
}

/// Normalize an absolute device path and reject traversal components.
pub fn normalize_device_path(raw: &str) -> Result<String, String> {
    let text = raw.trim().replace('\\', "/");
    if text.is_empty() {
        return Err("设备路径不能为空".into());
    }
    let mut parts = Vec::new();
    for part in text.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(format!("设备路径不能包含 '..'：{raw}"));
        }
        parts.push(part);
    }
    Ok(format!("/{}", parts.join("/")))
}

fn match_segment_glob(segment: &str, pattern: &str) -> bool {
    let text: Vec<char> = segment.chars().collect();
    let glob: Vec<char> = pattern.chars().collect();
    let (mut text_index, mut glob_index) = (0usize, 0usize);
    let mut star_index = None;
    let mut star_text_index = 0usize;
    while text_index < text.len() {
        if glob_index < glob.len()
            && (glob[glob_index] == '?' || glob[glob_index] == text[text_index])
        {
            text_index += 1;
            glob_index += 1;
        } else if glob_index < glob.len() && glob[glob_index] == '*' {
            star_index = Some(glob_index);
            star_text_index = text_index;
            glob_index += 1;
        } else if let Some(star) = star_index {
            glob_index = star + 1;
            star_text_index += 1;
            text_index = star_text_index;
        } else {
            return false;
        }
    }
    while glob_index < glob.len() && glob[glob_index] == '*' {
        glob_index += 1;
    }
    glob_index == glob.len()
}

fn path_matches_glob(path: &str, pattern: &str) -> bool {
    let path_parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let pattern_parts: Vec<&str> = pattern.trim_matches('/').split('/').collect();
    path_parts.len() == pattern_parts.len()
        && path_parts
            .iter()
            .zip(pattern_parts.iter())
            .all(|(segment, glob)| match_segment_glob(segment, glob))
}

fn path_matches_rule(path: &str, rule: &str) -> bool {
    let lowered = path.to_lowercase();
    let lowered_trimmed = lowered.trim_end_matches('/');
    let lowered = if lowered_trimmed.is_empty() {
        "/"
    } else {
        lowered_trimmed
    };
    let target = rule.to_lowercase();
    let target_trimmed = target.trim_end_matches('/');
    let target = if target_trimmed.is_empty() {
        "/"
    } else {
        target_trimmed
    };
    if target == "/" {
        return true;
    }
    if target.contains('*') || target.contains('?') {
        return path_matches_glob(lowered, target);
    }
    lowered == target || lowered.starts_with(&format!("{target}/"))
}

fn storage_base_from_status(status: &Value) -> String {
    let raw = status
        .get("storage_base_path")
        .and_then(Value::as_str)
        .unwrap_or("");
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.starts_with('/') && trimmed.len() > 1 {
        trimmed.to_string()
    } else {
        "/fatfs".to_string()
    }
}

fn safe_host_label(base: &str) -> String {
    let parsed = reqwest::Url::parse(base).ok();
    let mut host = parsed
        .as_ref()
        .and_then(reqwest::Url::host_str)
        .unwrap_or("device")
        .to_string();
    if let Some(port) = parsed.as_ref().and_then(reqwest::Url::port) {
        host = format!("{host}-{port}");
    }
    let cleaned: String = host
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('-');
    if cleaned.is_empty() {
        "device".to_string()
    } else {
        cleaned.to_string()
    }
}

fn valid_job_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && !id.contains("..")
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}

fn percent_encode(value: &str, keep_slash: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len() + 8);
    for byte in value.as_bytes() {
        let ch = *byte;
        let unreserved = ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'.' | b'_' | b'~');
        if unreserved || (keep_slash && ch == b'/') {
            out.push(ch as char);
        } else {
            out.push('%');
            out.push(HEX[(ch >> 4) as usize] as char);
            out.push(HEX[(ch & 0x0f) as usize] as char);
        }
    }
    out
}

fn temp_key(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = KEY_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut hasher = Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(counter.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    let digest = hasher.finalize();
    let mut key = String::from(prefix);
    for byte in &digest[..4] {
        use std::fmt::Write as _;
        let _ = write!(&mut key, "{byte:02x}");
    }
    key
}

fn hex_digest(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (year + i64::from(month <= 2), month as u32, day as u32)
}

fn time_parts(ms: u64) -> (i64, u32, u32, u32, u32, u32) {
    let total_secs = (ms / 1000) as i64;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = (secs_of_day / 3_600) as u32;
    let minute = ((secs_of_day % 3_600) / 60) as u32;
    let second = (secs_of_day % 60) as u32;
    let (year, month, day) = civil_from_days(days);
    (year, month, day, hour, minute, second)
}

fn iso8601_utc(ms: u64) -> String {
    let (year, month, day, hour, minute, second) = time_parts(ms);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn compact_timestamp(ms: u64) -> String {
    let (year, month, day, hour, minute, second) = time_parts(ms);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let prefix: String = text.chars().take(max_chars).collect();
    format!("{prefix}...")
}

fn summarize_value(value: Option<&Value>) -> String {
    match value {
        None => "null".to_string(),
        Some(Value::String(text)) => truncate_chars(text, 300),
        Some(other) => truncate_chars(&other.to_string(), 300),
    }
}

fn format_device_error(value: &Value) -> String {
    if let Some(object) = value.as_object() {
        let code = object
            .get("code")
            .and_then(Value::as_str)
            .map(str::to_string);
        let message = object
            .get("message")
            .map(|item| match item {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            })
            .unwrap_or_else(|| truncate_chars(&value.to_string(), 300));
        match code {
            Some(code) if !code.is_empty() => format!("{code}: {message}"),
            _ => message,
        }
    } else if let Some(text) = value.as_str() {
        truncate_chars(text, 300)
    } else {
        truncate_chars(&value.to_string(), 300)
    }
}

enum RequestBody {
    Empty,
    Json(Value),
    Bytes(Vec<u8>),
}

/// Minimal HTTP client for the ESP-Claw device control plane (port 80).
/// Redirects are disabled and desktop proxies are bypassed.
pub struct DeviceClient {
    base: String,
    client: reqwest::Client,
}

impl DeviceClient {
    pub fn new(raw_base: &str) -> Result<Self, DeviceError> {
        let base = normalize_device_url(raw_base).map_err(DeviceError::new)?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(UPSTREAM_TIMEOUT)
            .build()
            .map_err(|error| DeviceError::new(format!("创建设备 HTTP 客户端失败：{error}")))?;
        Ok(Self { base, client })
    }

    fn request_error(error: reqwest::Error) -> DeviceError {
        let kind = if error.is_timeout() {
            "超时"
        } else if error.is_connect() {
            "无法连接"
        } else {
            "通信失败"
        };
        DeviceError::new(format!("设备请求{kind}：{}", error.without_url()))
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: RequestBody,
        timeout: Duration,
    ) -> Result<reqwest::Response, DeviceError> {
        let url = format!("{}{}", self.base, path);
        let mut builder = self.client.request(method, &url).timeout(timeout);
        builder = match body {
            RequestBody::Empty => builder,
            RequestBody::Json(value) => {
                let bytes = serde_json::to_vec(&value)
                    .map_err(|error| DeviceError::new(format!("序列化请求失败：{error}")))?;
                builder
                    .header("content-type", "application/json")
                    .body(bytes)
            }
            RequestBody::Bytes(bytes) => builder
                .header("content-type", "application/octet-stream")
                .body(bytes),
        };
        builder.send().await.map_err(Self::request_error)
    }

    async fn expect_2xx(response: reqwest::Response, action: &str) -> Result<(), DeviceError> {
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(());
        }
        let body = response.text().await.unwrap_or_default();
        let trimmed = body.trim();
        let detail = if trimmed.is_empty() {
            String::new()
        } else {
            format!("：{}", truncate_chars(trimmed, 200))
        };
        Err(DeviceError::with_status(
            status,
            format!("{action}失败：HTTP {status}{detail}"),
        ))
    }

    async fn get_text_status(
        &self,
        path: &str,
        timeout: Duration,
    ) -> Result<(u16, String), DeviceError> {
        let response = self
            .send(Method::GET, path, RequestBody::Empty, timeout)
            .await?;
        let status = response.status().as_u16();
        let text = response.text().await.map_err(Self::request_error)?;
        Ok((status, text))
    }

    /// Read a device file as text and return its HTTP status code.
    pub async fn get_text(&self, path: &str) -> Result<(u16, String), DeviceError> {
        self.get_text_status(path, UPSTREAM_TIMEOUT).await
    }

    pub async fn get_json(&self, path: &str) -> Result<Value, DeviceError> {
        let (status, text) = self.get_text_status(path, UPSTREAM_TIMEOUT).await?;
        if !(200..300).contains(&status) {
            return Err(DeviceError::with_status(
                status,
                format!(
                    "设备返回 HTTP {status}：{}",
                    truncate_chars(text.trim(), 200)
                ),
            ));
        }
        serde_json::from_str(&text)
            .map_err(|error| DeviceError::new(format!("设备返回了无效 JSON：{error}")))
    }

    pub async fn upload_file(&self, path: &str, data: &[u8]) -> Result<(), DeviceError> {
        let total = data.len();
        let encoded = percent_encode(path, false);
        if total <= UPLOAD_CHUNK_BYTES {
            let response = self
                .send(
                    Method::POST,
                    &format!("/api/files/upload?path={encoded}"),
                    RequestBody::Bytes(data.to_vec()),
                    UPLOAD_TIMEOUT,
                )
                .await?;
            let status = response.status().as_u16();
            if !(200..300).contains(&status) {
                // Never echo response bodies for uploads (credentials upload).
                return Err(DeviceError::with_status(
                    status,
                    format!("上传 {path} 失败：HTTP {status}"),
                ));
            }
            return Ok(());
        }
        let mut offset = 0usize;
        while offset < total {
            let end = (offset + UPLOAD_CHUNK_BYTES).min(total);
            let chunk = &data[offset..end];
            let suffix = if offset == 0 {
                format!("&offset=0&total={total}")
            } else {
                format!("&offset={offset}")
            };
            let url = format!("/api/files/upload?path={encoded}{suffix}");
            let mut last_error = None;
            for attempt in 0..UPLOAD_ATTEMPTS {
                let result = async {
                    let response = self
                        .send(
                            Method::POST,
                            &url,
                            RequestBody::Bytes(chunk.to_vec()),
                            UPLOAD_TIMEOUT,
                        )
                        .await?;
                    let status = response.status().as_u16();
                    if !(200..300).contains(&status) {
                        return Err(DeviceError::with_status(
                            status,
                            format!("上传 {path} 失败：HTTP {status}"),
                        ));
                    }
                    Ok(())
                }
                .await;
                match result {
                    Ok(()) => {
                        last_error = None;
                        break;
                    }
                    Err(error) => {
                        last_error = Some(error);
                        if attempt + 1 < UPLOAD_ATTEMPTS {
                            tokio::time::sleep(Duration::from_millis(300)).await;
                        }
                    }
                }
            }
            if let Some(error) = last_error {
                return Err(error);
            }
            offset = end;
        }
        Ok(())
    }

    pub async fn delete_file(&self, path: &str) -> Result<(), DeviceError> {
        let response = self
            .send(
                Method::DELETE,
                &format!("/api/files?path={}", percent_encode(path, false)),
                RequestBody::Empty,
                Duration::from_secs(15),
            )
            .await?;
        let status = response.status().as_u16();
        if status == 404 || (200..300).contains(&status) {
            Ok(())
        } else {
            Err(DeviceError::with_status(
                status,
                format!("删除设备文件 {path} 失败：HTTP {status}"),
            ))
        }
    }

    /// Recursively delete a device directory (missing paths are idempotent).
    pub async fn delete_directory(&self, path: &str) -> Result<(), DeviceError> {
        let response = self
            .send(
                Method::DELETE,
                &format!("/api/files?path={}&recursive=1", percent_encode(path, false)),
                RequestBody::Empty,
                Duration::from_secs(30),
            )
            .await?;
        let status = response.status().as_u16();
        if status == 404 || (200..300).contains(&status) {
            Ok(())
        } else {
            Err(DeviceError::with_status(
                status,
                format!("删除设备目录 {path} 失败：HTTP {status}"),
            ))
        }
    }

    async fn ensure_parent_directory(&self, path: &str) -> Result<(), DeviceError> {
        if let Some((parent, _)) = path.rsplit_once('/')
            && !parent.is_empty()
            && parent != "/"
        {
            self.ensure_directory(parent).await?;
        }
        Ok(())
    }

    /// Create a device directory (recursively; idempotent when it exists).
    pub async fn ensure_directory(&self, directory: &str) -> Result<(), DeviceError> {
        let response = self
            .send(
                Method::POST,
                "/api/files/mkdir",
                RequestBody::Json(json!({ "path": directory, "recursive": true })),
                UPSTREAM_TIMEOUT,
            )
            .await?;
        Self::expect_2xx(response, "创建设备目录").await
    }

    async fn send_upload_chunk(
        &self,
        encoded_path: &str,
        path: &str,
        offset: u64,
        total: u64,
        chunk: &[u8],
    ) -> Result<(), DeviceError> {
        let url = format!("/api/files/upload?path={encoded_path}&offset={offset}&total={total}");
        let mut last_error = None;
        for attempt in 0..UPLOAD_ATTEMPTS {
            let result = async {
                let response = self
                    .send(
                        Method::POST,
                        &url,
                        RequestBody::Bytes(chunk.to_vec()),
                        UPLOAD_TIMEOUT,
                    )
                    .await?;
                let status = response.status().as_u16();
                if !(200..300).contains(&status) {
                    let detail = response.text().await.unwrap_or_default();
                    let detail = detail.trim();
                    let suffix = if detail.is_empty() {
                        String::new()
                    } else {
                        format!("：{}", truncate_chars(detail, 200))
                    };
                    return Err(DeviceError::with_status(
                        status,
                        format!("上传 {path} 失败：HTTP {status}{suffix}"),
                    ));
                }
                Ok(())
            }
            .await;
            match result {
                Ok(()) => {
                    last_error = None;
                    break;
                }
                Err(error) => {
                    last_error = Some(error);
                    if attempt + 1 < UPLOAD_ATTEMPTS {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    }
                }
            }
        }
        if let Some(error) = last_error {
            return Err(error);
        }
        Ok(())
    }

    /// Stream an upload to the device in bounded chunks without buffering the
    /// whole body in memory. `total` must match the bytes read from `stream`.
    pub async fn upload_file_stream<S, E>(
        &self,
        path: &str,
        total: u64,
        mut stream: S,
    ) -> Result<(), DeviceError>
    where
        S: Stream<Item = Result<Bytes, E>> + Unpin,
        E: std::fmt::Display,
    {
        let encoded = percent_encode(path, false);
        let mut buffer: Vec<u8> = Vec::with_capacity(UPLOAD_CHUNK_BYTES);
        let mut received = 0u64;
        while let Some(item) = stream.next().await {
            let bytes =
                item.map_err(|error| DeviceError::new(format!("读取上传数据失败：{error}")))?;
            let mut slice = bytes.as_ref();
            while !slice.is_empty() {
                let remaining = total.saturating_sub(received);
                if remaining == 0 {
                    return Err(DeviceError::with_status(
                        413,
                        "上传数据超过声明的文件大小".to_string(),
                    ));
                }
                let take = (UPLOAD_CHUNK_BYTES - buffer.len()).min(slice.len());
                let take = (take as u64).min(remaining) as usize;
                buffer.extend_from_slice(&slice[..take]);
                slice = &slice[take..];
                received += take as u64;
                if buffer.len() == UPLOAD_CHUNK_BYTES {
                    let offset = received - buffer.len() as u64;
                    self.send_upload_chunk(&encoded, path, offset, total, &buffer)
                        .await?;
                    buffer.clear();
                }
            }
        }
        if received != total {
            return Err(DeviceError::with_status(
                400,
                format!("上传数据大小与声明不一致：收到 {received} 字节，预期 {total} 字节"),
            ));
        }
        if !buffer.is_empty() {
            let offset = received - buffer.len() as u64;
            self.send_upload_chunk(&encoded, path, offset, total, &buffer)
                .await?;
        }
        Ok(())
    }

    fn revision_text(value: Option<&Value>) -> String {
        match value {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        }
    }

    async fn add_rule(&self, rule: &Value) -> Result<(), DeviceError> {
        let rules = self.get_json("/api/automation/rules").await?;
        let revision = Self::revision_text(rules.get("revision"));
        let rule_id = rule.get("id").and_then(Value::as_str).unwrap_or("");
        let mut items: Vec<Value> = rules
            .get("rules")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|item| item.get("id").and_then(Value::as_str) != Some(rule_id))
            .collect();
        items.push(rule.clone());
        let path = format!(
            "/api/automation/rules?revision={}",
            percent_encode(&revision, false)
        );
        let response = self
            .send(
                Method::PUT,
                &path,
                RequestBody::Json(Value::Array(items)),
                UPSTREAM_TIMEOUT,
            )
            .await?;
        Self::expect_2xx(response, "写入临时自动化规则").await
    }

    async fn remove_rule(&self, rule_id: &str) -> Result<(), DeviceError> {
        for attempt in 0..3 {
            let rules = self.get_json("/api/automation/rules").await?;
            let revision = Self::revision_text(rules.get("revision"));
            let existing = rules
                .get("rules")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let items: Vec<Value> = existing
                .iter()
                .filter(|item| item.get("id").and_then(Value::as_str) != Some(rule_id))
                .cloned()
                .collect();
            if items.len() == existing.len() {
                return Ok(());
            }
            let path = format!(
                "/api/automation/rules?revision={}",
                percent_encode(&revision, false)
            );
            let response = self
                .send(
                    Method::PUT,
                    &path,
                    RequestBody::Json(Value::Array(items)),
                    Duration::from_secs(15),
                )
                .await?;
            let status = response.status().as_u16();
            if (200..300).contains(&status) {
                return Ok(());
            }
            if status == 409 && attempt < 2 {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
            return Err(DeviceError::with_status(
                status,
                format!("移除临时规则失败：HTTP {status}"),
            ));
        }
        Err(DeviceError::new(format!("无法移除临时规则 {rule_id}")))
    }

    async fn retry_conflict<T, F, Fut>(attempts: usize, mut operation: F) -> Result<T, DeviceError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<T, DeviceError>>,
    {
        for attempt in 0..attempts {
            match operation().await {
                Ok(value) => return Ok(value),
                Err(error) => {
                    if !error.is_conflict() || attempt + 1 == attempts {
                        return Err(error);
                    }
                    tokio::time::sleep(Duration::from_millis(250 * (attempt as u64 + 1))).await;
                }
            }
        }
        Err(DeviceError::new("自动化规则冲突重试失败"))
    }

    async fn start_schedule(&self, key: &str, rule: &Value) -> Result<(), DeviceError> {
        Self::retry_conflict(4, || self.add_rule(rule)).await?;
        let schedules = self.get_json("/api/automation/schedules").await?;
        let now_ms = match schedules.get("now_ms") {
            Some(Value::Number(number)) => number.as_i64().unwrap_or(0),
            Some(Value::String(text)) => text.parse::<i64>().unwrap_or(0),
            _ => 0,
        };
        let schedule = json!({
            "id": key,
            "enabled": true,
            "kind": "once",
            "start_at_ms": (now_ms + 3_600_000).to_string(),
            "end_at_ms": "0",
            "interval_ms": "0",
            "cron_expr": "",
            "event_type": "schedule",
            "event_key": key,
            "source_channel": "time",
            "chat_id": "",
            "content_type": "trigger",
            "session_policy": "trigger",
            "text": key,
            "payload_json": "{}",
            "max_runs": 0,
        });
        Self::retry_conflict(4, || async {
            let response = self
                .send(
                    Method::POST,
                    "/api/automation/schedules",
                    RequestBody::Json(schedule.clone()),
                    UPSTREAM_TIMEOUT,
                )
                .await?;
            Self::expect_2xx(response, "创建临时计划").await
        })
        .await?;
        let trigger_path = format!(
            "/api/automation/schedules/{}/trigger",
            percent_encode(key, false)
        );
        Self::retry_conflict(4, || async {
            let response = self
                .send(
                    Method::POST,
                    &trigger_path,
                    RequestBody::Empty,
                    UPSTREAM_TIMEOUT,
                )
                .await?;
            Self::expect_2xx(response, "触发临时计划").await
        })
        .await?;
        Ok(())
    }

    async fn cleanup_temporary(&self, key: &str, paths: &[String]) {
        let cleanup = async {
            let schedule_path = format!("/api/automation/schedules/{}", percent_encode(key, false));
            let _ = self
                .send(
                    Method::DELETE,
                    &schedule_path,
                    RequestBody::Empty,
                    Duration::from_secs(5),
                )
                .await;
            let _ = self.remove_rule(key).await;
            for path in paths {
                let _ = self.delete_file(path).await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(10), cleanup).await;
    }

    async fn storage_base_path(&self) -> Result<String, DeviceError> {
        let status = self.get_json("/api/status").await?;
        Ok(storage_base_from_status(&status))
    }

    async fn run_device_lua(
        &self,
        script_path: &str,
        script_args: Value,
        timeout_s: u64,
        action_timeout_ms: u64,
        upload_helper: Option<&str>,
    ) -> Result<Value, DeviceError> {
        let storage_base = self.storage_base_path().await?;
        let key = temp_key("skilld_");
        let runner_path = format!("/scripts/{key}_runner.lua");
        let result_name = format!("{key}_result.txt");
        let fs_runner = format!("{storage_base}/scripts/{key}_runner.lua");
        let fs_result = format!("{storage_base}/scripts/{result_name}");
        let http_result = format!("/files/scripts/{result_name}");
        let helper_paths = upload_helper.map(|_| {
            (
                format!("/scripts/{key}_helper.lua"),
                format!("{storage_base}/scripts/{key}_helper.lua"),
            )
        });
        let mut cleanup_paths = vec![runner_path.clone(), format!("/scripts/{result_name}")];
        if let Some((helper_http, _)) = &helper_paths {
            cleanup_paths.push(helper_http.clone());
        }
        let outcome = async {
            let target_fs = if let (Some(helper), Some((helper_http, helper_fs))) =
                (upload_helper, &helper_paths)
            {
                self.upload_file(helper_http, helper.as_bytes()).await?;
                helper_fs.clone()
            } else {
                script_path.to_string()
            };
            let runner = RUNNER_LUA
                .replace("__HELPER__", &target_fs)
                .replace("__RESULT__", &fs_result);
            self.upload_file(&runner_path, runner.as_bytes()).await?;
            self.delete_file(&format!("/scripts/{result_name}")).await?;
            let rule = json!({
                "id": key,
                "description": "Temporary device Skill deployment helper",
                "enabled": true,
                "consume_on_match": true,
                "match": { "event_type": "schedule", "event_key": key },
                "actions": [{
                    "type": "run_script",
                    "fail_open": true,
                    "input": {
                        "path": fs_runner,
                        "args": script_args,
                        "timeout_ms": action_timeout_ms,
                    }
                }]
            });
            self.start_schedule(&key, &rule).await?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_s.max(1));
            loop {
                let (status, text) = self
                    .get_text_status(&http_result, Duration::from_secs(5))
                    .await?;
                if status == 200 && !text.is_empty() {
                    return serde_json::from_str::<Value>(&text).map_err(|error| {
                        DeviceError::new(format!("设备脚本返回了无效 JSON：{error}"))
                    });
                }
                if status != 404 && status != 200 {
                    return Err(DeviceError::with_status(
                        status,
                        format!("读取设备脚本结果失败：HTTP {status}"),
                    ));
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(DeviceError::new(format!(
                        "等待设备临时脚本超时（{timeout_s} 秒）"
                    )));
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        .await;
        self.cleanup_temporary(&key, &cleanup_paths).await;
        outcome
    }

    pub async fn run_helper(
        &self,
        action: &str,
        arguments: Option<Value>,
        timeout_s: u64,
        action_timeout_ms: u64,
    ) -> Result<Value, DeviceError> {
        let mut payload = serde_json::Map::new();
        payload.insert("action".into(), Value::String(action.to_string()));
        if let Some(Value::Object(map)) = arguments {
            for (key, value) in map {
                payload.insert(key, value);
            }
        }
        let result = self
            .run_device_lua(
                "/fatfs/scripts/unused.lua",
                Value::Object(payload),
                timeout_s,
                action_timeout_ms,
                Some(SKILL_HELPER_LUA),
            )
            .await?;
        if result.get("called").and_then(Value::as_bool) != Some(true) {
            return Err(DeviceError::new(format!(
                "helper action {action} raised: {}",
                summarize_value(result.get("value"))
            )));
        }
        let value = result.get("value").cloned().unwrap_or(Value::Null);
        let error = result.get("error").cloned().unwrap_or(Value::Null);
        if value.is_null() && !error.is_null() {
            return Err(DeviceError::new(format!(
                "helper action {action} failed: {}",
                format_device_error(&error)
            )));
        }
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Generic MCP / Skill configuration management
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpPackageFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpVerifyConfig {
    pub script: String,
    pub args: Value,
    pub timeout_ms: u64,
    pub require_ok: bool,
    pub message: Option<String>,
}

impl Default for McpVerifyConfig {
    fn default() -> Self {
        Self {
            script: String::new(),
            args: json!({}),
            timeout_ms: 30_000,
            require_ok: false,
            message: None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct McpVerifyInput {
    pub script: Option<String>,
    pub args: Option<Value>,
    pub timeout_ms: Option<u64>,
    pub require_ok: Option<bool>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct McpPackageFileInput {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct McpConfigInput {
    pub id: Option<String>,
    pub name: Option<String>,
    pub skill_id: Option<String>,
    pub entry_script: Option<String>,
    pub doc_path: Option<String>,
    pub config_path: Option<String>,
    pub required_modules: Option<Vec<String>>,
    pub package_files: Option<Vec<McpPackageFileInput>>,
    pub verify: Option<McpVerifyInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpConfig {
    pub id: String,
    pub name: String,
    pub skill_id: String,
    pub entry_script: String,
    pub doc_path: String,
    #[serde(default)]
    pub config_path: Option<String>,
    #[serde(default)]
    pub required_modules: Vec<String>,
    #[serde(default)]
    pub package_files: Vec<McpPackageFile>,
    #[serde(default)]
    pub verify: McpVerifyConfig,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct McpConfigFile {
    #[serde(default)]
    schema_version: u32,
    #[serde(default)]
    configs: Vec<McpConfig>,
}

fn ithot_mcp_config() -> McpConfig {
    McpConfig {
        id: ITHOT_CONFIG_ID.to_string(),
        name: "ITHOT MCP".to_string(),
        skill_id: ITHOT_SKILL_ID.to_string(),
        entry_script: ITHOT_ENTRY_SCRIPT.to_string(),
        doc_path: ITHOT_DOC_PATH.to_string(),
        config_path: None,
        required_modules: vec!["http".into(), "json".into()],
        package_files: ITHOT_PACKAGE
            .iter()
            .map(|(path, bytes)| McpPackageFile {
                path: (*path).to_string(),
                content: String::from_utf8_lossy(bytes).into_owned(),
            })
            .collect(),
        verify: McpVerifyConfig {
            script: ITHOT_ENTRY_SCRIPT.to_string(),
            args: json!({ "tool": "ithot_get_latest", "arguments": { "limit": 1 } }),
            timeout_ms: 30_000,
            require_ok: true,
            message: Some("只读 ithot_get_latest 调用成功".to_string()),
        },
        builtin: true,
        updated_at: 0,
    }
}

fn assistant_mcp_config() -> McpConfig {
    McpConfig {
        id: ASSISTANT_CONFIG_ID.to_string(),
        name: "个人助手".to_string(),
        skill_id: ASSISTANT_SKILL_ID.to_string(),
        entry_script: ASSISTANT_ENTRY_SCRIPT.to_string(),
        doc_path: ASSISTANT_DOC_PATH.to_string(),
        config_path: None,
        required_modules: vec!["http".into(), "json".into(), "storage".into()],
        package_files: ASSISTANT_PACKAGE
            .iter()
            .map(|(path, bytes)| McpPackageFile {
                path: (*path).to_string(),
                content: String::from_utf8_lossy(bytes).into_owned(),
            })
            .collect(),
        verify: McpVerifyConfig {
            script: ASSISTANT_ENTRY_SCRIPT.to_string(),
            args: json!({ "action": "status" }),
            timeout_ms: 15_000,
            require_ok: true,
            message: Some("只读 status 调用成功".to_string()),
        },
        builtin: true,
        updated_at: 0,
    }
}

fn coding_mcp_config() -> McpConfig {
    McpConfig {
        id: CODING_CONFIG_ID.to_string(),
        name: "开发监控".to_string(),
        skill_id: CODING_SKILL_ID.to_string(),
        entry_script: CODING_ENTRY_SCRIPT.to_string(),
        doc_path: CODING_DOC_PATH.to_string(),
        config_path: None,
        required_modules: vec!["http".into(), "json".into(), "storage".into()],
        package_files: CODING_PACKAGE
            .iter()
            .map(|(path, bytes)| McpPackageFile {
                path: (*path).to_string(),
                content: String::from_utf8_lossy(bytes).into_owned(),
            })
            .collect(),
        verify: McpVerifyConfig {
            script: CODING_ENTRY_SCRIPT.to_string(),
            args: json!({ "action": "status" }),
            timeout_ms: 15_000,
            require_ok: true,
            message: Some("只读开发状态调用成功".to_string()),
        },
        builtin: true,
        updated_at: 0,
    }
}

fn valid_mcp_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 48
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
}

fn normalize_relative_package_path(raw: &str) -> Result<String, String> {
    let text = raw.trim().replace('\\', "/");
    if text.is_empty() {
        return Err("Skill 文件路径不能为空".into());
    }
    if text.starts_with('/') {
        return Err(format!("Skill 文件路径必须是相对路径：{raw}"));
    }
    let mut parts = Vec::new();
    for part in text.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(format!("Skill 文件路径不能包含 '..'：{raw}"));
        }
        if !safe_filename_part(part) {
            return Err(format!("Skill 文件路径包含无效字符：{raw}"));
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return Err("Skill 文件路径不能为空".into());
    }
    Ok(parts.join("/"))
}

fn normalize_verify_script(raw: &str) -> Result<String, String> {
    let text = raw.trim().replace('\\', "/");
    if text.is_empty() {
        return Err("验证脚本路径不能为空".into());
    }
    if text.starts_with('/') {
        let normalized = normalize_device_path(&text)?;
        if normalized == "/" {
            return Err("验证脚本路径不能为空".into());
        }
        Ok(normalized)
    } else {
        normalize_relative_package_path(&text)
    }
}

fn validate_mcp_config(config: &mut McpConfig) -> Result<(), String> {
    if !valid_mcp_identifier(&config.id) {
        return Err("配置 ID 只能包含字母、数字、下划线和连字符（1-48 字符）".into());
    }
    if is_builtin_mcp_config_id(&config.id) {
        config.builtin = true;
    }
    let name = config.name.trim();
    if name.is_empty() {
        return Err("配置名称不能为空".into());
    }
    if name.chars().count() > 80 {
        return Err("配置名称不能超过 80 个字符".into());
    }
    config.name = name.to_string();
    let skill_id = config.skill_id.trim();
    if !valid_mcp_identifier(skill_id) {
        return Err("Skill ID 只能包含字母、数字、下划线和连字符（1-48 字符）".into());
    }
    config.skill_id = skill_id.to_string();
    if config.package_files.is_empty() {
        return Err("至少需要一个 Skill 文件".into());
    }
    if config.package_files.len() > MAX_MCP_PACKAGE_FILES {
        return Err(format!("Skill 文件数量不能超过 {MAX_MCP_PACKAGE_FILES} 个"));
    }
    let mut seen = HashSet::new();
    let mut total_bytes = 0usize;
    let mut files = Vec::with_capacity(config.package_files.len());
    for file in &config.package_files {
        let path = normalize_relative_package_path(&file.path)?;
        if !seen.insert(path.clone()) {
            return Err(format!("Skill 文件路径重复：{path}"));
        }
        total_bytes = total_bytes
            .checked_add(file.content.len())
            .ok_or_else(|| "Skill 包过大".to_string())?;
        if total_bytes > MAX_MCP_PACKAGE_BYTES {
            return Err(format!(
                "Skill 包总大小不能超过 {} KiB",
                MAX_MCP_PACKAGE_BYTES / 1024
            ));
        }
        files.push(McpPackageFile {
            path,
            content: file.content.clone(),
        });
    }
    config.package_files = files;
    config.entry_script = normalize_relative_package_path(&config.entry_script)?;
    if !seen.contains(&config.entry_script) {
        return Err(format!("入口脚本不在 Skill 包中：{}", config.entry_script));
    }
    config.doc_path = normalize_relative_package_path(&config.doc_path)?;
    if !seen.contains(&config.doc_path) {
        return Err(format!("Skill 文档不在 Skill 包中：{}", config.doc_path));
    }
    config.config_path = match config.config_path.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let normalized = normalize_device_path(raw)?;
            if normalized == "/" {
                return Err("设备配置路径不能为根目录".into());
            }
            Some(normalized)
        }
        _ => None,
    };
    if config.required_modules.len() > 16 {
        return Err("required_modules 数量不能超过 16 个".into());
    }
    let mut modules: Vec<String> = Vec::new();
    for item in &config.required_modules {
        let module = item.trim();
        if module.is_empty() {
            continue;
        }
        if !valid_mcp_identifier(module) {
            return Err(format!("无效的模块名：{module}"));
        }
        if !modules.iter().any(|existing| existing == module) {
            modules.push(module.to_string());
        }
    }
    config.required_modules = modules;
    let verify_script = if config.verify.script.trim().is_empty() {
        config.entry_script.clone()
    } else {
        config.verify.script.trim().to_string()
    };
    config.verify.script = normalize_verify_script(&verify_script)?;
    if config.verify.args.is_null() {
        config.verify.args = json!({});
    }
    if !config.verify.args.is_object() {
        return Err("验证参数必须是 JSON 对象".into());
    }
    let args_bytes = serde_json::to_vec(&config.verify.args)
        .map_err(|error| format!("序列化验证参数失败：{error}"))?;
    if args_bytes.len() > MAX_MCP_VERIFY_ARGS_BYTES {
        return Err(format!(
            "验证参数不能超过 {} KiB",
            MAX_MCP_VERIFY_ARGS_BYTES / 1024
        ));
    }
    config.verify.timeout_ms = config.verify.timeout_ms.clamp(1_000, 30_000);
    config.verify.message = config
        .verify
        .message
        .as_deref()
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .map(str::to_string);
    Ok(())
}

fn package_inputs_to_files(inputs: &[McpPackageFileInput]) -> Vec<McpPackageFile> {
    inputs
        .iter()
        .map(|file| McpPackageFile {
            path: file.path.clone(),
            content: file.content.clone(),
        })
        .collect()
}

fn generate_mcp_config_id(input: &McpConfigInput, existing: &[McpConfig]) -> String {
    let name_slug = input
        .name
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect::<String>();
    let trimmed = name_slug.trim_matches(|ch| ch == '-' || ch == '_');
    let mut base = if !trimmed.is_empty() {
        trimmed.chars().take(40).collect::<String>()
    } else {
        let skill = input.skill_id.as_deref().unwrap_or("").trim();
        if valid_mcp_identifier(skill) && !is_builtin_mcp_config_id(skill) {
            skill.to_string()
        } else {
            format!("mcp-{}", now_ms())
        }
    };
    if is_builtin_mcp_config_id(&base) {
        base.push_str("-2");
    }
    if existing.iter().all(|config| config.id != base) {
        return base;
    }
    for suffix in 2..10_000u32 {
        let candidate = format!("{base}-{suffix}");
        if existing.iter().all(|config| config.id != candidate) {
            return candidate;
        }
    }
    format!("mcp-{}", temp_key("id"))
}

fn helper_args_for_config(config: &McpConfig) -> Value {
    json!({
        "skill_id": config.skill_id,
        "entry_script": config.entry_script,
        "doc_path": config.doc_path,
        "config_path": config.config_path.as_deref().unwrap_or(""),
        "required_modules": config.required_modules,
    })
}

fn bool_field(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub async fn mcp_status_for_config(base: &str, config: &McpConfig) -> Result<Value, DeviceError> {
    let device = DeviceClient::new(base)?;
    let value = device
        .run_helper("status", Some(helper_args_for_config(config)), 15, 12_000)
        .await?;
    let config_present = value
        .get("config_present")
        .and_then(Value::as_bool)
        .or_else(|| value.get("credentials_present").and_then(Value::as_bool))
        .unwrap_or(false);
    let config_bytes = value
        .get("config_bytes")
        .filter(|item| !item.is_null())
        .cloned()
        .or_else(|| {
            value
                .get("credentials_bytes")
                .filter(|item| !item.is_null())
                .cloned()
        })
        .unwrap_or(Value::Null);
    Ok(json!({
        "device_url": device.base,
        "status": value.get("status").and_then(Value::as_str).unwrap_or("ok"),
        "config_id": config.id,
        "name": config.name,
        "skill_id": value.get("skill_id").and_then(Value::as_str).unwrap_or(&config.skill_id),
        "entry_script": config.entry_script,
        "doc_path": config.doc_path,
        "config_path": config.config_path,
        "config_source": value.get("config_source").cloned().unwrap_or(Value::Null),
        "skill_doc_present": bool_field(&value, "skill_doc_present"),
        "script_present": bool_field(&value, "script_present"),
        "script_valid": bool_field(&value, "script_valid"),
        "script_error": value.get("script_error").cloned().unwrap_or(Value::Null),
        "config_present": config_present,
        "config_bytes": config_bytes,
        "credentials_present": config_present,
        "credentials_bytes": config_bytes,
        "http_module": bool_field(&value, "http_module"),
        "json_module": bool_field(&value, "json_module"),
        "storage_module": bool_field(&value, "storage_module"),
        "required_modules_ok": value
            .get("required_modules_ok")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        "missing_modules": value.get("missing_modules").cloned().unwrap_or_else(|| json!([])),
    }))
}

pub fn validate_mcp_config_payload(config: &McpConfig, payload: &Value) -> Result<(), String> {
    if config.config_path.is_none() {
        return Err("该配置未设置设备配置路径，无法上传配置".into());
    }
    if payload.is_null() {
        return Err("设备配置内容不能为 null".into());
    }
    let bytes =
        serde_json::to_vec(payload).map_err(|error| format!("序列化设备配置失败：{error}"))?;
    if bytes.len() > MAX_MCP_CONFIG_PAYLOAD_BYTES {
        return Err(format!(
            "设备配置超过大小上限（{} KiB）",
            MAX_MCP_CONFIG_PAYLOAD_BYTES / 1024
        ));
    }
    Ok(())
}

pub async fn mcp_deploy_config(
    base: &str,
    config: &McpConfig,
    config_payload: Option<&Value>,
) -> Result<Value, DeviceError> {
    if let Some(payload) = config_payload {
        validate_mcp_config_payload(config, payload).map_err(DeviceError::new)?;
    }
    let device = DeviceClient::new(base)?;
    let mut uploaded = Vec::new();
    let mut total_bytes = 0usize;
    for file in &config.package_files {
        let relative = normalize_relative_package_path(&file.path).map_err(DeviceError::new)?;
        let target = format!("/skills/{}/{}", config.skill_id, relative);
        device.ensure_parent_directory(&target).await?;
        device.upload_file(&target, file.content.as_bytes()).await?;
        uploaded.push(json!({ "path": relative, "bytes": file.content.len() }));
        total_bytes += file.content.len();
    }
    let config_updated = if let Some(payload) = config_payload {
        let path = config
            .config_path
            .as_deref()
            .ok_or_else(|| DeviceError::new("该配置未设置设备配置路径，无法上传配置"))?;
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| DeviceError::new(format!("序列化设备配置失败：{error}")))?;
        device.ensure_parent_directory(path).await?;
        device.upload_file(path, &bytes).await?;
        true
    } else {
        false
    };
    let published = device
        .run_helper("publish", Some(helper_args_for_config(config)), 20, 15_000)
        .await?;
    logging::log(
        "INFO",
        &format!(
            "Skill 配置 {}（{}）已部署到设备 {}（设备配置{}）",
            config.id,
            config.skill_id,
            device.base,
            if config_updated {
                "已更新"
            } else {
                "保持不变"
            }
        ),
    );
    let config_present = published
        .get("config_present")
        .and_then(Value::as_bool)
        .or_else(|| {
            published
                .get("credentials_present")
                .and_then(Value::as_bool)
        })
        .unwrap_or(false);
    let config_bytes = published
        .get("config_bytes")
        .filter(|item| !item.is_null())
        .cloned()
        .or_else(|| {
            published
                .get("credentials_bytes")
                .filter(|item| !item.is_null())
                .cloned()
        })
        .unwrap_or(Value::Null);
    Ok(json!({
        "ok": true,
        "device_url": device.base,
        "config_id": config.id,
        "name": config.name,
        "status": published.get("status").and_then(Value::as_str).unwrap_or("published"),
        "skill_id": published.get("skill_id").and_then(Value::as_str).unwrap_or(&config.skill_id),
        "config_path": config.config_path,
        "config_source": published.get("config_source").cloned().unwrap_or(Value::Null),
        "config_present": config_present,
        "config_bytes": config_bytes,
        "config_updated": config_updated,
        "credentials_present": config_present,
        "credentials_updated": config_updated,
        "http_module": bool_field(&published, "http_module"),
        "json_module": bool_field(&published, "json_module"),
        "storage_module": bool_field(&published, "storage_module"),
        "required_modules_ok": published
            .get("required_modules_ok")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        "uploaded": uploaded,
        "uploaded_bytes": total_bytes,
    }))
}

fn resolve_verify_script_path(config: &McpConfig, storage_base: &str) -> String {
    let storage_base = storage_base.trim_end_matches('/');
    let script = config.verify.script.trim();
    if script.starts_with('/') {
        if script == "/fatfs" {
            storage_base.to_string()
        } else if let Some(rest) = script.strip_prefix("/fatfs/") {
            format!("{storage_base}/{rest}")
        } else if script == storage_base || script.starts_with(&format!("{storage_base}/")) {
            script.to_string()
        } else {
            format!("{storage_base}{script}")
        }
    } else {
        format!(
            "{storage_base}/skills/{}/{}",
            config.skill_id,
            script.trim_start_matches('/')
        )
    }
}

pub async fn mcp_verify_config(base: &str, config: &McpConfig) -> Result<Value, DeviceError> {
    let device = DeviceClient::new(base)?;
    let storage_base = device.storage_base_path().await?;
    let script_path = resolve_verify_script_path(config, &storage_base);
    let args = if config.verify.args.is_object() {
        config.verify.args.clone()
    } else {
        json!({})
    };
    let timeout_ms = config.verify.timeout_ms.clamp(1_000, 30_000);
    let timeout_s = (timeout_ms / 1000 + 5).clamp(10, 35);
    let result = device
        .run_device_lua(&script_path, args, timeout_s, timeout_ms, None)
        .await?;
    if result.get("called").and_then(Value::as_bool) != Some(true) {
        return Err(DeviceError::new(format!(
            "验证脚本异常：{}",
            summarize_value(result.get("value"))
        )));
    }
    let value = result.get("value").cloned().unwrap_or(Value::Null);
    let error = result.get("error").cloned().unwrap_or(Value::Null);
    if value.is_null() && !error.is_null() {
        return Err(DeviceError::new(format!(
            "验证失败：{}",
            format_device_error(&error)
        )));
    }
    if config.verify.require_ok && value.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(DeviceError::new("验证返回异常结果"));
    }
    if value.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(DeviceError::new("验证返回失败结果"));
    }
    logging::log(
        "INFO",
        &format!("Skill 配置 {} 验证通过：{}", config.id, device.base),
    );
    Ok(json!({
        "ok": true,
        "device_url": device.base,
        "config_id": config.id,
        "name": config.name,
        "skill_id": config.skill_id,
        "message": config.verify.message.as_deref().unwrap_or("验证脚本调用成功"),
    }))
}

const PERSONAL_ASSISTANT_CONFIG_PATH: &str = "/data/personal_assistant/config.json";
const LEGACY_PERSONAL_ASSISTANT_CONFIG_PATH: &str = "/reply_viewer/config.json";
const MAX_PERSONAL_ASSISTANT_CONFIG_BYTES: usize = 64 * 1024;

async fn read_optional_device_text(
    device: &DeviceClient,
    path: &str,
) -> Result<Option<String>, DeviceError> {
    let (status, text) = device.get_text(path).await?;
    if status == 200 {
        if text.len() > MAX_PERSONAL_ASSISTANT_CONFIG_BYTES {
            return Err(DeviceError::new(format!("设备配置过大：{path}")));
        }
        return Ok(Some(text));
    }
    if status == 404 {
        return Ok(None);
    }
    Err(DeviceError::with_status(
        status,
        format!("读取设备配置失败：HTTP {status}"),
    ))
}

/// Configure the selected device's personal-assistant TTS endpoint to point at
/// this service's LAN-reachable speech URL. Other configuration keys
/// (including `tts_api_key`, voice, speed, ...) are preserved untouched.
pub async fn configure_personal_assistant(base: &str, port: u16) -> Result<Value, DeviceError> {
    let device = DeviceClient::new(base)?;
    let status = device.get_json("/api/status").await?;
    let identity = crate::device::scan::parse_device_identity(&status).ok_or_else(|| {
        DeviceError::new("目标地址不是 ESP-Claw 设备（/api/status 缺少设备标识字段）")
    })?;
    if !identity.runtime_ready {
        return Err(DeviceError::new("设备运行环境尚未就绪，请稍后重试"));
    }
    let peer = reqwest::Url::parse(&device.base).ok().and_then(|url| {
        let host = url.host_str()?;
        if host.eq_ignore_ascii_case("localhost") {
            Some(std::net::Ipv4Addr::LOCALHOST)
        } else {
            host.parse::<std::net::Ipv4Addr>().ok()
        }
    });
    let urls = crate::device::scan::speech_urls_for_peer(port, peer)
        .ok_or_else(|| DeviceError::new("未能确定本机局域网地址，请检查服务所在主机的网络接口"))?;

    let storage = identity.storage_base_path.trim_matches('/');
    let mut candidates = vec![format!("/files{PERSONAL_ASSISTANT_CONFIG_PATH}")];
    if !storage.is_empty() {
        candidates.push(format!(
            "/files/{storage}/data/personal_assistant/config.json"
        ));
    }
    candidates.push(format!("/files{LEGACY_PERSONAL_ASSISTANT_CONFIG_PATH}"));
    if !storage.is_empty() {
        candidates.push(format!("/files/{storage}/reply_viewer/config.json"));
    }
    candidates.dedup();
    let mut raw = None;
    for candidate in &candidates {
        raw = read_optional_device_text(&device, candidate).await?;
        if raw.is_some() {
            break;
        }
    }

    let config_existed = raw.is_some();
    let mut config = match raw {
        Some(text) if !text.trim().is_empty() => {
            let value: Value = serde_json::from_str(&text).map_err(|error| {
                DeviceError::new(format!("设备个人助手配置不是有效 JSON：{error}"))
            })?;
            value
                .as_object()
                .cloned()
                .ok_or_else(|| DeviceError::new("设备个人助手配置必须是 JSON 对象"))?
        }
        Some(_) => {
            return Err(DeviceError::new("设备个人助手配置为空，拒绝覆盖"));
        }
        None => serde_json::Map::new(),
    };

    let mut changed = false;
    if config.get("tts_url").and_then(Value::as_str) != Some(urls.tts_url.as_str()) {
        config.insert("tts_url".into(), Value::String(urls.tts_url.clone()));
        changed = true;
    }
    if config.get("tts_resolve_url").and_then(Value::as_str) != Some(urls.resolve_url.as_str()) {
        config.insert(
            "tts_resolve_url".into(),
            Value::String(urls.resolve_url.clone()),
        );
        changed = true;
    }

    if changed {
        let bytes = serde_json::to_vec(&Value::Object(config))
            .map_err(|error| DeviceError::new(format!("序列化设备配置失败：{error}")))?;
        device
            .ensure_parent_directory(PERSONAL_ASSISTANT_CONFIG_PATH)
            .await?;
        device
            .upload_file(PERSONAL_ASSISTANT_CONFIG_PATH, &bytes)
            .await?;
        logging::log(
            "INFO",
            &format!(
                "设备个人助手 TTS 地址已自动配置：device={} tts_url={}",
                device.base, urls.tts_url
            ),
        );
    }

    Ok(json!({
        "ok": true,
        "device_url": device.base,
        "firmware_version": identity.firmware_version,
        "storage_base_path": identity.storage_base_path,
        "config_path": PERSONAL_ASSISTANT_CONFIG_PATH,
        "config_existed": config_existed,
        "config_updated": changed,
        "tts_url": urls.tts_url,
        "tts_resolve_url": urls.resolve_url,
        "message": if changed {
            "已写入设备个人助手配置，设备会周期性重新加载 TTS 地址"
        } else {
            "设备 TTS 地址已指向当前服务，无需更新"
        },
    }))
}

// ---------------------------------------------------------------------------
// Device data backup
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupJob {
    pub id: String,
    pub device_url: String,
    pub status: String,
    pub phase: String,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub error: Option<String>,
    pub current_path: Option<String>,
    pub directories: usize,
    pub files_downloaded: usize,
    pub bytes_downloaded: u64,
    pub skipped: usize,
    pub archive_bytes: Option<u64>,
    pub file_count: Option<usize>,
    pub directory_count: Option<usize>,
    pub total_bytes: Option<u64>,
    pub skipped_count: Option<usize>,
}

impl BackupJob {
    fn new_running(id: String, device_url: String, started_at: u64) -> Self {
        Self {
            id,
            device_url,
            status: "running".into(),
            phase: "listing".into(),
            started_at,
            finished_at: None,
            error: None,
            current_path: None,
            directories: 0,
            files_downloaded: 0,
            bytes_downloaded: 0,
            skipped: 0,
            archive_bytes: None,
            file_count: None,
            directory_count: None,
            total_bytes: None,
            skipped_count: None,
        }
    }
}

pub struct DeviceManager {
    backups_dir: PathBuf,
    mcp_dir: PathBuf,
    jobs: Mutex<HashMap<String, BackupJob>>,
    config_lock: Mutex<()>,
}

impl DeviceManager {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            backups_dir: data_dir.join("backups"),
            mcp_dir: data_dir.join("mcp"),
            jobs: Mutex::new(HashMap::new()),
            config_lock: Mutex::new(()),
        }
    }

    fn mcp_configs_path(&self) -> PathBuf {
        self.mcp_dir.join("configs.json")
    }

    fn load_mcp_configs_locked(&self) -> Vec<McpConfig> {
        let configs = match std::fs::read(self.mcp_configs_path()) {
            Ok(bytes) => match serde_json::from_slice::<McpConfigFile>(&bytes) {
                Ok(file) => file.configs,
                Err(error) => {
                    logging::log("WARN", &format!("读取 MCP 配置失败，使用内置预设：{error}"));
                    Vec::new()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                logging::log("WARN", &format!("读取 MCP 配置失败，使用内置预设：{error}"));
                Vec::new()
            }
        };
        let mut builtin_ithot = None;
        let mut builtin_assistant = None;
        let mut builtin_coding = None;
        let mut others = Vec::new();
        for mut config in configs {
            if config.id == ITHOT_CONFIG_ID {
                config.builtin = true;
                builtin_ithot = Some(config);
            } else if config.id == ASSISTANT_CONFIG_ID {
                config.builtin = true;
                builtin_assistant = Some(config);
            } else if config.id == CODING_CONFIG_ID {
                config.builtin = true;
                builtin_coding = Some(config);
            } else {
                config.builtin = false;
                others.push(config);
            }
        }
        let mut ordered = Vec::with_capacity(others.len() + 3);
        ordered.push(builtin_ithot.unwrap_or_else(ithot_mcp_config));
        ordered.push(builtin_assistant.unwrap_or_else(assistant_mcp_config));
        ordered.push(builtin_coding.unwrap_or_else(coding_mcp_config));
        ordered.extend(others);
        ordered
    }

    fn save_mcp_configs_locked(&self, configs: &[McpConfig]) -> Result<(), String> {
        std::fs::create_dir_all(&self.mcp_dir)
            .map_err(|error| format!("创建 MCP 配置目录失败：{error}"))?;
        let file = McpConfigFile {
            schema_version: 1,
            configs: configs.to_vec(),
        };
        let mut bytes = serde_json::to_vec_pretty(&file)
            .map_err(|error| format!("序列化 MCP 配置失败：{error}"))?;
        bytes.push(b'\n');
        let target = self.mcp_configs_path();
        let tmp = self
            .mcp_dir
            .join(format!("configs.{}.tmp", temp_key("mcp")));
        std::fs::write(&tmp, bytes).map_err(|error| format!("写入 MCP 配置失败：{error}"))?;
        if let Err(error) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("保存 MCP 配置失败：{error}"));
        }
        Ok(())
    }

    pub fn list_mcp_configs(&self) -> Vec<McpConfig> {
        let _guard = self
            .config_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.load_mcp_configs_locked()
    }

    pub fn get_mcp_config(&self, id: &str) -> Option<McpConfig> {
        self.list_mcp_configs()
            .into_iter()
            .find(|config| config.id == id)
    }

    pub fn create_mcp_config(&self, input: &McpConfigInput) -> Result<McpConfig, ApiError> {
        let _guard = self
            .config_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut configs = self.load_mcp_configs_locked();
        if configs.len() >= MAX_MCP_CONFIGS {
            return Err(ApiError::new(
                409,
                format!("MCP 配置数量不能超过 {MAX_MCP_CONFIGS} 个"),
            ));
        }
        let id = match input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            Some(id) => id.to_string(),
            None => generate_mcp_config_id(input, &configs),
        };
        if configs.iter().any(|config| config.id == id) {
            return Err(ApiError::new(409, format!("MCP 配置 ID 已存在：{id}")));
        }
        let package_files = input
            .package_files
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("package_files 不能为空"))?;
        let verify_input = input.verify.clone().unwrap_or_default();
        let mut config = McpConfig {
            id,
            name: input.name.clone().unwrap_or_default(),
            skill_id: input.skill_id.clone().unwrap_or_default(),
            entry_script: input.entry_script.clone().unwrap_or_default(),
            doc_path: input
                .doc_path
                .clone()
                .filter(|path| !path.trim().is_empty())
                .unwrap_or_else(|| "SKILL.md".to_string()),
            config_path: input.config_path.clone(),
            required_modules: input
                .required_modules
                .clone()
                .unwrap_or_else(|| vec!["http".into(), "json".into(), "storage".into()]),
            package_files: package_inputs_to_files(package_files),
            verify: McpVerifyConfig {
                script: verify_input.script.unwrap_or_default(),
                args: verify_input.args.unwrap_or_else(|| json!({})),
                timeout_ms: verify_input.timeout_ms.unwrap_or(30_000),
                require_ok: verify_input.require_ok.unwrap_or(false),
                message: verify_input.message,
            },
            builtin: false,
            updated_at: now_ms(),
        };
        validate_mcp_config(&mut config).map_err(ApiError::bad_request)?;
        configs.push(config.clone());
        self.save_mcp_configs_locked(&configs)
            .map_err(|error| ApiError::new(500, error))?;
        logging::log(
            "INFO",
            &format!(
                "已创建 MCP/Skill 配置：{}（{}）",
                config.id, config.skill_id
            ),
        );
        Ok(config)
    }

    pub fn update_mcp_config(
        &self,
        id: &str,
        input: &McpConfigInput,
    ) -> Result<McpConfig, ApiError> {
        let _guard = self
            .config_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut configs = self.load_mcp_configs_locked();
        let index = configs
            .iter()
            .position(|config| config.id == id)
            .ok_or_else(|| ApiError::new(404, "MCP 配置不存在"))?;
        let mut config = configs[index].clone();
        if let Some(name) = &input.name {
            config.name = name.clone();
        }
        if let Some(skill_id) = &input.skill_id {
            config.skill_id = skill_id.clone();
        }
        if let Some(entry_script) = &input.entry_script {
            config.entry_script = entry_script.clone();
        }
        if let Some(doc_path) = &input.doc_path {
            config.doc_path = doc_path.clone();
        }
        if let Some(config_path) = &input.config_path {
            config.config_path = Some(config_path.clone());
        }
        if let Some(required_modules) = &input.required_modules {
            config.required_modules = required_modules.clone();
        }
        if let Some(package_files) = &input.package_files {
            config.package_files = package_inputs_to_files(package_files);
        }
        if let Some(verify) = &input.verify {
            if let Some(script) = &verify.script {
                config.verify.script = script.clone();
            }
            if let Some(args) = &verify.args {
                config.verify.args = args.clone();
            }
            if let Some(timeout_ms) = verify.timeout_ms {
                config.verify.timeout_ms = timeout_ms;
            }
            if let Some(require_ok) = verify.require_ok {
                config.verify.require_ok = require_ok;
            }
            if let Some(message) = &verify.message {
                config.verify.message = Some(message.clone());
            }
        }
        config.updated_at = now_ms();
        validate_mcp_config(&mut config).map_err(ApiError::bad_request)?;
        configs[index] = config.clone();
        self.save_mcp_configs_locked(&configs)
            .map_err(|error| ApiError::new(500, error))?;
        logging::log(
            "INFO",
            &format!(
                "已更新 MCP/Skill 配置：{}（{}）",
                config.id, config.skill_id
            ),
        );
        Ok(config)
    }

    pub fn delete_mcp_config(&self, id: &str) -> Result<(), ApiError> {
        let _guard = self
            .config_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut configs = self.load_mcp_configs_locked();
        let Some(index) = configs.iter().position(|config| config.id == id) else {
            return Err(ApiError::new(404, "MCP 配置不存在"));
        };
        if configs[index].builtin || is_builtin_mcp_config_id(&configs[index].id) {
            return Err(ApiError::new(400, "内置 MCP 预设不能删除"));
        }
        configs.remove(index);
        self.save_mcp_configs_locked(&configs)
            .map_err(|error| ApiError::new(500, error))?;
        logging::log("INFO", &format!("已删除 MCP/Skill 配置：{id}"));
        Ok(())
    }

    fn lock_jobs(&self) -> std::sync::MutexGuard<'_, HashMap<String, BackupJob>> {
        self.jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn archive_path(&self, id: &str) -> PathBuf {
        self.backups_dir.join(format!("{id}.zip"))
    }

    fn meta_path(&self, id: &str) -> PathBuf {
        self.backups_dir.join(format!("{id}.json"))
    }

    fn temp_dir(&self, id: &str) -> PathBuf {
        self.backups_dir.join(format!(".tmp-{id}"))
    }

    fn job_snapshot(&self, id: &str) -> Option<BackupJob> {
        self.lock_jobs().get(id).cloned()
    }

    fn set_job(&self, job: BackupJob) {
        self.lock_jobs().insert(job.id.clone(), job);
    }

    fn update_job<F: FnOnce(&mut BackupJob)>(&self, id: &str, update: F) {
        let mut jobs = self.lock_jobs();
        if let Some(job) = jobs.get_mut(id) {
            update(job);
        }
    }

    async fn persist_job(&self, job: &BackupJob) -> Result<(), String> {
        tokio::fs::create_dir_all(&self.backups_dir)
            .await
            .map_err(|error| format!("创建备份目录失败：{error}"))?;
        let mut bytes = serde_json::to_vec_pretty(job)
            .map_err(|error| format!("序列化备份信息失败：{error}"))?;
        bytes.push(b'\n');
        tokio::fs::write(self.meta_path(&job.id), bytes)
            .await
            .map_err(|error| format!("写入备份信息失败：{error}"))
    }

    fn read_persisted_job(&self, id: &str) -> Option<BackupJob> {
        if !valid_job_id(id) {
            return None;
        }
        let bytes = std::fs::read(self.meta_path(id)).ok()?;
        let job: BackupJob = serde_json::from_slice(&bytes).ok()?;
        if job.id != id {
            return None;
        }
        if job.status == "completed" && !self.archive_path(id).is_file() {
            return None;
        }
        Some(job)
    }

    pub fn get_job(&self, id: &str) -> Option<BackupJob> {
        if !valid_job_id(id) {
            return None;
        }
        if let Some(job) = self.lock_jobs().get(id).cloned() {
            return Some(job);
        }
        self.read_persisted_job(id)
    }

    pub fn list_jobs(&self) -> Vec<BackupJob> {
        let mut by_id: HashMap<String, BackupJob> = HashMap::new();
        if let Ok(read_dir) = std::fs::read_dir(&self.backups_dir) {
            for entry in read_dir.flatten() {
                let path = entry.path();
                if path.extension().and_then(|value| value.to_str()) != Some("json") {
                    continue;
                }
                let Some(id) = path.file_stem().and_then(|value| value.to_str()) else {
                    continue;
                };
                if let Some(job) = self.read_persisted_job(id) {
                    by_id.insert(job.id.clone(), job);
                }
            }
        }
        for (id, job) in self.lock_jobs().iter() {
            by_id.insert(id.clone(), job.clone());
        }
        let mut jobs: Vec<BackupJob> = by_id.into_values().collect();
        jobs.sort_by(|left, right| {
            right
                .started_at
                .cmp(&left.started_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        jobs
    }
}

struct DeviceEntry {
    path: String,
    is_dir: bool,
    size: u64,
}

#[derive(Serialize)]
struct BackupFile {
    path: String,
    backup_path: String,
    size: u64,
    sha256: String,
}

#[derive(Serialize)]
struct BackupSkipped {
    path: String,
    #[serde(rename = "type")]
    kind: &'static str,
    reason: String,
}

struct BackupSummary {
    archive_bytes: u64,
    file_count: usize,
    directory_count: usize,
    total_bytes: u64,
    skipped_count: usize,
}

pub fn start_backup(
    state: SharedState,
    device_url: &str,
    excludes: &[String],
) -> Result<BackupJob, ApiError> {
    let base = normalize_device_url(device_url).map_err(ApiError::bad_request)?;
    let mut rules: Vec<(String, String)> = vec![(
        "/data/mcp/*/credentials.json".to_string(),
        "device credentials excluded from embedded backups".to_string(),
    )];
    for config in state.device.list_mcp_configs() {
        let Some(path) = config.config_path else {
            continue;
        };
        if rules
            .iter()
            .any(|(existing, _)| existing.eq_ignore_ascii_case(&path))
        {
            continue;
        }
        rules.push((
            path,
            "MCP config excluded from embedded backups".to_string(),
        ));
    }
    for raw in excludes {
        let normalized = normalize_device_path(raw).map_err(ApiError::bad_request)?;
        if rules
            .iter()
            .any(|(existing, _)| existing.eq_ignore_ascii_case(&normalized))
        {
            continue;
        }
        rules.push((normalized, "excluded by request".to_string()));
    }

    let manager = &state.device;
    let now = now_ms();
    let base_id = format!("{}-{}", safe_host_label(&base), compact_timestamp(now));
    let job = {
        let mut jobs = manager.lock_jobs();
        if jobs.values().any(|job| job.status == "running") {
            return Err(ApiError::new(409, "已有备份任务正在进行，请等待完成后再试"));
        }
        let mut id = base_id.clone();
        let mut suffix = 2;
        while jobs.contains_key(&id)
            || manager.meta_path(&id).exists()
            || manager.archive_path(&id).exists()
            || manager.temp_dir(&id).exists()
        {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }
        let job = BackupJob::new_running(id.clone(), base.clone(), now);
        jobs.insert(id, job.clone());
        job
    };

    let state_clone = state.clone();
    let task_id = job.id.clone();
    let task_base = base.clone();
    logging::log(
        "INFO",
        &format!("开始设备数据备份 {} device={base}", job.id),
    );
    tokio::spawn(async move {
        let result = execute_backup(&state_clone, &task_id, &task_base, &rules).await;
        finish_backup(&state_clone, task_id, task_base, result).await;
    });
    Ok(job)
}

async fn finish_backup(
    state: &SharedState,
    id: String,
    base: String,
    result: Result<BackupSummary, String>,
) {
    let manager = &state.device;
    let now = now_ms();
    match result {
        Ok(summary) => {
            let mut job = manager
                .job_snapshot(&id)
                .unwrap_or_else(|| BackupJob::new_running(id.clone(), base.clone(), now));
            job.status = "completed".into();
            job.phase = "done".into();
            job.finished_at = Some(now);
            job.error = None;
            job.current_path = None;
            job.archive_bytes = Some(summary.archive_bytes);
            job.file_count = Some(summary.file_count);
            job.directory_count = Some(summary.directory_count);
            job.total_bytes = Some(summary.total_bytes);
            job.skipped_count = Some(summary.skipped_count);
            if let Err(error) = manager.persist_job(&job).await {
                logging::log("WARN", &format!("设备备份信息写入失败 {id}：{error}"));
            }
            logging::log(
                "INFO",
                &format!(
                    "设备备份完成 {id} device={base} files={} directories={} bytes={} archive_bytes={} skipped={}",
                    summary.file_count,
                    summary.directory_count,
                    summary.total_bytes,
                    summary.archive_bytes,
                    summary.skipped_count
                ),
            );
            manager.set_job(job);
        }
        Err(error) => {
            let _ = tokio::fs::remove_dir_all(manager.temp_dir(&id)).await;
            let _ = tokio::fs::remove_file(manager.archive_path(&id)).await;
            let mut part_os = manager.archive_path(&id).into_os_string();
            part_os.push(".part");
            let _ = tokio::fs::remove_file(PathBuf::from(part_os)).await;
            let mut job = manager
                .job_snapshot(&id)
                .unwrap_or_else(|| BackupJob::new_running(id.clone(), base.clone(), now));
            job.status = "failed".into();
            job.phase = "failed".into();
            job.finished_at = Some(now);
            job.error = Some(error.clone());
            job.current_path = None;
            if let Err(persist_error) = manager.persist_job(&job).await {
                logging::log(
                    "WARN",
                    &format!("设备备份失败信息写入失败 {id}：{persist_error}"),
                );
            }
            logging::log("WARN", &format!("设备备份失败 {id} device={base}：{error}"));
            manager.set_job(job);
        }
    }
}

async fn execute_backup(
    state: &SharedState,
    id: &str,
    base: &str,
    rules: &[(String, String)],
) -> Result<BackupSummary, String> {
    let manager = &state.device;
    let client = DeviceClient::new(base).map_err(|error| error.message)?;
    let temp_dir = manager.temp_dir(id);
    let files_root = temp_dir.join("files");
    tokio::fs::create_dir_all(&files_root)
        .await
        .map_err(|error| format!("创建临时备份目录失败：{error}"))?;

    let device_status = match client.get_json("/api/status").await {
        Ok(value) => Some(value),
        Err(error) => {
            logging::log(
                "WARN",
                &format!("设备备份：读取设备状态失败：{}", error.message),
            );
            None
        }
    };

    manager.update_job(id, |job| {
        job.phase = "listing".into();
        job.current_path = Some("/".into());
        job.directories = 1;
    });

    let mut pending = vec!["/".to_string()];
    let mut visited: HashSet<String> = HashSet::new();
    let mut directories: Vec<String> = vec!["/".to_string()];
    let mut files_meta: Vec<BackupFile> = Vec::new();
    let mut skipped_meta: Vec<BackupSkipped> = Vec::new();
    let mut total_bytes = 0u64;

    while let Some(directory) = pending.pop() {
        if !visited.insert(directory.clone()) {
            continue;
        }
        let entries = list_directory(&client, &directory)
            .await
            .map_err(|error| error.message)?;
        for entry in entries {
            if !entry_under_directory(&entry.path, &directory) {
                return Err(format!("设备在 {directory} 下返回了异常路径"));
            }
            if let Some((_, reason)) = rules
                .iter()
                .find(|(rule, _)| path_matches_rule(&entry.path, rule))
            {
                skipped_meta.push(BackupSkipped {
                    path: entry.path.clone(),
                    kind: if entry.is_dir { "directory" } else { "file" },
                    reason: reason.clone(),
                });
                let skipped_count = skipped_meta.len();
                manager.update_job(id, |job| job.skipped = skipped_count);
                continue;
            }
            if entry.is_dir {
                if directories.len() >= MAX_BACKUP_DIRECTORIES {
                    return Err(format!("备份目录数量超过上限（{MAX_BACKUP_DIRECTORIES}）"));
                }
                let destination_dir = safe_local_path(&files_root, &entry.path)?;
                tokio::fs::create_dir_all(&destination_dir)
                    .await
                    .map_err(|error| format!("创建备份目录失败：{error}"))?;
                directories.push(entry.path.clone());
                pending.push(entry.path.clone());
                let directory_count = directories.len();
                manager.update_job(id, |job| {
                    job.directories = directory_count;
                    job.current_path = Some(entry.path.clone());
                });
                continue;
            }
            if files_meta.len() >= MAX_BACKUP_FILES {
                return Err(format!("备份文件数量超过上限（{MAX_BACKUP_FILES}）"));
            }
            if total_bytes.saturating_add(entry.size) > MAX_BACKUP_TOTAL_BYTES {
                return Err(format!(
                    "备份数据大小超过上限（{} MiB）",
                    MAX_BACKUP_TOTAL_BYTES / (1024 * 1024)
                ));
            }
            let destination = safe_local_path(&files_root, &entry.path)?;
            manager.update_job(id, |job| {
                job.phase = "downloading".into();
                job.current_path = Some(entry.path.clone());
            });
            let (size, sha256) =
                download_backup_file(&client, &entry.path, &destination, entry.size)
                    .await
                    .map_err(|error| error.message)?;
            let relative = entry.path.trim_start_matches('/');
            files_meta.push(BackupFile {
                path: entry.path.clone(),
                backup_path: format!("files/{relative}"),
                size,
                sha256,
            });
            total_bytes += size;
            let files_count = files_meta.len();
            manager.update_job(id, |job| {
                job.files_downloaded = files_count;
                job.bytes_downloaded = total_bytes;
            });
        }
    }

    directories.sort();
    files_meta.sort_by(|left, right| left.path.cmp(&right.path));
    skipped_meta.sort_by(|left, right| left.path.cmp(&right.path));

    let manifest = json!({
        "schema_version": MANIFEST_SCHEMA,
        "created_at": iso8601_utc(now_ms()),
        "device_url": base,
        "storage_root": "/",
        "include_credentials": false,
        "exclude_paths": rules.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>(),
        "device_status": device_status,
        "directories": directories,
        "files": files_meta,
        "skipped": skipped_meta,
        "summary": {
            "file_count": files_meta.len(),
            "directory_count": directories.len(),
            "total_bytes": total_bytes,
            "skipped_count": skipped_meta.len(),
        }
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| format!("生成备份清单失败：{error}"))?;
    tokio::fs::write(temp_dir.join("manifest.json"), manifest_bytes)
        .await
        .map_err(|error| format!("写入备份清单失败：{error}"))?;

    manager.update_job(id, |job| {
        job.phase = "packaging".into();
        job.current_path = None;
    });
    let archive_path = manager.archive_path(id);
    let temp_dir_clone = temp_dir.clone();
    let archive_path_clone = archive_path.clone();
    let backup_paths: Vec<String> = files_meta
        .iter()
        .map(|file| file.backup_path.clone())
        .collect();
    let archive_bytes = tokio::task::spawn_blocking(move || {
        package_backup(&temp_dir_clone, &archive_path_clone, &backup_paths)
    })
    .await
    .map_err(|error| format!("打包备份失败：{error}"))??;

    let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    Ok(BackupSummary {
        archive_bytes,
        file_count: files_meta.len(),
        directory_count: directories.len(),
        total_bytes,
        skipped_count: skipped_meta.len(),
    })
}

fn entry_under_directory(entry: &str, directory: &str) -> bool {
    let directory = directory.trim_end_matches('/');
    if directory.is_empty() {
        return entry.starts_with('/') && entry != "/";
    }
    entry.starts_with(directory) && entry.as_bytes().get(directory.len()) == Some(&b'/')
}

async fn list_directory(
    client: &DeviceClient,
    path: &str,
) -> Result<Vec<DeviceEntry>, DeviceError> {
    let mut entries = Vec::new();
    let mut offset = 0i64;
    let mut seen = HashSet::new();
    loop {
        if !seen.insert(offset) {
            return Err(DeviceError::new(format!("设备目录列表分页循环：{path}")));
        }
        let query = format!(
            "/api/files?path={}&offset={offset}&limit=64",
            percent_encode(path, false)
        );
        let page = client.get_json(&query).await.map_err(|error| DeviceError {
            status: error.status,
            message: format!("列出设备目录 {path} 失败：{}", error.message),
        })?;
        let object = page
            .as_object()
            .ok_or_else(|| DeviceError::new(format!("设备目录 {path} 返回格式异常")))?;
        let items = object
            .get("entries")
            .and_then(Value::as_array)
            .ok_or_else(|| DeviceError::new(format!("设备目录 {path} 返回格式异常")))?;
        for entry in items {
            let Some(entry) = entry.as_object() else {
                continue;
            };
            let raw_path = entry
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| DeviceError::new(format!("设备在 {path} 下返回了无效路径")))?;
            if !raw_path.starts_with('/') {
                return Err(DeviceError::new(format!("设备在 {path} 下返回了无效路径")));
            }
            let normalized = normalize_device_path(raw_path).map_err(DeviceError::new)?;
            let is_dir = entry
                .get("is_dir")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let size = entry.get("size").and_then(Value::as_u64).unwrap_or(0);
            entries.push(DeviceEntry {
                path: normalized,
                is_dir,
                size,
            });
            if entries.len() > MAX_LIST_ENTRIES {
                return Err(DeviceError::new("设备目录条目数量超过上限"));
            }
        }
        match object.get("next_offset") {
            None | Some(Value::Null) => break,
            Some(Value::Number(number)) => {
                offset = number
                    .as_i64()
                    .ok_or_else(|| DeviceError::new("设备分页偏移无效"))?;
            }
            Some(Value::String(text)) => {
                offset = text
                    .parse::<i64>()
                    .map_err(|_| DeviceError::new("设备分页偏移无效"))?;
            }
            Some(_) => return Err(DeviceError::new("设备分页偏移无效")),
        }
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(entries)
}

fn safe_filename_part(part: &str) -> bool {
    if part.is_empty() || part == "." || part == ".." {
        return false;
    }
    if part.ends_with(' ') || part.ends_with('.') {
        return false;
    }
    if part.chars().any(|ch| {
        ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' | '/')
    }) {
        return false;
    }
    // Reject Windows reserved device names on every platform so backups stay
    // portable to the Windows host/service.
    let stem = part.split('.').next().unwrap_or(part).trim_end();
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return false;
    }
    if (upper.starts_with("COM") || upper.starts_with("LPT"))
        && upper.len() == 4
        && upper.as_bytes()[3].is_ascii_digit()
        && upper.as_bytes()[3] != b'0'
    {
        return false;
    }
    true
}

/// Validate a music file name supplied by the admin UI. Only a single plain
/// `.mp3` base name is accepted; separators, traversal, control characters
/// and reserved device names are rejected.
pub fn validate_music_filename(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("音乐文件名不能为空".into());
    }
    if raw.len() > 200 {
        return Err("音乐文件名过长（最多 200 字节）".into());
    }
    if raw.contains('/') || raw.contains('\\') {
        return Err("音乐文件名不能包含路径分隔符".into());
    }
    if raw.contains("..") || raw == "." {
        return Err("音乐文件名不能包含 '..'".into());
    }
    if raw.starts_with('.') {
        return Err("音乐文件名不能以 '.' 开头".into());
    }
    if raw
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err("音乐文件名包含非法字符".into());
    }
    let lower = raw.to_ascii_lowercase();
    if !lower.ends_with(".mp3") || raw.len() <= 4 {
        return Err("仅支持 .mp3 文件".into());
    }
    let stem = &raw[..raw.len() - 4];
    if stem.trim().is_empty() || stem.trim() != stem {
        return Err("音乐文件名无效".into());
    }
    if !safe_filename_part(raw) {
        return Err("音乐文件名无效".into());
    }
    Ok(raw.to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct MusicFile {
    pub name: String,
    pub path: String,
    pub size: u64,
}

/// `GET /api/device/music`: list `.mp3` files under the device `/music` dir
/// and include DATA partition capacity from `/api/status`.
pub async fn list_music(base: &str) -> Result<Value, DeviceError> {
    let client = DeviceClient::new(base)?;
    let entries = match list_directory(&client, MUSIC_DIRECTORY).await {
        Ok(entries) => entries,
        Err(error) if error.status == Some(404) => Vec::new(),
        Err(error) => return Err(error),
    };
    let mut files: Vec<MusicFile> = Vec::new();
    for entry in entries {
        if entry.is_dir {
            continue;
        }
        let Some(name) = entry.path.rsplit('/').next() else {
            continue;
        };
        if validate_music_filename(name).is_err() {
            continue;
        }
        files.push(MusicFile {
            name: name.to_string(),
            path: entry.path,
            size: entry.size,
        });
    }
    files.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.name.cmp(&right.name))
    });
    let status = client
        .get_json("/api/status?fresh=1")
        .await
        .unwrap_or(Value::Null);
    let disk = status.get("disk");
    let total_bytes = disk
        .and_then(|disk| disk.get("total_bytes"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let free_bytes = disk
        .and_then(|disk| disk.get("free_bytes"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Ok(json!({
        "device_url": client.base,
        "files": files,
        "total_bytes": total_bytes,
        "free_bytes": free_bytes,
    }))
}

/// Stream-upload one MP3 to `/music/<name>`. Existing same-name files are
/// rejected with status 409 unless `overwrite` is true.
pub async fn upload_music<S, E>(
    base: &str,
    name: &str,
    size: u64,
    overwrite: bool,
    stream: S,
) -> Result<Value, DeviceError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
    E: std::fmt::Display,
{
    let name =
        validate_music_filename(name).map_err(|message| DeviceError::with_status(400, message))?;
    if size == 0 {
        return Err(DeviceError::with_status(400, "文件大小必须大于 0"));
    }
    if size > MAX_MUSIC_UPLOAD_BYTES {
        return Err(DeviceError::with_status(
            413,
            format!(
                "文件超过最大上传大小（{} MiB）",
                MAX_MUSIC_UPLOAD_BYTES / (1024 * 1024)
            ),
        ));
    }
    let client = DeviceClient::new(base)?;
    client.ensure_directory(MUSIC_DIRECTORY).await?;
    let existing = match list_directory(&client, MUSIC_DIRECTORY).await {
        Ok(entries) => entries,
        Err(error) if error.status == Some(404) => Vec::new(),
        Err(error) => return Err(error),
    };
    let existing_match = existing.iter().find(|entry| {
        entry
            .path
            .rsplit('/')
            .next()
            .is_some_and(|existing_name| existing_name.eq_ignore_ascii_case(&name))
    });
    if let Some(entry) = existing_match {
        if entry.is_dir {
            return Err(DeviceError::with_status(
                409,
                format!("设备上已存在同名目录：{name}"),
            ));
        }
        if !overwrite {
            return Err(DeviceError::with_status(
                409,
                format!("设备上已存在同名文件：{name}"),
            ));
        }
    }
    let path = format!("{MUSIC_DIRECTORY}/{name}");
    if let Some(entry) = existing_match {
        client.delete_file(&entry.path).await?;
    }
    if let Err(error) = client.upload_file_stream(&path, size, stream).await {
        let _ = client.delete_file(&path).await;
        return Err(error);
    }
    Ok(json!({
        "ok": true,
        "name": name,
        "path": path,
        "size": size,
        "overwritten": existing_match.is_some(),
    }))
}

/// Delete one MP3 from `/music` (missing files are treated as idempotent).
pub async fn delete_music(base: &str, name: &str) -> Result<Value, DeviceError> {
    let name =
        validate_music_filename(name).map_err(|message| DeviceError::with_status(400, message))?;
    let client = DeviceClient::new(base)?;
    let path = format!("{MUSIC_DIRECTORY}/{name}");
    client.delete_file(&path).await?;
    Ok(json!({ "ok": true, "name": name, "path": path }))
}

/// Validate a GIF upload file name supplied by the admin UI. Only a single
/// plain `.gif` base name is accepted.
pub fn validate_gif_filename(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("GIF 文件名不能为空".into());
    }
    if raw.len() > 200 {
        return Err("GIF 文件名过长（最多 200 字节）".into());
    }
    if raw.contains('/') || raw.contains('\\') {
        return Err("GIF 文件名不能包含路径分隔符".into());
    }
    if raw.contains("..") || raw == "." {
        return Err("GIF 文件名不能包含 '..'".into());
    }
    if raw.starts_with('.') {
        return Err("GIF 文件名不能以 '.' 开头".into());
    }
    if raw
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err("GIF 文件名包含非法字符".into());
    }
    let lower = raw.to_ascii_lowercase();
    if !lower.ends_with(".gif") || raw.len() <= 4 {
        return Err("仅支持 .gif 文件".into());
    }
    let stem = &raw[..raw.len() - 4];
    if stem.trim().is_empty() || stem.trim() != stem {
        return Err("GIF 文件名无效".into());
    }
    if !safe_filename_part(raw) {
        return Err("GIF 文件名无效".into());
    }
    Ok(raw.to_string())
}

fn validate_gif_package(raw: &str) -> Option<String> {
    let package = raw.trim();
    if package.is_empty() || package.len() > 80 {
        return None;
    }
    if !package
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
    {
        return None;
    }
    Some(package.to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct GifInfo {
    pub package: String,
    pub source_name: String,
    pub source_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
    pub duration_ms: u64,
    pub size: u64,
}

async fn active_gif_info(client: &DeviceClient) -> Result<Option<GifInfo>, DeviceError> {
    let (status, marker) = client.get_text("/files/gif/active").await?;
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err(DeviceError::with_status(
            status,
            format!("读取设备动图标记失败：HTTP {status}"),
        ));
    }
    let Some(package) = validate_gif_package(&marker) else {
        return Ok(None);
    };
    let manifest_path = format!("/files/gif/{package}/manifest.json");
    let (status, manifest_text) = client.get_text(&manifest_path).await?;
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err(DeviceError::with_status(
            status,
            format!("读取设备动图清单失败：HTTP {status}"),
        ));
    }
    let Ok(manifest) = gif::parse_manifest(manifest_text.as_bytes()) else {
        return Ok(None);
    };
    if manifest.package != package {
        return Ok(None);
    }
    let directory = format!("{GIF_DIRECTORY}/{package}");
    let entries = match list_directory(client, &directory).await {
        Ok(entries) => entries,
        Err(error) if error.status == Some(404) => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut sizes = HashMap::new();
    for entry in &entries {
        if entry.is_dir {
            continue;
        }
        if let Some(name) = entry.path.rsplit('/').next() {
            sizes.insert(name.to_string(), entry.size);
        }
    }
    let mut size = manifest_text.len() as u64;
    for frame in &manifest.frames {
        let Some(frame_size) = sizes.get(&frame.file) else {
            return Ok(None);
        };
        if *frame_size == 0 {
            return Ok(None);
        }
        size = size.saturating_add(*frame_size);
    }
    Ok(Some(GifInfo {
        package,
        source_name: manifest.source_name,
        source_bytes: manifest.source_bytes,
        width: manifest.width,
        height: manifest.height,
        frame_count: manifest.frame_count,
        duration_ms: manifest.duration_ms,
        size,
    }))
}

/// `GET /api/device/gif`: current active GIF metadata plus device capacity.
pub async fn list_gif(base: &str) -> Result<Value, DeviceError> {
    let client = DeviceClient::new(base)?;
    let gif = active_gif_info(&client).await?;
    let status = client
        .get_json("/api/status?fresh=1")
        .await
        .unwrap_or(Value::Null);
    let disk = status.get("disk");
    let total_bytes = disk
        .and_then(|disk| disk.get("total_bytes"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let free_bytes = disk
        .and_then(|disk| disk.get("free_bytes"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Ok(json!({
        "device_url": client.base,
        "gif": gif,
        "total_bytes": total_bytes,
        "free_bytes": free_bytes,
    }))
}

/// Convert and upload one GIF. The original GIF stays in memory for this
/// request only; the device receives JPEG frames plus a manifest and an active
/// marker. Replacing keeps the old package active until the new marker is
/// written, and only then cleans up older packages.
pub async fn upload_gif(
    base: &str,
    name: &str,
    size: u64,
    overwrite: bool,
    source: Vec<u8>,
) -> Result<Value, DeviceError> {
    let name =
        validate_gif_filename(name).map_err(|message| DeviceError::with_status(400, message))?;
    if size == 0 {
        return Err(DeviceError::with_status(400, "文件大小必须大于 0"));
    }
    if size > gif::MAX_GIF_UPLOAD_BYTES {
        return Err(DeviceError::with_status(
            413,
            format!(
                "GIF 文件超过最大上传大小（{} MiB）",
                gif::MAX_GIF_UPLOAD_BYTES / (1024 * 1024)
            ),
        ));
    }
    if source.len() as u64 != size {
        return Err(DeviceError::with_status(
            400,
            format!(
                "上传数据大小与声明不一致：收到 {} 字节，预期 {size} 字节",
                source.len()
            ),
        ));
    }
    let client = DeviceClient::new(base)?;
    let existing = active_gif_info(&client).await?;
    if existing.is_some() && !overwrite {
        return Err(DeviceError::with_status(
            409,
            "设备上已存在动图，请确认替换后再上传",
        ));
    }
    let package = temp_key("gif_");
    let convert_name = name.clone();
    let convert_package = package.clone();
    let converted = tokio::task::spawn_blocking(move || {
        gif::convert_gif(&source, &convert_name, &convert_package)
    })
    .await
    .map_err(|error| DeviceError::new(format!("GIF 转换失败：{error}")))?
    .map_err(|error| DeviceError::with_status(error.status, error.message))?;

    let directory = format!("{GIF_DIRECTORY}/{package}");
    let upload_result: Result<(), DeviceError> = async {
        client.ensure_directory(&directory).await?;
        for frame in &converted.frames {
            let path = format!("{directory}/{}", frame.file);
            client.upload_file(&path, &frame.bytes).await?;
        }
        client
            .upload_file(&format!("{directory}/manifest.json"), &converted.manifest)
            .await?;
        Ok(())
    }
    .await;
    if let Err(error) = upload_result {
        let _ = client.delete_directory(&directory).await;
        return Err(error);
    }
    if let Err(error) = client
        .upload_file(GIF_ACTIVE_MARKER, package.as_bytes())
        .await
    {
        let _ = client.delete_directory(&directory).await;
        return Err(error);
    }
    if let Ok(entries) = list_directory(&client, GIF_DIRECTORY).await {
        for entry in entries {
            if entry.is_dir && entry.path != directory {
                let _ = client.delete_directory(&entry.path).await;
            }
        }
    }
    Ok(json!({
        "ok": true,
        "package": package,
        "name": name,
        "path": directory,
        "source_bytes": size,
        "width": converted.width,
        "height": converted.height,
        "frame_count": converted.frame_count,
        "duration_ms": converted.duration_ms,
        "size": converted.total_bytes,
        "overwritten": existing.is_some(),
    }))
}

/// Delete the active GIF and all frame packages from `/gif`.
pub async fn delete_gif(base: &str) -> Result<Value, DeviceError> {
    let client = DeviceClient::new(base)?;
    client.delete_directory(GIF_DIRECTORY).await?;
    Ok(json!({ "ok": true, "path": GIF_DIRECTORY }))
}

fn safe_local_path(files_root: &Path, device_path: &str) -> Result<PathBuf, String> {
    let relative = device_path
        .strip_prefix('/')
        .ok_or_else(|| format!("设备路径无效：{device_path}"))?;
    if relative.is_empty() {
        return Err(format!("设备路径无效：{device_path}"));
    }
    let mut target = files_root.to_path_buf();
    for part in relative.split('/') {
        if !safe_filename_part(part) {
            return Err(format!("设备路径包含不安全的文件名：{device_path}"));
        }
        target.push(part);
    }
    if !target.starts_with(files_root) {
        return Err(format!("设备路径越界：{device_path}"));
    }
    Ok(target)
}

async fn download_attempt(
    client: &DeviceClient,
    url: &str,
    temp_path: &Path,
    expected_size: u64,
) -> Result<(u64, String), DeviceError> {
    let mut response = client
        .send(Method::GET, url, RequestBody::Empty, DOWNLOAD_TIMEOUT)
        .await?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(DeviceError::with_status(
            status,
            format!("下载设备文件失败：HTTP {status}"),
        ));
    }
    let mut file = tokio::fs::File::create(temp_path)
        .await
        .map_err(|error| DeviceError::new(format!("写入备份文件失败：{error}")))?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(DeviceClient::request_error)?
    {
        total += chunk.len() as u64;
        if total > expected_size {
            return Err(DeviceError::new("设备文件在下载期间大小发生变化"));
        }
        file.write_all(&chunk)
            .await
            .map_err(|error| DeviceError::new(format!("写入备份文件失败：{error}")))?;
        hasher.update(&chunk);
    }
    file.flush()
        .await
        .map_err(|error| DeviceError::new(format!("写入备份文件失败：{error}")))?;
    drop(file);
    if total != expected_size {
        return Err(DeviceError::new(format!(
            "设备文件在下载期间大小发生变化（列表 {expected_size} 字节，实际 {total} 字节）"
        )));
    }
    Ok((total, hex_digest(&hasher.finalize())))
}

async fn download_backup_file(
    client: &DeviceClient,
    path: &str,
    destination: &Path,
    expected_size: u64,
) -> Result<(u64, String), DeviceError> {
    if let Some(parent) = destination.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| DeviceError::new(format!("创建备份目录失败：{error}")))?;
    }
    let mut part_os = destination.as_os_str().to_os_string();
    part_os.push(".part");
    let temp_path = PathBuf::from(part_os);
    let url = format!("/files{}", percent_encode(path, true));
    let mut last_error: Option<DeviceError> = None;
    for attempt in 0..DOWNLOAD_ATTEMPTS {
        let _ = tokio::fs::remove_file(&temp_path).await;
        match download_attempt(client, &url, &temp_path, expected_size).await {
            Ok(result) => {
                if let Err(error) = tokio::fs::rename(&temp_path, destination).await {
                    let _ = tokio::fs::remove_file(&temp_path).await;
                    return Err(DeviceError::new(format!("保存备份文件失败：{error}")));
                }
                return Ok(result);
            }
            Err(error) => {
                let _ = tokio::fs::remove_file(&temp_path).await;
                if error.status == Some(400) || error.status == Some(404) {
                    return Err(error);
                }
                last_error = Some(error);
                if attempt + 1 < DOWNLOAD_ATTEMPTS {
                    tokio::time::sleep(Duration::from_millis(500 * (attempt as u64 + 1))).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| DeviceError::new(format!("下载设备文件失败：{path}"))))
}

fn package_backup(
    temp_dir: &Path,
    archive_path: &Path,
    backup_paths: &[String],
) -> Result<u64, String> {
    let mut part_os = archive_path.as_os_str().to_os_string();
    part_os.push(".part");
    let part_path = PathBuf::from(part_os);
    let _ = std::fs::remove_file(&part_path);
    let result = (|| -> Result<u64, String> {
        let file = std::fs::File::create(&part_path)
            .map_err(|error| format!("创建备份压缩包失败：{error}"))?;
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for backup_path in backup_paths {
            writer
                .start_file(backup_path.clone(), options)
                .map_err(|error| format!("写入备份压缩包失败：{error}"))?;
            let mut source = std::fs::File::open(temp_dir.join(backup_path))
                .map_err(|error| format!("读取备份文件失败：{error}"))?;
            std::io::copy(&mut source, &mut writer)
                .map_err(|error| format!("写入备份压缩包失败：{error}"))?;
        }
        writer
            .start_file("manifest.json", options)
            .map_err(|error| format!("写入备份压缩包失败：{error}"))?;
        let mut manifest = std::fs::File::open(temp_dir.join("manifest.json"))
            .map_err(|error| format!("读取备份清单失败：{error}"))?;
        std::io::copy(&mut manifest, &mut writer)
            .map_err(|error| format!("写入备份压缩包失败：{error}"))?;
        let file = writer
            .finish()
            .map_err(|error| format!("完成备份压缩包失败：{error}"))?;
        drop(file);
        let size = std::fs::metadata(&part_path)
            .map_err(|error| format!("读取备份压缩包大小失败：{error}"))?
            .len();
        std::fs::rename(&part_path, archive_path)
            .map_err(|error| format!("保存备份压缩包失败：{error}"))?;
        Ok(size)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part_path);
    }
    result
}

pub async fn delete_backup(state: &SharedState, id: &str) -> Result<(), ApiError> {
    let manager = &state.device;
    if !valid_job_id(id) {
        return Err(ApiError::new(404, "备份不存在"));
    }
    {
        let jobs = manager.lock_jobs();
        if jobs.get(id).is_some_and(|job| job.status == "running") {
            return Err(ApiError::new(409, "备份任务正在进行，无法删除"));
        }
    }
    let meta = manager.meta_path(id);
    let archive = manager.archive_path(id);
    let temp = manager.temp_dir(id);
    if !meta.exists() && !archive.exists() && !temp.exists() {
        return Err(ApiError::new(404, "备份不存在"));
    }
    if temp.exists() {
        let _ = tokio::fs::remove_dir_all(&temp).await;
    }
    if archive.exists() {
        tokio::fs::remove_file(&archive)
            .await
            .map_err(|error| ApiError::new(500, format!("删除备份失败：{error}")))?;
    }
    if meta.exists() {
        tokio::fs::remove_file(&meta)
            .await
            .map_err(|error| ApiError::new(500, format!("删除备份失败：{error}")))?;
    }
    manager.lock_jobs().remove(id);
    logging::log("INFO", &format!("已删除设备备份 {id}"));
    Ok(())
}

pub async fn download_backup(state: &SharedState, id: &str) -> Result<Response, ApiError> {
    if !valid_job_id(id) {
        return Err(ApiError::new(404, "备份不存在"));
    }
    let job = state
        .device
        .get_job(id)
        .ok_or_else(|| ApiError::new(404, "备份不存在"))?;
    if job.status != "completed" {
        return Err(ApiError::new(409, "备份尚未完成"));
    }
    let archive = state.device.archive_path(id);
    let file = tokio::fs::File::open(&archive)
        .await
        .map_err(|_| ApiError::new(404, "备份文件不存在"))?;
    let total_len = file.metadata().await.ok().map(|meta| meta.len());
    let stream = futures_util::stream::unfold(
        (file, vec![0u8; 64 * 1024]),
        |(mut file, mut buffer)| async move {
            match file.read(&mut buffer).await {
                Ok(0) => None,
                Ok(read) => {
                    let chunk = bytes::Bytes::copy_from_slice(&buffer[..read]);
                    Some((Ok::<_, std::io::Error>(chunk), (file, buffer)))
                }
                Err(error) => Some((Err(error), (file, buffer))),
            }
        },
    );
    let mut response = Response::new(Body::from_stream(stream));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    if let Some(len) = total_len
        && let Ok(value) = HeaderValue::from_str(&len.to_string())
    {
        headers.insert(header::CONTENT_LENGTH, value);
    }
    if let Ok(disposition) =
        HeaderValue::from_str(&format!("attachment; filename=\"device-backup-{id}.zip\""))
    {
        headers.insert(header::CONTENT_DISPOSITION, disposition);
    }
    Ok(response)
}

/// Convenience wrapper for admin JSON extraction errors.
pub fn json_payload<T>(
    payload: Result<Json<T>, axum::extract::rejection::JsonRejection>,
) -> Result<T, ApiError> {
    payload
        .map(|Json(value)| value)
        .map_err(crate::api::json_rejection)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_url_normalization_drops_path_and_hash() {
        assert_eq!(
            normalize_device_url("http://192.0.2.10/#status").unwrap(),
            "http://192.0.2.10"
        );
        assert_eq!(
            normalize_device_url(" https://example.test:8443/x?y=1 ").unwrap(),
            "https://example.test:8443"
        );
        assert!(normalize_device_url("").is_err());
        assert!(normalize_device_url("ftp://example.test").is_err());
        assert!(normalize_device_url("http://user:pass@example.test").is_err());
    }

    #[test]
    fn device_path_normalization_and_rule_matching() {
        assert_eq!(
            normalize_device_path("/agent/transcript/").unwrap(),
            "/agent/transcript"
        );
        assert_eq!(
            normalize_device_path("\\data\\mcp\\custom_mcp\\credentials.json").unwrap(),
            "/data/mcp/custom_mcp/credentials.json"
        );
        assert_eq!(
            normalize_device_path("\\custom_mcp\\config.json").unwrap(),
            "/custom_mcp/config.json"
        );
        assert!(normalize_device_path("/a/../b").is_err());
        assert!(normalize_device_path("  ").is_err());
        assert!(path_matches_rule(
            "/data/mcp/custom_mcp/credentials.json",
            "/data/mcp/*/credentials.json"
        ));
        assert!(path_matches_rule(
            "/Data/MCP/Other/CREDENTIALS.JSON",
            "/data/mcp/*/credentials.json"
        ));
        assert!(!path_matches_rule(
            "/data/mcp/custom_mcp/config.json",
            "/data/mcp/*/credentials.json"
        ));
        assert!(!path_matches_rule(
            "/data/mcp/nested/custom_mcp/credentials.json",
            "/data/mcp/*/credentials.json"
        ));
        assert!(path_matches_rule(
            "/Agent/Transcript/log.txt",
            "/agent/transcript"
        ));
        assert!(!path_matches_rule(
            "/agent/transcript2/log.txt",
            "/agent/transcript"
        ));
    }

    #[test]
    fn mcp_configs_keep_builtin_presets_and_custom_configs() {
        let dir = std::env::temp_dir().join(format!("esp-claw-mcp-test-{}", temp_key("cfg")));
        let mcp_dir = dir.join("mcp");
        std::fs::create_dir_all(&mcp_dir).unwrap();
        let file = json!({
            "schema_version": 1,
            "configs": [{
                "id": "custom_mcp",
                "name": "Custom MCP",
                "skill_id": "custom_skill",
                "entry_script": "scripts/main.lua",
                "doc_path": "SKILL.md",
                "config_path": "/custom_mcp/config.json",
                "builtin": true
            }]
        });
        std::fs::write(
            mcp_dir.join("configs.json"),
            serde_json::to_vec(&file).unwrap(),
        )
        .unwrap();
        let manager = DeviceManager::new(&dir);
        let configs = manager.list_mcp_configs();
        assert_eq!(configs.len(), 4);
        assert_eq!(configs[0].id, ITHOT_CONFIG_ID);
        assert!(configs[0].builtin);
        assert_eq!(configs[1].id, ASSISTANT_CONFIG_ID);
        assert!(configs[1].builtin);
        assert_eq!(configs[2].id, CODING_CONFIG_ID);
        assert!(configs[2].builtin);
        assert_eq!(configs[3].id, "custom_mcp");
        assert!(!configs[3].builtin);
        assert_eq!(configs[0].config_path, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn device_storage_base_uses_status_root() {
        assert_eq!(
            storage_base_from_status(&json!({ "storage_base_path": "/sdcard" })),
            "/sdcard"
        );
        assert_eq!(
            storage_base_from_status(&json!({ "storage_base_path": "/fatfs/" })),
            "/fatfs"
        );
        assert_eq!(storage_base_from_status(&json!({})), "/fatfs");
        assert_eq!(
            storage_base_from_status(&json!({ "storage_base_path": "sdcard" })),
            "/fatfs"
        );
    }

    #[test]
    fn verify_script_path_resolves_against_storage_root() {
        let mut config = McpConfig {
            id: "demo".into(),
            name: "Demo".into(),
            skill_id: "demo_skill".into(),
            entry_script: "scripts/main.lua".into(),
            doc_path: "SKILL.md".into(),
            config_path: None,
            required_modules: Vec::new(),
            package_files: Vec::new(),
            verify: McpVerifyConfig::default(),
            builtin: false,
            updated_at: 0,
        };
        config.verify.script = "scripts/check.lua".into();
        assert_eq!(
            resolve_verify_script_path(&config, "/sdcard"),
            "/sdcard/skills/demo_skill/scripts/check.lua"
        );
        config.verify.script = "/fatfs/scripts/check.lua".into();
        assert_eq!(
            resolve_verify_script_path(&config, "/sdcard"),
            "/sdcard/scripts/check.lua"
        );
        assert_eq!(
            resolve_verify_script_path(&config, "/fatfs"),
            "/fatfs/scripts/check.lua"
        );
        config.verify.script = "/sdcard/skills/demo_skill/check.lua".into();
        assert_eq!(
            resolve_verify_script_path(&config, "/sdcard"),
            "/sdcard/skills/demo_skill/check.lua"
        );
        config.verify.script = "/scripts/check.lua".into();
        assert_eq!(
            resolve_verify_script_path(&config, "/sdcard"),
            "/sdcard/scripts/check.lua"
        );
    }

    #[test]
    fn time_formatting_is_utc_iso() {
        assert_eq!(iso8601_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(compact_timestamp(0), "19700101-000000");
        assert_eq!(iso8601_utc(1_700_000_000_000), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn safe_local_path_rejects_traversal_and_invalid_parts() {
        let root = Path::new("backup-root");
        assert!(safe_local_path(root, "/skills/a.lua").is_ok());
        assert!(safe_local_path(root, "/a/../b").is_err());
        assert!(safe_local_path(root, "/").is_err());
        assert!(safe_local_path(root, "/bad:name").is_err());
    }

    #[test]
    fn music_filenames_are_strictly_validated() {
        for good in ["song.mp3", "Song.MP3", "中文 歌.mp3", "a-b_c.1.mp3"] {
            assert_eq!(validate_music_filename(good).unwrap(), good);
        }
        for bad in [
            "",
            "song.wav",
            "song.mp3.txt",
            ".mp3",
            ".hidden.mp3",
            "../a.mp3",
            "a/b.mp3",
            "a\\b.mp3",
            "a..b.mp3",
            "bad?.mp3",
            "bad:name.mp3",
            " bad.mp3",
            "bad .mp3",
            "CON.mp3",
            "..mp3",
            "lonely",
        ] {
            assert!(
                validate_music_filename(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn job_ids_are_restricted() {
        assert!(valid_job_id("device-20261228-120000"));
        assert!(valid_job_id("device-20261228-120000-2"));
        assert!(!valid_job_id("../escape"));
        assert!(!valid_job_id(".tmp-x"));
        assert!(!valid_job_id("a/b"));
        assert!(!valid_job_id(""));
    }
}
