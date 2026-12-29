//! Personal assistant snapshot aggregation: weather, schedule and todos.
//!
//! External weather/calendar data is fetched and cached on the server so the
//! device never talks to third-party services and never stores third-party
//! credentials. Todos and provider settings are persisted in the local SQLite
//! settings table. The public snapshot endpoint only returns bounded JSON.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::Mutex;

use crate::store::{Store, now_ms};

const SETTINGS_KEY: &str = "assistant.settings.v1";
const TODOS_KEY: &str = "assistant.todos.v1";
const MAX_LOCATION_CHARS: usize = 80;
const MAX_TODO_TITLE_CHARS: usize = 120;
const MAX_TODO_DUE_CHARS: usize = 32;
const MAX_TODOS: usize = 100;
const SNAPSHOT_TODO_ITEMS: usize = 30;
const MAX_SCHEDULE_EVENTS: usize = 30;
const MAX_ICS_BYTES: usize = 1024 * 1024;
const MAX_PROVIDER_RETRY: Duration = Duration::from_secs(30);
const WEATHER_GEOCODE_URL: &str = "https://geocoding-api.open-meteo.com/v1/search";
const WEATHER_FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AssistantSettings {
    pub weather_enabled: bool,
    pub weather_location: String,
    pub weather_latitude: Option<f64>,
    pub weather_longitude: Option<f64>,
    pub weather_temperature_unit: String,
    pub weather_refresh_minutes: u64,
    pub schedule_enabled: bool,
    pub schedule_ics_url: String,
    pub schedule_refresh_minutes: u64,
    pub schedule_days_ahead: u32,
    pub todo_enabled: bool,
}

impl Default for AssistantSettings {
    fn default() -> Self {
        Self {
            weather_enabled: false,
            weather_location: String::new(),
            weather_latitude: None,
            weather_longitude: None,
            weather_temperature_unit: "celsius".into(),
            weather_refresh_minutes: 15,
            schedule_enabled: false,
            schedule_ics_url: String::new(),
            schedule_refresh_minutes: 10,
            schedule_days_ahead: 14,
            todo_enabled: true,
        }
    }
}

impl AssistantSettings {
    fn normalize(mut self) -> Self {
        self.weather_location = truncate_chars(self.weather_location.trim(), MAX_LOCATION_CHARS);
        self.weather_temperature_unit = if self
            .weather_temperature_unit
            .eq_ignore_ascii_case("fahrenheit")
        {
            "fahrenheit".into()
        } else {
            "celsius".into()
        };
        self.weather_refresh_minutes = self.weather_refresh_minutes.clamp(5, 360);
        if self.weather_latitude.is_some() != self.weather_longitude.is_some() {
            self.weather_latitude = None;
            self.weather_longitude = None;
        }
        if !valid_latitude(self.weather_latitude.unwrap_or(0.0))
            || !valid_longitude(self.weather_longitude.unwrap_or(0.0))
        {
            self.weather_latitude = None;
            self.weather_longitude = None;
        }
        self.schedule_ics_url = normalize_ics_url(self.schedule_ics_url.trim()).unwrap_or_default();
        self.schedule_refresh_minutes = self.schedule_refresh_minutes.clamp(5, 360);
        self.schedule_days_ahead = self.schedule_days_ahead.clamp(1, 60);
        self
    }
}

fn deserialize_present_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AssistantSettingsPayload {
    pub weather_enabled: Option<bool>,
    pub weather_location: Option<String>,
    #[serde(deserialize_with = "deserialize_present_option")]
    pub weather_latitude: Option<Option<f64>>,
    #[serde(deserialize_with = "deserialize_present_option")]
    pub weather_longitude: Option<Option<f64>>,
    pub weather_temperature_unit: Option<String>,
    pub weather_refresh_minutes: Option<u64>,
    pub schedule_enabled: Option<bool>,
    pub schedule_ics_url: Option<String>,
    pub clear_schedule_ics_url: Option<bool>,
    pub schedule_refresh_minutes: Option<u64>,
    pub schedule_days_ahead: Option<u32>,
    pub todo_enabled: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct TodoMutation {
    pub action: String,
    pub id: Option<u64>,
    pub title: Option<String>,
    pub done: Option<bool>,
    pub due: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TodoItem {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub due: Option<String>,
    #[serde(default)]
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Default)]
struct ProviderCache {
    data: Option<Value>,
    fetched_at: Option<Instant>,
    fetched_epoch_ms: Option<u64>,
    last_attempt: Option<Instant>,
    last_error: Option<String>,
    error_code: Option<String>,
}

struct Inner {
    settings: AssistantSettings,
    weather: ProviderCache,
    schedule: ProviderCache,
}

pub struct AssistantService {
    store: Arc<Store>,
    client: reqwest::Client,
    inner: Mutex<Inner>,
}

impl AssistantService {
    pub fn new(store: Arc<Store>) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(6))
            .user_agent(format!("esp-claw-assistant/{}", crate::config::VERSION))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let settings = load_settings(&store);
        Self {
            store,
            client,
            inner: Mutex::new(Inner {
                settings,
                weather: ProviderCache::default(),
                schedule: ProviderCache::default(),
            }),
        }
    }

    pub async fn admin_state(&self) -> Value {
        let (settings, weather, schedule) = {
            let inner = self.inner.lock().await;
            (
                public_settings(&inner.settings),
                provider_status(&inner.weather),
                provider_status(&inner.schedule),
            )
        };
        let todos = load_todos(&self.store);
        json!({
            "ok": true,
            "settings": settings,
            "todos": todos,
            "cache": {
                "weather": weather,
                "schedule": schedule,
            },
        })
    }

    pub async fn update_settings(
        &self,
        payload: AssistantSettingsPayload,
    ) -> Result<Value, String> {
        if let Some(latitude) = payload.weather_latitude.and_then(|value| value)
            && !valid_latitude(latitude)
        {
            return Err("天气纬度需在 -90 到 90 之间".into());
        }
        if let Some(longitude) = payload.weather_longitude.and_then(|value| value)
            && !valid_longitude(longitude)
        {
            return Err("天气经度需在 -180 到 180 之间".into());
        }
        if let Some(url) = payload.schedule_ics_url.as_deref() {
            let trimmed = url.trim();
            if !trimmed.is_empty() && normalize_ics_url(trimmed).is_none() {
                return Err("日程地址仅支持 http、https 或 webcal URL".into());
            }
        }
        let mut changed = false;
        {
            let mut inner = self.inner.lock().await;
            let previous = inner.settings.clone();
            let mut next = previous.clone();
            if let Some(value) = payload.weather_enabled {
                next.weather_enabled = value;
            }
            if let Some(value) = payload.weather_location {
                next.weather_location = value;
            }
            if let Some(value) = payload.weather_latitude {
                next.weather_latitude = value;
            }
            if let Some(value) = payload.weather_longitude {
                next.weather_longitude = value;
            }
            if let Some(value) = payload.weather_temperature_unit {
                next.weather_temperature_unit = value;
            }
            if let Some(value) = payload.weather_refresh_minutes {
                next.weather_refresh_minutes = value;
            }
            if let Some(value) = payload.schedule_enabled {
                next.schedule_enabled = value;
            }
            if payload.clear_schedule_ics_url == Some(true) {
                next.schedule_ics_url.clear();
            } else if let Some(value) = payload.schedule_ics_url {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    next.schedule_ics_url = trimmed.to_string();
                }
            }
            if let Some(value) = payload.schedule_refresh_minutes {
                next.schedule_refresh_minutes = value;
            }
            if let Some(value) = payload.schedule_days_ahead {
                next.schedule_days_ahead = value;
            }
            if let Some(value) = payload.todo_enabled {
                next.todo_enabled = value;
            }
            let next = next.normalize();
            let weather_changed = previous.weather_enabled != next.weather_enabled
                || previous.weather_location != next.weather_location
                || previous.weather_latitude != next.weather_latitude
                || previous.weather_longitude != next.weather_longitude
                || previous.weather_temperature_unit != next.weather_temperature_unit;
            let schedule_changed = previous.schedule_enabled != next.schedule_enabled
                || previous.schedule_ics_url != next.schedule_ics_url
                || previous.schedule_days_ahead != next.schedule_days_ahead;
            if weather_changed {
                inner.weather = ProviderCache::default();
            }
            if schedule_changed {
                inner.schedule = ProviderCache::default();
            }
            if next != previous {
                save_settings(&self.store, &next);
                changed = true;
            }
            inner.settings = next;
        }
        if changed {
            crate::logging::log("INFO", "assistant settings updated");
        }
        Ok(self.admin_state().await)
    }

    pub async fn mutate_todo(&self, payload: TodoMutation) -> Result<Vec<TodoItem>, String> {
        let mut todos = load_todos(&self.store);
        match payload.action.as_str() {
            "add" => {
                let title = normalize_todo_title(payload.title.as_deref())?;
                if todos.len() >= MAX_TODOS {
                    return Err(format!("待办最多保存 {MAX_TODOS} 条"));
                }
                let id = todos.iter().map(|item| item.id).max().unwrap_or(0) + 1;
                todos.push(TodoItem {
                    id,
                    title,
                    done: false,
                    due: normalize_due(payload.due.as_deref()),
                    created_at_ms: now_ms(),
                });
            }
            "update" => {
                let id = payload.id.ok_or_else(|| "缺少待办 ID".to_string())?;
                let item = todos
                    .iter_mut()
                    .find(|item| item.id == id)
                    .ok_or_else(|| "待办不存在".to_string())?;
                if let Some(title) = payload.title.as_deref() {
                    item.title = normalize_todo_title(Some(title))?;
                }
                if let Some(done) = payload.done {
                    item.done = done;
                }
                if let Some(due) = payload.due.as_deref() {
                    let trimmed = due.trim();
                    item.due = if trimmed.is_empty() {
                        None
                    } else {
                        normalize_due(Some(trimmed))
                    };
                }
            }
            "delete" => {
                let id = payload.id.ok_or_else(|| "缺少待办 ID".to_string())?;
                let before = todos.len();
                todos.retain(|item| item.id != id);
                if todos.len() == before {
                    return Err("待办不存在".into());
                }
            }
            "clear_done" => {
                todos.retain(|item| !item.done);
            }
            _ => return Err("不支持的待办操作".into()),
        }
        save_todos(&self.store, &todos)?;
        Ok(todos)
    }

    /// Build the aggregated device snapshot, refreshing stale providers.
    pub async fn snapshot(&self, force: bool) -> Value {
        let (settings, do_weather, do_schedule) = {
            let inner = self.inner.lock().await;
            let settings = inner.settings.clone();
            let weather_ttl = Duration::from_secs(settings.weather_refresh_minutes * 60);
            let schedule_ttl = Duration::from_secs(settings.schedule_refresh_minutes * 60);
            let do_weather =
                settings.weather_enabled && provider_due(&inner.weather, weather_ttl, force);
            let do_schedule =
                settings.schedule_enabled && provider_due(&inner.schedule, schedule_ttl, force);
            (settings, do_weather, do_schedule)
        };

        if do_weather || do_schedule {
            let weather_fut = async {
                if do_weather {
                    Some(fetch_weather(&self.client, &settings).await)
                } else {
                    None
                }
            };
            let schedule_fut = async {
                if do_schedule {
                    Some(fetch_schedule(&self.client, &settings).await)
                } else {
                    None
                }
            };
            let (weather_result, schedule_result) = tokio::join!(weather_fut, schedule_fut);
            let mut inner = self.inner.lock().await;
            if let Some(result) = weather_result {
                apply_provider_result(&mut inner.weather, result);
            }
            if let Some(result) = schedule_result {
                apply_provider_result(&mut inner.schedule, result);
            }
        }

        let inner = self.inner.lock().await;
        let todos = load_todos(&self.store);
        build_snapshot(&inner, &todos)
    }
}

// Snapshot building helpers are intentionally kept pure over the locked state.

fn truncate_chars(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn valid_latitude(value: f64) -> bool {
    value.is_finite() && (-90.0..=90.0).contains(&value)
}

fn valid_longitude(value: f64) -> bool {
    value.is_finite() && (-180.0..=180.0).contains(&value)
}

fn normalize_ics_url(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.chars().count() > 1024 {
        return None;
    }
    let rewritten = if let Some(rest) = raw.strip_prefix("webcal://") {
        format!("https://{rest}")
    } else if let Some(rest) = raw.strip_prefix("webcals://") {
        format!("https://{rest}")
    } else {
        raw.to_string()
    };
    let parsed = reqwest::Url::parse(&rewritten).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    Some(rewritten)
}

fn load_settings(store: &Store) -> AssistantSettings {
    store
        .get_setting(SETTINGS_KEY)
        .and_then(|raw| serde_json::from_str::<AssistantSettings>(&raw).ok())
        .unwrap_or_default()
        .normalize()
}

fn save_settings(store: &Store, settings: &AssistantSettings) {
    if let Ok(raw) = serde_json::to_string(settings) {
        store.set_setting(SETTINGS_KEY, &raw);
    }
}

fn load_todos(store: &Store) -> Vec<TodoItem> {
    let mut items = store
        .get_setting(TODOS_KEY)
        .and_then(|raw| serde_json::from_str::<Vec<TodoItem>>(&raw).ok())
        .unwrap_or_default();
    for item in &mut items {
        item.title = truncate_chars(item.title.trim(), MAX_TODO_TITLE_CHARS);
        item.due = item
            .due
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| truncate_chars(value, MAX_TODO_DUE_CHARS));
    }
    items.retain(|item| !item.title.is_empty());
    items.truncate(MAX_TODOS);
    items
}

fn save_todos(store: &Store, todos: &[TodoItem]) -> Result<(), String> {
    let raw = serde_json::to_string(todos).map_err(|error| error.to_string())?;
    store.set_setting(TODOS_KEY, &raw);
    Ok(())
}

fn normalize_todo_title(raw: Option<&str>) -> Result<String, String> {
    let title = truncate_chars(raw.unwrap_or("").trim(), MAX_TODO_TITLE_CHARS);
    if title.is_empty() {
        return Err("待办内容不能为空".into());
    }
    Ok(title)
}

fn normalize_due(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| truncate_chars(value, MAX_TODO_DUE_CHARS))
}

fn public_settings(settings: &AssistantSettings) -> Value {
    let (ics_host, ics_configured) = match normalize_ics_url(&settings.schedule_ics_url) {
        Some(url) => {
            let host = reqwest::Url::parse(&url)
                .ok()
                .and_then(|parsed| parsed.host_str().map(str::to_string));
            (host, true)
        }
        None => (None, false),
    };
    json!({
        "weather_enabled": settings.weather_enabled,
        "weather_location": settings.weather_location,
        "weather_latitude": settings.weather_latitude,
        "weather_longitude": settings.weather_longitude,
        "weather_temperature_unit": settings.weather_temperature_unit,
        "weather_refresh_minutes": settings.weather_refresh_minutes,
        "schedule_enabled": settings.schedule_enabled,
        "schedule_ics_url_set": ics_configured,
        "schedule_ics_url_host": ics_host,
        "schedule_refresh_minutes": settings.schedule_refresh_minutes,
        "schedule_days_ahead": settings.schedule_days_ahead,
        "todo_enabled": settings.todo_enabled,
    })
}

fn provider_status(cache: &ProviderCache) -> Value {
    json!({
        "available": cache.data.is_some(),
        "stale": cache.data.is_some() && cache.last_error.is_some(),
        "updated_at": cache.fetched_epoch_ms,
        "error_code": cache.error_code,
        "error": cache.last_error,
    })
}

fn provider_due(cache: &ProviderCache, ttl: Duration, force: bool) -> bool {
    if force {
        return true;
    }
    if cache.error_code.as_deref() == Some("not_configured") {
        return false;
    }
    let retry = ttl.min(MAX_PROVIDER_RETRY);
    if let Some(attempt) = cache.last_attempt
        && cache.last_error.is_some()
        && attempt.elapsed() < retry
    {
        return false;
    }
    match cache.fetched_at {
        Some(fetched_at) => fetched_at.elapsed() >= ttl,
        None => true,
    }
}

fn apply_provider_result(cache: &mut ProviderCache, result: Result<Value, (String, String)>) {
    cache.last_attempt = Some(Instant::now());
    match result {
        Ok(data) => {
            cache.data = Some(data);
            cache.fetched_at = Some(Instant::now());
            cache.fetched_epoch_ms = Some(now_ms());
            cache.last_error = None;
            cache.error_code = None;
        }
        Err((code, message)) => {
            cache.last_error = Some(message);
            cache.error_code = Some(code);
        }
    }
}

fn provider_snapshot(enabled: bool, cache: &ProviderCache) -> Value {
    let mut object = Map::new();
    object.insert("enabled".into(), Value::Bool(enabled));
    if !enabled {
        object.insert("available".into(), Value::Bool(false));
        object.insert("stale".into(), Value::Bool(false));
        object.insert("updated_at".into(), Value::Null);
        object.insert("error_code".into(), Value::Null);
        return Value::Object(object);
    }
    if let Some(Value::Object(data)) = &cache.data {
        for (key, value) in data {
            object.insert(key.clone(), value.clone());
        }
    }
    object.insert("available".into(), Value::Bool(cache.data.is_some()));
    object.insert(
        "stale".into(),
        Value::Bool(cache.data.is_some() && cache.last_error.is_some()),
    );
    object.insert(
        "updated_at".into(),
        cache
            .fetched_epoch_ms
            .map(Value::from)
            .unwrap_or(Value::Null),
    );
    object.insert(
        "error_code".into(),
        cache
            .error_code
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    Value::Object(object)
}

fn build_snapshot(inner: &Inner, todos: &[TodoItem]) -> Value {
    let settings = &inner.settings;
    let weather = provider_snapshot(settings.weather_enabled, &inner.weather);
    let schedule = provider_snapshot(settings.schedule_enabled, &inner.schedule);

    let mut sorted_todos: Vec<&TodoItem> = todos.iter().collect();
    sorted_todos.sort_by(|left, right| {
        left.done
            .cmp(&right.done)
            .then_with(|| left.due.cmp(&right.due))
            .then_with(|| left.id.cmp(&right.id))
    });
    let open_count = todos.iter().filter(|item| !item.done).count();
    let done_count = todos.len() - open_count;
    let truncated = sorted_todos.len() > SNAPSHOT_TODO_ITEMS;
    let items: Vec<Value> = sorted_todos
        .into_iter()
        .take(SNAPSHOT_TODO_ITEMS)
        .map(|item| {
            json!({
                "id": item.id,
                "title": item.title,
                "done": item.done,
                "due": item.due,
            })
        })
        .collect();
    let todo = if settings.todo_enabled {
        json!({
            "enabled": true,
            "available": true,
            "updated_at": now_ms(),
            "open_count": open_count,
            "done_count": done_count,
            "items": items,
            "truncated": truncated,
        })
    } else {
        json!({
            "enabled": false,
            "available": false,
            "updated_at": null,
            "open_count": 0,
            "done_count": 0,
            "items": [],
            "truncated": false,
        })
    };

    json!({
        "ok": true,
        "version": 1,
        "generated_at": now_ms(),
        "weather": weather,
        "schedule": schedule,
        "todo": todo,
    })
}

fn error_result(code: &str, message: impl Into<String>) -> Result<Value, (String, String)> {
    Err((code.to_string(), message.into()))
}

async fn fetch_weather(
    client: &reqwest::Client,
    settings: &AssistantSettings,
) -> Result<Value, (String, String)> {
    let (latitude, longitude, location) =
        match (settings.weather_latitude, settings.weather_longitude) {
            (Some(latitude), Some(longitude)) => {
                let label = if settings.weather_location.trim().is_empty() {
                    "当前位置".to_string()
                } else {
                    settings.weather_location.trim().to_string()
                };
                (latitude, longitude, label)
            }
            _ => {
                let query = settings.weather_location.trim();
                if query.is_empty() {
                    return error_result("not_configured", "未配置天气地点或经纬度");
                }
                geocode(client, query).await?
            }
        };

    let temperature_unit = if settings.weather_temperature_unit == "fahrenheit" {
        "fahrenheit"
    } else {
        "celsius"
    };
    let url = reqwest::Url::parse_with_params(
        WEATHER_FORECAST_URL,
        &[
            ("latitude", latitude.to_string()),
            ("longitude", longitude.to_string()),
            (
                "current",
                "temperature_2m,relative_humidity_2m,apparent_temperature,weather_code,wind_speed_10m,is_day".into(),
            ),
            (
                "daily",
                "weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max".into(),
            ),
            ("timezone", "auto".into()),
            ("forecast_days", "4".into()),
            ("temperature_unit", temperature_unit.into()),
            ("wind_speed_unit", "kmh".into()),
        ],
    )
    .map_err(|_| ("request_error".to_string(), "无法构造天气请求".to_string()))?;
    let response = client.get(url).send().await.map_err(request_error)?;
    let status = response.status();
    if !status.is_success() {
        return error_result(
            "http_error",
            format!("天气接口返回 HTTP {}", status.as_u16()),
        );
    }
    let value: Value = response.json().await.map_err(|error| {
        if error.is_timeout() {
            ("timeout".to_string(), "天气接口响应超时".to_string())
        } else {
            (
                "parse_error".to_string(),
                "天气接口返回的数据无法解析".to_string(),
            )
        }
    })?;
    let mut data = parse_weather_payload(&value, &location)?;
    if let Some(object) = data.as_object_mut() {
        object.insert("source".into(), Value::String("open-meteo".into()));
    }
    Ok(data)
}

async fn geocode(
    client: &reqwest::Client,
    query: &str,
) -> Result<(f64, f64, String), (String, String)> {
    let url = reqwest::Url::parse_with_params(
        WEATHER_GEOCODE_URL,
        &[
            ("name", query),
            ("count", "1"),
            ("language", "zh"),
            ("format", "json"),
        ],
    )
    .map_err(|_| ("request_error".to_string(), "无法构造地点查询".to_string()))?;
    let response = client.get(url).send().await.map_err(request_error)?;
    let status = response.status();
    if !status.is_success() {
        return Err((
            "http_error".to_string(),
            format!("天气地点查询返回 HTTP {}", status.as_u16()),
        ));
    }
    let value: Value = response.json().await.map_err(|error| {
        if error.is_timeout() {
            ("timeout".to_string(), "天气地点查询超时".to_string())
        } else {
            (
                "parse_error".to_string(),
                "天气地点查询结果无法解析".to_string(),
            )
        }
    })?;
    let Some(first) = value
        .get("results")
        .and_then(Value::as_array)
        .and_then(|results| results.first())
    else {
        return Err(("not_found".to_string(), "未找到天气地点".to_string()));
    };
    let latitude = first
        .get("latitude")
        .and_then(Value::as_f64)
        .filter(|value| valid_latitude(*value))
        .ok_or_else(|| ("parse_error".to_string(), "天气地点缺少纬度".to_string()))?;
    let longitude = first
        .get("longitude")
        .and_then(Value::as_f64)
        .filter(|value| valid_longitude(*value))
        .ok_or_else(|| ("parse_error".to_string(), "天气地点缺少经度".to_string()))?;
    let name = first
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(query);
    let admin = first
        .get("admin1")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != name);
    let label = match admin {
        Some(admin) => format!("{name} {admin}"),
        None => name.to_string(),
    };
    Ok((latitude, longitude, label))
}

fn request_error(error: reqwest::Error) -> (String, String) {
    if error.is_timeout() {
        ("timeout".to_string(), "外部数据源请求超时".to_string())
    } else {
        (
            "network_error".to_string(),
            "无法连接外部数据源".to_string(),
        )
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn parse_weather_payload(value: &Value, location: &str) -> Result<Value, (String, String)> {
    let current = value
        .get("current")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            (
                "parse_error".to_string(),
                "天气数据缺少当前天气".to_string(),
            )
        })?;
    let number = |source: &Map<String, Value>, key: &str| source.get(key).and_then(Value::as_f64);
    let temperature = number(current, "temperature_2m")
        .ok_or_else(|| ("parse_error".to_string(), "天气数据缺少温度".to_string()))?;
    let weather_code = number(current, "weather_code").unwrap_or(-1.0).round() as i32;
    let (condition, condition_en, icon) = weather_condition(weather_code);
    let apparent = number(current, "apparent_temperature").map(round1);
    let humidity = number(current, "relative_humidity_2m").map(round1);
    let wind = number(current, "wind_speed_10m").map(round1);
    let is_day = current
        .get("is_day")
        .and_then(Value::as_f64)
        .map(|value| value >= 0.5);

    let daily = value.get("daily").and_then(Value::as_object);
    let array = |key: &str| {
        daily
            .and_then(|daily| daily.get(key))
            .and_then(Value::as_array)
    };
    let dates = array("time");
    let codes = array("weather_code");
    let highs = array("temperature_2m_max");
    let lows = array("temperature_2m_min");
    let precip = array("precipitation_probability_max");
    let mut days = Vec::new();
    if let Some(dates) = dates {
        for (index, date_value) in dates.iter().take(4).enumerate() {
            let Some(date) = date_value.as_str() else {
                continue;
            };
            let code = codes
                .and_then(|values| values.get(index))
                .and_then(Value::as_f64)
                .map(|value| value.round() as i32)
                .unwrap_or(-1);
            let (day_condition, day_condition_en, day_icon) = weather_condition(code);
            days.push(json!({
                "date": date,
                "weather_code": code,
                "condition": day_condition,
                "condition_en": day_condition_en,
                "icon": day_icon,
                "high": highs.and_then(|values| values.get(index)).and_then(Value::as_f64).map(round1),
                "low": lows.and_then(|values| values.get(index)).and_then(Value::as_f64).map(round1),
                "precip_probability": precip.and_then(|values| values.get(index)).and_then(Value::as_f64).map(round1),
            }));
        }
    }
    let high = highs
        .and_then(|values| values.first())
        .and_then(Value::as_f64)
        .map(round1);
    let low = lows
        .and_then(|values| values.first())
        .and_then(Value::as_f64)
        .map(round1);
    let unit = if value
        .get("current_units")
        .and_then(|units| units.get("temperature_2m"))
        .and_then(Value::as_str)
        .is_some_and(|unit| unit.contains('F'))
    {
        "fahrenheit"
    } else {
        "celsius"
    };
    Ok(json!({
        "location": location,
        "temperature": round1(temperature),
        "apparent_temperature": apparent,
        "humidity": humidity,
        "wind_kmh": wind,
        "weather_code": weather_code,
        "condition": condition,
        "condition_en": condition_en,
        "icon": icon,
        "is_day": is_day,
        "high": high,
        "low": low,
        "unit": unit,
        "daily": days,
    }))
}

fn weather_condition(code: i32) -> (&'static str, &'static str, &'static str) {
    match code {
        0 => ("晴", "Clear", "sun"),
        1 => ("少云", "Mostly clear", "sun"),
        2 => ("多云", "Partly cloudy", "cloud-sun"),
        3 => ("阴", "Overcast", "cloud"),
        45 | 48 => ("雾", "Fog", "fog"),
        51 | 53 | 55 => ("毛毛雨", "Drizzle", "drizzle"),
        56 | 57 => ("冻毛毛雨", "Freezing drizzle", "drizzle"),
        61 | 63 | 65 => ("雨", "Rain", "rain"),
        66 | 67 => ("冻雨", "Freezing rain", "rain"),
        71 | 73 | 75 | 77 => ("雪", "Snow", "snow"),
        80..=82 => ("阵雨", "Showers", "rain"),
        85 | 86 => ("阵雪", "Snow showers", "snow"),
        95 => ("雷暴", "Thunderstorm", "storm"),
        96 | 99 => ("雷暴冰雹", "Thunderstorm hail", "storm"),
        _ => ("未知", "Unknown", "cloud"),
    }
}

async fn fetch_schedule(
    client: &reqwest::Client,
    settings: &AssistantSettings,
) -> Result<Value, (String, String)> {
    let Some(url) = normalize_ics_url(settings.schedule_ics_url.trim()) else {
        return error_result("not_configured", "未配置日程订阅地址");
    };
    let response = client
        .get(url)
        .header("Accept", "text/calendar, text/plain;q=0.8, */*;q=0.5")
        .send()
        .await
        .map_err(request_error)?;
    let status = response.status();
    if !status.is_success() {
        return error_result("http_error", format!("日程源返回 HTTP {}", status.as_u16()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_ICS_BYTES as u64)
    {
        return error_result("too_large", "日程源响应过大");
    }
    let mut response = response;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(request_error)? {
        if body.len() + chunk.len() > MAX_ICS_BYTES {
            return error_result("too_large", "日程源响应过大");
        }
        body.extend_from_slice(&chunk);
    }
    let text = String::from_utf8_lossy(&body);
    let today_days = utc_today_days();
    let events = parse_ics_events(&text, settings.schedule_days_ahead, today_days)
        .into_iter()
        .take(MAX_SCHEDULE_EVENTS)
        .map(|event| {
            json!({
                "uid": event.uid,
                "title": event.title,
                "location": event.location,
                "start_date": event.start_date,
                "start_time": event.start_time,
                "end_date": event.end_date,
                "end_time": event.end_time,
                "all_day": event.all_day,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({ "events": events }))
}

fn utc_today_days() -> i64 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    (seconds / 86_400) as i64
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day = i64::from(day);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year as i32, month as u32, day as u32)
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 30,
    }
}

fn format_ymd(year: i32, month: u32, day: u32) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

fn parse_ymd_compact(value: &str) -> Option<(i32, u32, u32)> {
    let digits = value.trim().trim_end_matches('Z');
    if digits.len() < 8 || !digits.as_bytes()[..8].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let year = digits.get(0..4)?.parse().ok()?;
    let month = digits.get(4..6)?.parse().ok()?;
    let day = digits.get(6..8)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some((year, month, day))
}

#[derive(Debug, Clone)]
struct ParsedDate {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    all_day: bool,
}

fn parse_ics_date(value: &str, all_day_hint: bool) -> Option<ParsedDate> {
    let value = value.trim().trim_end_matches('Z');
    let (date_part, time_part) = match value.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (value, None),
    };
    let date_part = date_part.trim();
    let (year, month, day) = parse_ymd_compact(date_part)?;
    let (hour, minute, all_day) = match time_part {
        Some(time) if time.len() >= 4 && time.as_bytes()[..4].iter().all(u8::is_ascii_digit) => {
            let hour: u32 = time.get(0..2)?.parse().ok()?;
            let minute: u32 = time.get(2..4)?.parse().ok()?;
            if hour > 23 || minute > 59 {
                return None;
            }
            (hour, minute, false)
        }
        _ => (0, 0, true),
    };
    Some(ParsedDate {
        year,
        month,
        day,
        hour,
        minute,
        all_day: all_day || all_day_hint,
    })
}

fn normalize_event_title(raw: &str) -> String {
    let title = raw.trim();
    if title.is_empty() {
        "(无标题)".to_string()
    } else {
        truncate_chars(title, 120)
    }
}

fn unescape_ics_text(value: &str) -> String {
    let mut output = String::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') | Some('N') => output.push(' '),
                Some(other) => output.push(other),
                None => {}
            }
        } else {
            output.push(ch);
        }
    }
    output
}

#[derive(Debug, Clone)]
struct EventInstance {
    uid: String,
    title: String,
    location: String,
    start_date: String,
    start_time: String,
    end_date: String,
    end_time: String,
    all_day: bool,
    sort_key: String,
}

#[derive(Debug, Clone, Default)]
struct RawEvent {
    uid: String,
    summary: String,
    location: String,
    dtstart: Option<ParsedDate>,
    dtend: Option<ParsedDate>,
    rrule: Option<String>,
    cancelled: bool,
}

fn parse_ics_lines(raw: &str) -> Vec<String> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = Vec::new();
    for line in normalized.split('\n') {
        if let Some(stripped) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            if let Some(last) = lines.last_mut() {
                last.push_str(stripped);
            }
        } else {
            lines.push(line.to_string());
        }
    }
    lines
}

fn parse_property_line(line: &str) -> Option<(String, HashMap<String, String>, String)> {
    let (header, value) = line.split_once(':')?;
    let mut parts = header.split(';');
    let name = parts.next()?.trim().to_ascii_uppercase();
    let mut params = HashMap::new();
    for part in parts {
        if let Some((key, value)) = part.split_once('=') {
            let value = value.trim().trim_matches('"');
            params.insert(key.trim().to_ascii_uppercase(), value.to_string());
        }
    }
    Some((name, params, value.to_string()))
}

fn parse_raw_events(raw: &str) -> Vec<RawEvent> {
    let mut events = Vec::new();
    let mut current: Option<RawEvent> = None;
    for line in parse_ics_lines(raw) {
        let Some((name, params, value)) = parse_property_line(&line) else {
            continue;
        };
        match name.as_str() {
            "BEGIN" if value.trim().eq_ignore_ascii_case("VEVENT") => {
                current = Some(RawEvent::default());
            }
            "END" if value.trim().eq_ignore_ascii_case("VEVENT") => {
                if let Some(event) = current.take() {
                    events.push(event);
                }
            }
            "UID" => {
                if let Some(event) = current.as_mut() {
                    event.uid = truncate_chars(value.trim(), 160);
                }
            }
            "SUMMARY" => {
                if let Some(event) = current.as_mut() {
                    event.summary = unescape_ics_text(&value);
                }
            }
            "LOCATION" => {
                if let Some(event) = current.as_mut() {
                    event.location = truncate_chars(&unescape_ics_text(&value), 120);
                }
            }
            "DTSTART" => {
                if let Some(event) = current.as_mut() {
                    let hint = params
                        .get("VALUE")
                        .is_some_and(|value| value.eq_ignore_ascii_case("DATE"));
                    event.dtstart = parse_ics_date(&value, hint);
                }
            }
            "DTEND" => {
                if let Some(event) = current.as_mut() {
                    let hint = params
                        .get("VALUE")
                        .is_some_and(|value| value.eq_ignore_ascii_case("DATE"));
                    event.dtend = parse_ics_date(&value, hint);
                }
            }
            "RRULE" => {
                if let Some(event) = current.as_mut() {
                    event.rrule = Some(value.trim().to_string());
                }
            }
            "STATUS" => {
                if let Some(event) = current.as_mut() {
                    event.cancelled = value.trim().eq_ignore_ascii_case("CANCELLED");
                }
            }
            _ => {}
        }
    }
    events
}

fn parse_rrule(raw: &str) -> HashMap<String, String> {
    let mut parts = HashMap::new();
    for segment in raw.split(';') {
        if let Some((key, value)) = segment.split_once('=') {
            parts.insert(key.trim().to_ascii_uppercase(), value.trim().to_string());
        }
    }
    parts
}

fn event_from_instance(
    raw: &RawEvent,
    start_days: i64,
    start: &ParsedDate,
    duration_days: i64,
    end: Option<&ParsedDate>,
) -> EventInstance {
    let (year, month, day) = civil_from_days(start_days);
    let end_days = start_days + duration_days.max(0);
    let (end_year, end_month, end_day) = civil_from_days(end_days);
    let start_date = format_ymd(year, month, day);
    let end_date = format_ymd(end_year, end_month, end_day);
    let (start_time, end_time) = if start.all_day {
        (String::new(), String::new())
    } else {
        let end_clock = end
            .filter(|value| !value.all_day)
            .map(|value| format!("{:02}:{:02}", value.hour, value.minute))
            .unwrap_or_else(|| format!("{:02}:{:02}", start.hour, start.minute));
        (format!("{:02}:{:02}", start.hour, start.minute), end_clock)
    };
    let sort_key = format!(
        "{year:04}{month:02}{day:02}{:02}{:02}",
        start.hour, start.minute
    );
    EventInstance {
        uid: raw.uid.clone(),
        title: normalize_event_title(&raw.summary),
        location: raw.location.clone(),
        start_date,
        start_time,
        end_date,
        end_time,
        all_day: start.all_day,
        sort_key,
    }
}

fn parse_ics_events(raw: &str, days_ahead: u32, today_days: i64) -> Vec<EventInstance> {
    let min_days = today_days - 1;
    let max_days = today_days + i64::from(days_ahead.max(1)) + 1;
    let mut results = Vec::new();
    for raw_event in parse_raw_events(raw) {
        if raw_event.cancelled {
            continue;
        }
        let Some(start) = raw_event.dtstart.clone() else {
            continue;
        };
        let start_days = days_from_civil(start.year, start.month, start.day);
        let duration_days = raw_event
            .dtend
            .as_ref()
            .map(|end| days_from_civil(end.year, end.month, end.day) - start_days)
            .unwrap_or(0);
        let end_ref = raw_event.dtend.as_ref();
        let Some(rrule_raw) = raw_event.rrule.as_deref() else {
            if start_days >= min_days && start_days <= max_days {
                results.push(event_from_instance(
                    &raw_event,
                    start_days,
                    &start,
                    duration_days,
                    end_ref,
                ));
            }
            continue;
        };
        let rule = parse_rrule(rrule_raw);
        let freq = rule
            .get("FREQ")
            .map(|value| value.to_ascii_uppercase())
            .unwrap_or_default();
        let interval = rule
            .get("INTERVAL")
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(1);
        let count = rule
            .get("COUNT")
            .and_then(|value| value.parse::<usize>().ok());
        let until = rule
            .get("UNTIL")
            .and_then(|value| parse_ics_date(value, false));
        let until_key = until.map(|value| {
            let days = days_from_civil(value.year, value.month, value.day);
            (days, value.hour, value.minute)
        });
        let mut emitted = 0usize;
        let mut generated = 0usize;
        let max_iterations = 5000usize;
        while generated < max_iterations && emitted < 60 {
            let occurrence = match freq.as_str() {
                "DAILY" => {
                    let days = start_days + generated as i64 * interval;
                    let (y, m, d) = civil_from_days(days);
                    Some((days, y, m, d))
                }
                "WEEKLY" => {
                    let days = start_days + generated as i64 * 7 * interval;
                    let (y, m, d) = civil_from_days(days);
                    Some((days, y, m, d))
                }
                "MONTHLY" => {
                    let total_months = i64::from(start.year) * 12
                        + i64::from(start.month - 1)
                        + generated as i64 * interval;
                    let year = (total_months.div_euclid(12)) as i32;
                    let month = (total_months.rem_euclid(12) + 1) as u32;
                    let day = start.day.min(days_in_month(year, month));
                    let days = days_from_civil(year, month, day);
                    Some((days, year, month, day))
                }
                "YEARLY" => {
                    let year = start.year + (generated as i64 * interval) as i32;
                    let month = start.month;
                    let day = start.day.min(days_in_month(year, month));
                    let days = days_from_civil(year, month, day);
                    Some((days, year, month, day))
                }
                _ => {
                    if generated == 0 {
                        Some((start_days, start.year, start.month, start.day))
                    } else {
                        None
                    }
                }
            };
            let Some((days, year, month, day)) = occurrence else {
                break;
            };
            generated += 1;
            if days > max_days {
                break;
            }
            if let Some((until_days, until_hour, until_minute)) = until_key {
                let after_until = days > until_days
                    || (days == until_days
                        && (start.hour > until_hour
                            || (start.hour == until_hour && start.minute > until_minute)));
                if after_until {
                    break;
                }
            }
            if let Some(count) = count
                && generated > count
            {
                break;
            }
            if days < min_days {
                continue;
            }
            let occurrence_start = ParsedDate {
                year,
                month,
                day,
                hour: start.hour,
                minute: start.minute,
                all_day: start.all_day,
            };
            results.push(event_from_instance(
                &raw_event,
                days,
                &occurrence_start,
                duration_days,
                end_ref,
            ));
            emitted += 1;
        }
    }
    results.sort_by(|left, right| {
        left.sort_key
            .cmp(&right.sort_key)
            .then_with(|| left.title.cmp(&right.title))
    });
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_service() -> AssistantService {
        let store = Arc::new(Store::open(std::path::Path::new(":memory:")));
        AssistantService::new(store)
    }

    #[test]
    fn weather_condition_maps_common_codes() {
        assert_eq!(weather_condition(0).0, "晴");
        assert_eq!(weather_condition(61).2, "rain");
        assert_eq!(weather_condition(75).1, "Snow");
        assert_eq!(weather_condition(999).0, "未知");
    }

    #[test]
    fn weather_payload_extracts_current_and_daily() {
        let payload = json!({
            "current_units": {"temperature_2m": "°C"},
            "current": {
                "temperature_2m": 12.34,
                "apparent_temperature": 10.0,
                "relative_humidity_2m": 65,
                "weather_code": 2,
                "wind_speed_10m": 8.25,
                "is_day": 1
            },
            "daily": {
                "time": ["2026-12-29", "2026-12-30"],
                "weather_code": [2, 61],
                "temperature_2m_max": [15.0, 14.0],
                "temperature_2m_min": [6.0, 8.0],
                "precipitation_probability_max": [20, 80]
            }
        });
        let data = parse_weather_payload(&payload, "上海").unwrap();
        assert_eq!(data["location"], "上海");
        assert_eq!(data["temperature"], 12.3);
        assert_eq!(data["condition"], "多云");
        assert_eq!(data["high"], 15.0);
        assert_eq!(data["low"], 6.0);
        assert_eq!(data["daily"].as_array().unwrap().len(), 2);
        assert_eq!(data["daily"][1]["condition"], "雨");
    }

    #[test]
    fn ics_parser_handles_folding_escaping_and_all_day() {
        let raw = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Team\\, sync\\nRoom A\r\nDTSTART;VALUE=DATE:20261229\r\nDTEND;VALUE=DATE:20261230\r\nLOCATION:Floor 2\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let today = days_from_civil(2026, 12, 29);
        let events = parse_ics_events(raw, 14, today);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "Team, sync Room A");
        assert_eq!(events[0].start_date, "2026-12-29");
        assert_eq!(events[0].end_date, "2026-12-30");
        assert!(events[0].all_day);
    }

    #[test]
    fn ics_parser_expands_weekly_recurrence_and_skips_old_events() {
        let raw = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:weekly\r\nSUMMARY:Weekly review\r\nDTSTART:20261201T090000\r\nDTEND:20261201T100000\r\nRRULE:FREQ=WEEKLY;INTERVAL=1;COUNT=10\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:old\r\nSUMMARY:Old event\r\nDTSTART:20250101T090000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let today = days_from_civil(2026, 12, 29);
        let events = parse_ics_events(raw, 14, today);
        assert!(events.iter().all(|event| event.uid == "weekly"));
        assert!(events.len() >= 3);
        assert_eq!(events[1].start_date, "2027-01-05");
        assert_eq!(events[1].start_time, "09:00");
    }

    #[tokio::test]
    async fn settings_can_clear_coordinates_with_null() {
        let service = memory_service();
        service
            .update_settings(AssistantSettingsPayload {
                weather_latitude: Some(Some(31.2)),
                weather_longitude: Some(Some(121.5)),
                ..Default::default()
            })
            .await
            .unwrap();
        let state = service.admin_state().await;
        assert_eq!(state["settings"]["weather_latitude"], 31.2);
        let payload: AssistantSettingsPayload =
            serde_json::from_str(r#"{"weather_latitude":null,"weather_longitude":null}"#).unwrap();
        service.update_settings(payload).await.unwrap();
        let state = service.admin_state().await;
        assert!(state["settings"]["weather_latitude"].is_null());
        assert!(state["settings"]["weather_longitude"].is_null());
    }

    #[tokio::test]
    async fn snapshot_reports_disabled_and_configured_state() {
        let service = memory_service();
        let snapshot = service.snapshot(false).await;
        assert_eq!(snapshot["ok"], true);
        assert_eq!(snapshot["version"], 1);
        assert_eq!(snapshot["weather"]["enabled"], false);
        assert_eq!(snapshot["weather"]["available"], false);
        assert_eq!(snapshot["schedule"]["enabled"], false);
        assert_eq!(snapshot["todo"]["enabled"], true);
        assert_eq!(snapshot["todo"]["items"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn settings_and_todos_persist_without_echoing_calendar_url() {
        let service = memory_service();
        service
            .update_settings(AssistantSettingsPayload {
                weather_enabled: Some(true),
                weather_location: Some("上海".into()),
                schedule_enabled: Some(true),
                schedule_ics_url: Some(
                    "https://calendar.example.test/secret-token/basic.ics".into(),
                ),
                ..Default::default()
            })
            .await
            .unwrap();
        let state = service.admin_state().await;
        assert_eq!(state["settings"]["schedule_ics_url_set"], true);
        assert_eq!(
            state["settings"]["schedule_ics_url_host"],
            "calendar.example.test"
        );
        assert!(state["settings"].get("schedule_ics_url").is_none());
        assert!(
            !serde_json::to_string(&state)
                .unwrap()
                .contains("secret-token")
        );

        let added = service
            .mutate_todo(TodoMutation {
                action: "add".into(),
                title: Some("买牛奶".into()),
                due: Some("2026-12-30".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].title, "买牛奶");
        let id = added[0].id;
        let updated = service
            .mutate_todo(TodoMutation {
                action: "update".into(),
                id: Some(id),
                done: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(updated[0].done);
        // Disable network-backed providers before building a snapshot so this
        // test stays fully offline.
        service
            .update_settings(AssistantSettingsPayload {
                weather_enabled: Some(false),
                schedule_enabled: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();
        let snapshot = service.snapshot(false).await;
        assert_eq!(snapshot["todo"]["open_count"], 0);
        assert_eq!(snapshot["todo"]["done_count"], 1);
        let deleted = service
            .mutate_todo(TodoMutation {
                action: "delete".into(),
                id: Some(id),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(deleted.is_empty());
    }

    #[tokio::test]
    async fn calendar_source_fetches_from_url_and_caches() {
        use axum::Router;
        use axum::routing::get;

        let today = utc_today_days();
        let (y, m, d) = civil_from_days(today + 1);
        let ics = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:mock\r\nSUMMARY:Mock event\r\nDTSTART:{y:04}{m:02}{d:02}T100000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let body = ics.clone();
        let router = Router::new().route(
            "/basic.ics",
            get(move || {
                let body = body.clone();
                async move { body }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let service = memory_service();
        let parsed = parse_ics_events(&ics, 14, today);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].title, "Mock event");

        service
            .update_settings(AssistantSettingsPayload {
                schedule_enabled: Some(true),
                schedule_ics_url: Some(format!("http://{addr}/basic.ics")),
                ..Default::default()
            })
            .await
            .unwrap();
        let snapshot = service.snapshot(false).await;
        assert_eq!(snapshot["schedule"]["enabled"], true);
        assert_eq!(snapshot["schedule"]["available"], true);
        let events = snapshot["schedule"]["events"].as_array().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["title"], "Mock event");
        handle.abort();
    }
}
