//! Loopback-only admin API handlers used by the embedded admin page.
//!
//! Authentication/CSRF checks (custom header and same-origin/loopback Origin) are
//! enforced by the middleware in `http.rs`; these handlers only implement the
//! operations and validate their inputs.

use std::time::{Duration, Instant};

use axum::Json;
use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::speech::{self, ApiError, SpeechRequest};
use crate::config::{self, RuntimeSettings};
use crate::device;
use crate::state::SharedState;
use crate::storage::store::{
    CodingConfig, LabelProfile, RequestAudio, RequestDetail, RequestFilter, StatusFilter,
};

const VOICE_CACHE_TTL: Duration = Duration::from_secs(600);
const RECENT_LIMIT: usize = 100;

/// `GET /api/status`
pub async fn status(State(state): State<SharedState>) -> Json<Value> {
    let settings = state.settings();
    let cache = state.cache.stats();
    let autostart = crate::platform::autostart::status(&state.data_dir, state.port);
    let voices_cached: usize = state
        .voices
        .lock()
        .await
        .values()
        .map(|(_, voices)| voices.len())
        .sum();
    Json(json!({
        "status": "ok",
        "version": config::VERSION,
        "engine": settings.default_engine,
        "available_engines": config::AVAILABLE_ENGINES,
        "voices_cached": voices_cached,
        "uptime_s": state.uptime_s(),
        "started_ms": state.started_ms,
        "port": state.port,
        "listen": format!("0.0.0.0:{}", state.port),
        "data_dir": state.data_dir.display().to_string(),
        "db_path": state.store.path().display().to_string(),
        "db_degraded": state.store.degraded(),
        "log_path": crate::platform::logging::log_path().map(|path| path.display().to_string()),
        "console_mode": crate::platform::logging::console_mode(),
        "settings": settings,
        "cache": cache,
        "disk_cache": state.disk_cache.stats(),
        "storage": storage_sizes(&state),
        "autostart": autostart,
    }))
}

fn file_size(path: &std::path::Path) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

fn dir_stats(path: &std::path::Path) -> (u64, u64) {
    let mut bytes = 0u64;
    let mut files = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                bytes += meta.len();
                files += 1;
            }
        }
    }
    (bytes, files)
}

fn storage_sizes(state: &SharedState) -> Value {
    let db_path = state.store.path();
    let log_dir = state.data_dir.join("logs");
    let (cache_bytes, cache_files) = dir_stats(state.disk_cache.dir());
    json!({
        "db_bytes": file_size(db_path),
        "wal_bytes": file_size(&std::path::PathBuf::from(format!("{}-wal", db_path.display()))),
        "shm_bytes": file_size(&std::path::PathBuf::from(format!("{}-shm", db_path.display()))),
        "log_bytes": file_size(&log_dir.join("tts.log")),
        "log_rotated_bytes": file_size(&log_dir.join("tts.log.1")),
        "device_log_bytes": file_size(&log_dir.join("device.log")),
        "device_log_rotated_bytes": file_size(&log_dir.join("device.log.1")),
        "cache_bytes": cache_bytes,
        "cache_files": cache_files,
    })
}

/// `GET /api/settings`
pub async fn get_settings(State(state): State<SharedState>) -> Json<RuntimeSettings> {
    Json(state.settings())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SettingsPayload {
    default_engine: Option<String>,
    default_voice: Option<String>,
    mili_default_voice: Option<String>,
    mili_concurrency: Option<i64>,
    mili_default_speed: Option<f64>,
    edge_default_speed: Option<f64>,
    edge_pitch_hz: Option<i64>,
    edge_volume_percent: Option<i64>,
    default_max_chars: Option<i64>,
    default_summary_strategy: Option<String>,
    default_response_format: Option<String>,
    first_segment_chars: Option<i64>,
    segment_chars: Option<i64>,
    edge_concurrency: Option<i64>,
    cache_ttl_s: Option<i64>,
    cache_max_bytes: Option<i64>,
    requests_max_count: Option<i64>,
    requests_max_bytes: Option<i64>,
    persistent_cache_enabled: Option<bool>,
    persistent_cache_ttl_s: Option<i64>,
    persistent_cache_max_bytes: Option<i64>,
    coding_enabled: Option<bool>,
    coding_opencode_url: Option<String>,
    coding_project_dir: Option<String>,
}

fn validate_range(field: &str, value: i64, min: i64, max: i64) -> Result<(), ApiError> {
    if value < min || value > max {
        Err(ApiError::bad_request(format!(
            "{field} 必须在 {min}..{max} 之间"
        )))
    } else {
        Ok(())
    }
}

fn validate_speed(field: &str, value: f64) -> Result<f64, ApiError> {
    if !value.is_finite() || !(config::MIN_SPEED..=config::MAX_SPEED).contains(&value) {
        Err(ApiError::bad_request(format!(
            "{field} 必须在 {:.1}..{:.1} 之间",
            config::MIN_SPEED,
            config::MAX_SPEED
        )))
    } else {
        Ok(value)
    }
}

/// `POST /api/settings`: partial or full update; validates, persists and applies live.
pub async fn post_settings(
    State(state): State<SharedState>,
    payload: Result<Json<SettingsPayload>, JsonRejection>,
) -> Result<Json<RuntimeSettings>, ApiError> {
    let Json(payload) = payload.map_err(crate::api::json_rejection)?;
    let mut settings = state.settings();

    if let Some(engine) = payload.default_engine {
        settings.default_engine = config::normalize_engine(&engine)
            .ok_or_else(|| {
                ApiError::bad_request(format!(
                    "default_engine must be one of: {}",
                    config::AVAILABLE_ENGINES.join(", ")
                ))
            })?
            .to_string();
    }
    if let Some(voice) = payload.default_voice {
        settings.default_voice =
            config::validate_voice_name(&voice).map_err(ApiError::bad_request)?;
    }
    if let Some(voice) = payload.mili_default_voice {
        settings.mili_default_voice =
            config::validate_mili_voice_name(&voice).map_err(ApiError::bad_request)?;
    }
    if let Some(value) = payload.mili_concurrency {
        validate_range(
            "mili_concurrency",
            value,
            i64::from(config::MIN_MILI_CONCURRENCY),
            i64::from(config::MAX_MILI_CONCURRENCY),
        )?;
        settings.mili_concurrency = value as u32;
    }
    if let Some(value) = payload.mili_default_speed {
        settings.mili_default_speed = validate_speed("mili_default_speed", value)?;
    }
    if let Some(value) = payload.edge_default_speed {
        settings.edge_default_speed = validate_speed("edge_default_speed", value)?;
    }
    if let Some(value) = payload.edge_pitch_hz {
        validate_range(
            "edge_pitch_hz",
            value,
            i64::from(config::MIN_EDGE_PITCH_HZ),
            i64::from(config::MAX_EDGE_PITCH_HZ),
        )?;
        settings.edge_pitch_hz = value as i32;
    }
    if let Some(value) = payload.edge_volume_percent {
        validate_range(
            "edge_volume_percent",
            value,
            i64::from(config::MIN_EDGE_VOLUME_PERCENT),
            i64::from(config::MAX_EDGE_VOLUME_PERCENT),
        )?;
        settings.edge_volume_percent = value as i32;
    }
    if let Some(value) = payload.default_max_chars {
        validate_range(
            "default_max_chars",
            value,
            i64::from(config::MIN_MAX_CHARS),
            i64::from(config::MAX_MAX_CHARS),
        )?;
        settings.default_max_chars = value as u32;
    }
    if let Some(value) = payload.default_summary_strategy {
        settings.default_summary_strategy =
            config::normalize_summary_strategy(&value)
                .ok_or_else(|| {
                    ApiError::bad_request(
                        "default_summary_strategy must be one of: truncate, head_tail, first_key, items, auto",
                    )
                })?
                .to_string();
    }
    if let Some(value) = payload.default_response_format {
        settings.default_response_format = config::normalize_response_format(&value)
            .ok_or_else(|| ApiError::bad_request("default_response_format must be mp3 or wav"))?
            .to_string();
    }
    if let Some(value) = payload.segment_chars {
        validate_range(
            "segment_chars",
            value,
            i64::from(config::MIN_SEGMENT_CHARS),
            i64::from(config::MAX_SEGMENT_CHARS),
        )?;
        settings.segment_chars = value as u32;
    }
    if let Some(value) = payload.first_segment_chars {
        validate_range(
            "first_segment_chars",
            value,
            i64::from(config::MIN_FIRST_SEGMENT_CHARS),
            i64::from(config::MAX_FIRST_SEGMENT_CHARS),
        )?;
        settings.first_segment_chars = value as u32;
    }
    if (payload.first_segment_chars.is_some() || payload.segment_chars.is_some())
        && settings.first_segment_chars > settings.segment_chars
    {
        return Err(ApiError::bad_request(format!(
            "first_segment_chars 不能大于 segment_chars（当前 {} > {}）",
            settings.first_segment_chars, settings.segment_chars
        )));
    }
    if let Some(value) = payload.edge_concurrency {
        validate_range(
            "edge_concurrency",
            value,
            i64::from(config::MIN_EDGE_CONCURRENCY),
            i64::from(config::MAX_EDGE_CONCURRENCY),
        )?;
        settings.edge_concurrency = value as u32;
    }
    if let Some(value) = payload.cache_ttl_s {
        validate_range(
            "cache_ttl_s",
            value,
            config::MIN_CACHE_TTL_S as i64,
            config::MAX_CACHE_TTL_S as i64,
        )?;
        settings.cache_ttl_s = value as u64;
    }
    if let Some(value) = payload.cache_max_bytes {
        validate_range(
            "cache_max_bytes",
            value,
            config::MIN_CACHE_MAX_BYTES as i64,
            config::MAX_CACHE_MAX_BYTES as i64,
        )?;
        settings.cache_max_bytes = value as u64;
    }
    if let Some(value) = payload.requests_max_count {
        validate_range(
            "requests_max_count",
            value,
            config::MIN_REQUESTS_MAX_COUNT as i64,
            config::MAX_REQUESTS_MAX_COUNT as i64,
        )?;
        settings.requests_max_count = value as u64;
    }
    if let Some(value) = payload.requests_max_bytes {
        validate_range(
            "requests_max_bytes",
            value,
            config::MIN_REQUESTS_MAX_BYTES as i64,
            config::MAX_REQUESTS_MAX_BYTES as i64,
        )?;
        settings.requests_max_bytes = value as u64;
    }
    if let Some(value) = payload.persistent_cache_enabled {
        settings.persistent_cache_enabled = value;
    }
    if let Some(value) = payload.persistent_cache_ttl_s {
        validate_range(
            "persistent_cache_ttl_s",
            value,
            config::MIN_PERSISTENT_CACHE_TTL_S as i64,
            config::MAX_PERSISTENT_CACHE_TTL_S as i64,
        )?;
        settings.persistent_cache_ttl_s = value as u64;
    }
    if let Some(value) = payload.persistent_cache_max_bytes {
        validate_range(
            "persistent_cache_max_bytes",
            value,
            config::MIN_PERSISTENT_CACHE_MAX_BYTES as i64,
            config::MAX_PERSISTENT_CACHE_MAX_BYTES as i64,
        )?;
        settings.persistent_cache_max_bytes = value as u64;
    }
    if let Some(value) = payload.coding_enabled {
        settings.coding_enabled = value;
    }
    if let Some(value) = payload.coding_opencode_url {
        settings.coding_opencode_url =
            config::normalize_coding_opencode_url(&value).map_err(ApiError::bad_request)?;
    }
    if let Some(value) = payload.coding_project_dir {
        settings.coding_project_dir = config::normalize_coding_project_dir(&value);
    }

    state.update_settings(settings);
    crate::platform::logging::log(
        "INFO",
        &format!(
            "设置已更新：{}",
            serde_json::to_string(&state.settings()).unwrap_or_default()
        ),
    );
    Ok(Json(state.settings()))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct VoicesQuery {
    engine: Option<String>,
}

/// `GET /api/voices?engine=...`
pub async fn voices(
    State(state): State<SharedState>,
    Query(query): Query<VoicesQuery>,
) -> Result<Json<Value>, ApiError> {
    let settings = state.settings();
    let engine = match query
        .engine
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => config::normalize_engine(raw)
            .ok_or_else(|| {
                ApiError::bad_request(format!(
                    "engine must be one of: {}",
                    config::AVAILABLE_ENGINES.join(", ")
                ))
            })?
            .to_string(),
        None => settings.default_engine.clone(),
    };
    let mut guard = state.voices.lock().await;
    let fresh = guard
        .get(&engine)
        .map(|(fetched, _)| fetched.elapsed() < VOICE_CACHE_TTL)
        .unwrap_or(false);
    if !fresh {
        let mut list = state.backend_for(&engine).voices().await.map_err(|error| {
            crate::platform::logging::log(
                "WARN",
                &format!("获取音色列表失败：{}", error.message()),
            );
            ApiError::new(502, "获取音色列表失败，请检查网络或稍后重试")
        })?;
        if engine == config::ENGINE_EDGE {
            list.sort_by(|a, b| {
                a.locale
                    .cmp(&b.locale)
                    .then_with(|| a.short_name.cmp(&b.short_name))
            });
        }
        guard.insert(engine.clone(), (Instant::now(), list));
    }
    let list = guard
        .get(&engine)
        .map(|(_, voices)| voices.clone())
        .unwrap_or_default();
    let default_voice = if engine == config::ENGINE_MILI {
        settings.mili_default_voice
    } else {
        settings.default_voice
    };
    Ok(Json(json!({
        "engine": engine,
        "voices": list,
        "default_voice": default_voice,
    })))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct TestPayload {
    text: Option<String>,
    input: Option<String>,
    voice: Option<String>,
    engine: Option<String>,
    speed: Option<f64>,
    format: Option<String>,
    response_format: Option<String>,
    label: Option<String>,
    max_chars: Option<i64>,
    summary_strategy: Option<String>,
}

/// `POST /api/test`: synthesize a preview through the same validation and
/// synthesis pipeline as `/v1/audio/speech`, returning audio bytes directly.
pub async fn test_speech(
    State(state): State<SharedState>,
    payload: Result<Json<TestPayload>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(payload) = payload.map_err(crate::api::json_rejection)?;
    let raw_input = payload
        .input
        .or(payload.text)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("测试文本不能为空"))?;
    let request = SpeechRequest {
        model: None,
        input: Some(raw_input.clone()),
        voice: payload.voice,
        engine: payload.engine,
        response_format: payload.format.or(payload.response_format),
        speed: payload.speed,
        label: payload.label,
        max_chars: payload.max_chars,
        segment: None,
        summary_strategy: payload.summary_strategy,
    };
    let settings = state.settings();
    let profiles = state.store.list_profiles();
    let prepared = speech::prepare_with_profiles(&request, &settings, &profiles)?;
    let raw_chars = raw_input.chars().count();
    Ok(crate::api::synthesize_and_respond(&state, &prepared, raw_chars).await)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct TextPreviewPayload {
    text: Option<String>,
    input: Option<String>,
    voice: Option<String>,
    engine: Option<String>,
    speed: Option<f64>,
    label: Option<String>,
    max_chars: Option<i64>,
    summary_strategy: Option<String>,
}

/// `POST /api/text/preview`: run the text pipeline and segmentation without
/// synthesizing audio so the admin page can compare summary strategies.
pub async fn preview_text(
    State(state): State<SharedState>,
    payload: Result<Json<TextPreviewPayload>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(payload) = payload.map_err(crate::api::json_rejection)?;
    let raw_input = payload
        .input
        .or(payload.text)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("preview text must not be empty"))?;
    let request = SpeechRequest {
        model: None,
        input: Some(raw_input.clone()),
        voice: payload.voice,
        engine: payload.engine,
        response_format: None,
        speed: payload.speed,
        label: payload.label,
        max_chars: payload.max_chars,
        segment: None,
        summary_strategy: payload.summary_strategy,
    };
    let settings = state.settings();
    let profiles = state.store.list_profiles();
    let prepared = speech::prepare_with_profiles(&request, &settings, &profiles)?;
    let segments = crate::tts::text::split_spoken_segments_with(
        &prepared.spoken_text,
        settings.first_segment_chars as usize,
        settings.segment_chars as usize,
    );
    Ok(Json(json!({
        "spoken_text": prepared.spoken_text,
        "raw_chars": raw_input.chars().count(),
        "spoken_chars": prepared.spoken_text.chars().count(),
        "segments": segments,
        "summary_strategy": prepared.summary_strategy,
        "preset": prepared.preset,
        "priority": prepared.priority,
        "engine": prepared.engine,
        "voice": prepared.voice,
        "speed": prepared.speed,
        "max_chars": prepared.spoken_text.chars().count().max(1),
    })))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RequestQuery {
    q: Option<String>,
    label: Option<String>,
    format: Option<String>,
    status: Option<String>,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
    sort: Option<String>,
    order: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
    grouped: Option<String>,
}

fn parse_bool_flag(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|raw| {
        matches!(
            raw.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn parse_status_filter(value: Option<&str>) -> Result<Option<StatusFilter>, ApiError> {
    let Some(raw) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    match raw.to_ascii_lowercase().as_str() {
        "success" | "ok" | "2xx" => Ok(Some(StatusFilter::Success)),
        "failed" | "failure" | "error" => Ok(Some(StatusFilter::Failed)),
        other => other
            .parse::<u16>()
            .map(|code| Some(StatusFilter::Exact(code)))
            .map_err(|_| {
                ApiError::bad_request("status must be success, failed or an HTTP status code")
            }),
    }
}

fn parse_request_sort(
    sort: Option<&str>,
    order: Option<&str>,
) -> Result<(Option<String>, Option<String>), ApiError> {
    let sort = sort.map(str::trim).filter(|value| !value.is_empty());
    let order = order.map(str::trim).filter(|value| !value.is_empty());
    let sort = match sort.map(str::to_ascii_lowercase).as_deref() {
        None => None,
        Some("time" | "created_at" | "id" | "elapsed_ms" | "elapsed" | "bytes" | "status") => {
            sort.map(str::to_string)
        }
        Some(_) => {
            return Err(ApiError::bad_request(
                "sort must be time, id, elapsed_ms, bytes or status",
            ));
        }
    };
    let order = match order.map(str::to_ascii_lowercase).as_deref() {
        None => None,
        Some("asc" | "desc") => order.map(str::to_string),
        Some(_) => return Err(ApiError::bad_request("order must be asc or desc")),
    };
    Ok((sort, order))
}

fn filter_from_query(query: &RequestQuery) -> Result<RequestFilter, ApiError> {
    let (sort, order) = parse_request_sort(query.sort.as_deref(), query.order.as_deref())?;
    Ok(RequestFilter {
        q: query.q.clone(),
        label: query.label.clone(),
        format: query.format.clone(),
        status: parse_status_filter(query.status.as_deref())?,
        from_ms: query.from_ms,
        to_ms: query.to_ms,
        sort,
        order,
        offset: query.offset.unwrap_or(0),
        limit: query.limit.unwrap_or(RECENT_LIMIT).clamp(1, 500),
    })
}

/// `GET /api/requests` with optional search/filter/pagination. Passing
/// `grouped=1` returns one logical request per segmented reply group while
/// keeping the legacy per-segment response unchanged by default.
pub async fn requests(
    State(state): State<SharedState>,
    Query(query): Query<RequestQuery>,
) -> Result<Json<Value>, ApiError> {
    let filter = filter_from_query(&query)?;
    if parse_bool_flag(query.grouped.as_deref()) {
        let (requests, total) = state.store.query_request_groups(&filter);
        return Ok(Json(json!({
            "requests": requests,
            "total": total,
            "limit": filter.limit,
            "offset": filter.offset,
            "grouped": true,
        })));
    }
    let (requests, total) = state.store.query_requests(&filter);
    Ok(Json(json!({
        "requests": requests,
        "total": total,
        "limit": filter.limit,
        "offset": filter.offset,
    })))
}

/// `GET /api/requests/{id}`: full request detail including saved segments.
pub async fn request_detail(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> Result<Json<RequestDetail>, ApiError> {
    state
        .store
        .request_detail(id)
        .map(Json)
        .ok_or_else(|| ApiError::new(404, "request not found"))
}

/// `DELETE /api/requests/{id}`
pub async fn delete_request(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    if state.store.delete_request(id) {
        Ok(Json(json!({ "ok": true, "id": id })))
    } else {
        Err(ApiError::new(404, "request not found"))
    }
}

/// `DELETE /api/requests/group/{id}`: delete every segment of a grouped
/// logical request, where `{id}` is the group leader (first segment id).
pub async fn delete_request_group(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    match state.store.delete_request_group(id) {
        Some(removed) => {
            crate::platform::logging::log(
                "INFO",
                &format!("admin deleted request group {id} ({removed} segment rows)"),
            );
            Ok(Json(json!({ "ok": true, "id": id, "removed": removed })))
        }
        None => Err(ApiError::new(404, "request group not found")),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct DeleteRequestsPayload {
    ids: Vec<i64>,
}

/// `POST /api/requests/delete`
pub async fn delete_requests(
    State(state): State<SharedState>,
    payload: Result<Json<DeleteRequestsPayload>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(payload) = payload.map_err(crate::api::json_rejection)?;
    if payload.ids.is_empty() {
        return Err(ApiError::bad_request("ids must not be empty"));
    }
    let removed = state.store.delete_requests(&payload.ids);
    crate::platform::logging::log("INFO", &format!("admin deleted {removed} recent requests"));
    Ok(Json(json!({ "ok": true, "removed": removed })))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ClearRequestsPayload {
    q: Option<String>,
    label: Option<String>,
    format: Option<String>,
    status: Option<String>,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
    #[serde(default)]
    grouped: bool,
}

/// `POST /api/requests/clear`: clear all or the currently filtered requests.
/// With `grouped: true`, filtering is evaluated per logical request group and
/// matching groups are removed as a whole.
pub async fn clear_requests(
    State(state): State<SharedState>,
    payload: Result<Json<ClearRequestsPayload>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(payload) = payload.map_err(crate::api::json_rejection)?;
    let filter = RequestFilter {
        q: payload.q,
        label: payload.label,
        format: payload.format,
        status: parse_status_filter(payload.status.as_deref())?,
        from_ms: payload.from_ms,
        to_ms: payload.to_ms,
        ..RequestFilter::default()
    };
    if payload.grouped {
        let (removed_segments, removed_groups) = state.store.clear_request_groups(&filter);
        crate::platform::logging::log(
            "INFO",
            &format!(
                "admin cleared {removed_groups} request groups ({removed_segments} segment rows)"
            ),
        );
        return Ok(Json(json!({
            "ok": true,
            "removed": removed_groups,
            "removed_segments": removed_segments,
        })));
    }
    let removed = state.store.clear_requests(&filter);
    crate::platform::logging::log("INFO", &format!("admin cleared {removed} recent requests"));
    Ok(Json(json!({ "ok": true, "removed": removed })))
}

/// `GET /api/profiles`
pub async fn list_profiles(State(state): State<SharedState>) -> Json<Value> {
    Json(json!({ "profiles": state.store.list_profiles() }))
}

/// `POST /api/profiles`: create (id <= 0) or update a label profile.
pub async fn save_profile(
    State(state): State<SharedState>,
    payload: Result<Json<LabelProfile>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(mut profile) = payload.map_err(crate::api::json_rejection)?;
    profile.name = profile.name.trim().to_string();
    if profile.name.chars().count() > 64 {
        return Err(ApiError::bad_request("name must be at most 64 characters"));
    }
    profile.pattern = profile.pattern.trim().to_string();
    if profile.pattern.is_empty() || profile.pattern.chars().count() > 256 {
        return Err(ApiError::bad_request("pattern must be 1..256 characters"));
    }
    profile.match_kind = profile.match_kind.trim().to_lowercase();
    if profile.match_kind != "exact" && profile.match_kind != "contains" {
        return Err(ApiError::bad_request(
            "match_kind must be exact or contains",
        ));
    }
    profile.voice = profile.voice.trim().to_string();
    if !profile.voice.is_empty() {
        profile.voice =
            config::validate_profile_voice_name(&profile.voice).map_err(ApiError::bad_request)?;
    }
    if let Some(speed) = profile.speed
        && (!speed.is_finite() || !(config::MIN_SPEED..=config::MAX_SPEED).contains(&speed))
    {
        return Err(ApiError::bad_request(format!(
            "speed must be {:.1}..{:.1}",
            config::MIN_SPEED,
            config::MAX_SPEED
        )));
    }
    if let Some(max_chars) = profile.max_chars {
        validate_range(
            "max_chars",
            i64::from(max_chars),
            i64::from(config::MIN_MAX_CHARS),
            i64::from(config::MAX_MAX_CHARS),
        )?;
    }
    profile.summary_strategy = profile.summary_strategy.trim().to_string();
    if !profile.summary_strategy.is_empty() {
        let strategy = crate::tts::text::SummaryStrategy::parse(&profile.summary_strategy)
            .ok_or_else(|| {
                ApiError::bad_request(
                    "summary_strategy must be one of: truncate, head_tail, first_key, items, auto",
                )
            })?;
        profile.summary_strategy = strategy.as_str().to_string();
    }
    profile.priority = profile.priority.trim().to_lowercase();
    if profile.priority != "normal" && profile.priority != "high" {
        return Err(ApiError::bad_request("priority must be normal or high"));
    }
    profile.interrupt_policy = profile.interrupt_policy.trim().to_lowercase();
    if !matches!(
        profile.interrupt_policy.as_str(),
        "interrupt" | "queue" | "drop"
    ) {
        return Err(ApiError::bad_request(
            "interrupt_policy must be interrupt, queue or drop",
        ));
    }
    let id = state
        .store
        .save_profile(&profile)
        .map_err(|error| ApiError::new(500, format!("save profile failed: {error}")))?;
    crate::platform::logging::log(
        "INFO",
        &format!("label profile saved id={id} pattern={}", profile.pattern),
    );
    Ok(Json(
        json!({ "ok": true, "id": id, "profiles": state.store.list_profiles() }),
    ))
}

/// `DELETE /api/profiles/{id}`
pub async fn delete_profile(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    if state.store.delete_profile(id) {
        Ok(Json(
            json!({ "ok": true, "id": id, "profiles": state.store.list_profiles() }),
        ))
    } else {
        Err(ApiError::new(404, "profile not found"))
    }
}

fn coding_configs_response(state: &SharedState) -> Value {
    json!({
        "configs": state.store.list_coding_configs(),
        "max_configs": config::MAX_CODING_CONFIGS,
        "max_monitored": config::MAX_MONITORED_CODING_CONFIGS,
        "monitored_count": state.store.count_monitored_coding_configs(),
    })
}

fn monitored_limit_error() -> ApiError {
    ApiError::bad_request(format!(
        "最多同时监控 {} 个项目，请先将其他项目移到历史记录",
        config::MAX_MONITORED_CODING_CONFIGS
    ))
}

/// `GET /api/coding/configs`: list saved named coding monitor configurations.
pub async fn list_coding_configs(State(state): State<SharedState>) -> Json<Value> {
    Json(coding_configs_response(&state))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CodingConfigPayload {
    id: i64,
    name: String,
    enabled: Option<bool>,
    monitored: Option<bool>,
    opencode_url: String,
    project_dir: String,
}

/// `POST /api/coding/configs`: create (`id <= 0`) or update a saved coding
/// monitor configuration. Only configuration paths/flags are stored.
pub async fn save_coding_config(
    State(state): State<SharedState>,
    payload: Result<Json<CodingConfigPayload>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(payload) = payload.map_err(crate::api::json_rejection)?;
    let name = payload.name.trim().to_string();
    if name.is_empty() || name.chars().count() > config::MAX_CODING_CONFIG_NAME_CHARS {
        return Err(ApiError::bad_request(format!(
            "配置名称必须为 1–{} 个字符",
            config::MAX_CODING_CONFIG_NAME_CHARS
        )));
    }
    let opencode_url = config::normalize_coding_opencode_url(&payload.opencode_url)
        .map_err(ApiError::bad_request)?;
    let project_dir = config::normalize_coding_project_dir(&payload.project_dir);
    let existing = state.store.list_coding_configs();
    let previous = if payload.id > 0 {
        Some(
            existing
                .iter()
                .find(|item| item.id == payload.id)
                .cloned()
                .ok_or_else(|| ApiError::new(404, "配置不存在"))?,
        )
    } else {
        None
    };
    if existing
        .iter()
        .any(|item| item.id != payload.id && item.name.trim().eq_ignore_ascii_case(&name))
    {
        return Err(ApiError::bad_request("配置名称已存在"));
    }
    if payload.id <= 0 && existing.len() >= config::MAX_CODING_CONFIGS {
        return Err(ApiError::bad_request(format!(
            "最多保存 {} 个开发监控配置",
            config::MAX_CODING_CONFIGS
        )));
    }
    let monitored_count = state.store.count_monitored_coding_configs();
    let was_monitored = previous
        .as_ref()
        .map(|item| item.monitored)
        .unwrap_or(false);
    let wants_monitored = match payload.monitored {
        Some(value) => value,
        None => previous
            .as_ref()
            .map(|item| item.monitored)
            .unwrap_or(monitored_count < config::MAX_MONITORED_CODING_CONFIGS),
    };
    if wants_monitored && !was_monitored && monitored_count >= config::MAX_MONITORED_CODING_CONFIGS
    {
        return Err(monitored_limit_error());
    }
    let config = CodingConfig {
        id: payload.id.max(0),
        name,
        enabled: payload
            .enabled
            .or_else(|| previous.as_ref().map(|item| item.enabled))
            .unwrap_or(true),
        monitored: wants_monitored,
        opencode_url,
        project_dir,
        ..CodingConfig::default()
    };
    let id = state
        .store
        .save_coding_config(&config)
        .map_err(|error| ApiError::new(500, format!("save coding config failed: {error}")))?
        .ok_or_else(|| ApiError::new(404, "配置不存在"))?;
    state.sync_coding();
    crate::platform::logging::log(
        "INFO",
        &format!("开发监控配置已保存 id={id} name={}", config.name),
    );
    let mut response = coding_configs_response(&state);
    if let Some(object) = response.as_object_mut() {
        object.insert("ok".into(), json!(true));
        object.insert("id".into(), json!(id));
    }
    Ok(Json(response))
}

/// `DELETE /api/coding/configs/{id}`
pub async fn delete_coding_config(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    if state.store.delete_coding_config(id) {
        state.sync_coding();
        crate::platform::logging::log("INFO", &format!("开发监控配置已删除 id={id}"));
        let mut response = coding_configs_response(&state);
        if let Some(object) = response.as_object_mut() {
            object.insert("ok".into(), json!(true));
            object.insert("id".into(), json!(id));
        }
        Ok(Json(response))
    } else {
        Err(ApiError::new(404, "配置不存在"))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CodingConfigMonitorPayload {
    monitored: bool,
}

/// `POST /api/coding/configs/{id}/monitor`: move a configuration between the
/// actively monitored set and history.
pub async fn move_coding_config(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    payload: Result<Json<CodingConfigMonitorPayload>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(payload) = payload.map_err(crate::api::json_rejection)?;
    let config = state
        .store
        .get_coding_config(id)
        .ok_or_else(|| ApiError::new(404, "配置不存在"))?;
    if payload.monitored
        && !config.monitored
        && state.store.count_monitored_coding_configs() >= config::MAX_MONITORED_CODING_CONFIGS
    {
        return Err(monitored_limit_error());
    }
    if config.monitored != payload.monitored {
        state
            .store
            .set_coding_config_monitored(id, payload.monitored);
        state.sync_coding();
        crate::platform::logging::log(
            "INFO",
            &format!(
                "开发监控配置已{} id={id} name={}",
                if payload.monitored {
                    "加入监控"
                } else {
                    "移入历史记录"
                },
                config.name
            ),
        );
    }
    let mut response = coding_configs_response(&state);
    if let Some(object) = response.as_object_mut() {
        object.insert("ok".into(), json!(true));
        object.insert("id".into(), json!(id));
        object.insert("config".into(), json!(state.store.get_coding_config(id)));
    }
    Ok(Json(response))
}

/// `POST /api/coding/configs/{id}/activate`: apply a saved coding monitor
/// configuration live and persist it as the current runtime settings.
pub async fn activate_coding_config(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let config = state
        .store
        .get_coding_config(id)
        .ok_or_else(|| ApiError::new(404, "配置不存在"))?;
    let mut settings = state.settings();
    settings.coding_enabled = config.enabled;
    settings.coding_opencode_url = config::normalize_coding_opencode_url(&config.opencode_url)
        .map_err(ApiError::bad_request)?;
    settings.coding_project_dir = config::normalize_coding_project_dir(&config.project_dir);
    state.update_settings(settings);
    crate::platform::logging::log(
        "INFO",
        &format!("已切换到开发监控配置 id={id} name={}", config.name),
    );
    Ok(Json(json!({
        "ok": true,
        "config": state.store.get_coding_config(id),
        "settings": state.settings(),
    })))
}

/// `POST /api/profiles/resolve`: preview which profile matches a label.
pub async fn resolve_profile(
    State(state): State<SharedState>,
    payload: Result<Json<speech::ResolveRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = payload.map_err(crate::api::json_rejection)?;
    let settings = state.settings();
    let profiles = state.store.list_profiles();
    let effective = speech::resolve_effective(&request, &settings, &profiles)?;
    Ok(Json(serde_json::to_value(effective).unwrap_or_default()))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct LogQuery {
    lines: Option<usize>,
    level: Option<String>,
    q: Option<String>,
}

/// `GET /api/logs`: tail the rotating log with level/text filters.
pub async fn logs(State(state): State<SharedState>, Query(query): Query<LogQuery>) -> Json<Value> {
    let tail = crate::platform::logging::read_tail(
        &state.data_dir.join("logs"),
        query.lines.unwrap_or(200),
        query.level.as_deref(),
        query.q.as_deref(),
    );
    Json(serde_json::to_value(tail).unwrap_or_default())
}

const MAX_DEVICE_LOG_ENTRIES: usize = 200;
const MAX_DEVICE_LOG_MESSAGE_CHARS: usize = 2048;

#[derive(Debug, Deserialize)]
pub struct DeviceLogEntry {
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DeviceLogsPayload {
    #[serde(default)]
    device: Option<String>,
    #[serde(default)]
    entries: Vec<DeviceLogEntry>,
}

fn sanitize_device_label(raw: Option<&str>) -> Option<String> {
    let label: String = raw?
        .chars()
        .filter(|ch| !ch.is_control() && *ch != '[' && *ch != ']')
        .take(64)
        .collect();
    let label = label.trim();
    if label.is_empty() {
        None
    } else {
        Some(label.to_string())
    }
}

fn normalize_device_log_level(raw: Option<&str>) -> &'static str {
    match raw.unwrap_or("").trim().to_ascii_uppercase().as_str() {
        "ERROR" | "ERR" | "FATAL" => "ERROR",
        "WARN" | "WARNING" => "WARN",
        _ => "INFO",
    }
}

fn normalize_device_log_message(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    let mut chars = trimmed.chars();
    let prefix: String = chars.by_ref().take(MAX_DEVICE_LOG_MESSAGE_CHARS).collect();
    if chars.next().is_some() {
        format!("{prefix}...")
    } else {
        prefix
    }
}

/// `POST /v1/device/logs`: accept a bounded batch of device-side log lines
/// from a LAN device and persist it to the rotating `device.log` file.
pub async fn ingest_device_logs(
    State(state): State<SharedState>,
    payload: Result<Json<DeviceLogsPayload>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(payload) = payload.map_err(crate::api::json_rejection)?;
    if payload.entries.len() > MAX_DEVICE_LOG_ENTRIES {
        return Err(ApiError::bad_request(format!(
            "entries must contain at most {MAX_DEVICE_LOG_ENTRIES} items"
        )));
    }
    let device = sanitize_device_label(payload.device.as_deref());
    let log_dir = state.data_dir.join("logs");
    let mut accepted = 0usize;
    for entry in &payload.entries {
        let message = entry
            .message
            .as_deref()
            .map(normalize_device_log_message)
            .unwrap_or_default();
        if message.is_empty() {
            continue;
        }
        let level = normalize_device_log_level(entry.level.as_deref());
        let line = match &device {
            Some(device) => format!("[{device}] {message}"),
            None => message,
        };
        crate::platform::logging::append_device_log(&log_dir, level, &line)
            .map_err(|error| ApiError::new(500, format!("write device log failed: {error}")))?;
        accepted += 1;
    }
    Ok(Json(json!({ "ok": true, "accepted": accepted })))
}

/// `GET /api/device-logs`: tail the device-side rotating log with filters.
pub async fn device_logs(
    State(state): State<SharedState>,
    Query(query): Query<LogQuery>,
) -> Json<Value> {
    let tail = crate::platform::logging::read_device_tail(
        &state.data_dir.join("logs"),
        query.lines.unwrap_or(200),
        query.level.as_deref(),
        query.q.as_deref(),
    );
    Json(serde_json::to_value(tail).unwrap_or_default())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct DeviceQuery {
    device_url: Option<String>,
}

fn device_base(raw: Option<&str>) -> Result<String, ApiError> {
    device::normalize_device_url(raw.unwrap_or("")).map_err(ApiError::bad_request)
}

/// `POST /api/devices/scan`
pub async fn device_scan(
    payload: Result<Json<crate::device::scan::ScanRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let request = device::json_payload(payload)?;
    let value = crate::device::scan::scan_devices(&request)
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct DeviceConfigurePayload {
    device_url: String,
}

/// `POST /api/device/configure`: write this service's LAN speech URL into the
/// selected device's personal-assistant configuration.
pub async fn device_configure(
    State(state): State<SharedState>,
    payload: Result<Json<DeviceConfigurePayload>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let payload = device::json_payload(payload)?;
    let base = device_base(Some(&payload.device_url))?;
    let value = device::configure_personal_assistant(&base, state.port).await?;
    Ok(Json(value))
}

fn music_device_error(error: device::DeviceError) -> ApiError {
    match error.status {
        Some(400) => ApiError::new(400, error.message),
        Some(413) => ApiError::new(413, error.message),
        Some(409) => ApiError::new(409, error.message),
        Some(507) => ApiError::new(507, error.message),
        _ => ApiError::from(error),
    }
}

/// `GET /api/device/music?device_url=<url>`
pub async fn device_music_list(Query(query): Query<DeviceQuery>) -> Result<Json<Value>, ApiError> {
    let base = device_base(query.device_url.as_deref())?;
    let value = device::list_music(&base)
        .await
        .map_err(music_device_error)?;
    Ok(Json(value))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct DeviceMusicUploadQuery {
    device_url: Option<String>,
    name: Option<String>,
    size: Option<String>,
    overwrite: Option<String>,
}

fn query_flag(value: Option<&str>) -> bool {
    matches!(
        value.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

/// `POST /api/device/music/upload?device_url=<url>&name=<name>&size=<bytes>[&overwrite=1]`
///
/// The raw request body is streamed to the device in 32 KiB chunks; nothing is
/// persisted by the Hub and no content is logged.
pub async fn device_music_upload(
    Query(query): Query<DeviceMusicUploadQuery>,
    request: Request,
) -> Result<Json<Value>, ApiError> {
    let base = device_base(query.device_url.as_deref())?;
    let name = device::validate_music_filename(query.name.as_deref().unwrap_or(""))
        .map_err(ApiError::bad_request)?;
    let size_text = query.size.as_deref().unwrap_or("").trim();
    if size_text.is_empty() {
        return Err(ApiError::bad_request("缺少文件大小参数 size"));
    }
    let size = size_text
        .parse::<u64>()
        .map_err(|_| ApiError::bad_request("文件大小参数 size 无效"))?;
    if size == 0 {
        return Err(ApiError::bad_request("文件大小必须大于 0"));
    }
    if size > device::MAX_MUSIC_UPLOAD_BYTES {
        return Err(ApiError::new(
            413,
            format!(
                "文件超过最大上传大小（{} MiB）",
                device::MAX_MUSIC_UPLOAD_BYTES / (1024 * 1024)
            ),
        ));
    }
    if let Some(value) = request.headers().get(header::CONTENT_LENGTH)
        && let Some(text) = value.to_str().ok()
        && let Ok(length) = text.trim().parse::<u64>()
        && length != size
    {
        return Err(ApiError::bad_request("Content-Length 与 size 不一致"));
    }
    let overwrite = query_flag(query.overwrite.as_deref());
    let stream = request.into_body().into_data_stream();
    let value = device::upload_music(&base, &name, size, overwrite, stream)
        .await
        .map_err(music_device_error)?;
    Ok(Json(value))
}

/// `DELETE /api/device/music/{name}?device_url=<url>`
pub async fn device_music_delete(
    Path(raw_name): Path<String>,
    Query(query): Query<DeviceQuery>,
) -> Result<Json<Value>, ApiError> {
    let base = device_base(query.device_url.as_deref())?;
    let name = device::validate_music_filename(&raw_name).map_err(ApiError::bad_request)?;
    let value = device::delete_music(&base, &name)
        .await
        .map_err(music_device_error)?;
    Ok(Json(value))
}

/// `GET /api/device/gif?device_url=<url>`
pub async fn device_gif_list(Query(query): Query<DeviceQuery>) -> Result<Json<Value>, ApiError> {
    let base = device_base(query.device_url.as_deref())?;
    let value = device::list_gif(&base)
        .await
        .map_err(music_device_error)?;
    Ok(Json(value))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct DeviceGifUploadQuery {
    device_url: Option<String>,
    name: Option<String>,
    size: Option<String>,
    overwrite: Option<String>,
}

/// `POST /api/device/gif/upload?device_url=<url>&name=<name>&size=<bytes>[&overwrite=1]`
///
/// The raw GIF body is buffered only long enough to convert it in memory and
/// send JPEG frames to the device; it is never persisted or logged by the Hub.
pub async fn device_gif_upload(
    Query(query): Query<DeviceGifUploadQuery>,
    request: Request,
) -> Result<Json<Value>, ApiError> {
    let base = device_base(query.device_url.as_deref())?;
    let name = device::validate_gif_filename(query.name.as_deref().unwrap_or(""))
        .map_err(ApiError::bad_request)?;
    let size_text = query.size.as_deref().unwrap_or("").trim();
    if size_text.is_empty() {
        return Err(ApiError::bad_request("缺少文件大小参数 size"));
    }
    let size = size_text
        .parse::<u64>()
        .map_err(|_| ApiError::bad_request("文件大小参数 size 无效"))?;
    if size == 0 {
        return Err(ApiError::bad_request("文件大小必须大于 0"));
    }
    if size > device::gif::MAX_GIF_UPLOAD_BYTES {
        return Err(ApiError::new(
            413,
            format!(
                "GIF 文件超过最大上传大小（{} MiB）",
                device::gif::MAX_GIF_UPLOAD_BYTES / (1024 * 1024)
            ),
        ));
    }
    if let Some(value) = request.headers().get(header::CONTENT_LENGTH)
        && let Some(text) = value.to_str().ok()
        && let Ok(length) = text.trim().parse::<u64>()
        && length != size
    {
        return Err(ApiError::bad_request("Content-Length 与 size 不一致"));
    }
    let limit = device::gif::MAX_GIF_UPLOAD_BYTES as usize + 1;
    let body = axum::body::to_bytes(request.into_body(), limit)
        .await
        .map_err(|error| {
            let text = error.to_string();
            if text.contains("length limit") {
                ApiError::new(
                    413,
                    format!(
                        "GIF 文件超过最大上传大小（{} MiB）",
                        device::gif::MAX_GIF_UPLOAD_BYTES / (1024 * 1024)
                    ),
                )
            } else {
                ApiError::bad_request(format!("读取上传数据失败：{text}"))
            }
        })?;
    let overwrite = query_flag(query.overwrite.as_deref());
    let value = device::upload_gif(&base, &name, size, overwrite, body.to_vec())
        .await
        .map_err(music_device_error)?;
    Ok(Json(value))
}

/// `DELETE /api/device/gif?device_url=<url>`
pub async fn device_gif_delete(Query(query): Query<DeviceQuery>) -> Result<Json<Value>, ApiError> {
    let base = device_base(query.device_url.as_deref())?;
    let value = device::delete_gif(&base)
        .await
        .map_err(music_device_error)?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct DeviceMcpCommandPayload {
    device_url: String,
}

/// `GET /api/device/mcp/configs`
pub async fn device_mcp_configs_list(State(state): State<SharedState>) -> Json<Value> {
    Json(json!({ "configs": state.device.list_mcp_configs() }))
}

/// `GET /api/device/mcp/configs/{id}`
pub async fn device_mcp_config_get(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let config = state
        .device
        .get_mcp_config(&id)
        .ok_or_else(|| ApiError::new(404, "MCP 配置不存在"))?;
    Ok(Json(json!({ "config": config })))
}

/// `POST /api/device/mcp/configs`
pub async fn device_mcp_config_create(
    State(state): State<SharedState>,
    payload: Result<Json<device::McpConfigInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let input = device::json_payload(payload)?;
    let config = state.device.create_mcp_config(&input)?;
    Ok(Json(json!({ "ok": true, "config": config })))
}

/// `PUT /api/device/mcp/configs/{id}`
pub async fn device_mcp_config_update(
    State(state): State<SharedState>,
    Path(id): Path<String>,
    payload: Result<Json<device::McpConfigInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let input = device::json_payload(payload)?;
    let config = state.device.update_mcp_config(&id, &input)?;
    Ok(Json(json!({ "ok": true, "config": config })))
}

/// `DELETE /api/device/mcp/configs/{id}`
pub async fn device_mcp_config_delete(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    state.device.delete_mcp_config(&id)?;
    Ok(Json(json!({ "ok": true })))
}

/// `GET /api/device/mcp/configs/{id}/status?device_url=...`
pub async fn device_mcp_config_status(
    State(state): State<SharedState>,
    Path(id): Path<String>,
    Query(query): Query<DeviceQuery>,
) -> Result<Json<Value>, ApiError> {
    let base = device_base(query.device_url.as_deref())?;
    let config = state
        .device
        .get_mcp_config(&id)
        .ok_or_else(|| ApiError::new(404, "MCP 配置不存在"))?;
    let value = device::mcp_status_for_config(&base, &config).await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct DeviceMcpConfigDeployPayload {
    device_url: String,
    #[serde(default)]
    config: Option<Value>,
    #[serde(default)]
    credentials: Option<Value>,
}

/// `POST /api/device/mcp/configs/{id}/deploy`
pub async fn device_mcp_config_deploy(
    State(state): State<SharedState>,
    Path(id): Path<String>,
    payload: Result<Json<DeviceMcpConfigDeployPayload>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let payload = device::json_payload(payload)?;
    let base = device_base(Some(&payload.device_url))?;
    let config = state
        .device
        .get_mcp_config(&id)
        .ok_or_else(|| ApiError::new(404, "MCP 配置不存在"))?;
    let secret_payload = match (&payload.config, &payload.credentials) {
        (Some(_), Some(_)) => {
            return Err(ApiError::bad_request("config 与 credentials 只能提供一个"));
        }
        (Some(value), None) => Some(value),
        (None, Some(value)) => Some(value),
        (None, None) => None,
    };
    if let Some(value) = secret_payload {
        device::validate_mcp_config_payload(&config, value).map_err(ApiError::bad_request)?;
    }
    let value = device::mcp_deploy_config(&base, &config, secret_payload).await?;
    Ok(Json(value))
}

/// `POST /api/device/mcp/configs/{id}/verify`
pub async fn device_mcp_config_verify(
    State(state): State<SharedState>,
    Path(id): Path<String>,
    payload: Result<Json<DeviceMcpCommandPayload>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let payload = device::json_payload(payload)?;
    let base = device_base(Some(&payload.device_url))?;
    let config = state
        .device
        .get_mcp_config(&id)
        .ok_or_else(|| ApiError::new(404, "MCP 配置不存在"))?;
    let value = device::mcp_verify_config(&base, &config).await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct DeviceBackupStartPayload {
    device_url: String,
    #[serde(default)]
    exclude: Vec<String>,
}

/// `POST /api/device/backups`
pub async fn device_backup_start(
    State(state): State<SharedState>,
    payload: Result<Json<DeviceBackupStartPayload>, JsonRejection>,
) -> Result<(StatusCode, Json<device::BackupJob>), ApiError> {
    let payload = device::json_payload(payload)?;
    let job = device::start_backup(state, &payload.device_url, &payload.exclude)?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

/// `GET /api/device/backups`
pub async fn device_backups_list(State(state): State<SharedState>) -> Json<Value> {
    Json(json!({ "backups": state.device.list_jobs() }))
}

/// `GET /api/device/backups/jobs/{id}`
pub async fn device_backup_job(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<Json<device::BackupJob>, ApiError> {
    state
        .device
        .get_job(&id)
        .map(Json)
        .ok_or_else(|| ApiError::new(404, "备份不存在"))
}

/// `GET /api/device/backups/{id}/download`
pub async fn device_backup_download(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    device::download_backup(&state, &id).await
}

/// `DELETE /api/device/backups/{id}`
pub async fn device_backup_delete(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    device::delete_backup(&state, &id).await?;
    Ok(Json(json!({ "ok": true })))
}

/// `GET /api/metrics`: metrics over retained request records plus cache stats.
pub async fn metrics(State(state): State<SharedState>) -> Json<Value> {
    Json(json!({
        "metrics": state.store.request_metrics(),
        "cache": state.cache.stats(),
        "disk_cache": state.disk_cache.stats(),
        "storage": storage_sizes(&state),
    }))
}

fn audio_download_response(id: i64, audio: RequestAudio) -> Response {
    let format = config::AudioFormat::parse(&audio.format);
    let (mime, extension) = match format {
        Some(format) => (format.mime(), format.as_str()),
        None => ("application/octet-stream", "bin"),
    };
    let mut response = Response::new(Body::from(audio.data));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(disposition) =
        HeaderValue::from_str(&format!("inline; filename=\"tts-{id}.{extension}\""))
    {
        headers.insert(header::CONTENT_DISPOSITION, disposition);
    }
    response
}

/// `GET /api/requests/{id}/audio`: return the synthesized audio file stored
/// with a recent request.
pub async fn request_audio(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let audio = state
        .store
        .request_audio(id)
        .ok_or_else(|| ApiError::new(404, "audio not found"))?;
    Ok(audio_download_response(id, audio))
}

/// `GET /api/requests/group/{id}/audio`: return the merged audio for a
/// complete segmented request group, where `{id}` is the group leader.
pub async fn request_group_audio(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let audio = state
        .store
        .request_group_audio(id)
        .map_err(|detail| ApiError::new(409, detail))?
        .ok_or_else(|| ApiError::new(404, "request group not found"))?;
    Ok(audio_download_response(id, audio))
}

/// `POST /api/cache/reset`
pub async fn cache_reset(State(state): State<SharedState>) -> Json<Value> {
    state.cache.reset();
    state.disk_cache.clear();
    crate::platform::logging::log("INFO", "分段缓存已手动清空");
    Json(json!({
        "ok": true,
        "cache": state.cache.stats(),
        "disk_cache": state.disk_cache.stats()
    }))
}

/// `GET /api/autostart`
pub async fn autostart_get(
    State(state): State<SharedState>,
) -> Json<crate::platform::autostart::AutostartStatus> {
    Json(crate::platform::autostart::status(
        &state.data_dir,
        state.port,
    ))
}

#[derive(Debug, Deserialize)]
pub struct AutostartPayload {
    enabled: bool,
}

/// `POST /api/autostart`
pub async fn autostart_post(
    State(state): State<SharedState>,
    payload: Result<Json<AutostartPayload>, JsonRejection>,
) -> Result<Json<crate::platform::autostart::AutostartStatus>, ApiError> {
    let Json(payload) = payload.map_err(crate::api::json_rejection)?;
    let status =
        crate::platform::autostart::set_enabled(payload.enabled, &state.data_dir, state.port)
            .map_err(|error| ApiError::new(500, error))?;
    crate::platform::logging::log(
        "INFO",
        &format!("开机自启已{}", if status.enabled { "开启" } else { "关闭" }),
    );
    Ok(Json(status))
}

/// `POST /api/open-data`
pub async fn open_data(State(state): State<SharedState>) -> Result<Json<Value>, ApiError> {
    if crate::platform::browser::open_folder(&state.data_dir) {
        Ok(Json(
            json!({ "ok": true, "path": state.data_dir.display().to_string() }),
        ))
    } else {
        Err(ApiError::new(500, "打开数据目录失败"))
    }
}

/// `POST /api/restart`: start a replacement process that waits for this
/// instance to release the single-instance mutex, then shut down.
pub async fn restart(State(state): State<SharedState>) -> Result<Json<Value>, ApiError> {
    let exe = std::env::current_exe()
        .map_err(|error| ApiError::new(500, format!("无法确定当前可执行文件路径：{error}")))?;
    let mut command = std::process::Command::new(&exe);
    command
        .arg("--restart")
        .arg("--no-open")
        .arg("--port")
        .arg(state.port.to_string())
        .arg("--data-dir")
        .arg(&state.data_dir);
    let child = command.spawn().map_err(|error| {
        crate::platform::logging::log("WARN", &format!("重启：启动新进程失败：{error}"));
        ApiError::new(500, format!("启动新进程失败：{error}"))
    })?;
    crate::platform::logging::log(
        "INFO",
        &format!("管理页请求重启：新进程 pid {}", child.id()),
    );
    let quit = state.quit.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        quit.notify_one();
    });
    Ok(Json(json!({ "ok": true, "pid": child.id() })))
}

/// `POST /api/shutdown`
pub async fn shutdown(State(state): State<SharedState>) -> Json<Value> {
    crate::platform::logging::log("INFO", "管理页请求退出服务");
    let quit = state.quit.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        quit.notify_one();
    });
    Json(json!({ "ok": true }))
}
