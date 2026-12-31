//! Configuration constants, legacy environment compatibility and path helpers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Edge TTS default voice used when nothing else is configured.
pub const DEFAULT_VOICE: &str = "zh-CN-XiaoxiaoNeural";
/// Legacy Kokoro default voice that must be forwarded to the configured default.
pub const LEGACY_KOKORO_DEFAULT_VOICE: &str = "zf_001";
/// Legacy voice aliases that resolve to the configured default voice.
pub const LEGACY_VOICE_ALIASES: &[&str] = &["zh_CN-huayan-medium"];

/// Logical engine identifiers.
pub const ENGINE_MILI: &str = "mili";
pub const ENGINE_EDGE: &str = "edge";
/// Default logical engine.
pub const DEFAULT_ENGINE: &str = ENGINE_MILI;
/// Engines accepted by the request validation and settings API.
pub const AVAILABLE_ENGINES: &[&str] = &[ENGINE_MILI, ENGINE_EDGE];

/// Mili Mandarin voices bundled with the service.
pub const MILI_VOICES: &[&str] = &["suqing", "linxi", "luchuan"];
/// Default Mili voice.
pub const DEFAULT_MILI_VOICE: &str = "suqing";

pub const EDGE_SAMPLE_RATE: u32 = 24000;
pub const EDGE_MIN_RATE_PERCENT: i32 = -50;
pub const EDGE_MAX_RATE_PERCENT: i32 = 100;

pub const MIN_MAX_CHARS: u32 = 20;
pub const MAX_MAX_CHARS: u32 = 2000;
pub const LABEL_MAX_CHARS: usize = 80;
pub const MAX_RAW_INPUT_BYTES: usize = 32 * 1024;
pub const MAX_LABEL_BYTES: usize = 1024;
pub const MIN_SPEED: f64 = 0.5;
pub const MAX_SPEED: f64 = 2.0;
pub const DEFAULT_SPEED: f64 = 1.0;
pub const MIN_EDGE_PITCH_HZ: i32 = -100;
pub const MAX_EDGE_PITCH_HZ: i32 = 100;
pub const DEFAULT_EDGE_PITCH_HZ: i32 = 0;
pub const MIN_EDGE_VOLUME_PERCENT: i32 = -100;
pub const MAX_EDGE_VOLUME_PERCENT: i32 = 100;
pub const DEFAULT_EDGE_VOLUME_PERCENT: i32 = 0;
pub const DEFAULT_SUMMARY_STRATEGY: &str = "truncate";
pub const DEFAULT_RESPONSE_FORMAT: &str = "wav";
pub const SILENCE_PEAK: f32 = 1e-4;

pub const DEFAULT_MAX_CHARS: u32 = 300;
pub const MIN_SEGMENT_CHARS: u32 = 20;
pub const MAX_SEGMENT_CHARS: u32 = 300;
pub const DEFAULT_SEGMENT_CHARS: u32 = 55;
pub const MIN_FIRST_SEGMENT_CHARS: u32 = 10;
pub const MAX_FIRST_SEGMENT_CHARS: u32 = 300;
pub const DEFAULT_FIRST_SEGMENT_CHARS: u32 = 30;
pub const MIN_EDGE_CONCURRENCY: u32 = 1;
pub const MAX_EDGE_CONCURRENCY: u32 = 8;
pub const DEFAULT_EDGE_CONCURRENCY: u32 = 3;
pub const MIN_MILI_CONCURRENCY: u32 = 1;
pub const MAX_MILI_CONCURRENCY: u32 = 8;
pub const DEFAULT_MILI_CONCURRENCY: u32 = 1;
pub const MIN_CACHE_TTL_S: u64 = 5;
pub const MAX_CACHE_TTL_S: u64 = 3600;
pub const DEFAULT_CACHE_TTL_S: u64 = 120;
pub const MIN_CACHE_MAX_BYTES: u64 = 1024 * 1024;
pub const MAX_CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024;
pub const DEFAULT_CACHE_MAX_BYTES: u64 = 32 * 1024 * 1024;
pub const MIN_REQUESTS_MAX_COUNT: u64 = 10;
pub const MAX_REQUESTS_MAX_COUNT: u64 = 10000;
pub const DEFAULT_REQUESTS_MAX_COUNT: u64 = 100;
pub const MIN_REQUESTS_MAX_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_REQUESTS_MAX_BYTES: u64 = 4096 * 1024 * 1024;
pub const DEFAULT_REQUESTS_MAX_BYTES: u64 = 64 * 1024 * 1024;
pub const MIN_PERSISTENT_CACHE_TTL_S: u64 = 60;
pub const MAX_PERSISTENT_CACHE_TTL_S: u64 = 365 * 24 * 3600;
pub const DEFAULT_PERSISTENT_CACHE_TTL_S: u64 = 7 * 24 * 3600;
pub const MIN_PERSISTENT_CACHE_MAX_BYTES: u64 = 1024 * 1024;
pub const MAX_PERSISTENT_CACHE_MAX_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub const DEFAULT_PERSISTENT_CACHE_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Default LAN listen port.
pub const DEFAULT_PORT: u16 = 5000;
/// Request body limit for the speech endpoint (larger than the 32 KiB input
/// limit so oversized inputs receive the legacy JSON error instead of a bare
/// body-limit response).
pub const MAX_REQUEST_BODY_BYTES: usize = 256 * 1024;

pub const SETTING_DEFAULT_ENGINE: &str = "tts.default_engine";
pub const SETTING_DEFAULT_VOICE: &str = "tts.default_voice";
pub const SETTING_MILI_DEFAULT_VOICE: &str = "tts.mili_default_voice";
pub const SETTING_MILI_CONCURRENCY: &str = "tts.mili_concurrency";
pub const SETTING_MILI_DEFAULT_SPEED: &str = "tts.mili_default_speed";
pub const SETTING_EDGE_DEFAULT_SPEED: &str = "tts.edge_default_speed";
pub const SETTING_EDGE_PITCH_HZ: &str = "tts.edge_pitch_hz";
pub const SETTING_EDGE_VOLUME_PERCENT: &str = "tts.edge_volume_percent";
pub const SETTING_DEFAULT_MAX_CHARS: &str = "tts.default_max_chars";
pub const SETTING_DEFAULT_SUMMARY_STRATEGY: &str = "tts.default_summary_strategy";
pub const SETTING_DEFAULT_RESPONSE_FORMAT: &str = "tts.default_response_format";
pub const SETTING_FIRST_SEGMENT_CHARS: &str = "tts.first_segment_chars";
pub const SETTING_SEGMENT_CHARS: &str = "tts.segment_chars";
pub const SETTING_EDGE_CONCURRENCY: &str = "tts.edge_concurrency";
pub const SETTING_CACHE_TTL_S: &str = "tts.cache_ttl_s";
pub const SETTING_CACHE_MAX_BYTES: &str = "tts.cache_max_bytes";
pub const SETTING_REQUESTS_MAX_COUNT: &str = "tts.requests_max_count";
pub const SETTING_REQUESTS_MAX_BYTES: &str = "tts.requests_max_bytes";
pub const SETTING_PERSISTENT_CACHE_ENABLED: &str = "tts.persistent_cache_enabled";
pub const SETTING_PERSISTENT_CACHE_TTL_S: &str = "tts.persistent_cache_ttl_s";
pub const SETTING_PERSISTENT_CACHE_MAX_BYTES: &str = "tts.persistent_cache_max_bytes";
pub const SETTING_CODING_ENABLED: &str = "coding.enabled";
pub const SETTING_CODING_OPENCODE_URL: &str = "coding.opencode_url";
pub const SETTING_CODING_PROJECT_DIR: &str = "coding.project_dir";

/// Default loopback OpenCode server address used by the coding monitor.
pub const DEFAULT_CODING_OPENCODE_URL: &str = "http://127.0.0.1:4096";
/// Maximum stored length of the monitored project directory.
pub const MAX_CODING_PROJECT_DIR_CHARS: usize = 512;
/// Maximum number of saved named coding monitor configurations.
pub const MAX_CODING_CONFIGS: usize = 50;
/// Maximum number of saved configurations that can be monitored at once.
pub const MAX_MONITORED_CODING_CONFIGS: usize = 16;
/// Maximum length of a saved coding monitor configuration name.
pub const MAX_CODING_CONFIG_NAME_CHARS: usize = 64;

/// Default project directory: `CODING_PROJECT_DIR`, the repository containing
/// this build when it still exists, otherwise the current working directory.
pub fn default_coding_project_dir() -> String {
    if let Ok(value) = std::env::var("CODING_PROJECT_DIR") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Some(manifest_dir) = option_env!("CARGO_MANIFEST_DIR")
        && let Some(repo) = Path::new(manifest_dir).parent()
        && repo.is_dir()
    {
        return repo.display().to_string();
    }
    std::env::current_dir()
        .map(|dir| dir.display().to_string())
        .unwrap_or_default()
}

/// Validate and normalize an OpenCode server URL. Only loopback IPv4/IPv6
/// addresses are accepted; credentials, paths and query strings are rejected.
pub fn normalize_coding_opencode_url(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("OpenCode 地址不能为空".into());
    }
    if text.chars().count() > 256 {
        return Err("OpenCode 地址过长".into());
    }
    let url = reqwest::Url::parse(text).map_err(|_| "OpenCode 地址格式无效".to_string())?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err("OpenCode 地址仅支持 http:// 或 https://".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("OpenCode 地址不能包含用户名或密码".into());
    }
    match url.host_str() {
        Some("127.0.0.1") | Some("::1") | Some("[::1]") => {}
        _ => return Err("OpenCode 地址必须为本机回环地址 127.0.0.1 或 ::1".into()),
    }
    if url.path() != "/" && !url.path().is_empty() {
        return Err("OpenCode 地址不能包含路径".into());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("OpenCode 地址不能包含查询参数或片段".into());
    }
    let host = url
        .host_str()
        .unwrap_or("127.0.0.1")
        .trim_start_matches('[')
        .trim_end_matches(']');
    let host_text = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    Ok(format!("{}://{}{}", url.scheme(), host_text, port))
}

/// Trim and bound a project directory; empty values fall back to the default.
pub fn normalize_coding_project_dir(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return default_coding_project_dir();
    }
    trimmed.chars().take(MAX_CODING_PROJECT_DIR_CHARS).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    Mp3,
    Wav,
}

impl AudioFormat {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "mp3" => Some(Self::Mp3),
            "wav" => Some(Self::Wav),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Mp3 => "audio/mpeg",
            Self::Wav => "audio/wav",
        }
    }
}

/// Effective runtime settings. Defaults come from the legacy environment
/// variables and can be overridden from the admin page (persisted in SQLite).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RuntimeSettings {
    pub default_engine: String,
    pub default_voice: String,
    pub mili_default_voice: String,
    pub mili_concurrency: u32,
    pub mili_default_speed: f64,
    pub edge_default_speed: f64,
    pub edge_pitch_hz: i32,
    pub edge_volume_percent: i32,
    pub default_max_chars: u32,
    pub default_summary_strategy: String,
    pub default_response_format: String,
    pub first_segment_chars: u32,
    pub segment_chars: u32,
    pub edge_concurrency: u32,
    pub cache_ttl_s: u64,
    pub cache_max_bytes: u64,
    pub requests_max_count: u64,
    pub requests_max_bytes: u64,
    pub persistent_cache_enabled: bool,
    pub persistent_cache_ttl_s: u64,
    pub persistent_cache_max_bytes: u64,
    pub coding_enabled: bool,
    pub coding_opencode_url: String,
    pub coding_project_dir: String,
}

impl RuntimeSettings {
    pub fn defaults_from_env() -> Self {
        let segment_chars = env_int(
            "TTS_SEGMENT_CHARS",
            i64::from(DEFAULT_SEGMENT_CHARS),
            i64::from(MIN_SEGMENT_CHARS),
            i64::from(MAX_SEGMENT_CHARS),
        ) as u32;
        let first_segment_chars = env_int(
            "TTS_FIRST_SEGMENT_CHARS",
            i64::from(DEFAULT_FIRST_SEGMENT_CHARS),
            i64::from(MIN_FIRST_SEGMENT_CHARS),
            i64::from(MAX_FIRST_SEGMENT_CHARS),
        ) as u32;
        Self {
            default_engine: env_default_engine(),
            default_voice: env_default_voice(),
            mili_default_voice: env_mili_default_voice(),
            mili_concurrency: env_int(
                "TTS_MILI_CONCURRENCY",
                i64::from(DEFAULT_MILI_CONCURRENCY),
                i64::from(MIN_MILI_CONCURRENCY),
                i64::from(MAX_MILI_CONCURRENCY),
            ) as u32,
            mili_default_speed: env_float(
                "TTS_MILI_DEFAULT_SPEED",
                DEFAULT_SPEED,
                MIN_SPEED,
                MAX_SPEED,
            ),
            edge_default_speed: env_float(
                "TTS_EDGE_DEFAULT_SPEED",
                DEFAULT_SPEED,
                MIN_SPEED,
                MAX_SPEED,
            ),
            edge_pitch_hz: env_int(
                "EDGE_DEFAULT_PITCH",
                i64::from(DEFAULT_EDGE_PITCH_HZ),
                i64::from(MIN_EDGE_PITCH_HZ),
                i64::from(MAX_EDGE_PITCH_HZ),
            ) as i32,
            edge_volume_percent: env_int(
                "EDGE_DEFAULT_VOLUME",
                i64::from(DEFAULT_EDGE_VOLUME_PERCENT),
                i64::from(MIN_EDGE_VOLUME_PERCENT),
                i64::from(MAX_EDGE_VOLUME_PERCENT),
            ) as i32,
            default_max_chars: env_int(
                "KOKORO_MAX_CHARS",
                i64::from(DEFAULT_MAX_CHARS),
                i64::from(MIN_MAX_CHARS),
                i64::from(MAX_MAX_CHARS),
            ) as u32,
            default_summary_strategy: env_summary_strategy(),
            default_response_format: env_response_format(),
            first_segment_chars: first_segment_chars.min(segment_chars),
            segment_chars,
            edge_concurrency: env_int(
                "TTS_EDGE_CONCURRENCY",
                i64::from(DEFAULT_EDGE_CONCURRENCY),
                i64::from(MIN_EDGE_CONCURRENCY),
                i64::from(MAX_EDGE_CONCURRENCY),
            ) as u32,
            cache_ttl_s: env_int(
                "TTS_CACHE_TTL_S",
                DEFAULT_CACHE_TTL_S as i64,
                MIN_CACHE_TTL_S as i64,
                MAX_CACHE_TTL_S as i64,
            ) as u64,
            cache_max_bytes: env_int(
                "TTS_CACHE_MAX_BYTES",
                DEFAULT_CACHE_MAX_BYTES as i64,
                MIN_CACHE_MAX_BYTES as i64,
                MAX_CACHE_MAX_BYTES as i64,
            ) as u64,
            requests_max_count: env_int(
                "TTS_REQUESTS_MAX_COUNT",
                DEFAULT_REQUESTS_MAX_COUNT as i64,
                MIN_REQUESTS_MAX_COUNT as i64,
                MAX_REQUESTS_MAX_COUNT as i64,
            ) as u64,
            requests_max_bytes: env_int(
                "TTS_REQUESTS_MAX_BYTES",
                DEFAULT_REQUESTS_MAX_BYTES as i64,
                MIN_REQUESTS_MAX_BYTES as i64,
                MAX_REQUESTS_MAX_BYTES as i64,
            ) as u64,
            persistent_cache_enabled: false,
            persistent_cache_ttl_s: DEFAULT_PERSISTENT_CACHE_TTL_S,
            persistent_cache_max_bytes: DEFAULT_PERSISTENT_CACHE_MAX_BYTES,
            coding_enabled: std::env::var("CODING_ENABLED")
                .map(|value| {
                    let value = value.trim();
                    value.eq_ignore_ascii_case("true") || value == "1"
                })
                .unwrap_or(false),
            coding_opencode_url: std::env::var("CODING_OPENCODE_URL")
                .ok()
                .and_then(|value| normalize_coding_opencode_url(&value).ok())
                .unwrap_or_else(|| DEFAULT_CODING_OPENCODE_URL.to_string()),
            coding_project_dir: default_coding_project_dir(),
        }
    }

    /// Clamp every field into its supported range, keeping first segment no
    /// longer than the normal segment size.
    pub fn normalized(mut self) -> Self {
        self.default_engine = normalize_engine(&self.default_engine)
            .unwrap_or(DEFAULT_ENGINE)
            .to_string();
        self.mili_concurrency = self
            .mili_concurrency
            .clamp(MIN_MILI_CONCURRENCY, MAX_MILI_CONCURRENCY);
        self.mili_default_voice = self.mili_default_voice.trim().to_ascii_lowercase();
        if !MILI_VOICES.contains(&self.mili_default_voice.as_str()) {
            self.mili_default_voice = DEFAULT_MILI_VOICE.to_string();
        }
        self.mili_default_speed = normalize_speed(self.mili_default_speed, DEFAULT_SPEED);
        self.edge_default_speed = normalize_speed(self.edge_default_speed, DEFAULT_SPEED);
        self.edge_pitch_hz = self
            .edge_pitch_hz
            .clamp(MIN_EDGE_PITCH_HZ, MAX_EDGE_PITCH_HZ);
        self.edge_volume_percent = self
            .edge_volume_percent
            .clamp(MIN_EDGE_VOLUME_PERCENT, MAX_EDGE_VOLUME_PERCENT);
        self.default_max_chars = self.default_max_chars.clamp(MIN_MAX_CHARS, MAX_MAX_CHARS);
        self.default_summary_strategy = normalize_summary_strategy(&self.default_summary_strategy)
            .unwrap_or(DEFAULT_SUMMARY_STRATEGY)
            .to_string();
        self.default_response_format = normalize_response_format(&self.default_response_format)
            .unwrap_or(DEFAULT_RESPONSE_FORMAT)
            .to_string();
        self.segment_chars = self
            .segment_chars
            .clamp(MIN_SEGMENT_CHARS, MAX_SEGMENT_CHARS);
        self.first_segment_chars = self
            .first_segment_chars
            .clamp(MIN_FIRST_SEGMENT_CHARS, MAX_FIRST_SEGMENT_CHARS)
            .min(self.segment_chars);
        self.edge_concurrency = self
            .edge_concurrency
            .clamp(MIN_EDGE_CONCURRENCY, MAX_EDGE_CONCURRENCY);
        self.cache_ttl_s = self.cache_ttl_s.clamp(MIN_CACHE_TTL_S, MAX_CACHE_TTL_S);
        self.cache_max_bytes = self
            .cache_max_bytes
            .clamp(MIN_CACHE_MAX_BYTES, MAX_CACHE_MAX_BYTES);
        self.requests_max_count = self
            .requests_max_count
            .clamp(MIN_REQUESTS_MAX_COUNT, MAX_REQUESTS_MAX_COUNT);
        self.requests_max_bytes = self
            .requests_max_bytes
            .clamp(MIN_REQUESTS_MAX_BYTES, MAX_REQUESTS_MAX_BYTES);
        self.persistent_cache_ttl_s = self
            .persistent_cache_ttl_s
            .clamp(MIN_PERSISTENT_CACHE_TTL_S, MAX_PERSISTENT_CACHE_TTL_S);
        self.persistent_cache_max_bytes = self.persistent_cache_max_bytes.clamp(
            MIN_PERSISTENT_CACHE_MAX_BYTES,
            MAX_PERSISTENT_CACHE_MAX_BYTES,
        );
        if self.default_voice.trim().is_empty() {
            self.default_voice = DEFAULT_VOICE.to_string();
        } else {
            self.default_voice = self.default_voice.trim().to_string();
        }
        self.coding_opencode_url = normalize_coding_opencode_url(&self.coding_opencode_url)
            .unwrap_or_else(|_| DEFAULT_CODING_OPENCODE_URL.to_string());
        self.coding_project_dir = normalize_coding_project_dir(&self.coding_project_dir);
        self
    }

    /// Overlay persisted settings (SQLite `settings` table keys). Invalid
    /// values are ignored so a corrupted row cannot break startup.
    pub fn apply_stored(&mut self, values: &HashMap<String, String>) {
        if let Some(engine) = values
            .get(SETTING_DEFAULT_ENGINE)
            .and_then(|value| normalize_engine(value))
        {
            self.default_engine = engine.to_string();
        }
        if let Some(value) = values.get(SETTING_DEFAULT_VOICE)
            && let Ok(voice) = validate_voice_name(value)
        {
            self.default_voice = voice;
        }
        if let Some(value) = values.get(SETTING_MILI_DEFAULT_VOICE)
            && let Ok(voice) = validate_mili_voice_name(value)
        {
            self.mili_default_voice = voice;
        }
        if let Some(value) = values
            .get(SETTING_MILI_CONCURRENCY)
            .and_then(|value| value.trim().parse::<u32>().ok())
        {
            self.mili_concurrency = value.clamp(MIN_MILI_CONCURRENCY, MAX_MILI_CONCURRENCY);
        }
        if let Some(value) = values
            .get(SETTING_MILI_DEFAULT_SPEED)
            .and_then(|value| value.trim().parse::<f64>().ok())
        {
            self.mili_default_speed = normalize_speed(value, self.mili_default_speed);
        }
        if let Some(value) = values
            .get(SETTING_EDGE_DEFAULT_SPEED)
            .and_then(|value| value.trim().parse::<f64>().ok())
        {
            self.edge_default_speed = normalize_speed(value, self.edge_default_speed);
        }
        if let Some(value) = values
            .get(SETTING_EDGE_PITCH_HZ)
            .and_then(|value| value.trim().parse::<i32>().ok())
        {
            self.edge_pitch_hz = value.clamp(MIN_EDGE_PITCH_HZ, MAX_EDGE_PITCH_HZ);
        }
        if let Some(value) = values
            .get(SETTING_EDGE_VOLUME_PERCENT)
            .and_then(|value| value.trim().parse::<i32>().ok())
        {
            self.edge_volume_percent =
                value.clamp(MIN_EDGE_VOLUME_PERCENT, MAX_EDGE_VOLUME_PERCENT);
        }
        if let Some(value) = values
            .get(SETTING_DEFAULT_MAX_CHARS)
            .and_then(|value| value.trim().parse::<u32>().ok())
        {
            self.default_max_chars = value.clamp(MIN_MAX_CHARS, MAX_MAX_CHARS);
        }
        if let Some(value) = values.get(SETTING_DEFAULT_SUMMARY_STRATEGY)
            && let Some(strategy) = normalize_summary_strategy(value)
        {
            self.default_summary_strategy = strategy.to_string();
        }
        if let Some(value) = values.get(SETTING_DEFAULT_RESPONSE_FORMAT)
            && let Some(format) = normalize_response_format(value)
        {
            self.default_response_format = format.to_string();
        }
        if let Some(value) = values
            .get(SETTING_SEGMENT_CHARS)
            .and_then(|value| value.trim().parse::<u32>().ok())
        {
            self.segment_chars = value.clamp(MIN_SEGMENT_CHARS, MAX_SEGMENT_CHARS);
        }
        if let Some(value) = values
            .get(SETTING_FIRST_SEGMENT_CHARS)
            .and_then(|value| value.trim().parse::<u32>().ok())
        {
            self.first_segment_chars = value
                .clamp(MIN_FIRST_SEGMENT_CHARS, MAX_FIRST_SEGMENT_CHARS)
                .min(self.segment_chars);
        } else {
            self.first_segment_chars = self.first_segment_chars.min(self.segment_chars);
        }
        if let Some(value) = values
            .get(SETTING_EDGE_CONCURRENCY)
            .and_then(|value| value.trim().parse::<u32>().ok())
        {
            self.edge_concurrency = value.clamp(MIN_EDGE_CONCURRENCY, MAX_EDGE_CONCURRENCY);
        }
        if let Some(value) = values
            .get(SETTING_CACHE_TTL_S)
            .and_then(|value| value.trim().parse::<u64>().ok())
        {
            self.cache_ttl_s = value.clamp(MIN_CACHE_TTL_S, MAX_CACHE_TTL_S);
        }
        if let Some(value) = values
            .get(SETTING_CACHE_MAX_BYTES)
            .and_then(|value| value.trim().parse::<u64>().ok())
        {
            self.cache_max_bytes = value.clamp(MIN_CACHE_MAX_BYTES, MAX_CACHE_MAX_BYTES);
        }
        if let Some(value) = values
            .get(SETTING_REQUESTS_MAX_COUNT)
            .and_then(|value| value.trim().parse::<u64>().ok())
        {
            self.requests_max_count = value.clamp(MIN_REQUESTS_MAX_COUNT, MAX_REQUESTS_MAX_COUNT);
        }
        if let Some(value) = values
            .get(SETTING_REQUESTS_MAX_BYTES)
            .and_then(|value| value.trim().parse::<u64>().ok())
        {
            self.requests_max_bytes = value.clamp(MIN_REQUESTS_MAX_BYTES, MAX_REQUESTS_MAX_BYTES);
        }
        if let Some(value) = values.get(SETTING_PERSISTENT_CACHE_ENABLED) {
            self.persistent_cache_enabled =
                value.trim().eq_ignore_ascii_case("true") || value.trim() == "1";
        }
        if let Some(value) = values
            .get(SETTING_PERSISTENT_CACHE_TTL_S)
            .and_then(|value| value.trim().parse::<u64>().ok())
        {
            self.persistent_cache_ttl_s =
                value.clamp(MIN_PERSISTENT_CACHE_TTL_S, MAX_PERSISTENT_CACHE_TTL_S);
        }
        if let Some(value) = values
            .get(SETTING_PERSISTENT_CACHE_MAX_BYTES)
            .and_then(|value| value.trim().parse::<u64>().ok())
        {
            self.persistent_cache_max_bytes = value.clamp(
                MIN_PERSISTENT_CACHE_MAX_BYTES,
                MAX_PERSISTENT_CACHE_MAX_BYTES,
            );
        }
        if let Some(value) = values.get(SETTING_CODING_ENABLED) {
            self.coding_enabled = value.trim().eq_ignore_ascii_case("true") || value.trim() == "1";
        }
        if let Some(value) = values.get(SETTING_CODING_OPENCODE_URL)
            && let Ok(url) = normalize_coding_opencode_url(value)
        {
            self.coding_opencode_url = url;
        }
        if let Some(value) = values.get(SETTING_CODING_PROJECT_DIR) {
            self.coding_project_dir = normalize_coding_project_dir(value);
        }
        *self = self.clone().normalized();
    }
}

fn env_default_voice() -> String {
    std::env::var("EDGE_DEFAULT_VOICE")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_VOICE.to_string())
}

fn env_default_engine() -> String {
    std::env::var("TTS_DEFAULT_ENGINE")
        .ok()
        .and_then(|value| normalize_engine(&value))
        .or_else(|| {
            std::env::var("TTS_ENGINE")
                .ok()
                .and_then(|value| normalize_engine(&value))
        })
        .unwrap_or(DEFAULT_ENGINE)
        .to_string()
}

fn env_mili_default_voice() -> String {
    std::env::var("TTS_MILI_DEFAULT_VOICE")
        .ok()
        .and_then(|value| validate_mili_voice_name(&value).ok())
        .or_else(|| {
            std::env::var("MILI_DEFAULT_VOICE")
                .ok()
                .and_then(|value| validate_mili_voice_name(&value).ok())
        })
        .unwrap_or_else(|| DEFAULT_MILI_VOICE.to_string())
}

fn env_summary_strategy() -> String {
    std::env::var("TTS_DEFAULT_SUMMARY_STRATEGY")
        .ok()
        .and_then(|value| normalize_summary_strategy(&value).map(str::to_string))
        .unwrap_or_else(|| DEFAULT_SUMMARY_STRATEGY.to_string())
}

fn env_response_format() -> String {
    std::env::var("TTS_DEFAULT_FORMAT")
        .ok()
        .and_then(|value| normalize_response_format(&value).map(str::to_string))
        .unwrap_or_else(|| DEFAULT_RESPONSE_FORMAT.to_string())
}

/// Clamp a requested speed into the supported range, falling back to
/// `fallback` for non-finite values.
pub fn normalize_speed(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(MIN_SPEED, MAX_SPEED)
    } else {
        fallback.clamp(MIN_SPEED, MAX_SPEED)
    }
}

/// Normalize a configured summary strategy to its canonical identifier.
pub fn normalize_summary_strategy(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "truncate" | "default" => Some("truncate"),
        "head_tail" | "headtail" => Some("head_tail"),
        "first_key" | "firstkey" | "key" => Some("first_key"),
        "items" | "list" => Some("items"),
        "auto" => Some("auto"),
        _ => None,
    }
}

/// Normalize a configured audio response format to `wav` or `mp3`.
pub fn normalize_response_format(value: &str) -> Option<&'static str> {
    AudioFormat::parse(value.trim().to_ascii_lowercase().as_str()).map(AudioFormat::as_str)
}

/// Normalize and validate a logical engine identifier.
pub fn normalize_engine(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        ENGINE_MILI => Some(ENGINE_MILI),
        ENGINE_EDGE => Some(ENGINE_EDGE),
        _ => None,
    }
}

/// Model directory for Mili GGUF files. `MILI_MODEL_DIR` overrides the
/// `<data_dir>/models/mili/` default.
pub fn mili_model_dir(data_dir: &Path) -> PathBuf {
    if let Some(dir) = std::env::var_os("MILI_MODEL_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    data_dir.join("models").join("mili")
}

/// Legacy `EDGE_PROXY`: honored by mapping it onto reqwest's proxy environment
/// before the async runtime starts.
pub fn edge_proxy_from_env() -> Option<String> {
    std::env::var("EDGE_PROXY")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn env_int(name: &str, default: i64, low: i64, high: i64) -> i64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|value| value.clamp(low, high))
        .unwrap_or(default)
}

fn env_float(name: &str, default: f64, low: f64, high: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<f64>().ok())
        .map(|value| {
            if value.is_finite() {
                value.clamp(low, high)
            } else {
                default
            }
        })
        .unwrap_or(default)
}

const DATA_DIR_NAME: &str = "esp-claw-hub";
const LEGACY_DATA_DIR_NAME: &str = "esp-claw-tts";

fn default_data_dir_named(dir_name: &str, fallback_name: &str) -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA")
        && !local.is_empty()
    {
        return PathBuf::from(local).join(dir_name);
    }
    if let Some(profile) = std::env::var_os("USERPROFILE")
        && !profile.is_empty()
    {
        return PathBuf::from(profile)
            .join("AppData")
            .join("Local")
            .join(dir_name);
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(fallback_name)
}

/// Default data directory: `%LOCALAPPDATA%\esp-claw-hub\` on Windows.
pub fn default_data_dir() -> PathBuf {
    default_data_dir_named(DATA_DIR_NAME, "esp-claw-hub-data")
}

fn legacy_default_data_dir() -> PathBuf {
    default_data_dir_named(LEGACY_DATA_DIR_NAME, "esp-claw-tts-data")
}

/// Move the legacy `esp-claw-tts` data directory to the new default on first
/// start after the rename. Existing new data or a missing legacy directory is
/// left untouched.
pub fn migrate_legacy_data_dir(target: &Path) -> bool {
    migrate_legacy_data_dir_from(target, &legacy_default_data_dir())
}

pub(crate) fn migrate_legacy_data_dir_from(target: &Path, legacy: &Path) -> bool {
    if target == legacy || target.exists() || !legacy.exists() {
        return false;
    }
    if std::fs::rename(legacy, target).is_ok() {
        return true;
    }
    // Cross-volume or locked rename: copy instead and keep the legacy directory
    // as a safety net. The presence of the target prevents repeated copies.
    match copy_dir_all(legacy, target) {
        Ok(()) => true,
        Err(error) => {
            eprintln!(
                "无法迁移旧数据目录 {} 到 {}：{error}",
                legacy.display(),
                target.display()
            );
            false
        }
    }
}

fn copy_dir_all(source: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let destination = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&entry.path(), &destination)?;
        } else {
            std::fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}

pub fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("tts.db")
}

pub fn log_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

/// Validate a voice name for the admin default-voice setting.
pub fn validate_voice_name(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("默认音色不能为空".to_string());
    }
    if trimmed.chars().count() > 128
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err("默认音色格式无效，例如：zh-CN-XiaoxiaoNeural".to_string());
    }
    if edge_tts_rust::normalize_voice(trimmed).is_err() {
        return Err("默认音色格式无效，例如：zh-CN-XiaoxiaoNeural".to_string());
    }
    Ok(trimmed.to_string())
}

/// Validate a Mili voice name for the admin settings API.
pub fn validate_mili_voice_name(value: &str) -> Result<String, String> {
    let trimmed = value.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Err("Mili 默认音色不能为空".to_string());
    }
    if !MILI_VOICES.contains(&trimmed.as_str()) {
        return Err(format!("Mili 默认音色必须是：{}", MILI_VOICES.join("、")));
    }
    Ok(trimmed)
}

/// Validate a profile voice, accepting either an Edge voice name or a Mili voice.
pub fn validate_profile_voice_name(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if let Ok(voice) = validate_voice_name(trimmed) {
        return Ok(voice);
    }
    if let Ok(voice) = validate_mili_voice_name(trimmed) {
        return Ok(voice);
    }
    Err("音色格式无效，例如：zh-CN-XiaoxiaoNeural 或 suqing".to_string())
}

/// Return whether `value` names a bundled Mili voice.
pub fn is_mili_voice(value: &str) -> bool {
    MILI_VOICES.contains(&value.trim().to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_round_trip() {
        assert_eq!(AudioFormat::parse("wav"), Some(AudioFormat::Wav));
        assert_eq!(AudioFormat::parse("MP3"), None);
        assert_eq!(AudioFormat::Wav.mime(), "audio/wav");
        assert_eq!(AudioFormat::Mp3.as_str(), "mp3");
    }

    #[test]
    fn voice_validation_accepts_short_and_full_names() {
        assert_eq!(
            validate_voice_name(" zh-CN-XiaoxiaoNeural ").as_deref(),
            Ok("zh-CN-XiaoxiaoNeural")
        );
        assert!(validate_voice_name("not-a-voice").is_err());
        assert!(validate_voice_name("").is_err());
        assert_eq!(
            validate_mili_voice_name(" SuQing ").as_deref(),
            Ok("suqing")
        );
        assert!(validate_mili_voice_name("not-a-voice").is_err());
        assert_eq!(validate_profile_voice_name("linxi").as_deref(), Ok("linxi"));
    }

    #[test]
    fn defaults_prefer_mili() {
        let settings = RuntimeSettings::defaults_from_env().normalized();
        assert_eq!(settings.default_engine, "mili");
        assert_eq!(settings.mili_default_voice, "suqing");
        assert_eq!(settings.mili_concurrency, 1);
        assert_eq!(settings.mili_default_speed, 1.0);
        assert_eq!(settings.edge_default_speed, 1.0);
        assert_eq!(settings.edge_pitch_hz, 0);
        assert_eq!(settings.edge_volume_percent, 0);
        assert_eq!(settings.default_summary_strategy, "truncate");
        assert_eq!(settings.default_response_format, "wav");
    }

    #[test]
    fn speech_setting_normalizers_are_strict_and_canonical() {
        assert_eq!(normalize_summary_strategy(" HeadTail "), Some("head_tail"));
        assert_eq!(normalize_summary_strategy("firstkey"), Some("first_key"));
        assert_eq!(normalize_summary_strategy("bogus"), None);
        assert_eq!(normalize_response_format(" MP3 "), Some("mp3"));
        assert_eq!(normalize_response_format("ogg"), None);
        assert_eq!(normalize_speed(9.0, 1.0), 2.0);
        assert_eq!(normalize_speed(f64::NAN, 1.2), 1.2);
    }

    #[test]
    fn legacy_data_dir_moves_when_new_dir_is_missing() {
        let stamp = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let base = std::env::temp_dir().join(format!("esp-claw-hub-migrate-{stamp}"));
        let legacy = base.join("esp-claw-tts");
        let target = base.join("esp-claw-hub");
        std::fs::create_dir_all(legacy.join("logs")).unwrap();
        std::fs::write(legacy.join("tts.db"), b"legacy-db").unwrap();
        std::fs::write(legacy.join("logs").join("tts.log"), b"log").unwrap();

        assert!(migrate_legacy_data_dir_from(&target, &legacy));
        assert!(!legacy.exists());
        assert_eq!(std::fs::read(target.join("tts.db")).unwrap(), b"legacy-db");
        assert_eq!(
            std::fs::read(target.join("logs").join("tts.log")).unwrap(),
            b"log"
        );

        // Existing target data is never overwritten or merged.
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("tts.db"), b"stale").unwrap();
        std::fs::write(target.join("tts.db"), b"new-db").unwrap();
        assert!(!migrate_legacy_data_dir_from(&target, &legacy));
        assert_eq!(std::fs::read(target.join("tts.db")).unwrap(), b"new-db");
        assert!(legacy.join("tts.db").exists());

        std::fs::remove_dir_all(&base).unwrap();
    }
}
