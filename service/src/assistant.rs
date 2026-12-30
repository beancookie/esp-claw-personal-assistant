//! Stateless weather proxy for the device-local personal assistant.
//!
//! Weather settings, cached results and todo items live only on the device.
//! The device submits its local weather settings to `POST /v1/assistant/weather`
//! and this module forwards the bounded query to Open-Meteo. Nothing about the
//! assistant is persisted on the server and no third-party credentials are
//! stored or accepted from the device.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::storage::store::now_ms;

const MAX_LOCATION_CHARS: usize = 80;
const WEATHER_GEOCODE_URL: &str = "https://geocoding-api.open-meteo.com/v1/search";
const WEATHER_FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct WeatherQuery {
    pub location: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub unit: Option<String>,
}

#[derive(Debug, Clone)]
struct NormalizedWeatherQuery {
    location: String,
    latitude: Option<f64>,
    longitude: Option<f64>,
    unit: String,
}

pub struct AssistantService {
    client: reqwest::Client,
    geocode_url: String,
    forecast_url: String,
}

impl AssistantService {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(6))
            .user_agent(format!("esp-claw-assistant/{}", crate::config::VERSION))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            geocode_url: WEATHER_GEOCODE_URL.to_string(),
            forecast_url: WEATHER_FORECAST_URL.to_string(),
        }
    }

    #[doc(hidden)]
    pub fn with_urls(geocode_url: String, forecast_url: String) -> Self {
        let mut service = Self::new();
        service.geocode_url = geocode_url;
        service.forecast_url = forecast_url;
        service
    }

    /// Query Open-Meteo using the device-supplied weather settings. Returns a
    /// bounded JSON payload with `ok=true` or an error code/message pair.
    pub async fn query_weather(&self, query: WeatherQuery) -> Result<Value, (String, String)> {
        let normalized = normalize_query(query)?;
        let weather = fetch_weather(
            &self.client,
            &normalized,
            &self.geocode_url,
            &self.forecast_url,
        )
        .await?;
        Ok(json!({
            "ok": true,
            "version": 1,
            "generated_at": now_ms(),
            "weather": weather,
        }))
    }
}

impl Default for AssistantService {
    fn default() -> Self {
        Self::new()
    }
}

fn normalize_query(query: WeatherQuery) -> Result<NormalizedWeatherQuery, (String, String)> {
    let location = truncate_chars(
        query.location.unwrap_or_default().trim(),
        MAX_LOCATION_CHARS,
    );
    let (latitude, longitude) = match (query.latitude, query.longitude) {
        (Some(latitude), Some(longitude)) => {
            if !valid_latitude(latitude) {
                return error_result("invalid_args", "天气纬度需在 -90 到 90 之间");
            }
            if !valid_longitude(longitude) {
                return error_result("invalid_args", "天气经度需在 -180 到 180 之间");
            }
            (Some(latitude), Some(longitude))
        }
        (Some(_), None) | (None, Some(_)) => {
            return error_result("invalid_args", "天气经纬度需同时提供");
        }
        (None, None) => (None, None),
    };
    if latitude.is_none() && location.is_empty() {
        return error_result("not_configured", "未配置天气地点或经纬度");
    }
    let unit = if query
        .unit
        .as_deref()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("fahrenheit"))
    {
        "fahrenheit".to_string()
    } else {
        "celsius".to_string()
    };
    Ok(NormalizedWeatherQuery {
        location,
        latitude,
        longitude,
        unit,
    })
}

fn truncate_chars(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn valid_latitude(value: f64) -> bool {
    value.is_finite() && (-90.0..=90.0).contains(&value)
}

fn valid_longitude(value: f64) -> bool {
    value.is_finite() && (-180.0..=180.0).contains(&value)
}

fn error_result<T>(code: &str, message: impl Into<String>) -> Result<T, (String, String)> {
    Err((code.to_string(), message.into()))
}

async fn fetch_weather(
    client: &reqwest::Client,
    query: &NormalizedWeatherQuery,
    geocode_url: &str,
    forecast_url: &str,
) -> Result<Value, (String, String)> {
    let (latitude, longitude, location) = match (query.latitude, query.longitude) {
        (Some(latitude), Some(longitude)) => {
            let label = if query.location.is_empty() {
                "当前位置".to_string()
            } else {
                query.location.clone()
            };
            (latitude, longitude, label)
        }
        _ => {
            let location = query.location.trim();
            if location.is_empty() {
                return error_result("not_configured", "未配置天气地点或经纬度");
            }
            geocode(client, geocode_url, location).await?
        }
    };

    let temperature_unit = if query.unit == "fahrenheit" {
        "fahrenheit"
    } else {
        "celsius"
    };
    let url = reqwest::Url::parse_with_params(
        forecast_url,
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
    geocode_url: &str,
    query: &str,
) -> Result<(f64, f64, String), (String, String)> {
    let url = reqwest::Url::parse_with_params(
        geocode_url,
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::Json;
    use axum::Router;
    use axum::extract::Query;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::routing::get;

    use super::*;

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
    fn weather_query_normalizes_and_validates() {
        let missing = normalize_query(WeatherQuery::default()).unwrap_err();
        assert_eq!(missing.0, "not_configured");

        let bad_lat = normalize_query(WeatherQuery {
            latitude: Some(91.0),
            longitude: Some(10.0),
            ..Default::default()
        })
        .unwrap_err();
        assert_eq!(bad_lat.0, "invalid_args");

        let half = normalize_query(WeatherQuery {
            latitude: Some(31.2),
            ..Default::default()
        })
        .unwrap_err();
        assert_eq!(half.0, "invalid_args");

        let direct = normalize_query(WeatherQuery {
            latitude: Some(31.2),
            longitude: Some(121.5),
            unit: Some("Fahrenheit".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(direct.unit, "fahrenheit");
        assert_eq!(direct.location, "");

        let named = normalize_query(WeatherQuery {
            location: Some("  上海  ".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(named.location, "上海");
        assert_eq!(named.unit, "celsius");
        assert!(named.latitude.is_none());
    }

    #[tokio::test]
    async fn weather_query_proxies_geocode_and_forecast() {
        let geocode_hits = Arc::new(AtomicUsize::new(0));
        let forecast_hits = Arc::new(AtomicUsize::new(0));
        let forecast_status = Arc::new(AtomicUsize::new(200));
        let mock_router = Router::new()
            .route(
                "/search",
                get({
                    let hits = geocode_hits.clone();
                    move |Query(params): Query<HashMap<String, String>>| {
                        let hits = hits.clone();
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            if params.get("name").map(String::as_str) == Some("不存在") {
                                return Json(json!({"results": []})).into_response();
                            }
                            Json(json!({
                                "results": [{
                                    "latitude": 31.23,
                                    "longitude": 121.47,
                                    "name": "上海",
                                    "admin1": "上海市"
                                }]
                            }))
                            .into_response()
                        }
                    }
                }),
            )
            .route(
                "/forecast",
                get({
                    let hits = forecast_hits.clone();
                    let status = forecast_status.clone();
                    move || {
                        let hits = hits.clone();
                        let status = status.clone();
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            if status.load(Ordering::SeqCst) != 200 {
                                return (StatusCode::SERVICE_UNAVAILABLE, "down").into_response();
                            }
                            Json(json!({
                                "current_units": {"temperature_2m": "°F"},
                                "current": {
                                    "temperature_2m": 65.7,
                                    "apparent_temperature": 64.0,
                                    "relative_humidity_2m": 70,
                                    "weather_code": 61,
                                    "wind_speed_10m": 12.5,
                                    "is_day": 1
                                },
                                "daily": {
                                    "time": ["2026-12-29", "2026-12-30"],
                                    "weather_code": [3, 0],
                                    "temperature_2m_max": [70, 72],
                                    "temperature_2m_min": [55, 56],
                                    "precipitation_probability_max": [80, 10]
                                }
                            }))
                            .into_response()
                        }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_router).await;
        });

        let service = AssistantService::with_urls(
            format!("http://{addr}/search"),
            format!("http://{addr}/forecast"),
        );
        let result = service
            .query_weather(WeatherQuery {
                location: Some("上海市".into()),
                unit: Some("fahrenheit".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["version"], 1);
        assert!(result["generated_at"].is_u64());
        assert_eq!(result["weather"]["location"], "上海 上海市");
        assert_eq!(result["weather"]["temperature"], 65.7);
        assert_eq!(result["weather"]["condition"], "雨");
        assert_eq!(result["weather"]["unit"], "fahrenheit");
        assert_eq!(result["weather"]["source"], "open-meteo");
        assert_eq!(result["weather"]["daily"].as_array().unwrap().len(), 2);
        assert_eq!(geocode_hits.load(Ordering::SeqCst), 1);
        assert_eq!(forecast_hits.load(Ordering::SeqCst), 1);

        // Direct coordinates skip geocoding and use the label from the device.
        let direct = service
            .query_weather(WeatherQuery {
                location: Some("当前位置".into()),
                latitude: Some(31.2),
                longitude: Some(121.5),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(direct["weather"]["location"], "当前位置");
        assert_eq!(geocode_hits.load(Ordering::SeqCst), 1);
        assert_eq!(forecast_hits.load(Ordering::SeqCst), 2);

        // Unknown place and upstream HTTP failure map to stable error codes.
        let not_found = service
            .query_weather(WeatherQuery {
                location: Some("不存在".into()),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(not_found.0, "not_found");

        forecast_status.store(503, Ordering::SeqCst);
        let http_error = service
            .query_weather(WeatherQuery {
                location: Some("上海市".into()),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(http_error.0, "http_error");

        server.abort();
    }
}
