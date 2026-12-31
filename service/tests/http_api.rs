//! HTTP/API integration tests using an injected fake TTS backend.
//!
//! These port the legacy `tts/test_server.py` behaviors (segmentation, cache,
//! prefetch, retry, TTL, validation) and exercise the axum routes, headers,
//! admin guard, settings persistence and admin preview endpoint
//! without touching the Edge network.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use edge_tts_rust::{Voice, VoiceTag};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use tower::ServiceExt;

use esp_claw_hub::api;
use esp_claw_hub::assistant::AssistantService;
use esp_claw_hub::config::{self, AudioFormat, RuntimeSettings};
use esp_claw_hub::state::{AppState, SharedState};
use esp_claw_hub::storage::store::{CodingConfig, Store};
use esp_claw_hub::tts::edge::{SynthError, SynthParams, TtsBackend};
use esp_claw_hub::tts::text;

const CHINESE_TEXT: &str = "你好，这是一段分段语音播报测试。我们会先合成第一段并尽快开始播放，同时预取后续内容。这样就不需要等待整段文本全部合成完毕，同时仍然完整播报回复的全部内容。";
const DEFAULT_VOICE: &str = "zh-CN-XiaoxiaoNeural";
const ADMIN_HEADER: (&str, &str) = ("x-requested-with", "esp-claw-hub");
const LEGACY_ADMIN_HEADER: (&str, &str) = ("x-requested-with", "esp-claw-tts");
const ORIGIN: (&str, &str) = ("origin", "http://127.0.0.1:5000");

#[derive(Debug, Clone)]
struct Call {
    text: String,
    voice: String,
    speed: f64,
    pitch_hz: i32,
    volume_percent: i32,
    format: AudioFormat,
}

#[derive(Default)]
struct FakeInner {
    calls: Vec<Call>,
    active: usize,
    max_active: usize,
    fail_once: Option<String>,
    fail_mili_once: Option<String>,
    empty_text: Option<String>,
    invalid_voice_once: bool,
}

#[derive(Clone, Copy)]
enum FakeCatalog {
    Edge,
    Mili,
}

struct FakeEngine {
    inner: Mutex<FakeInner>,
    delay: Duration,
    semaphore: RwLock<Arc<Semaphore>>,
    voices_calls: AtomicUsize,
    catalog: FakeCatalog,
}

impl FakeEngine {
    fn new(concurrency: u32) -> Arc<Self> {
        Self::new_with_catalog(concurrency, FakeCatalog::Edge)
    }

    fn new_mili(concurrency: u32) -> Arc<Self> {
        Self::new_with_catalog(concurrency, FakeCatalog::Mili)
    }

    fn new_with_catalog(concurrency: u32, catalog: FakeCatalog) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(FakeInner::default()),
            delay: Duration::ZERO,
            semaphore: RwLock::new(Arc::new(Semaphore::new(concurrency.max(1) as usize))),
            voices_calls: AtomicUsize::new(0),
            catalog,
        })
    }

    fn with_delay(self: &Arc<Self>, delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(FakeInner::default()),
            delay,
            semaphore: RwLock::new(Arc::new(Semaphore::new(
                self.semaphore.read().unwrap().available_permits().max(1),
            ))),
            voices_calls: AtomicUsize::new(0),
            catalog: self.catalog,
        })
    }

    fn calls(&self) -> Vec<Call> {
        self.inner.lock().unwrap().calls.clone()
    }

    fn max_active(&self) -> usize {
        self.inner.lock().unwrap().max_active
    }

    fn fail_once(&self, text: &str) {
        self.inner.lock().unwrap().fail_once = Some(text.to_string());
    }

    fn fail_mili_once(&self, text: &str) {
        self.inner.lock().unwrap().fail_mili_once = Some(text.to_string());
    }

    fn empty_for(&self, text: &str) {
        self.inner.lock().unwrap().empty_text = Some(text.to_string());
    }

    fn fail_invalid_voice_once(&self) {
        self.inner.lock().unwrap().invalid_voice_once = true;
    }
}

impl TtsBackend for FakeEngine {
    fn synth<'a>(
        &'a self,
        text: &'a str,
        voice: &'a str,
        params: SynthParams,
        format: AudioFormat,
    ) -> BoxFuture<'a, Result<Bytes, SynthError>> {
        async move {
            let semaphore = self.semaphore.read().unwrap().clone();
            let _permit = semaphore.acquire_owned().await.unwrap();
            {
                let mut inner = self.inner.lock().unwrap();
                inner.calls.push(Call {
                    text: text.to_string(),
                    voice: voice.to_string(),
                    speed: params.speed,
                    pitch_hz: params.pitch_hz,
                    volume_percent: params.volume_percent,
                    format,
                });
                inner.active += 1;
                inner.max_active = inner.max_active.max(inner.active);
                if inner.invalid_voice_once {
                    inner.invalid_voice_once = false;
                    inner.active -= 1;
                    return Err(SynthError::InvalidVoice(voice.to_string()));
                }
                if inner.fail_once.as_deref() == Some(text) {
                    inner.fail_once = None;
                    inner.active -= 1;
                    return Err(SynthError::Edge("temporary failure".into()));
                }
                if inner.fail_mili_once.as_deref() == Some(text) {
                    inner.fail_mili_once = None;
                    inner.active -= 1;
                    return Err(SynthError::Mili("temporary failure".into()));
                }
                if inner.empty_text.as_deref() == Some(text) {
                    inner.active -= 1;
                    return Ok(Bytes::new());
                }
            }
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            self.inner.lock().unwrap().active -= 1;
            Ok(Bytes::from(format!("audio:{text}")))
        }
        .boxed()
    }

    fn set_concurrency(&self, concurrency: u32) {
        *self.semaphore.write().unwrap() = Arc::new(Semaphore::new(concurrency as usize));
    }

    fn voices<'a>(&'a self) -> BoxFuture<'a, Result<Vec<Voice>, SynthError>> {
        async move {
            self.voices_calls.fetch_add(1, Ordering::SeqCst);
            if matches!(self.catalog, FakeCatalog::Mili) {
                return Ok(esp_claw_hub::tts::mili::MiliEngine::catalog());
            }
            Ok(vec![
                Voice {
                    name: "Microsoft Server Speech Text to Speech Voice (zh-CN, YunxiNeural)"
                        .into(),
                    short_name: "zh-CN-YunxiNeural".into(),
                    gender: "Male".into(),
                    locale: "zh-CN".into(),
                    suggested_codec: Some("audio-24khz-48kbitrate-mono-mp3".into()),
                    friendly_name: Some("Yunxi".into()),
                    status: Some("GA".into()),
                    voice_tag: VoiceTag::default(),
                    extra: BTreeMap::new(),
                },
                Voice {
                    name: "Microsoft Server Speech Text to Speech Voice (en-US, AriaNeural)".into(),
                    short_name: "en-US-AriaNeural".into(),
                    gender: "Female".into(),
                    locale: "en-US".into(),
                    suggested_codec: None,
                    friendly_name: Some("Aria".into()),
                    status: None,
                    voice_tag: VoiceTag::default(),
                    extra: BTreeMap::new(),
                },
                Voice {
                    name: "Microsoft Server Speech Text to Speech Voice (zh-CN, XiaoxiaoNeural)"
                        .into(),
                    short_name: "zh-CN-XiaoxiaoNeural".into(),
                    gender: "Female".into(),
                    locale: "zh-CN".into(),
                    suggested_codec: None,
                    friendly_name: Some("Xiaoxiao".into()),
                    status: None,
                    voice_tag: VoiceTag::default(),
                    extra: BTreeMap::new(),
                },
            ])
        }
        .boxed()
    }
}

fn test_settings(concurrency: u32) -> RuntimeSettings {
    RuntimeSettings {
        default_engine: "edge".into(),
        default_voice: DEFAULT_VOICE.into(),
        mili_default_voice: "suqing".into(),
        mili_concurrency: 1,
        mili_default_speed: 1.0,
        edge_default_speed: 1.0,
        edge_pitch_hz: 0,
        edge_volume_percent: 0,
        default_max_chars: 300,
        default_summary_strategy: "truncate".into(),
        default_response_format: "wav".into(),
        first_segment_chars: 30,
        segment_chars: 55,
        edge_concurrency: concurrency,
        cache_ttl_s: 120,
        cache_max_bytes: config::DEFAULT_CACHE_MAX_BYTES,
        requests_max_count: config::DEFAULT_REQUESTS_MAX_COUNT,
        requests_max_bytes: config::DEFAULT_REQUESTS_MAX_BYTES,
        persistent_cache_enabled: false,
        persistent_cache_ttl_s: config::DEFAULT_PERSISTENT_CACHE_TTL_S,
        persistent_cache_max_bytes: config::DEFAULT_PERSISTENT_CACHE_MAX_BYTES,
        coding_enabled: false,
        coding_opencode_url: config::DEFAULT_CODING_OPENCODE_URL.into(),
        coding_project_dir: "C:\\esp-claw-reply-viewer".into(),
    }
}

fn state_with_data_dir(
    fake: Arc<FakeEngine>,
    settings: RuntimeSettings,
    data_dir: PathBuf,
) -> SharedState {
    let store = Store::open(std::path::Path::new(":memory:"));
    AppState::with_engine(data_dir, 5000, store, settings, fake)
}

fn state_with(fake: Arc<FakeEngine>, settings: RuntimeSettings) -> SharedState {
    state_with_data_dir(fake, settings, PathBuf::from(r"C:\esp-claw-hub-test-data"))
}

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "esp-claw-hub-test-{tag}-{}-{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn state(fake: Arc<FakeEngine>) -> SharedState {
    state_with(fake, test_settings(3))
}

fn mili_settings() -> RuntimeSettings {
    let mut settings = test_settings(3);
    settings.default_engine = "mili".into();
    settings.mili_default_voice = "suqing".into();
    settings.mili_concurrency = 2;
    settings
}

fn state_with_engines(
    edge: Arc<FakeEngine>,
    mili: Arc<FakeEngine>,
    settings: RuntimeSettings,
) -> SharedState {
    state_with_engines_and_data_dir(
        edge,
        mili,
        settings,
        PathBuf::from(r"C:\esp-claw-hub-test-data"),
    )
}

fn state_with_engines_and_data_dir(
    edge: Arc<FakeEngine>,
    mili: Arc<FakeEngine>,
    settings: RuntimeSettings,
    data_dir: PathBuf,
) -> SharedState {
    let store = Store::open(std::path::Path::new(":memory:"));
    AppState::with_engines(data_dir, 5000, store, settings, edge, mili)
}

fn app(state: &SharedState) -> Router {
    api::router(state.clone())
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("response is JSON")
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    loopback: bool,
    headers: &[(&str, &str)],
) -> Reply {
    let mut builder = Request::builder().method(method).uri(uri);
    let mut has_host = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("host") {
            has_host = true;
        }
        builder = builder.header(*name, *value);
    }
    if !has_host {
        builder = builder.header("host", "127.0.0.1:5000");
    }
    let body = if let Some(value) = body {
        builder = builder.header("content-type", "application/json");
        Body::from(serde_json::to_vec(&value).unwrap())
    } else {
        Body::empty()
    };
    let mut request = builder.body(body).unwrap();
    let ip = if loopback {
        [127, 0, 0, 1]
    } else {
        [192, 168, 1, 50]
    };
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((ip, 40000))));
    let response: Response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    Reply {
        status,
        headers,
        body,
    }
}

async fn call_raw(
    router: &Router,
    method: Method,
    uri: &str,
    body: Body,
    loopback: bool,
    headers: &[(&str, &str)],
) -> Reply {
    let mut builder = Request::builder().method(method).uri(uri);
    let mut has_host = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("host") {
            has_host = true;
        }
        builder = builder.header(*name, *value);
    }
    if !has_host {
        builder = builder.header("host", "127.0.0.1:5000");
    }
    let mut request = builder.body(body).unwrap();
    let ip = if loopback {
        [127, 0, 0, 1]
    } else {
        [192, 168, 1, 50]
    };
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((ip, 40000))));
    let response: Response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    Reply {
        status,
        headers,
        body,
    }
}

fn speech_body(segment: Option<i64>, response_format: &str, voice: &str) -> Value {
    let mut body = json!({
        "input": CHINESE_TEXT,
        "label": "测试",
        "max_chars": 300,
        "engine": "edge",
        "voice": voice,
        "response_format": response_format,
    });
    if let Some(segment) = segment {
        body["segment"] = json!(segment);
    }
    body
}

fn header<'a>(reply: &'a Reply, name: &str) -> &'a str {
    reply
        .headers
        .get(name)
        .unwrap_or_else(|| panic!("missing header {name}"))
        .to_str()
        .unwrap()
}

fn spoken() -> String {
    text::build_spoken_text(CHINESE_TEXT, Some("测试"), 300)
}

#[tokio::test]
async fn health_and_unsegmented_speech_keep_legacy_contract() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);

    let health = call(&router, Method::GET, "/health", None, false, &[]).await;
    assert_eq!(health.status, StatusCode::OK);
    let payload = health.json();
    assert_eq!(payload["status"], "ok");
    assert_eq!(payload["engine"], "edge");
    assert_eq!(payload["model"], "edge-tts");
    assert_eq!(payload["default_voice"], DEFAULT_VOICE);
    assert_eq!(payload["voices"], json!([DEFAULT_VOICE]));
    assert_eq!(payload["formats"], json!(["mp3", "wav"]));
    assert_eq!(payload["default_max_chars"], 300);
    assert_eq!(payload["available_engines"], json!(["mili", "edge"]));
    assert_eq!(
        payload["engine_defaults"],
        json!({"mili": "suqing", "edge": DEFAULT_VOICE})
    );

    let response = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(speech_body(None, "wav", "zf_001")),
        false,
        &[],
    )
    .await;
    assert_eq!(response.status, StatusCode::OK);
    let expected = spoken();
    assert_eq!(response.body, Bytes::from(format!("audio:{expected}")));
    assert_eq!(header(&response, "content-type"), "audio/wav");
    assert_eq!(header(&response, "cache-control"), "no-store");
    assert_eq!(header(&response, "x-tts-engine"), "edge");
    assert_eq!(header(&response, "x-tts-voice"), DEFAULT_VOICE);
    assert_eq!(header(&response, "x-audio-format"), "wav");
    assert_eq!(
        header(&response, "x-spoken-chars"),
        expected.chars().count().to_string()
    );
    assert!(response.headers.get("x-tts-segment-index").is_none());
    assert!(response.headers.get("x-tts-segment-count").is_none());
    assert!(response.headers.get("x-tts-total-chars").is_none());

    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].text, expected);
    assert_eq!(calls[0].voice, DEFAULT_VOICE);
    assert_eq!(calls[0].speed, 1.0);
    assert_eq!(calls[0].format, AudioFormat::Wav);

    // Explicit MP3 output and the other legacy voice alias.
    let mp3 = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({
            "input": "你好世界",
            "response_format": "mp3",
            "voice": "zh_CN-huayan-medium",
            "speed": 1.25,
        })),
        true,
        &[],
    )
    .await;
    assert_eq!(mp3.status, StatusCode::OK);
    assert_eq!(header(&mp3, "content-type"), "audio/mpeg");
    assert_eq!(header(&mp3, "x-audio-format"), "mp3");
    assert_eq!(header(&mp3, "x-tts-voice"), DEFAULT_VOICE);
    let calls = fake.calls();
    let last = calls.last().unwrap();
    assert_eq!(last.format, AudioFormat::Mp3);
    assert_eq!(last.speed, 1.25);
    assert_eq!(last.voice, DEFAULT_VOICE);
}

#[tokio::test]
async fn segment_requests_cover_full_text_and_reuse_cache() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);
    let spoken = spoken();
    let expected_segments = text::split_spoken_segments_with(&spoken, 30, 55);
    assert!(expected_segments.len() > 1);

    let first = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(speech_body(Some(0), "wav", "zf_001")),
        true,
        &[],
    )
    .await;
    assert_eq!(first.status, StatusCode::OK);
    let count: usize = header(&first, "x-tts-segment-count").parse().unwrap();
    assert_eq!(count, expected_segments.len());
    assert_eq!(header(&first, "x-tts-segment-index"), "0");
    assert_eq!(
        header(&first, "x-tts-total-chars"),
        spoken.chars().count().to_string()
    );

    let mut responses = vec![first];
    for index in 1..count {
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(speech_body(Some(index as i64), "wav", "zf_001")),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(header(&response, "x-tts-segment-index"), index.to_string());
        assert_eq!(header(&response, "x-tts-segment-count"), count.to_string());
        assert_eq!(
            header(&response, "x-tts-total-chars"),
            spoken.chars().count().to_string()
        );
        responses.push(response);
    }

    let calls = fake.calls();
    let mut synthesized: Vec<String> = calls.iter().map(|call| call.text.clone()).collect();
    synthesized.sort();
    let mut expected_sorted = expected_segments.clone();
    expected_sorted.sort();
    assert_eq!(synthesized, expected_sorted);
    assert!(expected_segments[0].chars().count() <= 30);
    for segment in &expected_segments[1..] {
        assert!(segment.chars().count() <= 55);
    }
    for (index, response) in responses.iter().enumerate() {
        assert_eq!(
            header(response, "x-spoken-chars"),
            expected_segments[index].chars().count().to_string()
        );
        assert_eq!(
            response.body,
            Bytes::from(format!("audio:{}", expected_segments[index]))
        );
    }

    // A second pass over every segment is served from cache.
    let calls_before = fake.calls().len();
    for (index, expected) in expected_segments.iter().enumerate() {
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(speech_body(Some(index as i64), "wav", "zf_001")),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.body, Bytes::from(format!("audio:{expected}")));
    }
    assert_eq!(fake.calls().len(), calls_before);
}

#[tokio::test]
async fn segment_synthesis_is_concurrent_and_bounded() {
    let fake = FakeEngine::new(3).with_delay(Duration::from_millis(50));
    let state = state(fake.clone());
    let router = app(&state);
    let response = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(speech_body(Some(0), "wav", "zf_001")),
        true,
        &[],
    )
    .await;
    assert_eq!(response.status, StatusCode::OK);
    let count: usize = header(&response, "x-tts-segment-count").parse().unwrap();
    for index in 1..count {
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(speech_body(Some(index as i64), "wav", "zf_001")),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, StatusCode::OK);
    }
    assert!(fake.max_active() <= 3, "max active {}", fake.max_active());
    if count > 1 {
        assert!(fake.max_active() >= 2, "max active {}", fake.max_active());
    }
}

#[tokio::test]
async fn failed_segment_is_not_cached_and_can_retry() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);
    let spoken = spoken();
    let segments = text::split_spoken_segments_with(&spoken, 30, 55);
    let first_segment = segments[0].clone();
    fake.fail_once(&first_segment);

    let failed = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(speech_body(Some(0), "wav", "zf_001")),
        true,
        &[],
    )
    .await;
    assert_eq!(failed.status, StatusCode::BAD_GATEWAY);
    assert_eq!(
        failed.json(),
        json!({ "detail": "Edge TTS synthesis failed" })
    );

    let retried = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(speech_body(Some(0), "wav", "zf_001")),
        true,
        &[],
    )
    .await;
    assert_eq!(retried.status, StatusCode::OK);
    assert_eq!(retried.body, Bytes::from(format!("audio:{first_segment}")));
    for (index, segment) in segments.iter().enumerate().skip(1) {
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(speech_body(Some(index as i64), "wav", "zf_001")),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.body, Bytes::from(format!("audio:{segment}")));
    }
    let first_calls = fake
        .calls()
        .into_iter()
        .filter(|call| call.text == first_segment)
        .count();
    assert_eq!(first_calls, 2);
}

#[tokio::test]
async fn segment_cache_expires_by_ttl() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);
    let spoken = spoken();
    let count = text::split_spoken_segments_with(&spoken, 30, 55).len();

    for index in 0..count {
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(speech_body(Some(index as i64), "wav", "zf_001")),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, StatusCode::OK);
    }
    let calls_before = fake.calls().len();
    tokio::time::sleep(Duration::from_millis(10)).await;
    state.cache.set_limits(0, config::DEFAULT_CACHE_MAX_BYTES);
    for index in 0..count {
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(speech_body(Some(index as i64), "wav", "zf_001")),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, StatusCode::OK);
    }
    assert!(fake.calls().len() > calls_before);
}

#[tokio::test]
async fn validation_errors_happen_before_synthesis() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);

    let cases = [
        (json!({}), 400),
        (json!({"input": ""}), 400),
        (json!({"input": "hello", "engine": "unknown"}), 400),
        (json!({"input": "hello", "response_format": "ogg"}), 400),
        (json!({"input": "hello", "speed": 0.4}), 400),
        (json!({"input": "hello", "speed": 2.5}), 400),
        (json!({"input": "hello", "max_chars": 19}), 400),
        (json!({"input": "hello", "max_chars": 2001}), 400),
        (json!({"input": "   ", "label": "测试"}), 400),
        (json!({"input": "hello", "segment": -1}), 400),
        (json!({"input": CHINESE_TEXT, "segment": 99}), 400),
    ];
    for (body, status) in cases {
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(body.clone()),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, status, "body: {body}");
        assert!(response.json().get("detail").is_some(), "body: {body}");
    }
    assert!(fake.calls().is_empty());

    // Malformed JSON is mapped to the legacy JSON 400 detail shape.
    let request = Request::builder()
        .method(Method::POST)
        .uri("/v1/audio/speech")
        .header("content-type", "application/json")
        .body(Body::from("{not json"))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let payload: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(
        payload["detail"]
            .as_str()
            .unwrap()
            .starts_with("invalid request body:")
    );
}

#[tokio::test]
async fn invalid_voice_and_empty_audio_map_to_legacy_errors() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);

    fake.fail_invalid_voice_once();
    let invalid = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": "你好", "voice": "bad-voice"})),
        true,
        &[],
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert_eq!(invalid.json(), json!({ "detail": "invalid voice id" }));

    // Unsegmented empty audio -> 500 synthesis produced no audio.
    fake.empty_for("你好");
    let empty = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": "你好"})),
        true,
        &[],
    )
    .await;
    assert_eq!(empty.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        empty.json(),
        json!({ "detail": "synthesis produced no audio" })
    );

    // Segmented empty audio is an engine failure in the cache path -> 502 and
    // remains uncached so a retry can succeed.
    let spoken = spoken();
    let segments = text::split_spoken_segments_with(&spoken, 30, 55);
    fake.empty_for(&segments[0]);
    let failed = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(speech_body(Some(0), "wav", "zf_001")),
        true,
        &[],
    )
    .await;
    assert_eq!(failed.status, StatusCode::BAD_GATEWAY);

    // Clear the empty condition only for segment 0 by replacing the fake field.
    fake.inner.lock().unwrap().empty_text = None;
    let retry = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(speech_body(Some(0), "wav", "zf_001")),
        true,
        &[],
    )
    .await;
    assert_eq!(retry.status, StatusCode::OK);
    assert_eq!(retry.body, Bytes::from(format!("audio:{}", segments[0])));

    let requests = call(&router, Method::GET, "/api/requests", None, true, &[]).await;
    let payload = requests.json();
    let items = payload["requests"].as_array().unwrap();
    let failed_item = items
        .iter()
        .find(|item| item["status"] == 502)
        .expect("failed segment request is recorded");
    assert_eq!(failed_item["has_audio"], false);
    assert_eq!(failed_item["input_text"], CHINESE_TEXT);
    let failed_id = failed_item["id"].as_i64().unwrap();
    let failed_audio = call(
        &router,
        Method::GET,
        &format!("/api/requests/{failed_id}/audio"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(failed_audio.status, StatusCode::NOT_FOUND);
    assert_eq!(failed_audio.json(), json!({ "detail": "audio not found" }));
}

#[tokio::test]
async fn admin_api_is_lan_accessible_and_csrf_protected() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);

    // LAN clients can reach admin/static routes for read-only GETs.
    let lan_status = call(&router, Method::GET, "/api/status", None, false, &[]).await;
    assert_eq!(lan_status.status, StatusCode::OK);

    let lan_static = call(&router, Method::GET, "/", None, false, &[]).await;
    assert_eq!(lan_static.status, StatusCode::OK);

    // Mutating LAN requests still require the custom header and same-origin
    // Origin matching the request Host (or a loopback Origin).
    let lan_denied = call(
        &router,
        Method::POST,
        "/api/cache/reset",
        Some(json!({})),
        false,
        &[("host", "192.0.2.10:5000")],
    )
    .await;
    assert_eq!(lan_denied.status, StatusCode::FORBIDDEN);

    let lan_allowed = call(
        &router,
        Method::POST,
        "/api/cache/reset",
        Some(json!({})),
        false,
        &[
            ADMIN_HEADER,
            ("host", "192.0.2.10:5000"),
            ("origin", "http://192.0.2.10:5000"),
        ],
    )
    .await;
    assert_eq!(lan_allowed.status, StatusCode::OK);

    let lan_bad_origin = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({"default_max_chars": 500})),
        false,
        &[
            ADMIN_HEADER,
            ("host", "192.0.2.10:5000"),
            ("origin", "http://evil.example:5000"),
        ],
    )
    .await;
    assert_eq!(lan_bad_origin.status, StatusCode::FORBIDDEN);

    let lan_hostname_origin = call(
        &router,
        Method::POST,
        "/api/cache/reset",
        Some(json!({})),
        false,
        &[
            ADMIN_HEADER,
            ("host", "tts.local:5000"),
            ("origin", "http://tts.local:5000"),
        ],
    )
    .await;
    assert_eq!(lan_hostname_origin.status, StatusCode::OK);

    // Mutation without the custom header is rejected.
    let no_header = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({"default_max_chars": 500})),
        true,
        &[],
    )
    .await;
    assert_eq!(no_header.status, StatusCode::FORBIDDEN);

    let wrong_header = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({"default_max_chars": 500})),
        true,
        &[("x-requested-with", "something-else")],
    )
    .await;
    assert_eq!(wrong_header.status, StatusCode::FORBIDDEN);

    // The legacy header name remains accepted for compatibility.
    let legacy_header = call(
        &router,
        Method::POST,
        "/api/cache/reset",
        Some(json!({})),
        true,
        &[LEGACY_ADMIN_HEADER],
    )
    .await;
    assert_eq!(legacy_header.status, StatusCode::OK);

    let bad_origin = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({"default_max_chars": 500})),
        true,
        &[ADMIN_HEADER, ("origin", "http://evil.example:5000")],
    )
    .await;
    assert_eq!(bad_origin.status, StatusCode::FORBIDDEN);

    // Loopback GET works without CSRF headers.
    let status = call(&router, Method::GET, "/api/status", None, true, &[]).await;
    assert_eq!(status.status, StatusCode::OK);
    let payload = status.json();
    assert_eq!(payload["status"], "ok");
    assert_eq!(payload["engine"], "edge");
    assert_eq!(payload["port"], 5000);
    assert_eq!(payload["settings"]["default_voice"], DEFAULT_VOICE);
    assert!(payload["settings"].get("discovery_enabled").is_none());
    assert!(payload.get("discovery").is_none());
    assert!(payload["autostart"]["supported"].is_boolean());

    // Static assets and unknown API 404.
    let index = call(&router, Method::GET, "/", None, true, &[]).await;
    assert_eq!(index.status, StatusCode::OK);
    assert!(header(&index, "content-type").starts_with("text/html"));
    assert!(index.text().contains("ESP-Claw Hub 管理台"));
    let css = call(&router, Method::GET, "/styles.css", None, true, &[]).await;
    assert_eq!(css.status, StatusCode::OK);
    assert!(header(&css, "content-type").starts_with("text/css"));
    assert!(!css.body.is_empty());
    let js = call(&router, Method::GET, "/app.js", None, true, &[]).await;
    assert_eq!(js.status, StatusCode::OK);
    assert!(header(&js, "content-type").contains("javascript"));
    let icon = call(&router, Method::GET, "/favicon.ico", None, true, &[]).await;
    assert_eq!(icon.status, StatusCode::OK);
    let unknown = call(&router, Method::GET, "/api/does-not-exist", None, true, &[]).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.json(), json!({ "detail": "not found" }));

    // Loopback mutation with header + allowed Origin succeeds, validates and
    // persists settings.
    let updated = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({
            "default_voice": "en-US-AriaNeural",
            "mili_default_speed": 0.85,
            "edge_default_speed": 1.3,
            "edge_pitch_hz": 12,
            "edge_volume_percent": -20,
            "default_max_chars": 420,
            "default_summary_strategy": "head_tail",
            "default_response_format": "mp3",
            "first_segment_chars": 25,
            "segment_chars": 60,
            "edge_concurrency": 2,
            "cache_ttl_s": 30,
            "cache_max_bytes": 2 * 1024 * 1024,
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK);
    let payload = updated.json();
    assert_eq!(payload["default_voice"], "en-US-AriaNeural");
    assert_eq!(payload["mili_default_speed"], 0.85);
    assert_eq!(payload["edge_default_speed"], 1.3);
    assert_eq!(payload["edge_pitch_hz"], 12);
    assert_eq!(payload["edge_volume_percent"], -20);
    assert_eq!(payload["default_max_chars"], 420);
    assert_eq!(payload["default_summary_strategy"], "head_tail");
    assert_eq!(payload["default_response_format"], "mp3");
    assert_eq!(payload["first_segment_chars"], 25);
    assert_eq!(payload["segment_chars"], 60);
    assert_eq!(payload["edge_concurrency"], 2);
    assert_eq!(payload["cache_ttl_s"], 30);
    assert_eq!(payload["cache_max_bytes"], 2 * 1024 * 1024);

    // The in-memory SQLite store persisted the overrides.
    let stored = state.store.load_runtime_settings(test_settings(3));
    assert_eq!(stored.default_voice, "en-US-AriaNeural");
    assert_eq!(stored.mili_default_speed, 0.85);
    assert_eq!(stored.edge_default_speed, 1.3);
    assert_eq!(stored.edge_pitch_hz, 12);
    assert_eq!(stored.edge_volume_percent, -20);
    assert_eq!(stored.default_max_chars, 420);
    assert_eq!(stored.default_summary_strategy, "head_tail");
    assert_eq!(stored.default_response_format, "mp3");
    assert_eq!(stored.segment_chars, 60);
    assert_eq!(stored.cache_max_bytes, 2 * 1024 * 1024);
    assert_eq!(state.cache.max_bytes(), 2 * 1024 * 1024);
    assert_eq!(state.cache.ttl_s(), 30);

    // first_segment_chars > segment_chars is rejected and does not mutate state.
    let invalid = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({"first_segment_chars": 100})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert!(
        invalid.json()["detail"]
            .as_str()
            .unwrap()
            .contains("first_segment_chars")
    );
    assert_eq!(state.settings().first_segment_chars, 25);

    let invalid_voice = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({"default_voice": "not-a-voice"})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(invalid_voice.status, StatusCode::BAD_REQUEST);
    assert_eq!(state.settings().default_voice, "en-US-AriaNeural");

    for invalid_port in [0, 65536, -1] {
        let response = call(
            &router,
            Method::POST,
            "/api/settings",
            Some(json!({"cache_ttl_s": invalid_port})),
            true,
            &[ADMIN_HEADER, ORIGIN],
        )
        .await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST);
        assert_eq!(state.settings().cache_ttl_s, 30);
    }

    for invalid_body in [
        json!({"mili_default_speed": 0.4}),
        json!({"edge_default_speed": 2.1}),
        json!({"edge_pitch_hz": 101}),
        json!({"edge_volume_percent": -101}),
        json!({"default_summary_strategy": "bogus"}),
        json!({"default_response_format": "ogg"}),
    ] {
        let response = call(
            &router,
            Method::POST,
            "/api/settings",
            Some(invalid_body),
            true,
            &[ADMIN_HEADER, ORIGIN],
        )
        .await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST);
    }
    let unchanged = state.settings();
    assert_eq!(unchanged.mili_default_speed, 0.85);
    assert_eq!(unchanged.edge_default_speed, 1.3);
    assert_eq!(unchanged.edge_pitch_hz, 12);
    assert_eq!(unchanged.edge_volume_percent, -20);
    assert_eq!(unchanged.default_summary_strategy, "head_tail");
    assert_eq!(unchanged.default_response_format, "mp3");

    // New defaults apply to speech requests without explicit parameters.
    let speech = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": "hello there", "voice": "zf_001"})),
        false,
        &[],
    )
    .await;
    assert_eq!(speech.status, StatusCode::OK);
    assert_eq!(header(&speech, "x-tts-voice"), "en-US-AriaNeural");
    let speech_call = fake.calls().last().unwrap().clone();
    assert_eq!(speech_call.speed, 1.3);
    assert_eq!(speech_call.pitch_hz, 12);
    assert_eq!(speech_call.volume_percent, -20);
    assert_eq!(speech_call.format, AudioFormat::Mp3);

    // Explicit request parameters still win over global defaults.
    let explicit = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({
            "input": "hello there",
            "speed": 1.5,
            "response_format": "wav",
            "summary_strategy": "items"
        })),
        false,
        &[],
    )
    .await;
    assert_eq!(explicit.status, StatusCode::OK);
    let explicit_call = fake.calls().last().unwrap().clone();
    assert_eq!(explicit_call.speed, 1.5);
    assert_eq!(explicit_call.pitch_hz, 12);
    assert_eq!(explicit_call.volume_percent, -20);
    assert_eq!(explicit_call.format, AudioFormat::Wav);
}

#[tokio::test]
async fn coding_configs_crud_validation_and_activation() {
    let fake = FakeEngine::new(3);
    let state = state(fake);
    let router = app(&state);

    let initial = call(&router, Method::GET, "/api/coding/configs", None, true, &[]).await;
    assert_eq!(initial.status, StatusCode::OK);
    assert_eq!(initial.json()["configs"], json!([]));
    assert_eq!(initial.json()["max_configs"], 50);
    assert_eq!(initial.json()["max_monitored"], 16);
    assert_eq!(initial.json()["monitored_count"], 0);

    let first = call(
        &router,
        Method::POST,
        "/api/coding/configs",
        Some(json!({
            "name": " reply-viewer ",
            "enabled": true,
            "opencode_url": "http://127.0.0.1:4096/",
            "project_dir": " C:\\work\\reply ",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(first.status, StatusCode::OK);
    let first_json = first.json();
    let first_id = first_json["id"].as_i64().unwrap();
    assert!(first_id > 0);
    assert_eq!(first_json["configs"][0]["name"], "reply-viewer");
    assert_eq!(
        first_json["configs"][0]["opencode_url"],
        "http://127.0.0.1:4096"
    );
    assert_eq!(first_json["configs"][0]["project_dir"], "C:\\work\\reply");
    assert_eq!(first_json["configs"][0]["enabled"], true);
    assert_eq!(first_json["configs"][0]["monitored"], true);
    assert_eq!(first_json["monitored_count"], 1);

    let second = call(
        &router,
        Method::POST,
        "/api/coding/configs",
        Some(json!({
            "name": "record-service",
            "enabled": false,
            "opencode_url": "http://[::1]:4096",
            "project_dir": "C:\\work\\record",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(second.status, StatusCode::OK);
    let second_json = second.json();
    let second_id = second_json["id"].as_i64().unwrap();
    assert_eq!(second_json["configs"].as_array().unwrap().len(), 2);

    let duplicate = call(
        &router,
        Method::POST,
        "/api/coding/configs",
        Some(json!({
            "name": "REPLY-VIEWER",
            "enabled": true,
            "opencode_url": "http://127.0.0.1:4096",
            "project_dir": "C:\\work\\other",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(duplicate.status, StatusCode::BAD_REQUEST);

    for payload in [
        json!({
            "name": "   ",
            "enabled": true,
            "opencode_url": "http://127.0.0.1:4096",
            "project_dir": "C:\\work\\other",
        }),
        json!({
            "name": "x".repeat(65),
            "enabled": true,
            "opencode_url": "http://127.0.0.1:4096",
            "project_dir": "C:\\work\\other",
        }),
        json!({
            "name": "remote",
            "enabled": true,
            "opencode_url": "http://192.168.1.10:4096",
            "project_dir": "C:\\work\\other",
        }),
    ] {
        let invalid = call(
            &router,
            Method::POST,
            "/api/coding/configs",
            Some(payload),
            true,
            &[ADMIN_HEADER, ORIGIN],
        )
        .await;
        assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    }

    let activated = call(
        &router,
        Method::POST,
        &format!("/api/coding/configs/{first_id}/activate"),
        Some(json!({})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(activated.status, StatusCode::OK);
    let activated_json = activated.json();
    assert_eq!(activated_json["settings"]["coding_enabled"], true);
    assert_eq!(
        activated_json["settings"]["coding_opencode_url"],
        "http://127.0.0.1:4096"
    );
    assert_eq!(
        activated_json["settings"]["coding_project_dir"],
        "C:\\work\\reply"
    );
    let current = state.settings();
    assert!(current.coding_enabled);
    assert_eq!(current.coding_opencode_url, "http://127.0.0.1:4096");
    assert_eq!(current.coding_project_dir, "C:\\work\\reply");
    let stored = state.store.load_runtime_settings(test_settings(3));
    assert_eq!(stored.coding_project_dir, "C:\\work\\reply");
    assert_eq!(stored.coding_opencode_url, "http://127.0.0.1:4096");

    let updated = call(
        &router,
        Method::POST,
        "/api/coding/configs",
        Some(json!({
            "id": second_id,
            "name": "record-service-2",
            "enabled": true,
            "opencode_url": "http://127.0.0.1:5001",
            "project_dir": "C:\\work\\record2",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK);
    let updated_json = updated.json();
    assert_eq!(updated_json["id"], second_id);
    let configs = updated_json["configs"].as_array().unwrap();
    assert_eq!(configs.len(), 2);
    let updated_entry = configs
        .iter()
        .find(|config| config["id"] == second_id)
        .unwrap();
    assert_eq!(updated_entry["name"], "record-service-2");
    assert_eq!(updated_entry["enabled"], true);
    assert_eq!(updated_entry["project_dir"], "C:\\work\\record2");

    let missing_update = call(
        &router,
        Method::POST,
        "/api/coding/configs",
        Some(json!({
            "id": 9999,
            "name": "missing",
            "enabled": true,
            "opencode_url": "http://127.0.0.1:4096",
            "project_dir": "C:\\work\\missing",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(missing_update.status, StatusCode::NOT_FOUND);

    let deleted = call(
        &router,
        Method::DELETE,
        &format!("/api/coding/configs/{second_id}"),
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.json()["configs"].as_array().unwrap().len(), 1);

    let deleted_again = call(
        &router,
        Method::DELETE,
        &format!("/api/coding/configs/{second_id}"),
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted_again.status, StatusCode::NOT_FOUND);

    let missing_activate = call(
        &router,
        Method::POST,
        &format!("/api/coding/configs/{second_id}/activate"),
        Some(json!({})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(missing_activate.status, StatusCode::NOT_FOUND);

    // The saved configuration count is bounded.
    for index in 1..config::MAX_CODING_CONFIGS {
        state
            .store
            .save_coding_config(&CodingConfig {
                name: format!("fill-{index}"),
                enabled: true,
                opencode_url: "http://127.0.0.1:4096".into(),
                project_dir: format!("C:\\work\\fill-{index}"),
                ..CodingConfig::default()
            })
            .unwrap();
    }
    assert_eq!(
        state.store.count_coding_configs(),
        config::MAX_CODING_CONFIGS
    );
    let over_limit = call(
        &router,
        Method::POST,
        "/api/coding/configs",
        Some(json!({
            "name": "one-too-many",
            "enabled": true,
            "opencode_url": "http://127.0.0.1:4096",
            "project_dir": "C:\\work\\extra",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(over_limit.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        state.store.count_coding_configs(),
        config::MAX_CODING_CONFIGS
    );
}

#[tokio::test]
async fn coding_configs_monitor_limit_history_move_and_status_lookup() {
    let state = state(FakeEngine::new(1));
    let router = app(&state);

    let mut seeded_ids = Vec::new();
    for index in 0..config::MAX_MONITORED_CODING_CONFIGS {
        let id = state
            .store
            .save_coding_config(&CodingConfig {
                name: format!("project-{index}"),
                enabled: true,
                monitored: true,
                opencode_url: "http://127.0.0.1:4096".into(),
                project_dir: format!("C:\\work\\project-{index}"),
                ..CodingConfig::default()
            })
            .unwrap()
            .unwrap();
        seeded_ids.push(id);
    }
    state.sync_coding();

    let listed = call(&router, Method::GET, "/api/coding/configs", None, true, &[]).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.json()["monitored_count"], 16);
    assert_eq!(
        listed.json()["configs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["monitored"] == true)
            .count(),
        16
    );

    // Creating a new configuration at the monitoring cap succeeds but starts
    // in history instead of silently exceeding the limit.
    let created = call(
        &router,
        Method::POST,
        "/api/coding/configs",
        Some(json!({
            "name": "project-seventeenth",
            "enabled": true,
            "opencode_url": "http://127.0.0.1:4096",
            "project_dir": "C:\\work\\project-17",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(created.status, StatusCode::OK);
    let created_json = created.json();
    assert_eq!(created_json["monitored_count"], 16);
    let seventeenth_id = created_json["id"].as_i64().unwrap();
    let seventeenth = created_json["configs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == seventeenth_id)
        .unwrap();
    assert_eq!(seventeenth["monitored"], false);

    let rejected_create = call(
        &router,
        Method::POST,
        "/api/coding/configs",
        Some(json!({
            "name": "project-eighteenth",
            "enabled": true,
            "monitored": true,
            "opencode_url": "http://127.0.0.1:4096",
            "project_dir": "C:\\work\\project-18",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(rejected_create.status, StatusCode::BAD_REQUEST);
    assert_eq!(state.store.count_coding_configs(), 17);

    let rejected_move = call(
        &router,
        Method::POST,
        &format!("/api/coding/configs/{seventeenth_id}/monitor"),
        Some(json!({"monitored": true})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(rejected_move.status, StatusCode::BAD_REQUEST);
    assert!(
        rejected_move.json()["detail"]
            .as_str()
            .unwrap()
            .contains("16")
    );
    assert_eq!(state.store.count_monitored_coding_configs(), 16);
    assert!(
        !state
            .store
            .get_coding_config(seventeenth_id)
            .unwrap()
            .monitored
    );

    let moved_left = call(
        &router,
        Method::POST,
        &format!("/api/coding/configs/{}/monitor", seeded_ids[0]),
        Some(json!({"monitored": false})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(moved_left.status, StatusCode::OK);
    assert_eq!(moved_left.json()["monitored_count"], 15);
    assert_eq!(moved_left.json()["config"]["monitored"], false);

    let moved_right = call(
        &router,
        Method::POST,
        &format!("/api/coding/configs/{seventeenth_id}/monitor"),
        Some(json!({"monitored": true})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(moved_right.status, StatusCode::OK);
    assert_eq!(moved_right.json()["monitored_count"], 16);
    assert_eq!(moved_right.json()["config"]["monitored"], true);

    // Moving an already monitored project to monitored is idempotent even at
    // the cap.
    let idempotent = call(
        &router,
        Method::POST,
        &format!("/api/coding/configs/{seventeenth_id}/monitor"),
        Some(json!({"monitored": true})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(idempotent.status, StatusCode::OK);
    assert_eq!(state.store.count_monitored_coding_configs(), 16);

    let detail = call(
        &router,
        Method::GET,
        &format!("/v1/coding/status?project={seventeenth_id}"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK);
    let detail_json = detail.json();
    assert_eq!(detail_json["status"], "ok");
    assert_eq!(detail_json["project_id"], seventeenth_id);
    assert_eq!(detail_json["project_name"], "project-seventeenth");
    assert_eq!(detail_json["projects"].as_array().unwrap().len(), 16);
    for key in ["enabled", "monitor", "project", "session", "permission"] {
        assert!(detail_json.get(key).is_some(), "missing {key}");
    }

    let missing = call(
        &router,
        Method::GET,
        "/v1/coding/status?project=999999",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let missing_json = missing.json();
    assert_eq!(missing_json["status"], "error");
    assert_eq!(missing_json["projects"].as_array().unwrap().len(), 16);
}

#[tokio::test]
async fn admin_preview_voices_requests_and_cache_reset() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);

    // Voices are fetched once (cached) and sorted by locale, then short name.
    let voices = call(&router, Method::GET, "/api/voices", None, true, &[]).await;
    assert_eq!(voices.status, StatusCode::OK);
    let payload = voices.json();
    assert_eq!(payload["default_voice"], DEFAULT_VOICE);
    let list = payload["voices"].as_array().unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(list[0]["ShortName"], "en-US-AriaNeural");
    assert_eq!(list[1]["ShortName"], "zh-CN-XiaoxiaoNeural");
    assert_eq!(list[2]["ShortName"], "zh-CN-YunxiNeural");
    assert_eq!(fake.voices_calls.load(Ordering::SeqCst), 1);
    let again = call(&router, Method::GET, "/api/voices", None, true, &[]).await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(fake.voices_calls.load(Ordering::SeqCst), 1);

    // Preview goes through the same pipeline and records a recent request.
    let preview = call(
        &router,
        Method::POST,
        "/api/test",
        Some(json!({
            "text": "试听一段文字",
            "voice": "zh-CN-YunxiNeural",
            "format": "mp3",
            "speed": 1.1,
            "label": "试听",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(preview.status, StatusCode::OK);
    assert_eq!(header(&preview, "content-type"), "audio/mpeg");
    assert_eq!(header(&preview, "x-tts-voice"), "zh-CN-YunxiNeural");
    assert_eq!(header(&preview, "x-audio-format"), "mp3");
    assert_eq!(header(&preview, "x-spoken-chars"), "9");
    assert_eq!(preview.body, Bytes::from("audio:试听。试听一段文字"));

    let requests = call(&router, Method::GET, "/api/requests", None, true, &[]).await;
    assert_eq!(requests.status, StatusCode::OK);
    let payload = requests.json();
    let items = payload["requests"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["voice"], "zh-CN-YunxiNeural");
    assert_eq!(items[0]["format"], "mp3");
    assert_eq!(items[0]["status"], 200);
    assert_eq!(items[0]["input_chars"], 6);
    assert_eq!(items[0]["spoken_chars"], 9);
    assert_eq!(items[0]["bytes"], "audio:试听。试听一段文字".len());
    assert_eq!(items[0]["error"], "");
    assert_eq!(items[0]["input_text"], "试听一段文字");
    assert_eq!(items[0]["input_label"], "试听");
    assert_eq!(items[0]["spoken_text"], "试听。试听一段文字");
    assert_eq!(items[0]["synth_text"], "试听。试听一段文字");
    assert_eq!(items[0]["has_audio"], true);
    assert!(items[0].get("segments").is_none());
    let audio_id = items[0]["id"].as_i64().unwrap();
    let detail = call(
        &router,
        Method::GET,
        &format!("/api/requests/{audio_id}"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK);
    let detail = detail.json();
    assert_eq!(detail["id"], audio_id);
    assert_eq!(detail["synth_text"], "试听。试听一段文字");
    assert_eq!(detail["segments"], json!([]));
    let missing_detail = call(&router, Method::GET, "/api/requests/99999", None, true, &[]).await;
    assert_eq!(missing_detail.status, StatusCode::NOT_FOUND);
    assert_eq!(
        missing_detail.json(),
        json!({ "detail": "request not found" })
    );
    let audio = call(
        &router,
        Method::GET,
        &format!("/api/requests/{audio_id}/audio"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(audio.status, StatusCode::OK);
    assert_eq!(header(&audio, "content-type"), "audio/mpeg");
    assert_eq!(header(&audio, "cache-control"), "no-store");
    assert_eq!(
        header(&audio, "content-disposition"),
        format!("inline; filename=\"tts-{audio_id}.mp3\"")
    );
    assert_eq!(audio.body, Bytes::from("audio:试听。试听一段文字"));
    let missing_audio = call(
        &router,
        Method::GET,
        "/api/requests/99999/audio",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(missing_audio.status, StatusCode::NOT_FOUND);
    assert_eq!(missing_audio.json(), json!({ "detail": "audio not found" }));

    // Missing body for preview is a JSON 400.
    let bad = call(
        &router,
        Method::POST,
        "/api/test",
        Some(json!({})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);

    // Cache reset clears segment data and returns updated stats.
    let spoken = spoken();
    let segments = text::split_spoken_segments_with(&spoken, 30, 55);
    let segment = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(speech_body(Some(0), "wav", "zf_001")),
        true,
        &[],
    )
    .await;
    assert_eq!(segment.status, StatusCode::OK);
    let requests = call(&router, Method::GET, "/api/requests", None, true, &[]).await;
    let payload = requests.json();
    let item = &payload["requests"][0];
    assert_eq!(item["input_text"], CHINESE_TEXT);
    assert_eq!(item["input_label"], "测试");
    assert_eq!(item["spoken_text"].as_str(), Some(spoken.as_str()));
    assert_eq!(item["synth_text"].as_str(), Some(segments[0].as_str()));
    assert_eq!(item["segment_index"], 0);
    assert_eq!(item["segment_count"], segments.len());
    assert_eq!(item["has_audio"], true);
    let audio_id = item["id"].as_i64().unwrap();
    let detail = call(
        &router,
        Method::GET,
        &format!("/api/requests/{audio_id}"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK);
    let detail = detail.json();
    assert_eq!(detail["id"], audio_id);
    assert_eq!(detail["synth_text"].as_str(), Some(segments[0].as_str()));
    assert_eq!(detail["segments"], json!(segments));
    let audio = call(
        &router,
        Method::GET,
        &format!("/api/requests/{audio_id}/audio"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(audio.status, StatusCode::OK);
    assert_eq!(header(&audio, "content-type"), "audio/wav");
    assert_eq!(
        header(&audio, "content-disposition"),
        format!("inline; filename=\"tts-{audio_id}.wav\"")
    );
    assert_eq!(audio.body, Bytes::from(format!("audio:{}", segments[0])));
    // Wait for all prefetched segments to finish before resetting.
    for index in 1..segments.len() {
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(speech_body(Some(index as i64), "wav", "zf_001")),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, StatusCode::OK);
    }
    let status = call(&router, Method::GET, "/api/status", None, true, &[]).await;
    assert!(status.json()["cache"]["bytes"].as_u64().unwrap() > 0);
    let reset = call(
        &router,
        Method::POST,
        "/api/cache/reset",
        Some(json!({})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(reset.status, StatusCode::OK);
    assert_eq!(reset.json()["ok"], true);
    assert_eq!(reset.json()["cache"]["bytes"], 0);
    assert_eq!(reset.json()["cache"]["entries"], 0);
}

#[tokio::test]
async fn mili_default_routing_preserves_logical_identity_without_fallback() {
    let edge = FakeEngine::new(3);
    let mili = FakeEngine::new_mili(2);
    let state = state_with_engines(edge.clone(), mili.clone(), mili_settings());
    let router = app(&state);

    let mut body = speech_body(Some(0), "wav", "SuQing");
    body.as_object_mut().unwrap().remove("engine");
    let first = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(body.clone()),
        true,
        &[],
    )
    .await;
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(header(&first, "x-tts-engine"), "mili");
    assert_eq!(header(&first, "x-tts-voice"), "suqing");
    let spoken = spoken();
    let segments = text::split_spoken_segments_with(&spoken, 30, 55);
    assert_eq!(first.body, Bytes::from(format!("audio:{}", segments[0])));
    assert!(edge.calls().is_empty());
    assert!(
        mili.calls()
            .iter()
            .all(|call| call.voice == "suqing" && call.format == AudioFormat::Wav)
    );

    for (index, segment) in segments.iter().enumerate().skip(1) {
        let mut segment_body = body.clone();
        segment_body["segment"] = json!(index);
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(segment_body),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(header(&response, "x-tts-engine"), "mili");
        assert_eq!(header(&response, "x-tts-voice"), "suqing");
        assert_eq!(response.body, Bytes::from(format!("audio:{segment}")));
    }
    let calls_after_all = mili.calls().len();
    assert!(calls_after_all >= segments.len());
    assert!(edge.calls().is_empty());

    let cached = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(body),
        true,
        &[],
    )
    .await;
    assert_eq!(cached.status, StatusCode::OK);
    assert_eq!(header(&cached, "x-tts-engine"), "mili");
    assert_eq!(header(&cached, "x-tts-voice"), "suqing");
    assert_eq!(cached.body, Bytes::from(format!("audio:{}", segments[0])));
    assert_eq!(mili.calls().len(), calls_after_all);
    assert!(edge.calls().is_empty());

    let requests = call(
        &router,
        Method::GET,
        "/api/requests?limit=1",
        None,
        true,
        &[],
    )
    .await;
    let payload = requests.json();
    assert_eq!(payload["requests"][0]["engine"], "mili");
    assert_eq!(payload["requests"][0]["voice"], "suqing");

    let log_dir = temp_data_dir("mili-no-fallback-log");
    esp_claw_hub::platform::logging::init(log_dir.clone(), false);
    let rejected = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({
            "input": "hello from fallback",
            "engine": "mili",
            "voice": "linxi",
            "response_format": "mp3",
        })),
        true,
        &[],
    )
    .await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        rejected.json(),
        json!({"detail": "input has no speakable Mandarin text"})
    );
    assert_eq!(mili.calls().len(), calls_after_all);
    assert!(edge.calls().is_empty());
    let requests = call(
        &router,
        Method::GET,
        "/api/requests?limit=1",
        None,
        true,
        &[],
    )
    .await;
    let payload = requests.json();
    assert_eq!(payload["requests"][0]["engine"], "mili");
    assert_eq!(payload["requests"][0]["voice"], "linxi");
    assert_eq!(payload["requests"][0]["status"], 400);
    let log = std::fs::read_to_string(log_dir.join("tts.log")).unwrap();
    assert!(log.contains("mili rejected input reason=no_hanzi"));
    assert!(!log.contains("mili fallback to edge"));

    let edge_reply = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({
            "input": "你好世界",
            "engine": "edge",
            "voice": "zh-CN-YunxiNeural",
        })),
        true,
        &[],
    )
    .await;
    assert_eq!(edge_reply.status, StatusCode::OK);
    assert_eq!(header(&edge_reply, "x-tts-engine"), "edge");
    assert_eq!(header(&edge_reply, "x-tts-voice"), "zh-CN-YunxiNeural");
    let edge_calls = edge.calls();
    assert_eq!(edge_calls.len(), 1);
    assert_eq!(edge_calls[0].text, "你好世界");
    assert_eq!(edge_calls[0].voice, "zh-CN-YunxiNeural");
    let requests = call(
        &router,
        Method::GET,
        "/api/requests?limit=1",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(requests.json()["requests"][0]["engine"], "edge");
}

#[tokio::test]
async fn mili_router_validates_voice_and_surfaces_failures() {
    let edge = FakeEngine::new(3);
    let mili = FakeEngine::new_mili(2);
    let state = state_with_engines(edge.clone(), mili.clone(), mili_settings());
    let router = app(&state);

    for input in ["你好世界", "hello world"] {
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(json!({"input": input, "engine": "mili", "voice": "bogus"})),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST);
        assert_eq!(response.json(), json!({"detail": "invalid voice id"}));
    }
    assert!(mili.calls().is_empty());
    assert!(edge.calls().is_empty());

    let english = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": "hello fallback", "engine": "mili"})),
        true,
        &[],
    )
    .await;
    assert_eq!(english.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        english.json(),
        json!({"detail": "input has no speakable Mandarin text"})
    );
    assert!(mili.calls().is_empty());
    assert!(edge.calls().is_empty());

    mili.fail_mili_once("你好世界");
    let failed = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": "你好世界", "engine": "mili", "voice": "linxi"})),
        true,
        &[],
    )
    .await;
    assert_eq!(failed.status, StatusCode::BAD_GATEWAY);
    assert_eq!(
        failed.json(),
        json!({"detail": "Mili TTS synthesis failed"})
    );
    assert_eq!(mili.calls().len(), 1);
    assert!(edge.calls().is_empty());

    let retry = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": "你好世界", "engine": "mili", "voice": "linxi"})),
        true,
        &[],
    )
    .await;
    assert_eq!(retry.status, StatusCode::OK);
    assert_eq!(header(&retry, "x-tts-engine"), "mili");
    assert_eq!(header(&retry, "x-tts-voice"), "linxi");
    assert_eq!(retry.body, Bytes::from("audio:你好世界"));
    assert_eq!(mili.calls().len(), 2);
    assert!(edge.calls().is_empty());

    mili.empty_for("你好世界");
    let empty = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": "你好世界", "engine": "mili", "voice": "linxi"})),
        true,
        &[],
    )
    .await;
    assert_eq!(empty.status, StatusCode::BAD_GATEWAY);
    assert_eq!(empty.json(), json!({"detail": "Mili TTS synthesis failed"}));
    assert_eq!(mili.calls().len(), 3);
    assert!(edge.calls().is_empty());
    let requests = call(
        &router,
        Method::GET,
        "/api/requests?limit=1",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(requests.json()["requests"][0]["engine"], "mili");
    assert_eq!(requests.json()["requests"][0]["status"], 502);
}

#[tokio::test]
async fn mili_admin_voices_settings_health_and_preview() {
    let edge = FakeEngine::new(3);
    let mili = FakeEngine::new_mili(2);
    let mut settings = mili_settings();
    settings.mili_default_voice = "linxi".into();
    let state = state_with_engines(edge.clone(), mili.clone(), settings);
    let router = app(&state);

    let health = call(&router, Method::GET, "/health", None, false, &[]).await;
    assert_eq!(health.status, StatusCode::OK);
    let payload = health.json();
    assert_eq!(payload["engine"], "mili");
    assert_eq!(payload["model"], "mili-tts");
    assert_eq!(payload["default_voice"], "linxi");
    assert_eq!(payload["default_engine"], "mili");
    assert_eq!(payload["available_engines"], json!(["mili", "edge"]));
    assert_eq!(payload["voices"], json!(["suqing", "linxi", "luchuan"]));
    assert_eq!(
        payload["engine_defaults"],
        json!({"mili": "linxi", "edge": DEFAULT_VOICE})
    );

    let status = call(&router, Method::GET, "/api/status", None, true, &[]).await;
    assert_eq!(status.status, StatusCode::OK);
    let payload = status.json();
    assert_eq!(payload["engine"], "mili");
    assert_eq!(payload["available_engines"], json!(["mili", "edge"]));
    assert_eq!(payload["settings"]["default_engine"], "mili");
    assert_eq!(payload["settings"]["mili_default_voice"], "linxi");
    assert_eq!(payload["settings"]["mili_concurrency"], 2);

    let voices = call(&router, Method::GET, "/api/voices", None, true, &[]).await;
    assert_eq!(voices.status, StatusCode::OK);
    let payload = voices.json();
    assert_eq!(payload["engine"], "mili");
    assert_eq!(payload["default_voice"], "linxi");
    let list = payload["voices"].as_array().unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(list[0]["ShortName"], "suqing");
    assert_eq!(list[1]["ShortName"], "linxi");
    assert_eq!(list[2]["ShortName"], "luchuan");
    assert_eq!(list[0]["Locale"], "zh-CN");
    assert_eq!(mili.voices_calls.load(Ordering::SeqCst), 1);
    assert_eq!(edge.voices_calls.load(Ordering::SeqCst), 0);

    let again = call(
        &router,
        Method::GET,
        "/api/voices?engine=mili",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(mili.voices_calls.load(Ordering::SeqCst), 1);

    let edge_voices = call(
        &router,
        Method::GET,
        "/api/voices?engine=edge",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(edge_voices.status, StatusCode::OK);
    let payload = edge_voices.json();
    assert_eq!(payload["engine"], "edge");
    assert_eq!(payload["default_voice"], DEFAULT_VOICE);
    let list = payload["voices"].as_array().unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(list[0]["ShortName"], "en-US-AriaNeural");
    assert_eq!(edge.voices_calls.load(Ordering::SeqCst), 1);
    let edge_again = call(
        &router,
        Method::GET,
        "/api/voices?engine=edge",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(edge_again.status, StatusCode::OK);
    assert_eq!(edge.voices_calls.load(Ordering::SeqCst), 1);

    let bad_engine = call(
        &router,
        Method::GET,
        "/api/voices?engine=unknown",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(bad_engine.status, StatusCode::BAD_REQUEST);
    let status = call(&router, Method::GET, "/api/status", None, true, &[]).await;
    assert_eq!(status.json()["voices_cached"], 6);

    let preview = call(
        &router,
        Method::POST,
        "/api/test",
        Some(json!({
            "text": "你好世界",
            "engine": "mili",
            "voice": "LuChuan",
            "format": "wav",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(preview.status, StatusCode::OK);
    assert_eq!(header(&preview, "x-tts-engine"), "mili");
    assert_eq!(header(&preview, "x-tts-voice"), "luchuan");
    assert_eq!(preview.body, Bytes::from("audio:你好世界"));
    let mili_calls = mili.calls();
    assert_eq!(mili_calls.len(), 1);
    assert_eq!(mili_calls[0].voice, "luchuan");
    assert!(edge.calls().is_empty());

    let text_preview = call(
        &router,
        Method::POST,
        "/api/text/preview",
        Some(json!({"text": "你好世界", "engine": "mili"})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(text_preview.status, StatusCode::OK);
    let payload = text_preview.json();
    assert_eq!(payload["engine"], "mili");
    assert_eq!(payload["voice"], "linxi");
    assert_eq!(payload["segments"], json!(["你好世界"]));

    let profile = call(
        &router,
        Method::POST,
        "/api/profiles",
        Some(json!({
            "name": "mili",
            "match_kind": "contains",
            "pattern": "任务",
            "enabled": true,
            "voice": "SuQing",
            "priority": "normal",
            "interrupt_policy": "queue",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(profile.status, StatusCode::OK);
    assert_eq!(profile.json()["profiles"][0]["voice"], "suqing");
    let bad_profile = call(
        &router,
        Method::POST,
        "/api/profiles",
        Some(json!({
            "name": "bad-voice",
            "match_kind": "contains",
            "pattern": "任务",
            "enabled": true,
            "voice": "not-a-voice",
            "priority": "normal",
            "interrupt_policy": "queue",
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(bad_profile.status, StatusCode::BAD_REQUEST);

    let updated = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({
            "default_engine": "edge",
            "default_voice": "zh-CN-YunxiNeural",
            "mili_default_voice": "LuChuan",
            "mili_concurrency": 3,
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK);
    let payload = updated.json();
    assert_eq!(payload["default_engine"], "edge");
    assert_eq!(payload["default_voice"], "zh-CN-YunxiNeural");
    assert_eq!(payload["mili_default_voice"], "luchuan");
    assert_eq!(payload["mili_concurrency"], 3);
    let current = state.settings();
    assert_eq!(current.default_engine, "edge");
    assert_eq!(current.mili_default_voice, "luchuan");
    assert_eq!(current.mili_concurrency, 3);
    let stored = state.store.load_runtime_settings(test_settings(3));
    assert_eq!(stored.default_engine, "edge");
    assert_eq!(stored.default_voice, "zh-CN-YunxiNeural");
    assert_eq!(stored.mili_default_voice, "luchuan");
    assert_eq!(stored.mili_concurrency, 3);

    let health = call(&router, Method::GET, "/health", None, false, &[]).await;
    let payload = health.json();
    assert_eq!(payload["engine"], "edge");
    assert_eq!(payload["model"], "edge-tts");
    assert_eq!(payload["default_voice"], "zh-CN-YunxiNeural");
    assert_eq!(payload["voices"], json!(["zh-CN-YunxiNeural"]));
    assert_eq!(payload["default_engine"], "edge");
    assert_eq!(
        payload["engine_defaults"],
        json!({"mili": "luchuan", "edge": "zh-CN-YunxiNeural"})
    );
    let status = call(&router, Method::GET, "/api/status", None, true, &[]).await;
    assert_eq!(status.json()["engine"], "edge");

    let default_voices = call(&router, Method::GET, "/api/voices", None, true, &[]).await;
    assert_eq!(default_voices.status, StatusCode::OK);
    let payload = default_voices.json();
    assert_eq!(payload["engine"], "edge");
    assert_eq!(payload["default_voice"], "zh-CN-YunxiNeural");
    assert_eq!(edge.voices_calls.load(Ordering::SeqCst), 1);
    let mili_voices = call(
        &router,
        Method::GET,
        "/api/voices?engine=mili",
        None,
        true,
        &[],
    )
    .await;
    let payload = mili_voices.json();
    assert_eq!(payload["engine"], "mili");
    assert_eq!(payload["default_voice"], "luchuan");
    assert_eq!(mili.voices_calls.load(Ordering::SeqCst), 1);

    for body in [
        json!({"default_engine": "unknown"}),
        json!({"mili_default_voice": "unknown"}),
        json!({"mili_concurrency": 0}),
        json!({"mili_concurrency": 9}),
    ] {
        let invalid = call(
            &router,
            Method::POST,
            "/api/settings",
            Some(body),
            true,
            &[ADMIN_HEADER, ORIGIN],
        )
        .await;
        assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    }
    let current = state.settings();
    assert_eq!(current.default_engine, "edge");
    assert_eq!(current.mili_default_voice, "luchuan");
    assert_eq!(current.mili_concurrency, 3);
}

#[tokio::test]
async fn label_profiles_resolve_override_and_speech_headers() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);

    let empty = call(&router, Method::GET, "/api/profiles", None, true, &[]).await;
    assert_eq!(empty.status, StatusCode::OK);
    assert_eq!(empty.json(), json!({ "profiles": [] }));

    let create = |body: Value| {
        call(
            &router,
            Method::POST,
            "/api/profiles",
            Some(body),
            true,
            &[ADMIN_HEADER, ORIGIN],
        )
    };

    let invalid = create(json!({
        "name": "bad",
        "match_kind": "contains",
        "pattern": "   ",
        "priority": "normal",
        "interrupt_policy": "interrupt"
    }))
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let invalid = create(json!({
        "name": "bad",
        "match_kind": "regex",
        "pattern": "任务",
        "priority": "normal",
        "interrupt_policy": "interrupt"
    }))
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let invalid = create(json!({
        "name": "bad",
        "match_kind": "contains",
        "pattern": "任务",
        "priority": "urgent",
        "interrupt_policy": "interrupt"
    }))
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);

    let short = create(json!({
        "name": "short",
        "match_kind": "contains",
        "pattern": "任务",
        "enabled": true,
        "voice": "en-US-AriaNeural",
        "speed": 1.2,
        "max_chars": 120,
        "summary_strategy": "head_tail",
        "priority": "normal",
        "interrupt_policy": "queue",
        "sort_order": 5
    }))
    .await;
    assert_eq!(short.status, StatusCode::OK);
    let short_id = short.json()["id"].as_i64().unwrap();

    let urgent = create(json!({
        "name": "urgent",
        "match_kind": "exact",
        "pattern": "紧急任务",
        "enabled": true,
        "voice": "zh-CN-YunxiNeural",
        "speed": 1.1,
        "max_chars": 80,
        "summary_strategy": "first_key",
        "priority": "high",
        "interrupt_policy": "interrupt",
        "sort_order": 10
    }))
    .await;
    assert_eq!(urgent.status, StatusCode::OK);

    let long = create(json!({
        "name": "long",
        "match_kind": "contains",
        "pattern": "任务通知",
        "enabled": true,
        "voice": "zh-CN-YunxiNeural",
        "speed": 1.3,
        "max_chars": 100,
        "summary_strategy": "items",
        "priority": "normal",
        "interrupt_policy": "drop",
        "sort_order": 20
    }))
    .await;
    assert_eq!(long.status, StatusCode::OK);
    let long_id = long.json()["id"].as_i64().unwrap();

    let listed = call(&router, Method::GET, "/api/profiles", None, true, &[]).await;
    assert_eq!(listed.json()["profiles"].as_array().unwrap().len(), 3);

    // Exact match wins, then the longer contains pattern wins.
    let resolved = call(
        &router,
        Method::POST,
        "/api/profiles/resolve",
        Some(json!({"label": "紧急任务"})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(resolved.status, StatusCode::OK);
    let payload = resolved.json();
    assert_eq!(payload["preset"], "urgent");
    assert_eq!(payload["matched"], true);
    assert_eq!(payload["priority"], "high");
    assert_eq!(payload["interrupt_policy"], "interrupt");
    assert_eq!(payload["engine"], "edge");
    assert_eq!(payload["voice"], "zh-CN-YunxiNeural");
    assert_eq!(payload["speed"], 1.1);
    assert_eq!(payload["max_chars"], 80);
    assert_eq!(payload["summary_strategy"], "first_key");

    let resolved = call(
        &router,
        Method::POST,
        "/v1/audio/resolve",
        Some(json!({"label": "普通任务通知"})),
        true,
        &[],
    )
    .await;
    assert_eq!(resolved.status, StatusCode::OK);
    let payload = resolved.json();
    assert_eq!(payload["status"], "ok");
    assert_eq!(payload["preset"], "long");
    assert_eq!(payload["interrupt_policy"], "drop");
    assert_eq!(payload["summary_strategy"], "items");

    // Explicit request fields override the matched profile.
    let resolved = call(
        &router,
        Method::POST,
        "/v1/audio/resolve",
        Some(json!({
            "label": "日常任务",
            "voice": "zh-CN-XiaoxiaoNeural",
            "speed": 0.9,
            "max_chars": 50,
            "summary_strategy": "truncate"
        })),
        true,
        &[],
    )
    .await;
    assert_eq!(resolved.status, StatusCode::OK);
    let payload = resolved.json();
    assert_eq!(payload["preset"], "short");
    assert_eq!(payload["matched"], true);
    assert_eq!(payload["voice"], "zh-CN-XiaoxiaoNeural");
    assert_eq!(payload["speed"], 0.9);
    assert_eq!(payload["max_chars"], 50);
    assert_eq!(payload["summary_strategy"], "truncate");
    assert_eq!(payload["priority"], "normal");
    assert_eq!(payload["interrupt_policy"], "queue");

    let unmatched = call(
        &router,
        Method::POST,
        "/v1/audio/resolve",
        Some(json!({"label": "没有匹配"})),
        true,
        &[],
    )
    .await;
    assert_eq!(unmatched.status, StatusCode::OK);
    let payload = unmatched.json();
    assert_eq!(payload["preset"], "");
    assert_eq!(payload["matched"], false);
    assert_eq!(payload["voice"], DEFAULT_VOICE);
    assert_eq!(payload["speed"], 1.0);
    assert_eq!(payload["max_chars"], 300);
    assert_eq!(payload["summary_strategy"], "truncate");
    assert_eq!(payload["priority"], "normal");
    assert_eq!(payload["interrupt_policy"], "interrupt");

    for body in [
        json!({"label": "日常任务", "speed": 3.0}),
        json!({"label": "日常任务", "max_chars": 5}),
        json!({"label": "日常任务", "summary_strategy": "nope"}),
    ] {
        let invalid = call(
            &router,
            Method::POST,
            "/v1/audio/resolve",
            Some(body),
            true,
            &[],
        )
        .await;
        assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    }

    // A speech request without explicit TTS fields uses the matched profile.
    let input = "测试配置档案的文本。";
    let speech = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": input, "label": "日常任务"})),
        true,
        &[],
    )
    .await;
    assert_eq!(speech.status, StatusCode::OK);
    assert_eq!(header(&speech, "x-tts-voice"), "en-US-AriaNeural");
    assert_eq!(header(&speech, "x-tts-preset"), "short");
    assert_eq!(header(&speech, "x-tts-priority"), "normal");
    assert_eq!(header(&speech, "x-tts-max-chars"), "120");
    let expected_spoken = text::build_spoken_text_with(
        input,
        Some("日常任务"),
        120,
        text::SummaryStrategy::HeadTail,
    );
    assert_eq!(speech.body, Bytes::from(format!("audio:{expected_spoken}")));
    let last_call = fake.calls().last().unwrap().clone();
    assert_eq!(last_call.voice, "en-US-AriaNeural");
    assert!((last_call.speed - 1.2).abs() < 1e-9);

    let requests = call(&router, Method::GET, "/api/requests", None, true, &[]).await;
    let item = &requests.json()["requests"][0];
    assert_eq!(item["preset"], "short");
    assert_eq!(item["summary_strategy"], "head_tail");
    assert_eq!(item["input_text"], input);
    assert_eq!(item["spoken_text"].as_str(), Some(expected_spoken.as_str()));

    // Explicit speech fields still override the profile and keep its preset.
    let overridden = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({
            "input": "覆盖测试文本。",
            "label": "日常任务",
            "voice": "zh-CN-XiaoxiaoNeural",
            "speed": 0.8,
            "max_chars": 60,
            "summary_strategy": "truncate"
        })),
        true,
        &[],
    )
    .await;
    assert_eq!(overridden.status, StatusCode::OK);
    assert_eq!(header(&overridden, "x-tts-voice"), "zh-CN-XiaoxiaoNeural");
    assert_eq!(header(&overridden, "x-tts-preset"), "short");
    assert_eq!(header(&overridden, "x-tts-max-chars"), "60");
    let last_call = fake.calls().last().unwrap().clone();
    assert_eq!(last_call.voice, "zh-CN-XiaoxiaoNeural");
    assert!((last_call.speed - 0.8).abs() < 1e-9);

    // Update and delete profiles through the admin API.
    let updated = create(json!({
        "id": short_id,
        "name": "short-updated",
        "match_kind": "contains",
        "pattern": "任务",
        "enabled": true,
        "voice": "en-US-AriaNeural",
        "speed": 1.25,
        "max_chars": 110,
        "summary_strategy": "auto",
        "priority": "normal",
        "interrupt_policy": "queue",
        "sort_order": 5
    }))
    .await;
    assert_eq!(updated.status, StatusCode::OK);
    assert_eq!(updated.json()["id"], short_id);
    assert_eq!(updated.json()["profiles"][0]["name"], "short-updated");

    let deleted = call(
        &router,
        Method::DELETE,
        &format!("/api/profiles/{long_id}"),
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.json()["profiles"].as_array().unwrap().len(), 2);
    let missing = call(
        &router,
        Method::DELETE,
        "/api/profiles/9999",
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn request_filters_delete_clear_retention_and_metrics() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);

    let first = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": "alpha one", "label": "Alpha", "response_format": "wav"})),
        true,
        &[],
    )
    .await;
    assert_eq!(first.status, StatusCode::OK);
    let second = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": "beta two", "label": "Beta", "response_format": "mp3"})),
        true,
        &[],
    )
    .await;
    assert_eq!(second.status, StatusCode::OK);
    let boom_spoken = text::build_spoken_text("boom", Some("Alpha"), 300);
    fake.fail_once(&boom_spoken);
    let failed = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": "boom", "label": "Alpha", "response_format": "wav"})),
        true,
        &[],
    )
    .await;
    assert_eq!(failed.status, StatusCode::BAD_GATEWAY);

    let all = call(&router, Method::GET, "/api/requests", None, true, &[]).await;
    let payload = all.json();
    assert_eq!(payload["total"], 3);
    assert_eq!(payload["limit"], 100);
    assert_eq!(payload["offset"], 0);
    let items = payload["requests"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    let failed_id = items[0]["id"].as_i64().unwrap();
    let beta_id = items[1]["id"].as_i64().unwrap();
    let alpha_id = items[2]["id"].as_i64().unwrap();
    assert_eq!(items[0]["input_text"], "boom");
    assert_eq!(items[0]["status"], 502);
    assert_eq!(items[0]["has_audio"], false);

    let filtered = call(
        &router,
        Method::GET,
        "/api/requests?q=beta&label=beta&format=mp3&status=success&limit=10&offset=0",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(filtered.status, StatusCode::OK);
    let payload = filtered.json();
    assert_eq!(payload["total"], 1);
    assert_eq!(payload["requests"][0]["id"], beta_id);

    let failed_only = call(
        &router,
        Method::GET,
        "/api/requests?status=failed",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(failed_only.json()["total"], 1);
    assert_eq!(failed_only.json()["requests"][0]["id"], failed_id);
    let exact = call(
        &router,
        Method::GET,
        "/api/requests?status=502&label=Alpha",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(exact.json()["total"], 1);
    let paged = call(
        &router,
        Method::GET,
        "/api/requests?limit=1&offset=1",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(paged.json()["total"], 3);
    assert_eq!(paged.json()["requests"].as_array().unwrap().len(), 1);
    assert_eq!(paged.json()["requests"][0]["id"], beta_id);
    let oldest_first = call(
        &router,
        Method::GET,
        "/api/requests?sort=id&order=asc",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(oldest_first.status, StatusCode::OK);
    let oldest_ids: Vec<i64> = oldest_first.json()["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_i64().unwrap())
        .collect();
    assert_eq!(oldest_ids, vec![alpha_id, beta_id, failed_id]);
    let bad_sort = call(
        &router,
        Method::GET,
        "/api/requests?sort=voice",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(bad_sort.status, StatusCode::BAD_REQUEST);
    let bad_order = call(
        &router,
        Method::GET,
        "/api/requests?order=sideways",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(bad_order.status, StatusCode::BAD_REQUEST);
    let out_of_range = call(
        &router,
        Method::GET,
        "/api/requests?from_ms=9223372036854775807",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(out_of_range.json()["total"], 0);
    let before = call(
        &router,
        Method::GET,
        "/api/requests?to_ms=0",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(before.json()["total"], 0);
    let bad_status = call(
        &router,
        Method::GET,
        "/api/requests?status=weird",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(bad_status.status, StatusCode::BAD_REQUEST);

    let metrics = call(&router, Method::GET, "/api/metrics", None, true, &[]).await;
    assert_eq!(metrics.status, StatusCode::OK);
    let payload = metrics.json();
    assert_eq!(payload["metrics"]["total"], 3);
    assert_eq!(payload["metrics"]["succeeded"], 2);
    assert_eq!(payload["metrics"]["failed"], 1);
    assert!((payload["metrics"]["failure_rate"].as_f64().unwrap() - 1.0 / 3.0).abs() < 1e-9);
    assert_eq!(payload["metrics"]["cache_hits"], 0);
    assert!(payload.get("cache").is_some());
    assert!(payload.get("disk_cache").is_some());
    assert!(payload["storage"].get("db_bytes").is_some());

    let deleted = call(
        &router,
        Method::DELETE,
        &format!("/api/requests/{beta_id}"),
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.json(), json!({"ok": true, "id": beta_id}));
    let deleted_again = call(
        &router,
        Method::DELETE,
        &format!("/api/requests/{beta_id}"),
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted_again.status, StatusCode::NOT_FOUND);

    let empty_delete = call(
        &router,
        Method::POST,
        "/api/requests/delete",
        Some(json!({"ids": []})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(empty_delete.status, StatusCode::BAD_REQUEST);
    let bulk_delete = call(
        &router,
        Method::POST,
        "/api/requests/delete",
        Some(json!({"ids": [failed_id]})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(bulk_delete.status, StatusCode::OK);
    assert_eq!(bulk_delete.json(), json!({"ok": true, "removed": 1}));

    let remaining = call(&router, Method::GET, "/api/requests", None, true, &[]).await;
    assert_eq!(remaining.json()["total"], 1);
    assert_eq!(remaining.json()["requests"][0]["id"], alpha_id);
    let clear_filtered = call(
        &router,
        Method::POST,
        "/api/requests/clear",
        Some(json!({"label": "Alpha"})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(clear_filtered.status, StatusCode::OK);
    assert_eq!(clear_filtered.json(), json!({"ok": true, "removed": 1}));

    for index in 0..2 {
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(json!({"input": format!("clear {index}"), "label": "Clear"})),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, StatusCode::OK);
    }
    let clear_all = call(
        &router,
        Method::POST,
        "/api/requests/clear",
        Some(json!({})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(clear_all.status, StatusCode::OK);
    assert_eq!(clear_all.json(), json!({"ok": true, "removed": 2}));
    let empty = call(&router, Method::GET, "/api/requests", None, true, &[]).await;
    assert_eq!(empty.json()["total"], 0);

    // Lower retention to the minimum count and verify old rows are trimmed.
    let settings = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({
            "requests_max_count": 10,
            "requests_max_bytes": config::MIN_REQUESTS_MAX_BYTES
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(settings.status, StatusCode::OK);
    assert_eq!(settings.json()["requests_max_count"], 10);
    assert_eq!(
        settings.json()["requests_max_bytes"],
        config::MIN_REQUESTS_MAX_BYTES
    );

    for index in 0..11 {
        let response = call(
            &router,
            Method::POST,
            "/v1/audio/speech",
            Some(json!({"input": format!("retained {index}"), "label": "Retain"})),
            true,
            &[],
        )
        .await;
        assert_eq!(response.status, StatusCode::OK);
    }
    let retained = call(
        &router,
        Method::GET,
        "/api/requests?limit=500",
        None,
        true,
        &[],
    )
    .await;
    let payload = retained.json();
    assert_eq!(payload["total"], 10);
    let items = payload["requests"].as_array().unwrap();
    assert_eq!(items.len(), 10);
    assert_eq!(items[0]["input_text"], "retained 10");
    assert_eq!(items[9]["input_text"], "retained 1");
}

#[tokio::test]
async fn logs_tail_and_persistent_cache_settings_and_reset() {
    let fake = FakeEngine::new(3);
    let dir = temp_data_dir("logs-cache");
    let state = state_with_data_dir(fake.clone(), test_settings(3), dir.clone());
    let router = app(&state);

    let log_dir = dir.join("logs");
    std::fs::create_dir_all(&log_dir).unwrap();
    std::fs::write(
        log_dir.join("tts.log.1"),
        "2026-01-01 00:00:00.000 [INFO] rotated boot\n",
    )
    .unwrap();
    std::fs::write(
        log_dir.join("tts.log"),
        concat!(
            "2026-01-01 00:00:01.000 [INFO] ready\n",
            "2026-01-01 00:00:02.000 [WARN] disk nearly full\n",
            "2026-01-01 00:00:03.000 [ERROR] synth failed alpha\n",
            "2026-01-01 00:00:04.000 [INFO] beta done\n"
        ),
    )
    .unwrap();

    let logs = call(&router, Method::GET, "/api/logs?lines=200", None, true, &[]).await;
    assert_eq!(logs.status, StatusCode::OK);
    let payload = logs.json();
    let lines = payload["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 5);
    assert!(lines[0].as_str().unwrap().contains("rotated boot"));
    assert!(lines[4].as_str().unwrap().contains("beta done"));
    assert_eq!(payload["truncated"], false);
    assert!(payload["file_bytes"].as_u64().unwrap() > 0);
    assert!(payload["rotated_bytes"].as_u64().unwrap() > 0);

    let warned = call(
        &router,
        Method::GET,
        "/api/logs?level=WARN&lines=200",
        None,
        true,
        &[],
    )
    .await;
    let lines = warned.json()["lines"].as_array().unwrap().clone();
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|line| {
        let text = line.as_str().unwrap();
        text.contains("[WARN]") || text.contains("[ERROR]")
    }));

    let filtered = call(
        &router,
        Method::GET,
        "/api/logs?level=ERROR&q=alpha&lines=200",
        None,
        true,
        &[],
    )
    .await;
    let lines = filtered.json()["lines"].as_array().unwrap().clone();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].as_str().unwrap().contains("synth failed alpha"));

    let tail = call(&router, Method::GET, "/api/logs?lines=1", None, true, &[]).await;
    let payload = tail.json();
    assert_eq!(payload["lines"].as_array().unwrap().len(), 1);
    assert_eq!(payload["truncated"], true);

    let status = call(&router, Method::GET, "/api/status", None, true, &[]).await;
    let payload = status.json();
    assert_eq!(payload["disk_cache"]["enabled"], false);
    assert_eq!(payload["disk_cache"]["entries"], 0);
    assert!(payload["storage"].get("log_bytes").is_some());

    // Enable the persistent cache live through settings.
    let updated = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({
            "persistent_cache_enabled": true,
            "persistent_cache_ttl_s": 120,
            "persistent_cache_max_bytes": 2 * 1024 * 1024
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK);
    let payload = updated.json();
    assert_eq!(payload["persistent_cache_enabled"], true);
    assert_eq!(payload["persistent_cache_ttl_s"], 120);
    assert_eq!(payload["persistent_cache_max_bytes"], 2 * 1024 * 1024);
    assert!(state.disk_cache.stats().enabled);
    assert_eq!(state.disk_cache.stats().ttl_s, 120);
    assert_eq!(state.disk_cache.stats().max_bytes, 2 * 1024 * 1024);
    assert!(state.disk_cache.dir().ends_with("cache/audio"));

    let invalid = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({"persistent_cache_ttl_s": 1})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert_eq!(state.settings().persistent_cache_ttl_s, 120);
    let invalid = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({"persistent_cache_max_bytes": 100})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert_eq!(state.settings().persistent_cache_max_bytes, 2 * 1024 * 1024);

    let body = json!({"input": "persist me", "response_format": "wav"});
    let first = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(body.clone()),
        true,
        &[],
    )
    .await;
    assert_eq!(first.status, StatusCode::OK);
    let first_body = first.body.clone();
    assert_eq!(fake.calls().len(), 1);
    let stats = state.disk_cache.stats();
    assert!(stats.entries >= 1);
    assert!(stats.writes >= 1);
    assert!(stats.bytes > 0);

    let second = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(body),
        true,
        &[],
    )
    .await;
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(second.body, first_body);
    assert_eq!(fake.calls().len(), 1);
    let requests = call(&router, Method::GET, "/api/requests", None, true, &[]).await;
    assert_eq!(requests.json()["requests"][0]["cache_hit"], true);

    let status = call(&router, Method::GET, "/api/status", None, true, &[]).await;
    let payload = status.json();
    assert_eq!(payload["disk_cache"]["enabled"], true);
    assert!(payload["disk_cache"]["entries"].as_u64().unwrap() >= 1);
    assert!(payload["storage"]["cache_files"].as_u64().unwrap() >= 1);
    assert!(payload["storage"]["cache_bytes"].as_u64().unwrap() > 0);

    let reset = call(
        &router,
        Method::POST,
        "/api/cache/reset",
        Some(json!({})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(reset.status, StatusCode::OK);
    let payload = reset.json();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["disk_cache"]["entries"], 0);
    assert_eq!(payload["disk_cache"]["bytes"], 0);
    let remaining = std::fs::read_dir(state.disk_cache.dir())
        .map(|entries| entries.flatten().count())
        .unwrap_or(0);
    assert_eq!(remaining, 0);
    assert_eq!(fake.calls().len(), 1);

    let disabled = call(
        &router,
        Method::POST,
        "/api/settings",
        Some(json!({"persistent_cache_enabled": false})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(disabled.status, StatusCode::OK);
    assert!(!state.disk_cache.stats().enabled);

    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn device_logs_ingest_tail_filter_and_storage_stats() {
    let fake = FakeEngine::new(3);
    let dir = temp_data_dir("device-logs");
    let state = state_with_data_dir(fake.clone(), test_settings(3), dir.clone());
    let router = app(&state);

    // Device ingestion is a public LAN endpoint: no admin CSRF headers needed.
    let ingested = call(
        &router,
        Method::POST,
        "/v1/device/logs",
        Some(json!({
            "device": "kitchen",
            "entries": [
                {"level": "info", "message": "[personal_assistant] tts synth start"},
                {"level": "warning", "message": "[personal_assistant] tts server offline\nline2"},
                {"level": "err", "message": "[personal_assistant] tts failed"},
                {"level": "info", "message": "   "}
            ]
        })),
        false,
        &[],
    )
    .await;
    assert_eq!(ingested.status, StatusCode::OK);
    let payload = ingested.json();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["accepted"], 3);

    let device_log = dir.join("logs").join("device.log");
    let raw = std::fs::read_to_string(&device_log).unwrap();
    assert!(raw.contains("[INFO] [kitchen] [personal_assistant] tts synth start"));
    assert!(raw.contains("[WARN] [kitchen] [personal_assistant] tts server offline line2"));
    assert!(raw.contains("[ERROR] [kitchen] [personal_assistant] tts failed"));

    std::fs::write(
        dir.join("logs").join("device.log.1"),
        "2026-01-01 00:00:00.000 [INFO] old device boot\n",
    )
    .unwrap();

    let logs = call(
        &router,
        Method::GET,
        "/api/device-logs?lines=200",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(logs.status, StatusCode::OK);
    let payload = logs.json();
    let lines = payload["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 4);
    assert!(lines[0].as_str().unwrap().contains("old device boot"));
    assert_eq!(payload["truncated"], false);
    assert!(payload["file_bytes"].as_u64().unwrap() > 0);
    assert!(payload["rotated_bytes"].as_u64().unwrap() > 0);

    let warned = call(
        &router,
        Method::GET,
        "/api/device-logs?level=WARN&lines=200",
        None,
        true,
        &[],
    )
    .await;
    let lines = warned.json()["lines"].as_array().unwrap().clone();
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|line| {
        let text = line.as_str().unwrap();
        text.contains("[WARN]") || text.contains("[ERROR]")
    }));

    let filtered = call(
        &router,
        Method::GET,
        "/api/device-logs?level=ERROR&q=FAILED&lines=200",
        None,
        true,
        &[],
    )
    .await;
    let lines = filtered.json()["lines"].as_array().unwrap().clone();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].as_str().unwrap().contains("tts failed"));

    let tail = call(
        &router,
        Method::GET,
        "/api/device-logs?lines=1",
        None,
        true,
        &[],
    )
    .await;
    let payload = tail.json();
    assert_eq!(payload["lines"].as_array().unwrap().len(), 1);
    assert_eq!(payload["truncated"], true);

    let status = call(&router, Method::GET, "/api/status", None, true, &[]).await;
    let payload = status.json();
    assert!(payload["storage"]["device_log_bytes"].as_u64().unwrap() > 0);
    assert!(
        payload["storage"]["device_log_rotated_bytes"]
            .as_u64()
            .unwrap()
            > 0
    );

    let too_many = (0..201)
        .map(|index| json!({"level": "INFO", "message": format!("line {index}")}))
        .collect::<Vec<_>>();
    let rejected = call(
        &router,
        Method::POST,
        "/v1/device/logs",
        Some(json!({"entries": too_many})),
        false,
        &[],
    )
    .await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
    assert!(rejected.json()["detail"].as_str().is_some());

    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[derive(Debug, Clone)]
struct MockUpload {
    path: String,
    bytes: usize,
    offset: Option<usize>,
    total: Option<usize>,
}

#[derive(Default)]
struct MockDeviceState {
    files: Mutex<HashMap<String, Vec<u8>>>,
    dirs: Mutex<HashSet<String>>,
    partials: Mutex<HashMap<String, (Vec<u8>, usize)>>,
    upload_log: Mutex<Vec<MockUpload>>,
    upload_attempts: AtomicUsize,
    fail_upload_once: AtomicBool,
    rules: Mutex<Vec<Value>>,
    revision: Mutex<u64>,
    rule_puts: AtomicUsize,
    fail_first_rule_put: AtomicBool,
    schedules: Mutex<HashMap<String, Value>>,
    schedule_posts: AtomicUsize,
    fail_first_schedule_post: AtomicBool,
    listed_paths: Mutex<Vec<String>>,
    requested_files: Mutex<Vec<String>>,
    missing_files: Mutex<HashSet<String>>,
    download_delay_ms: AtomicU64,
    runtime_not_ready: AtomicBool,
}

impl MockDeviceState {
    fn add_file(&self, path: &str, data: Vec<u8>) {
        self.files.lock().unwrap().insert(path.to_string(), data);
        self.add_parent_dirs(path);
    }

    fn add_dir(&self, path: &str) {
        let mut dirs = self.dirs.lock().unwrap();
        dirs.insert("/".to_string());
        let mut current = String::new();
        for part in path
            .trim_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
        {
            current.push('/');
            current.push_str(part);
            dirs.insert(current.clone());
        }
    }

    fn add_parent_dirs(&self, path: &str) {
        let mut dirs = self.dirs.lock().unwrap();
        dirs.insert("/".to_string());
        let parts: Vec<&str> = path
            .trim_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let mut current = String::new();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            current.push('/');
            current.push_str(part);
            dirs.insert(current.clone());
        }
    }
}

async fn mock_device_status(State(state): State<Arc<MockDeviceState>>) -> Json<Value> {
    Json(json!({
        "firmware_version": "mock-0.2.0",
        "storage_base_path": "/fatfs",
        "runtime_ready": !state.runtime_not_ready.load(Ordering::SeqCst),
        "disk": {
            "total_bytes": 1073741824u64,
            "free_bytes": 536870912u64,
        },
    }))
}

async fn mock_upload(
    State(state): State<Arc<MockDeviceState>>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    state.upload_attempts.fetch_add(1, Ordering::SeqCst);
    if state.fail_upload_once.swap(false, Ordering::SeqCst) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "temporary upload failure",
        )
            .into_response();
    }
    let Some(path) = query.get("path").cloned() else {
        return (StatusCode::BAD_REQUEST, "missing path").into_response();
    };
    let offset = query
        .get("offset")
        .and_then(|value| value.parse::<usize>().ok());
    let total = query
        .get("total")
        .and_then(|value| value.parse::<usize>().ok());
    state.upload_log.lock().unwrap().push(MockUpload {
        path: path.clone(),
        bytes: body.len(),
        offset,
        total,
    });
    if let Some(offset) = offset {
        let mut partials = state.partials.lock().unwrap();
        if offset == 0 {
            let Some(total) = total else {
                return (StatusCode::BAD_REQUEST, "missing total").into_response();
            };
            partials.insert(path.clone(), (body.to_vec(), total));
        } else {
            let Some(entry) = partials.get_mut(&path) else {
                return (StatusCode::BAD_REQUEST, "missing partial").into_response();
            };
            if entry.0.len() != offset {
                return (StatusCode::BAD_REQUEST, "offset mismatch").into_response();
            }
            entry.0.extend_from_slice(&body);
        }
        let complete = partials
            .get(&path)
            .is_some_and(|(data, expected)| data.len() == *expected);
        if complete {
            let (data, _) = partials.remove(&path).unwrap();
            drop(partials);
            state.add_file(&path, data);
        }
    } else {
        state.add_file(&path, body.to_vec());
    }
    Json(json!({"ok": true})).into_response()
}

async fn mock_list_files(
    State(state): State<Arc<MockDeviceState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let path = query
        .get("path")
        .cloned()
        .unwrap_or_else(|| "/".to_string());
    state.listed_paths.lock().unwrap().push(path.clone());
    let path = path.trim_end_matches('/');
    let path = if path.is_empty() { "/" } else { path };
    if !state.dirs.lock().unwrap().contains(path) {
        return (StatusCode::NOT_FOUND, "directory not found").into_response();
    }
    let prefix = if path == "/" {
        "/".to_string()
    } else {
        format!("{path}/")
    };
    let offset = query
        .get("offset")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut entries: Vec<Value> = Vec::new();
    {
        let files = state.files.lock().unwrap();
        for (file_path, data) in files.iter() {
            if let Some(rest) = file_path.strip_prefix(&prefix)
                && !rest.is_empty()
                && !rest.contains('/')
            {
                entries.push(json!({
                    "name": rest,
                    "path": file_path,
                    "is_dir": false,
                    "size": data.len(),
                }));
            }
        }
    }
    {
        let dirs = state.dirs.lock().unwrap();
        for dir_path in dirs.iter() {
            if dir_path == "/" || dir_path == path {
                continue;
            }
            if let Some(rest) = dir_path.strip_prefix(&prefix)
                && !rest.is_empty()
                && !rest.contains('/')
            {
                entries.push(json!({
                    "name": rest,
                    "path": dir_path,
                    "is_dir": true,
                    "size": 0,
                }));
            }
        }
    }
    entries.sort_by(|left, right| {
        left["name"]
            .as_str()
            .unwrap_or("")
            .cmp(right["name"].as_str().unwrap_or(""))
    });
    // Return one entry per page to exercise next_offset paging.
    let start = offset.min(entries.len());
    let end = (start + 1).min(entries.len());
    let page = entries[start..end].to_vec();
    let next_offset = if end < entries.len() {
        json!(end)
    } else {
        Value::Null
    };
    Json(json!({
        "path": path,
        "entries": page,
        "next_offset": next_offset,
    }))
    .into_response()
}

async fn mock_delete_file(
    State(state): State<Arc<MockDeviceState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let Some(path) = query.get("path") else {
        return (StatusCode::BAD_REQUEST, "missing path").into_response();
    };
    let recursive = matches!(
        query.get("recursive").map(String::as_str),
        Some("1" | "true")
    );
    if recursive {
        let prefix = format!("{path}/");
        let mut removed = false;
        {
            let mut files = state.files.lock().unwrap();
            let before = files.len();
            files.retain(|candidate, _| candidate != path && !candidate.starts_with(&prefix));
            removed |= files.len() != before;
        }
        {
            let mut dirs = state.dirs.lock().unwrap();
            let before = dirs.len();
            dirs.retain(|candidate| candidate != path && !candidate.starts_with(&prefix));
            removed |= dirs.len() != before;
        }
        return if removed {
            Json(json!({"ok": true})).into_response()
        } else {
            (StatusCode::NOT_FOUND, "not found").into_response()
        };
    }
    if state.files.lock().unwrap().remove(path).is_some() {
        Json(json!({"ok": true})).into_response()
    } else {
        (StatusCode::NOT_FOUND, "not found").into_response()
    }
}

async fn mock_mkdir(
    State(state): State<Arc<MockDeviceState>>,
    Json(body): Json<Value>,
) -> Response {
    if let Some(path) = body["path"].as_str() {
        state.add_parent_dirs(&format!("{path}/placeholder"));
    }
    Json(json!({"ok": true})).into_response()
}

async fn mock_get_file(
    State(state): State<Arc<MockDeviceState>>,
    AxumPath(path): AxumPath<String>,
) -> Response {
    let device_path = format!("/{}", path.trim_start_matches('/'));
    state
        .requested_files
        .lock()
        .unwrap()
        .push(device_path.clone());
    let delay = state.download_delay_ms.load(Ordering::SeqCst);
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    if state.missing_files.lock().unwrap().contains(&device_path) {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    let data = state.files.lock().unwrap().get(&device_path).cloned();
    match data {
        Some(bytes) => (StatusCode::OK, bytes).into_response(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

async fn mock_get_rules(State(state): State<Arc<MockDeviceState>>) -> Response {
    let revision = *state.revision.lock().unwrap();
    let rules = state.rules.lock().unwrap().clone();
    Json(json!({
        "revision": revision.to_string(),
        "rules": rules,
    }))
    .into_response()
}

async fn mock_put_rules(
    State(state): State<Arc<MockDeviceState>>,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> Response {
    state.rule_puts.fetch_add(1, Ordering::SeqCst);
    if state.fail_first_rule_put.swap(false, Ordering::SeqCst) {
        return (StatusCode::CONFLICT, "conflict").into_response();
    }
    let Some(items) = body.as_array() else {
        return (StatusCode::BAD_REQUEST, "rules must be an array").into_response();
    };
    let mut revision = state.revision.lock().unwrap();
    let expected = query.get("revision").cloned().unwrap_or_default();
    if expected != revision.to_string() {
        return (StatusCode::CONFLICT, "revision mismatch").into_response();
    }
    *state.rules.lock().unwrap() = items.clone();
    *revision += 1;
    let next = revision.to_string();
    drop(revision);
    Json(json!({"ok": true, "revision": next})).into_response()
}

async fn mock_get_schedules(State(state): State<Arc<MockDeviceState>>) -> Response {
    let items: Vec<Value> = state.schedules.lock().unwrap().values().cloned().collect();
    Json(json!({
        "now_ms": "1798430706827",
        "items": items,
    }))
    .into_response()
}

async fn mock_create_schedule(
    State(state): State<Arc<MockDeviceState>>,
    Json(body): Json<Value>,
) -> Response {
    state.schedule_posts.fetch_add(1, Ordering::SeqCst);
    if state.fail_first_schedule_post.swap(false, Ordering::SeqCst) {
        return (StatusCode::CONFLICT, "conflict").into_response();
    }
    let Some(id) = body["id"].as_str() else {
        return (StatusCode::BAD_REQUEST, "missing id").into_response();
    };
    state.schedules.lock().unwrap().insert(id.to_string(), body);
    Json(json!({"ok": true})).into_response()
}

async fn mock_delete_schedule(
    State(state): State<Arc<MockDeviceState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    state.schedules.lock().unwrap().remove(&id);
    Json(json!({"ok": true})).into_response()
}

async fn mock_trigger_schedule(
    State(state): State<Arc<MockDeviceState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let rule = state
        .rules
        .lock()
        .unwrap()
        .iter()
        .find(|rule| rule["id"].as_str() == Some(id.as_str()))
        .cloned();
    let args = rule
        .as_ref()
        .and_then(|rule| rule["actions"].get(0))
        .map(|action| action["input"]["args"].clone())
        .unwrap_or(Value::Null);
    let skill_id = args
        .get("skill_id")
        .and_then(Value::as_str)
        .unwrap_or("test_skill")
        .to_string();
    let entry_script = args
        .get("entry_script")
        .and_then(Value::as_str)
        .unwrap_or("scripts/main.lua")
        .to_string();
    let doc_path = args
        .get("doc_path")
        .and_then(Value::as_str)
        .unwrap_or("SKILL.md")
        .to_string();
    let config_path = match args.get("config_path") {
        Some(Value::String(path)) if !path.is_empty() => Some(path.clone()),
        _ => None,
    };
    let legacy_config_path = match args.get("legacy_config_path") {
        Some(Value::String(path)) if !path.is_empty() => Some(path.clone()),
        _ => None,
    };
    let required_modules: Vec<String> = match args.get("required_modules") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        _ => vec!["http".into(), "json".into(), "storage".into()],
    };
    let config_snapshot = || {
        let files = state.files.lock().unwrap();
        let current = config_path.as_ref().and_then(|path| files.get(path));
        let legacy = legacy_config_path.as_ref().and_then(|path| files.get(path));
        let (source, bytes) = match (current, legacy) {
            (Some(data), _) => (Some("current"), Some(data.len())),
            (None, Some(data)) => (Some("legacy"), Some(data.len())),
            (None, None) => (None, None),
        };
        (bytes.is_some(), bytes, source, legacy.is_some())
    };
    let available_modules = ["http", "json", "storage"];
    let missing_modules: Vec<String> = required_modules
        .iter()
        .filter(|module| !available_modules.contains(&module.as_str()))
        .cloned()
        .collect();
    let required_modules_ok = missing_modules.is_empty();
    let (value, error) = if let Some(action) = args.get("action").and_then(Value::as_str) {
        match action {
            "status" => {
                let (config_present, config_bytes, config_source, legacy_present) =
                    config_snapshot();
                let (skill_doc_present, script_present) = {
                    let files = state.files.lock().unwrap();
                    (
                        files.contains_key(&format!("/skills/{skill_id}/{doc_path}")),
                        files.contains_key(&format!("/skills/{skill_id}/{entry_script}")),
                    )
                };
                (
                    json!({
                        "status": "ok",
                        "skill_id": skill_id,
                        "skill_doc_present": skill_doc_present,
                        "script_present": script_present,
                        "script_valid": script_present,
                        "config_path": config_path,
                        "config_source": config_source,
                        "legacy_config_path": legacy_config_path,
                        "legacy_config_present": legacy_present,
                        "config_present": config_present,
                        "config_bytes": config_bytes,
                        "credentials_present": config_present,
                        "credentials_bytes": config_bytes,
                        "http_module": true,
                        "json_module": true,
                        "storage_module": true,
                        "required_modules_ok": required_modules_ok,
                        "missing_modules": missing_modules,
                    }),
                    Value::Null,
                )
            }
            "publish" => {
                let (config_present, config_bytes, config_source, legacy_present) =
                    config_snapshot();
                let (skill_doc_present, script_present) = {
                    let files = state.files.lock().unwrap();
                    (
                        files.contains_key(&format!("/skills/{skill_id}/{doc_path}")),
                        files.contains_key(&format!("/skills/{skill_id}/{entry_script}")),
                    )
                };
                if !required_modules_ok {
                    (
                        Value::Null,
                        json!({"code": "unsupported_firmware", "message": "missing modules"}),
                    )
                } else if skill_doc_present && script_present {
                    (
                        json!({
                            "status": "published",
                            "skill_id": skill_id,
                            "config_path": config_path,
                            "config_source": config_source,
                            "legacy_config_path": legacy_config_path,
                            "legacy_config_present": legacy_present,
                            "config_present": config_present,
                            "config_bytes": config_bytes,
                            "credentials_present": config_present,
                            "credentials_bytes": config_bytes,
                            "http_module": true,
                            "json_module": true,
                            "storage_module": true,
                            "required_modules_ok": required_modules_ok,
                            "missing_modules": missing_modules,
                        }),
                        Value::Null,
                    )
                } else {
                    (
                        Value::Null,
                        json!({"code": "not_found", "message": "missing skill file"}),
                    )
                }
            }
            "migrate_config" => {
                let (current_exists, legacy_exists) = {
                    let files = state.files.lock().unwrap();
                    (
                        config_path
                            .as_ref()
                            .is_some_and(|path| files.contains_key(path)),
                        legacy_config_path
                            .as_ref()
                            .is_some_and(|path| files.contains_key(path)),
                    )
                };
                let (status, migrated) = if current_exists {
                    ("already_present", false)
                } else if legacy_exists {
                    let legacy_data = {
                        let files = state.files.lock().unwrap();
                        files
                            .get(legacy_config_path.as_ref().unwrap())
                            .cloned()
                            .unwrap()
                    };
                    state.add_file(config_path.as_ref().unwrap(), legacy_data);
                    ("migrated", true)
                } else {
                    ("no_legacy", false)
                };
                let (config_present, config_bytes, config_source, legacy_present) =
                    config_snapshot();
                (
                    json!({
                        "status": status,
                        "migrated": migrated,
                        "content_matches": migrated,
                        "config_path": config_path,
                        "config_source": config_source,
                        "legacy_config_path": legacy_config_path,
                        "legacy_config_present": legacy_present,
                        "config_present": config_present,
                        "config_bytes": config_bytes,
                        "credentials_present": config_present,
                        "credentials_bytes": config_bytes,
                    }),
                    Value::Null,
                )
            }
            "cleanup_legacy_config" => {
                let current_data = config_path
                    .as_ref()
                    .and_then(|path| state.files.lock().unwrap().get(path).cloned());
                let legacy_data = legacy_config_path
                    .as_ref()
                    .and_then(|path| state.files.lock().unwrap().get(path).cloned());
                if current_data.is_none() {
                    (
                        Value::Null,
                        json!({"code": "not_found", "message": "new config missing"}),
                    )
                } else if legacy_data.is_none() {
                    let (config_present, config_bytes, config_source, legacy_present) =
                        config_snapshot();
                    (
                        json!({
                            "status": "no_legacy",
                            "removed": false,
                            "legacy_dir_removed": false,
                            "config_path": config_path,
                            "config_source": config_source,
                            "legacy_config_path": legacy_config_path,
                            "legacy_config_present": legacy_present,
                            "config_present": config_present,
                            "config_bytes": config_bytes,
                            "credentials_present": config_present,
                            "credentials_bytes": config_bytes,
                        }),
                        Value::Null,
                    )
                } else if current_data != legacy_data {
                    (
                        Value::Null,
                        json!({"code": "content_mismatch", "message": "config mismatch"}),
                    )
                } else {
                    if let Some(path) = legacy_config_path.as_ref() {
                        state.files.lock().unwrap().remove(path);
                    }
                    let (config_present, config_bytes, config_source, legacy_present) =
                        config_snapshot();
                    (
                        json!({
                            "status": "removed",
                            "removed": true,
                            "legacy_dir_removed": false,
                            "config_path": config_path,
                            "config_source": config_source,
                            "legacy_config_path": legacy_config_path,
                            "legacy_config_present": legacy_present,
                            "config_present": config_present,
                            "config_bytes": config_bytes,
                            "credentials_present": config_present,
                            "credentials_bytes": config_bytes,
                        }),
                        Value::Null,
                    )
                }
            }
            _ => (
                Value::Null,
                json!({"code": "invalid_argument", "message": "unknown action"}),
            ),
        }
    } else if args.get("tool").and_then(Value::as_str) == Some("ithot_get_latest") {
        (
            json!({"ok": true, "tool": "ithot_get_latest", "data": {"items": []}}),
            Value::Null,
        )
    } else if args.get("probe").and_then(Value::as_str) == Some("ping") {
        (json!({"ok": true, "pong": "pong"}), Value::Null)
    } else {
        (
            Value::Null,
            json!({"code": "invalid_argument", "message": "unexpected args"}),
        )
    };
    let wrapper = json!({"called": true, "value": value, "error": error});
    state.add_file(
        &format!("/scripts/{id}_result.txt"),
        serde_json::to_vec(&wrapper).unwrap(),
    );
    Json(json!({"ok": true})).into_response()
}

#[allow(clippy::too_many_lines)]
async fn start_mock_device() -> (Arc<MockDeviceState>, String, tokio::task::JoinHandle<()>) {
    let state = Arc::new(MockDeviceState::default());
    state.add_dir("/");
    state
        .rules
        .lock()
        .unwrap()
        .push(json!({"id": "keep_me", "description": "existing rule"}));
    let router = Router::new()
        .route("/api/status", get(mock_device_status))
        .route("/api/files", get(mock_list_files).delete(mock_delete_file))
        .route("/api/files/upload", post(mock_upload))
        .route("/api/files/mkdir", post(mock_mkdir))
        .route("/files/{*path}", get(mock_get_file))
        .route(
            "/api/automation/rules",
            get(mock_get_rules).put(mock_put_rules),
        )
        .route(
            "/api/automation/schedules",
            get(mock_get_schedules).post(mock_create_schedule),
        )
        .route(
            "/api/automation/schedules/{id}",
            axum::routing::delete(mock_delete_schedule),
        )
        .route(
            "/api/automation/schedules/{id}/trigger",
            post(mock_trigger_schedule),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (state, format!("http://{addr}"), handle)
}

fn encode_query_value(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

async fn wait_for_backup_job(router: &Router, id: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let reply = call(
            router,
            Method::GET,
            &format!("/api/device/backups/jobs/{id}"),
            None,
            true,
            &[],
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK);
        let job = reply.json();
        if job["status"] != "running" {
            return job;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "backup job {id} timed out"
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_mcp_generic_configs_crud_deploy_verify_and_never_persist_secrets() {
    let (mock, base, server) = start_mock_device().await;
    let dir = temp_data_dir("device-mcp-generic");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);

    let csrf = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs",
        Some(json!({"name": "x"})),
        true,
        &[],
    )
    .await;
    assert_eq!(csrf.status, StatusCode::FORBIDDEN);

    let list = call(
        &router,
        Method::GET,
        "/api/device/mcp/configs",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(list.status, StatusCode::OK);
    let configs = list.json()["configs"].as_array().unwrap().clone();
    assert_eq!(configs.len(), 3);
    assert_eq!(configs[0]["id"], "ithot_mcp");
    assert_eq!(configs[0]["name"], "ITHOT MCP");
    assert_eq!(configs[0]["builtin"], true);
    assert_eq!(configs[0]["skill_id"], "ithot_mcp");
    assert_eq!(configs[0]["entry_script"], "scripts/ithot_call.lua");
    assert_eq!(configs[0]["config_path"], Value::Null);
    assert_eq!(configs[0]["required_modules"], json!(["http", "json"]));
    assert_eq!(configs[0]["package_files"].as_array().unwrap().len(), 2);
    assert_eq!(configs[0]["verify"]["require_ok"], true);
    assert_eq!(
        configs[0]["verify"]["args"],
        json!({"tool": "ithot_get_latest", "arguments": {"limit": 1}})
    );
    assert_eq!(configs[1]["id"], "assistant_mcp");
    assert_eq!(configs[1]["name"], "个人助手");
    assert_eq!(configs[1]["builtin"], true);
    assert_eq!(configs[1]["skill_id"], "assistant_mcp");
    assert_eq!(configs[1]["entry_script"], "scripts/assistant_call.lua");
    assert_eq!(configs[1]["config_path"], Value::Null);
    assert_eq!(
        configs[1]["required_modules"],
        json!(["http", "json", "storage"])
    );
    assert_eq!(configs[1]["package_files"].as_array().unwrap().len(), 2);
    assert_eq!(configs[1]["verify"]["require_ok"], true);
    assert_eq!(configs[1]["verify"]["args"], json!({"action": "status"}));
    assert_eq!(configs[2]["id"], "coding_mcp");
    assert_eq!(configs[2]["name"], "开发监控");
    assert_eq!(configs[2]["builtin"], true);
    assert_eq!(configs[2]["skill_id"], "coding_mcp");
    assert_eq!(configs[2]["entry_script"], "scripts/coding_call.lua");
    assert_eq!(configs[2]["config_path"], Value::Null);
    assert_eq!(
        configs[2]["required_modules"],
        json!(["http", "json", "storage"])
    );
    assert_eq!(configs[2]["package_files"].as_array().unwrap().len(), 2);
    assert_eq!(configs[2]["verify"]["require_ok"], true);
    assert_eq!(configs[2]["verify"]["args"], json!({"action": "status"}));

    let delete_coding = call(
        &router,
        Method::DELETE,
        "/api/device/mcp/configs/coding_mcp",
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(delete_coding.status, StatusCode::BAD_REQUEST);

    let delete_ithot = call(
        &router,
        Method::DELETE,
        "/api/device/mcp/configs/ithot_mcp",
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(delete_ithot.status, StatusCode::BAD_REQUEST);
    let delete_assistant = call(
        &router,
        Method::DELETE,
        "/api/device/mcp/configs/assistant_mcp",
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(delete_assistant.status, StatusCode::BAD_REQUEST);

    let traversal = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs",
        Some(json!({
            "id": "bad_config",
            "name": "Bad",
            "skill_id": "bad_skill",
            "entry_script": "scripts/main.lua",
            "doc_path": "SKILL.md",
            "package_files": [
                {"path": "../escape.lua", "content": "x"},
                {"path": "SKILL.md", "content": "# Bad"}
            ]
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(traversal.status, StatusCode::BAD_REQUEST);

    let missing_entry = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs",
        Some(json!({
            "id": "missing_entry",
            "name": "Missing",
            "skill_id": "missing_skill",
            "entry_script": "scripts/missing.lua",
            "doc_path": "SKILL.md",
            "package_files": [
                {"path": "SKILL.md", "content": "# Missing"},
                {"path": "scripts/main.lua", "content": "return {}"}
            ]
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(missing_entry.status, StatusCode::BAD_REQUEST);

    let created = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs",
        Some(json!({
            "id": "weather_mcp",
            "name": "Weather MCP",
            "skill_id": "weather_skill",
            "entry_script": "scripts/weather.lua",
            "doc_path": "SKILL.md",
            "config_path": "/weather/config.json",
            "required_modules": ["http", "json"],
            "package_files": [
                {"path": "SKILL.md", "content": "# Weather"},
                {"path": "scripts/weather.lua", "content": "return { ok = true }"}
            ],
            "verify": {
                "script": "scripts/weather.lua",
                "args": {"probe": "ping"},
                "timeout_ms": 20000,
                "require_ok": true,
                "message": "weather ping ok"
            }
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.text());
    let created_config = created.json()["config"].clone();
    assert_eq!(created_config["id"], "weather_mcp");
    assert_eq!(created_config["builtin"], false);
    assert!(created_config["updated_at"].as_u64().unwrap() > 0);

    let duplicate = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs",
        Some(json!({
            "id": "weather_mcp",
            "name": "Duplicate",
            "skill_id": "weather_skill",
            "entry_script": "scripts/weather.lua",
            "doc_path": "SKILL.md",
            "package_files": [
                {"path": "SKILL.md", "content": "# Weather"},
                {"path": "scripts/weather.lua", "content": "return { ok = true }"}
            ]
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(duplicate.status, StatusCode::CONFLICT);

    let updated = call(
        &router,
        Method::PUT,
        "/api/device/mcp/configs/weather_mcp",
        Some(json!({"name": "Weather MCP v2"})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK, "{}", updated.text());
    let updated_config = updated.json()["config"].clone();
    assert_eq!(updated_config["name"], "Weather MCP v2");
    assert_eq!(updated_config["skill_id"], "weather_skill");
    assert_eq!(updated_config["package_files"].as_array().unwrap().len(), 2);

    let secret = "weather-secret-123";
    let token = "tok-abc-456";
    let deployed = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs/weather_mcp/deploy",
        Some(json!({
            "device_url": base,
            "config": {"api_key": secret, "token": token}
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deployed.status, StatusCode::OK, "{}", deployed.text());
    let deployed_text = deployed.text();
    assert!(!deployed_text.contains(secret));
    assert!(!deployed_text.contains(token));
    let deployed_json = deployed.json();
    assert_eq!(deployed_json["ok"], true);
    assert_eq!(deployed_json["config_id"], "weather_mcp");
    assert_eq!(deployed_json["skill_id"], "weather_skill");
    assert_eq!(deployed_json["config_updated"], true);
    assert_eq!(deployed_json["config_present"], true);
    assert_eq!(deployed_json["uploaded"].as_array().unwrap().len(), 2);
    assert_eq!(deployed_json["http_module"], true);
    {
        let files = mock.files.lock().unwrap();
        assert_eq!(
            files.get("/skills/weather_skill/SKILL.md").map(Vec::len),
            Some("# Weather".len())
        );
        assert!(files.contains_key("/skills/weather_skill/scripts/weather.lua"));
        let payload: Value =
            serde_json::from_slice(files.get("/weather/config.json").unwrap()).unwrap();
        assert_eq!(payload, json!({"api_key": secret, "token": token}));
        assert!(
            !files
                .keys()
                .any(|path| path.starts_with("/scripts/skilld_")),
            "temporary scripts should be cleaned up: {:?}",
            files.keys().collect::<Vec<_>>()
        );
    }

    let config_file = dir.join("mcp").join("configs.json");
    let persisted = std::fs::read_to_string(&config_file).unwrap();
    assert!(!persisted.contains(secret));
    assert!(!persisted.contains(token));

    // Redeploy without a config payload leaves the device config untouched.
    let redeployed = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs/weather_mcp/deploy",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(redeployed.status, StatusCode::OK, "{}", redeployed.text());
    let payload = redeployed.json();
    assert_eq!(payload["config_updated"], false);
    assert_eq!(payload["config_present"], true);
    {
        let files = mock.files.lock().unwrap();
        let saved: Value =
            serde_json::from_slice(files.get("/weather/config.json").unwrap()).unwrap();
        assert_eq!(saved["api_key"], secret);
    }

    let status = call(
        &router,
        Method::GET,
        &format!(
            "/api/device/mcp/configs/weather_mcp/status?device_url={}",
            encode_query_value(&base)
        ),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(status.status, StatusCode::OK, "{}", status.text());
    let payload = status.json();
    assert_eq!(payload["config_id"], "weather_mcp");
    assert_eq!(payload["skill_id"], "weather_skill");
    assert_eq!(payload["skill_doc_present"], true);
    assert_eq!(payload["script_present"], true);
    assert_eq!(payload["script_valid"], true);
    assert_eq!(payload["config_path"], "/weather/config.json");
    assert_eq!(payload["config_present"], true);
    assert_eq!(payload["required_modules_ok"], true);
    assert_eq!(payload["missing_modules"].as_array().unwrap().len(), 0);

    let verified = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs/weather_mcp/verify",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(verified.status, StatusCode::OK, "{}", verified.text());
    let verified_text = verified.text();
    assert!(!verified_text.contains(secret));
    let payload = verified.json();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["config_id"], "weather_mcp");
    assert_eq!(payload["message"], "weather ping ok");

    // Built-in ITHOT preset needs no device config file and verifies read-only.
    let ithot_with_config = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs/ithot_mcp/deploy",
        Some(json!({"device_url": base, "config": {"unexpected": true}})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(ithot_with_config.status, StatusCode::BAD_REQUEST);

    let ithot_deployed = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs/ithot_mcp/deploy",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(
        ithot_deployed.status,
        StatusCode::OK,
        "{}",
        ithot_deployed.text()
    );
    let payload = ithot_deployed.json();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["config_id"], "ithot_mcp");
    assert_eq!(payload["skill_id"], "ithot_mcp");
    assert_eq!(payload["config_path"], Value::Null);
    assert_eq!(payload["config_updated"], false);
    assert_eq!(payload["config_present"], false);
    assert_eq!(payload["uploaded"].as_array().unwrap().len(), 2);
    assert_eq!(payload["http_module"], true);
    assert_eq!(payload["json_module"], true);
    {
        let files = mock.files.lock().unwrap();
        assert_eq!(
            files.get("/skills/ithot_mcp/SKILL.md").map(Vec::len),
            Some(include_str!("../../mcp/ithot_mcp/SKILL.md").len())
        );
        assert_eq!(
            files
                .get("/skills/ithot_mcp/scripts/ithot_call.lua")
                .map(Vec::len),
            Some(include_str!("../../mcp/ithot_mcp/scripts/ithot_call.lua").len())
        );
        assert!(
            !files
                .keys()
                .any(|path| path.starts_with("/scripts/skilld_")),
            "temporary scripts should be cleaned up: {:?}",
            files.keys().collect::<Vec<_>>()
        );
    }

    let ithot_status = call(
        &router,
        Method::GET,
        &format!(
            "/api/device/mcp/configs/ithot_mcp/status?device_url={}",
            encode_query_value(&base)
        ),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(
        ithot_status.status,
        StatusCode::OK,
        "{}",
        ithot_status.text()
    );
    let payload = ithot_status.json();
    assert_eq!(payload["config_id"], "ithot_mcp");
    assert_eq!(payload["skill_id"], "ithot_mcp");
    assert_eq!(payload["skill_doc_present"], true);
    assert_eq!(payload["script_present"], true);
    assert_eq!(payload["script_valid"], true);
    assert_eq!(payload["config_path"], Value::Null);
    assert_eq!(payload["config_present"], false);
    assert_eq!(payload["required_modules_ok"], true);
    assert_eq!(payload["missing_modules"].as_array().unwrap().len(), 0);

    let ithot_verified = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs/ithot_mcp/verify",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(
        ithot_verified.status,
        StatusCode::OK,
        "{}",
        ithot_verified.text()
    );
    let payload = ithot_verified.json();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["config_id"], "ithot_mcp");
    assert_eq!(payload["message"], "只读 ithot_get_latest 调用成功");

    // Generic configs persist across service restarts without secrets.
    let reloaded_state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let reloaded_router = app(&reloaded_state);
    let reloaded = call(
        &reloaded_router,
        Method::GET,
        "/api/device/mcp/configs",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(reloaded.status, StatusCode::OK);
    let configs = reloaded.json()["configs"].as_array().unwrap().clone();
    assert_eq!(configs.len(), 4);
    assert_eq!(configs[0]["id"], "ithot_mcp");
    assert_eq!(configs[0]["builtin"], true);
    assert_eq!(configs[1]["id"], "assistant_mcp");
    assert_eq!(configs[1]["builtin"], true);
    assert_eq!(configs[2]["id"], "coding_mcp");
    assert_eq!(configs[2]["builtin"], true);
    assert_eq!(configs[3]["id"], "weather_mcp");
    assert_eq!(configs[3]["name"], "Weather MCP v2");
    assert_eq!(configs[3]["config_path"], "/weather/config.json");

    let deleted = call(
        &reloaded_router,
        Method::DELETE,
        "/api/device/mcp/configs/weather_mcp",
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    let missing = call(
        &reloaded_router,
        Method::DELETE,
        "/api/device/mcp/configs/weather_mcp",
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    server.abort();
    drop(reloaded_router);
    drop(reloaded_state);
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_mcp_deploy_rejects_payload_without_config_path() {
    let (mock, base, server) = start_mock_device().await;
    let dir = temp_data_dir("device-mcp-no-path");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);

    let created = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs",
        Some(json!({
            "id": "no_path",
            "name": "No Path",
            "skill_id": "no_path_skill",
            "entry_script": "scripts/main.lua",
            "doc_path": "SKILL.md",
            "package_files": [
                {"path": "SKILL.md", "content": "# No Path"},
                {"path": "scripts/main.lua", "content": "return {}"}
            ]
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.text());

    let rejected = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs/no_path/deploy",
        Some(json!({"device_url": base, "config": {"secret": "x"}})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
    assert!(mock.files.lock().unwrap().is_empty());

    let both = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs/no_path/deploy",
        Some(json!({
            "device_url": base,
            "config": {"a": 1},
            "credentials": {"b": 2}
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(both.status, StatusCode::BAD_REQUEST);

    server.abort();
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_personal_assistant_auto_configure_preserves_fields_and_requires_csrf() {
    let (mock, base, server) = start_mock_device().await;
    mock.add_file(
        "/data/personal_assistant/config.json",
        serde_json::to_vec(&json!({
            "tts_enabled": true,
            "tts_url": "http://192.0.2.1:5000/v1/audio/speech",
            "tts_voice": "zh-CN-XiaoxiaoNeural",
            "tts_api_key": "reply-config-secret",
            "font_size": 22,
            "history_limit": 5
        }))
        .unwrap(),
    );
    let dir = temp_data_dir("device-configure");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);

    let csrf = call(
        &router,
        Method::POST,
        "/api/device/configure",
        Some(json!({"device_url": base})),
        true,
        &[],
    )
    .await;
    assert_eq!(csrf.status, StatusCode::FORBIDDEN);

    let bad_origin = call(
        &router,
        Method::POST,
        "/api/device/configure",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ("origin", "http://evil.example")],
    )
    .await;
    assert_eq!(bad_origin.status, StatusCode::FORBIDDEN);

    let invalid_url = call(
        &router,
        Method::POST,
        "/api/device/configure",
        Some(json!({"device_url": "ftp://example.test"})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(invalid_url.status, StatusCode::BAD_REQUEST);

    let configured = call(
        &router,
        Method::POST,
        "/api/device/configure",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(configured.status, StatusCode::OK, "{}", configured.text());
    let configured_text = configured.text();
    assert!(!configured_text.contains("reply-config-secret"));
    let payload = configured.json();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["device_url"], base);
    assert_eq!(payload["firmware_version"], "mock-0.2.0");
    assert_eq!(payload["config_existed"], true);
    assert_eq!(payload["config_updated"], true);
    assert_eq!(payload["tts_url"], "http://127.0.0.1:5000/v1/audio/speech");
    assert_eq!(
        payload["tts_resolve_url"],
        "http://127.0.0.1:5000/v1/audio/resolve"
    );
    {
        let files = mock.files.lock().unwrap();
        let saved: Value =
            serde_json::from_slice(files.get("/data/personal_assistant/config.json").unwrap())
                .unwrap();
        assert_eq!(saved["tts_url"], "http://127.0.0.1:5000/v1/audio/speech");
        assert_eq!(
            saved["tts_resolve_url"],
            "http://127.0.0.1:5000/v1/audio/resolve"
        );
        assert_eq!(saved["tts_api_key"], "reply-config-secret");
        assert_eq!(saved["tts_voice"], "zh-CN-XiaoxiaoNeural");
        assert_eq!(saved["font_size"], 22);
        assert_eq!(saved["history_limit"], 5);
        assert_eq!(saved["tts_enabled"], true);
    }
    let upload_count = mock.upload_log.lock().unwrap().len();

    let unchanged = call(
        &router,
        Method::POST,
        "/api/device/configure",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(unchanged.status, StatusCode::OK, "{}", unchanged.text());
    assert_eq!(unchanged.json()["config_updated"], false);
    assert_eq!(mock.upload_log.lock().unwrap().len(), upload_count);

    // A device without data/personal_assistant/config.json gets a freshly created file.
    mock.files
        .lock()
        .unwrap()
        .remove("/data/personal_assistant/config.json");
    let created = call(
        &router,
        Method::POST,
        "/api/device/configure",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.text());
    let payload = created.json();
    assert_eq!(payload["config_existed"], false);
    assert_eq!(payload["config_updated"], true);
    {
        let files = mock.files.lock().unwrap();
        let saved: Value =
            serde_json::from_slice(files.get("/data/personal_assistant/config.json").unwrap())
                .unwrap();
        assert_eq!(saved["tts_url"], "http://127.0.0.1:5000/v1/audio/speech");
        assert!(saved.get("tts_api_key").is_none());
    }

    server.abort();
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_personal_assistant_auto_configure_reads_legacy_reply_viewer_config() {
    let (mock, base, server) = start_mock_device().await;
    let legacy = serde_json::to_vec(&json!({
        "tts_enabled": true,
        "tts_url": "http://192.0.2.1:5000/v1/audio/speech",
        "font_size": 24
    }))
    .unwrap();
    mock.add_file("/reply_viewer/config.json", legacy.clone());
    let dir = temp_data_dir("device-configure-legacy");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);

    let configured = call(
        &router,
        Method::POST,
        "/api/device/configure",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(configured.status, StatusCode::OK, "{}", configured.text());
    let payload = configured.json();
    assert_eq!(payload["config_existed"], true);
    assert_eq!(
        payload["config_path"],
        "/data/personal_assistant/config.json"
    );
    let files = mock.files.lock().unwrap();
    assert_eq!(
        files.get("/reply_viewer/config.json").cloned().unwrap(),
        legacy,
        "legacy config stays untouched"
    );
    let saved: Value =
        serde_json::from_slice(files.get("/data/personal_assistant/config.json").unwrap()).unwrap();
    assert_eq!(saved["tts_url"], "http://127.0.0.1:5000/v1/audio/speech");
    assert_eq!(saved["font_size"], 24);
    assert_eq!(saved["tts_enabled"], true);

    server.abort();
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_configure_rejects_not_ready_and_invalid_config_without_overwrite() {
    let (mock, base, server) = start_mock_device().await;
    let dir = temp_data_dir("device-configure-reject");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);

    mock.runtime_not_ready.store(true, Ordering::SeqCst);
    let not_ready = call(
        &router,
        Method::POST,
        "/api/device/configure",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(not_ready.status, StatusCode::BAD_GATEWAY);
    assert!(
        not_ready.json()["detail"]
            .as_str()
            .unwrap_or("")
            .contains("尚未就绪")
    );
    mock.runtime_not_ready.store(false, Ordering::SeqCst);

    let uploads_before = mock.upload_log.lock().unwrap().len();
    let oversized = "x".repeat(70 * 1024);
    for (label, content) in [
        ("invalid-json", "not json {"),
        ("array-json", "[1,2,3]"),
        ("empty-config", "   "),
        ("oversized-config", oversized.as_str()),
    ] {
        mock.add_file(
            "/data/personal_assistant/config.json",
            content.as_bytes().to_vec(),
        );
        let rejected = call(
            &router,
            Method::POST,
            "/api/device/configure",
            Some(json!({"device_url": base})),
            true,
            &[ADMIN_HEADER, ORIGIN],
        )
        .await;
        assert_eq!(
            rejected.status,
            StatusCode::BAD_GATEWAY,
            "{label} should be rejected"
        );
        let detail = rejected.json()["detail"].as_str().unwrap_or("").to_string();
        assert!(
            detail.contains("不是有效 JSON")
                || detail.contains("JSON 对象")
                || detail.contains("为空")
                || detail.contains("过大"),
            "{label}: {detail}"
        );
        let saved = mock
            .files
            .lock()
            .unwrap()
            .get("/data/personal_assistant/config.json")
            .cloned()
            .unwrap();
        assert_eq!(saved, content.as_bytes(), "{label} must not be overwritten");
        assert_eq!(mock.upload_log.lock().unwrap().len(), uploads_before);
    }

    server.abort();
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_configure_rejects_non_device_target() {
    let router_other =
        Router::new().route("/api/status", get(|| async { Json(json!({"ok": true})) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router_other).await;
    });
    let dir = temp_data_dir("device-configure-not-device");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);

    let rejected = call(
        &router,
        Method::POST,
        "/api/device/configure",
        Some(json!({"device_url": format!("http://{addr}")})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(rejected.status, StatusCode::BAD_GATEWAY);
    assert!(
        rejected.json()["detail"]
            .as_str()
            .unwrap_or("")
            .contains("不是 ESP-Claw 设备")
    );
    server.abort();
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_scan_validates_private_subnets_and_admin_guard() {
    let dir = temp_data_dir("device-scan");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);

    let csrf = call(
        &router,
        Method::POST,
        "/api/devices/scan",
        Some(json!({})),
        true,
        &[],
    )
    .await;
    assert_eq!(csrf.status, StatusCode::FORBIDDEN);

    let bad_origin = call(
        &router,
        Method::POST,
        "/api/devices/scan",
        Some(json!({})),
        true,
        &[ADMIN_HEADER, ("origin", "http://evil.example")],
    )
    .await;
    assert_eq!(bad_origin.status, StatusCode::FORBIDDEN);

    for subnet in [
        "8.8.8.0/24",
        "172.15.0.0/24",
        "192.168.0.0/16",
        "not-a-subnet",
    ] {
        let rejected = call(
            &router,
            Method::POST,
            "/api/devices/scan",
            Some(json!({"subnet": subnet})),
            true,
            &[ADMIN_HEADER, ORIGIN],
        )
        .await;
        assert_eq!(
            rejected.status,
            StatusCode::BAD_REQUEST,
            "subnet {subnet} should be rejected"
        );
        assert!(rejected.json()["detail"].as_str().is_some());
    }

    let scanned = call(
        &router,
        Method::POST,
        "/api/devices/scan",
        Some(json!({"subnet": "127.0.0.1/32"})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(scanned.status, StatusCode::OK, "{}", scanned.text());
    let payload = scanned.json();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["scanned"], 1);
    assert_eq!(payload["subnets"], json!(["127.0.0.1/32"]));
    assert!(payload["devices"].is_array());

    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_backup_excludes_all_configured_mcp_config_paths() {
    let (mock, base, server) = start_mock_device().await;
    mock.add_file(
        "/custom_mcp/config.json",
        b"{\"token\":\"custom-backup-secret\"}".to_vec(),
    );
    mock.add_file("/skills/custom_skill/SKILL.md", b"# Custom".to_vec());
    mock.add_file("/static/keep.txt", b"keep".to_vec());
    let dir = temp_data_dir("device-backup-custom-config");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);

    let created = call(
        &router,
        Method::POST,
        "/api/device/mcp/configs",
        Some(json!({
            "id": "custom_mcp",
            "name": "Custom MCP",
            "skill_id": "custom_skill",
            "entry_script": "scripts/main.lua",
            "doc_path": "SKILL.md",
            "config_path": "/custom_mcp/config.json",
            "package_files": [
                {"path": "SKILL.md", "content": "# Custom"},
                {"path": "scripts/main.lua", "content": "return {}"}
            ]
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.text());

    let started = call(
        &router,
        Method::POST,
        "/api/device/backups",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(started.status, StatusCode::ACCEPTED, "{}", started.text());
    let id = started.json()["id"].as_str().unwrap().to_string();
    let job = wait_for_backup_job(&router, &id).await;
    assert_eq!(job["status"], "completed", "{job}");
    assert_eq!(job["skipped_count"], 1);
    assert_eq!(job["file_count"], 2);
    {
        let requested = mock.requested_files.lock().unwrap().clone();
        assert!(
            !requested
                .iter()
                .any(|path| path == "/custom_mcp/config.json"),
            "configured MCP config must never be downloaded: {requested:?}"
        );
    }

    let download = call(
        &router,
        Method::GET,
        &format!("/api/device/backups/{id}/download"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(download.status, StatusCode::OK);
    assert!(!download.text().contains("custom-backup-secret"));
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(download.body.clone())).unwrap();
    let names: HashSet<String> = archive
        .file_names()
        .map(|name| name.unwrap().to_string())
        .collect();
    assert!(names.contains("files/skills/custom_skill/SKILL.md"));
    assert!(names.contains("files/static/keep.txt"));
    assert!(!names.iter().any(|name| name.contains("config.json")));
    let mut manifest_text = String::new();
    archive
        .by_name("manifest.json")
        .unwrap()
        .read_to_string(&mut manifest_text)
        .unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    let exclude_paths = manifest["exclude_paths"].as_array().unwrap();
    assert!(
        exclude_paths
            .iter()
            .any(|path| path == "/data/mcp/*/credentials.json")
    );
    assert!(
        exclude_paths
            .iter()
            .any(|path| path == "/custom_mcp/config.json")
    );

    server.abort();
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_client_chunked_upload_retries_and_reassembles() {
    let (mock, base, server) = start_mock_device().await;
    mock.fail_upload_once.store(true, Ordering::SeqCst);
    let client = esp_claw_hub::device::DeviceClient::new(&base).unwrap();
    let data: Vec<u8> = (0..(32 * 1024 * 2 + 123))
        .map(|index| (index % 251) as u8)
        .collect();
    client.upload_file("/scripts/big.lua", &data).await.unwrap();
    {
        let files = mock.files.lock().unwrap();
        assert_eq!(files.get("/scripts/big.lua"), Some(&data));
    }
    assert!(
        mock.upload_attempts.load(Ordering::SeqCst) >= 4,
        "expected one failed attempt plus three chunks"
    );
    let log = mock.upload_log.lock().unwrap().clone();
    assert_eq!(log.len(), 3);
    assert_eq!(log[0].path, "/scripts/big.lua");
    assert_eq!(log[0].bytes, 32 * 1024);
    assert_eq!(log[0].offset, Some(0));
    assert_eq!(log[0].total, Some(data.len()));
    assert_eq!(log[1].offset, Some(32 * 1024));
    assert_eq!(log[1].total, None);
    assert_eq!(log[2].offset, Some(64 * 1024));

    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_music_list_upload_conflict_overwrite_and_delete() {
    let (mock, base, server) = start_mock_device().await;
    let dir = temp_data_dir("device-music");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);
    let encoded_base = encode_query_value(&base);

    // Missing /music returns an empty list (not an error).
    let missing = call(
        &router,
        Method::GET,
        &format!("/api/device/music?device_url={encoded_base}"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(missing.status, StatusCode::OK, "{}", missing.text());
    let payload = missing.json();
    assert_eq!(payload["device_url"], base);
    assert_eq!(payload["files"], json!([]));
    assert_eq!(payload["total_bytes"], 1073741824u64);
    assert_eq!(payload["free_bytes"], 536870912u64);

    mock.add_file("/music/b.mp3", vec![1, 2, 3]);
    mock.add_file("/music/a.MP3", vec![4]);
    mock.add_file("/music/readme.txt", vec![5]);
    mock.add_file("/music/.hidden.mp3", vec![6]);
    mock.add_dir("/music/subdir.mp3");
    mock.add_file("/secret.mp3", vec![9]);

    let listed = call(
        &router,
        Method::GET,
        &format!(
            "/api/device/music?device_url={}",
            encode_query_value(&format!("{base}/#status"))
        ),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.text());
    let payload = listed.json();
    assert_eq!(payload["device_url"], base);
    assert_eq!(payload["files"].as_array().unwrap().len(), 2);
    assert_eq!(payload["files"][0]["name"], "a.MP3");
    assert_eq!(payload["files"][0]["path"], "/music/a.MP3");
    assert_eq!(payload["files"][0]["size"], 1);
    assert_eq!(payload["files"][1]["name"], "b.mp3");
    assert_eq!(payload["files"][1]["size"], 3);

    // Streaming multi-chunk upload with a non-ASCII name.
    let data: Vec<u8> = (0..(32 * 1024 * 2 + 123))
        .map(|index| (index % 251) as u8)
        .collect();
    let name = "歌 曲.mp3";
    let path = format!("/music/{name}");
    let encoded_name = encode_query_value(name);

    // Mutating routes require the admin CSRF header.
    let forbidden = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/music/upload?device_url={encoded_base}&name={encoded_name}&size={}",
            data.len()
        ),
        Body::from(data.clone()),
        true,
        &[],
    )
    .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

    let uploaded = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/music/upload?device_url={encoded_base}&name={encoded_name}&size={}",
            data.len()
        ),
        Body::from(data.clone()),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(uploaded.status, StatusCode::OK, "{}", uploaded.text());
    let payload = uploaded.json();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["name"], name);
    assert_eq!(payload["path"], path);
    assert_eq!(payload["size"], data.len());
    assert_eq!(payload["overwritten"], false);
    {
        let files = mock.files.lock().unwrap();
        assert_eq!(files.get(&path), Some(&data));
        assert_eq!(files.get("/music/readme.txt"), Some(&vec![5]));
        assert_eq!(files.get("/secret.mp3"), Some(&vec![9]));
    }
    {
        let log: Vec<MockUpload> = mock
            .upload_log
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.path == path)
            .cloned()
            .collect();
        assert_eq!(log.len(), 3);
        assert_eq!(log[0].offset, Some(0));
        assert_eq!(log[0].bytes, 32 * 1024);
        assert_eq!(log[0].total, Some(data.len()));
        assert_eq!(log[1].offset, Some(32 * 1024));
        assert_eq!(log[1].total, Some(data.len()));
        assert_eq!(log[2].offset, Some(64 * 1024));
        assert_eq!(log[2].bytes, 123);
        assert_eq!(log[2].total, Some(data.len()));
    }

    // Same-name upload requires explicit overwrite confirmation.
    let conflict = call_raw(
        &router,
        Method::POST,
        &format!("/api/device/music/upload?device_url={encoded_base}&name={encoded_name}&size=5"),
        Body::from(b"other".to_vec()),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(conflict.status, StatusCode::CONFLICT);
    let conflict_text = conflict.text();
    assert!(conflict_text.contains("同名"));
    assert!(!conflict_text.contains("other"));
    assert_eq!(mock.files.lock().unwrap().get(&path), Some(&data));

    let replacement = b"REPLACED-MP3-BYTES".to_vec();
    let overwritten = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/music/upload?device_url={encoded_base}&name={encoded_name}&size={}&overwrite=1",
            replacement.len()
        ),
        Body::from(replacement.clone()),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(overwritten.status, StatusCode::OK, "{}", overwritten.text());
    let payload = overwritten.json();
    assert_eq!(payload["overwritten"], true);
    assert_eq!(payload["size"], replacement.len());
    assert_eq!(mock.files.lock().unwrap().get(&path), Some(&replacement));

    // Bodies larger than the default 256 KiB admin JSON limit are accepted for
    // the streaming music upload route without buffering them in memory.
    let large: Vec<u8> = (0..(10 * 32 * 1024 + 7))
        .map(|index| (index % 241) as u8)
        .collect();
    let large_upload = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/music/upload?device_url={encoded_base}&name=large.mp3&size={}",
            large.len()
        ),
        Body::from(large.clone()),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(
        large_upload.status,
        StatusCode::OK,
        "{}",
        large_upload.text()
    );
    assert_eq!(
        mock.files.lock().unwrap().get("/music/large.mp3"),
        Some(&large)
    );
    assert_eq!(
        mock.upload_log
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.path == "/music/large.mp3")
            .count(),
        11
    );

    // Invalid names, missing/declared size mismatches and oversize requests.
    for bad in [
        "../evil.mp3",
        "a/b.mp3",
        "song.wav",
        ".hidden.mp3",
        "a..b.mp3",
    ] {
        let reply = call_raw(
            &router,
            Method::POST,
            &format!(
                "/api/device/music/upload?device_url={encoded_base}&name={}&size=3",
                encode_query_value(bad)
            ),
            Body::from(vec![1, 2, 3]),
            true,
            &[ADMIN_HEADER, ORIGIN],
        )
        .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "name {bad}");
    }
    let no_size = call_raw(
        &router,
        Method::POST,
        &format!("/api/device/music/upload?device_url={encoded_base}&name=nosize.mp3"),
        Body::from(vec![1, 2, 3]),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(no_size.status, StatusCode::BAD_REQUEST);

    let mismatch = call_raw(
        &router,
        Method::POST,
        &format!("/api/device/music/upload?device_url={encoded_base}&name=mismatch.mp3&size=10"),
        Body::from(vec![1, 2, 3]),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(mismatch.status, StatusCode::BAD_REQUEST);
    assert!(
        !mock
            .files
            .lock()
            .unwrap()
            .contains_key("/music/mismatch.mp3")
    );

    let oversized = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/music/upload?device_url={encoded_base}&name=big.mp3&size={}",
            esp_claw_hub::device::MAX_MUSIC_UPLOAD_BYTES + 1
        ),
        Body::from(vec![1]),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(oversized.status, StatusCode::PAYLOAD_TOO_LARGE);

    // Delete is admin-guarded, validated and idempotent.
    let delete_uri = format!(
        "/api/device/music/{}?device_url={encoded_base}",
        encode_query_value(name)
    );
    let delete_forbidden = call(&router, Method::DELETE, &delete_uri, None, true, &[]).await;
    assert_eq!(delete_forbidden.status, StatusCode::FORBIDDEN);

    let bad_delete = call(
        &router,
        Method::DELETE,
        &format!("/api/device/music/bad.wav?device_url={encoded_base}"),
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(bad_delete.status, StatusCode::BAD_REQUEST);

    let traversal_delete = call(
        &router,
        Method::DELETE,
        &format!("/api/device/music/..%2Fsecret.mp3?device_url={encoded_base}"),
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert!(matches!(
        traversal_delete.status,
        StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND
    ));
    assert_eq!(
        mock.files.lock().unwrap().get("/secret.mp3"),
        Some(&vec![9])
    );

    let deleted = call(
        &router,
        Method::DELETE,
        &delete_uri,
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.text());
    assert_eq!(deleted.json()["name"], name);
    assert!(!mock.files.lock().unwrap().contains_key(&path));

    let deleted_again = call(
        &router,
        Method::DELETE,
        &delete_uri,
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(
        deleted_again.status,
        StatusCode::OK,
        "{}",
        deleted_again.text()
    );

    let final_list = call(
        &router,
        Method::GET,
        &format!("/api/device/music?device_url={encoded_base}"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(final_list.status, StatusCode::OK, "{}", final_list.text());
    assert_eq!(final_list.json()["files"].as_array().unwrap().len(), 3);

    server.abort();
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

fn encode_test_gif(width: u32, height: u32, colors: &[[u8; 4]], delay_ms: u32) -> Vec<u8> {
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, Rgba, RgbaImage};
    let mut bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut bytes);
        encoder.set_repeat(Repeat::Infinite).unwrap();
        for color in colors {
            let image = RgbaImage::from_pixel(width, height, Rgba(*color));
            let frame = Frame::from_parts(
                image,
                0,
                0,
                Delay::from_numer_denom_ms(delay_ms, 1),
            );
            encoder.encode_frame(frame).unwrap();
        }
    }
    bytes
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_gif_upload_list_replace_delete_and_limits() {
    let (mock, base, server) = start_mock_device().await;
    let dir = temp_data_dir("device-gif");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);
    let encoded_base = encode_query_value(&base);

    let gif_dirs = |mock: &Arc<MockDeviceState>| -> Vec<String> {
        let mut dirs: Vec<String> = mock
            .dirs
            .lock()
            .unwrap()
            .iter()
            .filter(|path| {
                path.starts_with("/gif/") && !path["/gif/".len()..].contains('/')
            })
            .cloned()
            .collect();
        dirs.sort();
        dirs
    };

    // Missing /gif returns an empty slot (not an error).
    let missing = call(
        &router,
        Method::GET,
        &format!("/api/device/gif?device_url={encoded_base}"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(missing.status, StatusCode::OK, "{}", missing.text());
    let payload = missing.json();
    assert_eq!(payload["device_url"], base);
    assert_eq!(payload["gif"], Value::Null);
    assert_eq!(payload["total_bytes"], 1073741824u64);
    assert_eq!(payload["free_bytes"], 536870912u64);

    let first_gif = encode_test_gif(
        64,
        32,
        &[[255, 0, 0, 255], [0, 0, 255, 255]],
        250,
    );
    let first_name = "测试 动图.gif";
    let encoded_name = encode_query_value(first_name);

    // Upload routes require the admin CSRF header.
    let forbidden = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/gif/upload?device_url={encoded_base}&name={encoded_name}&size={}",
            first_gif.len()
        ),
        Body::from(first_gif.clone()),
        true,
        &[],
    )
    .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
    assert!(gif_dirs(&mock).is_empty());

    let uploaded = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/gif/upload?device_url={encoded_base}&name={encoded_name}&size={}",
            first_gif.len()
        ),
        Body::from(first_gif.clone()),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(uploaded.status, StatusCode::OK, "{}", uploaded.text());
    let uploaded_payload = uploaded.json();
    assert_eq!(uploaded_payload["ok"], true);
    assert_eq!(uploaded_payload["name"], first_name);
    assert_eq!(uploaded_payload["width"], 64);
    assert_eq!(uploaded_payload["height"], 32);
    assert_eq!(uploaded_payload["frame_count"], 2);
    assert_eq!(uploaded_payload["duration_ms"], 500);
    assert_eq!(uploaded_payload["source_bytes"], first_gif.len());
    assert_eq!(uploaded_payload["overwritten"], false);
    let first_package = uploaded_payload["package"].as_str().unwrap().to_string();
    assert!(first_package.starts_with("gif_"));
    let first_directory = format!("/gif/{first_package}");
    assert_eq!(uploaded_payload["path"], first_directory);
    assert!(uploaded_payload["size"].as_u64().unwrap() > 0);

    {
        let files = mock.files.lock().unwrap();
        assert_eq!(
            files.get("/gif/active"),
            Some(&first_package.as_bytes().to_vec())
        );
        let manifest_bytes = files
            .get(&format!("{first_directory}/manifest.json"))
            .expect("manifest uploaded");
        let manifest: Value = serde_json::from_slice(manifest_bytes).unwrap();
        assert_eq!(manifest["package"], first_package);
        assert_eq!(manifest["source_name"], first_name);
        assert_eq!(manifest["frame_count"], 2);
        assert_eq!(manifest["frames"][0]["file"], "f0000.jpg");
        assert_eq!(manifest["frames"][1]["file"], "f0001.jpg");
        let first_frame = files
            .get(&format!("{first_directory}/f0000.jpg"))
            .expect("frame 0 uploaded");
        assert_eq!(&first_frame[..2], &[0xFF, 0xD8]);
        assert!(files.contains_key(&format!("{first_directory}/f0001.jpg")));
    }
    assert_eq!(gif_dirs(&mock), vec![first_directory.clone()]);

    let listed = call(
        &router,
        Method::GET,
        &format!(
            "/api/device/gif?device_url={}",
            encode_query_value(&format!("{base}/#status"))
        ),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.text());
    let listed_payload = listed.json();
    assert_eq!(listed_payload["device_url"], base);
    assert_eq!(listed_payload["gif"]["package"], first_package);
    assert_eq!(listed_payload["gif"]["source_name"], first_name);
    assert_eq!(listed_payload["gif"]["source_bytes"], first_gif.len());
    assert_eq!(listed_payload["gif"]["width"], 64);
    assert_eq!(listed_payload["gif"]["height"], 32);
    assert_eq!(listed_payload["gif"]["frame_count"], 2);
    assert_eq!(listed_payload["gif"]["duration_ms"], 500);
    assert_eq!(listed_payload["gif"]["size"], uploaded_payload["size"]);
    assert_eq!(listed_payload["total_bytes"], 1073741824u64);
    assert_eq!(listed_payload["free_bytes"], 536870912u64);

    let second_gif = encode_test_gif(20, 10, &[[0, 255, 0, 255], [9, 9, 9, 255]], 300);

    // Same active GIF requires explicit overwrite confirmation.
    let conflict = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/gif/upload?device_url={encoded_base}&name=second.gif&size={}",
            second_gif.len()
        ),
        Body::from(second_gif.clone()),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(conflict.status, StatusCode::CONFLICT);
    assert!(conflict.text().contains("已存在动图"));
    assert_eq!(
        mock.files.lock().unwrap().get("/gif/active"),
        Some(&first_package.as_bytes().to_vec())
    );
    assert_eq!(gif_dirs(&mock), vec![first_directory.clone()]);

    // A failed replacement cleans the new package and keeps the old GIF active.
    mock.fail_upload_once.store(true, Ordering::SeqCst);
    let failed = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/gif/upload?device_url={encoded_base}&name=second.gif&size={}&overwrite=1",
            second_gif.len()
        ),
        Body::from(second_gif.clone()),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(failed.status, StatusCode::BAD_GATEWAY, "{}", failed.text());
    assert_eq!(
        mock.files.lock().unwrap().get("/gif/active"),
        Some(&first_package.as_bytes().to_vec())
    );
    assert_eq!(gif_dirs(&mock), vec![first_directory.clone()]);
    assert!(
        mock.files
            .lock()
            .unwrap()
            .contains_key(&format!("{first_directory}/f0000.jpg"))
    );
    assert_eq!(mock.upload_attempts.load(Ordering::SeqCst), 5);

    // Successful replacement switches the marker first, then removes the old package.
    let replaced = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/gif/upload?device_url={encoded_base}&name=second.gif&size={}&overwrite=1",
            second_gif.len()
        ),
        Body::from(second_gif.clone()),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(replaced.status, StatusCode::OK, "{}", replaced.text());
    let replaced_payload = replaced.json();
    assert_eq!(replaced_payload["overwritten"], true);
    assert_eq!(replaced_payload["name"], "second.gif");
    assert_eq!(replaced_payload["width"], 20);
    assert_eq!(replaced_payload["height"], 10);
    assert_eq!(replaced_payload["frame_count"], 2);
    assert_eq!(replaced_payload["duration_ms"], 600);
    let second_package = replaced_payload["package"].as_str().unwrap().to_string();
    assert_ne!(second_package, first_package);
    let second_directory = format!("/gif/{second_package}");
    assert_eq!(replaced_payload["path"], second_directory);
    assert_eq!(gif_dirs(&mock), vec![second_directory.clone()]);
    {
        let files = mock.files.lock().unwrap();
        assert_eq!(
            files.get("/gif/active"),
            Some(&second_package.as_bytes().to_vec())
        );
        assert!(
            !files
                .keys()
                .any(|path| path.starts_with(&format!("{first_directory}/")))
        );
        assert!(files.contains_key(&format!("{second_directory}/f0000.jpg")));
    }

    // Invalid names, non-GIF data, size mismatches and oversize declarations.
    for bad_name in ["../evil.gif", "a/b.gif", "anim.mp4", ".hidden.gif", "a..b.gif"] {
        let reply = call_raw(
            &router,
            Method::POST,
            &format!(
                "/api/device/gif/upload?device_url={encoded_base}&name={}&size=3&overwrite=1",
                encode_query_value(bad_name)
            ),
            Body::from(vec![1, 2, 3]),
            true,
            &[ADMIN_HEADER, ORIGIN],
        )
        .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "name {bad_name}");
    }
    let non_gif = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/gif/upload?device_url={encoded_base}&name=bad.gif&size=9&overwrite=1"
        ),
        Body::from(b"not a gif".to_vec()),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(non_gif.status, StatusCode::BAD_REQUEST, "{}", non_gif.text());
    assert_eq!(gif_dirs(&mock), vec![second_directory.clone()]);
    assert_eq!(
        mock.files.lock().unwrap().get("/gif/active"),
        Some(&second_package.as_bytes().to_vec())
    );

    let mismatch = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/gif/upload?device_url={encoded_base}&name=mismatch.gif&size=10&overwrite=1"
        ),
        Body::from(vec![1, 2, 3]),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(mismatch.status, StatusCode::BAD_REQUEST);

    let oversized = call_raw(
        &router,
        Method::POST,
        &format!(
            "/api/device/gif/upload?device_url={encoded_base}&name=big.gif&size={}&overwrite=1",
            esp_claw_hub::device::gif::MAX_GIF_UPLOAD_BYTES + 1
        ),
        Body::from(vec![1]),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(oversized.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(gif_dirs(&mock), vec![second_directory.clone()]);

    // Delete clears the active marker and packages, requires CSRF and is idempotent.
    let delete_uri = format!("/api/device/gif?device_url={encoded_base}");
    let delete_forbidden = call(&router, Method::DELETE, &delete_uri, None, true, &[]).await;
    assert_eq!(delete_forbidden.status, StatusCode::FORBIDDEN);
    let deleted = call(
        &router,
        Method::DELETE,
        &delete_uri,
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.text());
    assert_eq!(deleted.json()["ok"], true);
    assert!(gif_dirs(&mock).is_empty());
    assert!(
        !mock
            .files
            .lock()
            .unwrap()
            .keys()
            .any(|path| path == "/gif/active" || path.starts_with("/gif/"))
    );
    let deleted_again = call(
        &router,
        Method::DELETE,
        &delete_uri,
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted_again.status, StatusCode::OK, "{}", deleted_again.text());
    let final_list = call(
        &router,
        Method::GET,
        &format!("/api/device/gif?device_url={encoded_base}"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(final_list.status, StatusCode::OK, "{}", final_list.text());
    assert_eq!(final_list.json()["gif"], Value::Null);

    server.abort();
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_client_stream_upload_reassembles_without_buffering() {
    let (mock, base, server) = start_mock_device().await;
    let client = esp_claw_hub::device::DeviceClient::new(&base).unwrap();
    client.ensure_directory("/music").await.unwrap();
    let data: Vec<u8> = (0..(32 * 1024 + 77))
        .map(|index| (index % 239) as u8)
        .collect();
    let chunks: Vec<Result<Bytes, std::io::Error>> = data
        .chunks(1000)
        .map(|chunk| Ok(Bytes::copy_from_slice(chunk)))
        .collect();
    let stream = futures_util::stream::iter(chunks);
    client
        .upload_file_stream("/music/stream.mp3", data.len() as u64, stream)
        .await
        .unwrap();
    assert_eq!(
        mock.files.lock().unwrap().get("/music/stream.mp3"),
        Some(&data)
    );
    let log: Vec<MockUpload> = mock
        .upload_log
        .lock()
        .unwrap()
        .iter()
        .filter(|entry| entry.path == "/music/stream.mp3")
        .cloned()
        .collect();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0].bytes, 32 * 1024);
    assert_eq!(log[0].offset, Some(0));
    assert_eq!(log[1].bytes, 77);
    assert_eq!(log[1].offset, Some(32 * 1024));

    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_backup_excludes_credentials_and_streams_zip() {
    let (mock, base, server) = start_mock_device().await;
    mock.add_file("/static/logo.bin", b"LOGO-DATA".to_vec());
    mock.add_file("/static/hello world.txt", b"HELLO WORLD".to_vec());
    mock.add_file("/agent/transcript/note.txt", b"private transcript".to_vec());
    mock.add_file(
        "/data/mcp/custom_mcp/credentials.json",
        b"{\"password\":\"backup-secret\"}".to_vec(),
    );
    mock.add_file(
        "/data/mcp/other_mcp/credentials.json",
        b"{\"password\":\"new-credential-secret\"}".to_vec(),
    );
    mock.add_file("/skills/custom_skill/SKILL.md", b"# skill".to_vec());
    mock.add_file(
        "/skills/custom_skill/scripts/main.lua",
        b"return {}".to_vec(),
    );
    mock.download_delay_ms.store(120, Ordering::SeqCst);
    let dir = temp_data_dir("device-backup");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);

    let forbidden = call(
        &router,
        Method::POST,
        "/api/device/backups",
        Some(json!({"device_url": base})),
        true,
        &[],
    )
    .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

    let bad_exclude = call(
        &router,
        Method::POST,
        "/api/device/backups",
        Some(json!({"device_url": base, "exclude": ["/agent/../secret"]})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(bad_exclude.status, StatusCode::BAD_REQUEST);

    let started = call(
        &router,
        Method::POST,
        "/api/device/backups",
        Some(json!({
            "device_url": base,
            "exclude": ["/agent/transcript"]
        })),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(started.status, StatusCode::ACCEPTED, "{}", started.text());
    let started_job = started.json();
    let id = started_job["id"].as_str().unwrap().to_string();
    assert_eq!(started_job["status"], "running");
    assert_eq!(started_job["device_url"], base);

    let concurrent = call(
        &router,
        Method::POST,
        "/api/device/backups",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(concurrent.status, StatusCode::CONFLICT);

    let job = wait_for_backup_job(&router, &id).await;
    assert_eq!(job["status"], "completed", "{job}");
    assert_eq!(job["phase"], "done");
    assert_eq!(job["file_count"], 4);
    assert_eq!(job["skipped_count"], 3);
    assert_eq!(job["total_bytes"], 36);
    assert!(job["directory_count"].as_u64().unwrap() >= 8);
    assert!(job["archive_bytes"].as_u64().unwrap() > 0);
    assert!(job["finished_at"].as_u64().unwrap() > 0);
    assert!(
        !dir.join("backups").join(format!(".tmp-{id}")).exists(),
        "temporary backup directory should be cleaned"
    );

    {
        let requested = mock.requested_files.lock().unwrap().clone();
        assert!(
            !requested.iter().any(|path| {
                path == "/data/mcp/custom_mcp/credentials.json"
                    || path == "/data/mcp/other_mcp/credentials.json"
            }),
            "credentials must never be downloaded: {requested:?}"
        );
        assert!(
            !requested
                .iter()
                .any(|path| path.starts_with("/agent/transcript")),
            "excluded directories must not be traversed: {requested:?}"
        );
        let listed = mock.listed_paths.lock().unwrap().clone();
        assert!(
            !listed
                .iter()
                .any(|path| path == "/agent/transcript" || path.starts_with("/agent/transcript/")),
            "excluded directories must not be listed: {listed:?}"
        );
    }

    let list = call(&router, Method::GET, "/api/device/backups", None, true, &[]).await;
    assert_eq!(list.status, StatusCode::OK);
    let backups = list.json()["backups"].as_array().unwrap().clone();
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0]["id"], id.as_str());

    let download = call(
        &router,
        Method::GET,
        &format!("/api/device/backups/{id}/download"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(download.status, StatusCode::OK);
    assert_eq!(header(&download, "content-type"), "application/zip");
    assert!(header(&download, "content-disposition").contains(&format!("device-backup-{id}.zip")));
    assert!(!download.text().contains("backup-secret"));
    assert!(!download.text().contains("new-credential-secret"));
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(download.body.clone())).unwrap();
    let names: HashSet<String> = archive
        .file_names()
        .map(|name| name.unwrap().to_string())
        .collect();
    for expected in [
        "manifest.json",
        "files/static/logo.bin",
        "files/static/hello world.txt",
        "files/skills/custom_skill/SKILL.md",
        "files/skills/custom_skill/scripts/main.lua",
    ] {
        assert!(
            names.contains(expected),
            "missing zip entry {expected}: {names:?}"
        );
    }
    assert!(!names.iter().any(|name| name.contains("credentials")));
    assert!(!names.iter().any(|name| name.contains("transcript")));
    let mut manifest_text = String::new();
    archive
        .by_name("manifest.json")
        .unwrap()
        .read_to_string(&mut manifest_text)
        .unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(manifest["include_credentials"], false);
    assert_eq!(manifest["device_url"], base);
    assert_eq!(manifest["device_status"]["firmware_version"], "mock-0.2.0");
    let exclude_paths = manifest["exclude_paths"].as_array().unwrap();
    assert!(
        exclude_paths
            .iter()
            .any(|path| path == "/data/mcp/*/credentials.json")
    );
    assert!(exclude_paths.iter().any(|path| path == "/agent/transcript"));
    let manifest_files = manifest["files"].as_array().unwrap();
    assert_eq!(manifest_files.len(), 4);
    assert!(!manifest_files.iter().any(|file| {
        file["path"] == "/data/mcp/custom_mcp/credentials.json"
            || file["path"] == "/data/mcp/other_mcp/credentials.json"
    }));
    let skipped = manifest["skipped"].as_array().unwrap();
    for credentials_path in [
        "/data/mcp/custom_mcp/credentials.json",
        "/data/mcp/other_mcp/credentials.json",
    ] {
        assert!(skipped.iter().any(|entry| {
            entry["path"] == credentials_path
                && entry["type"] == "file"
                && entry["reason"].as_str().unwrap().contains("credentials")
        }));
    }
    assert!(
        skipped
            .iter()
            .any(|entry| { entry["path"] == "/agent/transcript" && entry["type"] == "directory" })
    );
    let hello = manifest_files
        .iter()
        .find(|file| file["path"] == "/static/hello world.txt")
        .unwrap();
    let mut hasher = Sha256::new();
    hasher.update(b"HELLO WORLD");
    let expected_hash: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(hello["sha256"], expected_hash);
    let mut hello_text = String::new();
    archive
        .by_name("files/static/hello world.txt")
        .unwrap()
        .read_to_string(&mut hello_text)
        .unwrap();
    assert_eq!(hello_text, "HELLO WORLD");

    // Metadata persisted on disk should be visible to a fresh service state.
    let reloaded_state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let reloaded_router = app(&reloaded_state);
    let reloaded_list = call(
        &reloaded_router,
        Method::GET,
        "/api/device/backups",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(reloaded_list.status, StatusCode::OK);
    let reloaded_backups = reloaded_list.json()["backups"].as_array().unwrap().clone();
    assert_eq!(reloaded_backups.len(), 1);
    assert_eq!(reloaded_backups[0]["id"], id.as_str());
    assert_eq!(reloaded_backups[0]["status"], "completed");

    let csrf_delete = call(
        &reloaded_router,
        Method::DELETE,
        &format!("/api/device/backups/{id}"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(csrf_delete.status, StatusCode::FORBIDDEN);
    let deleted = call(
        &reloaded_router,
        Method::DELETE,
        &format!("/api/device/backups/{id}"),
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.json()["ok"], true);
    assert!(!dir.join("backups").join(format!("{id}.zip")).exists());
    assert!(!dir.join("backups").join(format!("{id}.json")).exists());
    let missing = call(
        &reloaded_router,
        Method::GET,
        &format!("/api/device/backups/jobs/{id}"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    server.abort();
    drop(reloaded_router);
    drop(reloaded_state);
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_backup_failure_cleans_temporary_files() {
    let (mock, base, server) = start_mock_device().await;
    mock.add_file("/static/good.bin", b"good".to_vec());
    mock.add_file("/static/broken.bin", b"broken".to_vec());
    mock.missing_files
        .lock()
        .unwrap()
        .insert("/static/broken.bin".to_string());
    let dir = temp_data_dir("device-backup-fail");
    let state = state_with_data_dir(FakeEngine::new(3), test_settings(3), dir.clone());
    let router = app(&state);

    let started = call(
        &router,
        Method::POST,
        "/api/device/backups",
        Some(json!({"device_url": base})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(started.status, StatusCode::ACCEPTED);
    let id = started.json()["id"].as_str().unwrap().to_string();
    let job = wait_for_backup_job(&router, &id).await;
    assert_eq!(job["status"], "failed", "{job}");
    assert!(
        job["error"]
            .as_str()
            .unwrap_or("")
            .contains("下载设备文件失败")
    );
    assert!(!dir.join("backups").join(format!("{id}.zip")).exists());
    assert!(!dir.join("backups").join(format!(".tmp-{id}")).exists());
    assert!(dir.join("backups").join(format!("{id}.json")).exists());

    let download = call(
        &router,
        Method::GET,
        &format!("/api/device/backups/{id}/download"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(download.status, StatusCode::CONFLICT);

    let list = call(&router, Method::GET, "/api/device/backups", None, true, &[]).await;
    let backups = list.json()["backups"].as_array().unwrap().clone();
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0]["status"], "failed");

    let deleted = call(
        &router,
        Method::DELETE,
        &format!("/api/device/backups/{id}"),
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert!(!dir.join("backups").join(format!("{id}.json")).exists());

    server.abort();
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

async fn request_segment(router: &Router, input: &str, label: &str, segment: i64) -> Reply {
    call(
        router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({
            "input": input,
            "label": label,
            "max_chars": 300,
            "engine": "edge",
            "response_format": "mp3",
            "segment": segment,
        })),
        true,
        &[],
    )
    .await
}

#[tokio::test]
async fn grouped_requests_merge_segments_and_keep_legacy_api() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);
    let spoken = spoken();
    let segments = text::split_spoken_segments_with(&spoken, 30, 55);
    let count = segments.len();
    assert!(count > 1);

    for index in 0..count {
        let response = request_segment(&router, CHINESE_TEXT, "测试", index as i64).await;
        assert_eq!(response.status, StatusCode::OK);
    }

    let legacy = call(&router, Method::GET, "/api/requests", None, true, &[]).await;
    assert_eq!(legacy.status, StatusCode::OK);
    let legacy_payload = legacy.json();
    assert!(legacy_payload.get("grouped").is_none());
    assert_eq!(legacy_payload["total"], count);
    let legacy_items = legacy_payload["requests"].as_array().unwrap();
    assert_eq!(legacy_items.len(), count);
    let mut row_ids: Vec<i64> = legacy_items
        .iter()
        .map(|item| item["id"].as_i64().unwrap())
        .collect();
    row_ids.sort();

    let grouped = call(
        &router,
        Method::GET,
        "/api/requests?grouped=1&limit=20",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(grouped.status, StatusCode::OK);
    let payload = grouped.json();
    assert_eq!(payload["grouped"], true);
    assert_eq!(payload["total"], 1);
    let groups = payload["requests"].as_array().unwrap();
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    let group_id = group["id"].as_i64().unwrap();
    assert_eq!(group_id, row_ids[0]);
    let segment_ids: Vec<i64> = group["segment_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_i64().unwrap())
        .collect();
    assert_eq!(segment_ids, row_ids);
    assert_eq!(group["segment_count"], count);
    assert_eq!(group["successful_segments"], count);
    assert_eq!(group["received_segments"], count);
    assert_eq!(group["complete"], true);
    assert_eq!(group["has_full_audio"], true);
    assert_eq!(group["synth_text"].as_str(), Some(spoken.as_str()));
    assert_eq!(
        group["spoken_chars"].as_u64().unwrap() as usize,
        spoken.chars().count()
    );
    assert_eq!(group["members"].as_array().unwrap().len(), count);

    let detail_id = group["detail_id"].as_i64().unwrap();
    let detail = call(
        &router,
        Method::GET,
        &format!("/api/requests/{detail_id}"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK);
    assert_eq!(detail.json()["segments"], json!(segments));
    let first_detail = call(
        &router,
        Method::GET,
        &format!("/api/requests/{group_id}"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(first_detail.status, StatusCode::OK);
    assert_eq!(first_detail.json()["segments"], json!(segments));

    let audio = call(
        &router,
        Method::GET,
        &format!("/api/requests/group/{group_id}/audio"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(audio.status, StatusCode::OK);
    assert_eq!(header(&audio, "content-type"), "audio/mpeg");
    let expected_body: String = segments
        .iter()
        .map(|segment| format!("audio:{segment}"))
        .collect();
    assert_eq!(audio.body, Bytes::from(expected_body));

    let missing = call(
        &router,
        Method::GET,
        "/api/requests/group/999999/audio",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn grouped_requests_handle_retry_incomplete_and_repeat_playback() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);
    let spoken = spoken();
    let segments = text::split_spoken_segments_with(&spoken, 30, 55);
    let count = segments.len();
    assert!(count > 1);

    for index in 0..count - 1 {
        let response = request_segment(&router, CHINESE_TEXT, "测试", index as i64).await;
        assert_eq!(response.status, StatusCode::OK);
    }
    fake.fail_once(&segments[count - 1]);
    let failed = request_segment(&router, CHINESE_TEXT, "测试", (count - 1) as i64).await;
    assert_eq!(failed.status, StatusCode::BAD_GATEWAY);

    let incomplete = call(
        &router,
        Method::GET,
        "/api/requests?grouped=1",
        None,
        true,
        &[],
    )
    .await;
    let payload = incomplete.json();
    assert_eq!(payload["total"], 1);
    let group = &payload["requests"][0];
    let group_id = group["id"].as_i64().unwrap();
    assert_eq!(group["complete"], false);
    assert_eq!(group["has_full_audio"], false);
    assert_eq!(group["successful_segments"], count - 1);
    assert_eq!(group["received_segments"], count);
    assert_eq!(group["status"], 502);
    assert!(!group["error"].as_str().unwrap_or("").is_empty());
    let failed_filter = call(
        &router,
        Method::GET,
        "/api/requests?grouped=1&status=failed",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(failed_filter.json()["total"], 1);
    let incomplete_audio = call(
        &router,
        Method::GET,
        &format!("/api/requests/group/{group_id}/audio"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(incomplete_audio.status, StatusCode::CONFLICT);

    // Retrying the failed segment keeps it in the same logical group.
    let retried = request_segment(&router, CHINESE_TEXT, "测试", (count - 1) as i64).await;
    assert_eq!(retried.status, StatusCode::OK);
    let completed = call(
        &router,
        Method::GET,
        "/api/requests?grouped=1",
        None,
        true,
        &[],
    )
    .await;
    let payload = completed.json();
    assert_eq!(payload["total"], 1);
    let group = &payload["requests"][0];
    assert_eq!(group["id"].as_i64().unwrap(), group_id);
    assert_eq!(group["complete"], true);
    assert_eq!(group["has_full_audio"], true);
    assert_eq!(group["status"], 200);
    assert_eq!(group["error"], "");
    assert_eq!(group["members"].as_array().unwrap().len(), count + 1);
    let audio = call(
        &router,
        Method::GET,
        &format!("/api/requests/group/{group_id}/audio"),
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(audio.status, StatusCode::OK);
    let expected_body: String = segments
        .iter()
        .map(|segment| format!("audio:{segment}"))
        .collect();
    assert_eq!(audio.body, Bytes::from(expected_body));

    // Playing the same reply again starts a fresh group at segment 0.
    let replay = request_segment(&router, CHINESE_TEXT, "测试", 0).await;
    assert_eq!(replay.status, StatusCode::OK);
    let after_replay = call(
        &router,
        Method::GET,
        "/api/requests?grouped=1",
        None,
        true,
        &[],
    )
    .await;
    let payload = after_replay.json();
    assert_eq!(payload["total"], 2);
    let groups = payload["requests"].as_array().unwrap();
    let replay_group = groups
        .iter()
        .find(|candidate| candidate["id"].as_i64().unwrap() != group_id)
        .unwrap();
    assert_eq!(replay_group["complete"], false);
    assert_eq!(replay_group["has_full_audio"], false);
    assert_eq!(replay_group["segment_ids"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn grouped_request_delete_and_clear_remove_whole_groups() {
    let fake = FakeEngine::new(3);
    let state = state(fake.clone());
    let router = app(&state);
    let input_b = "这是另一条用于清空测试的分段请求。我们会生成足够长的文本以确保至少包含两个分段，从而验证按组清空不会留下残余记录。";
    let spoken_a = spoken();
    let spoken_b = text::build_spoken_text(input_b, Some("Beta"), 300);
    let segments_a = text::split_spoken_segments_with(&spoken_a, 30, 55);
    let segments_b = text::split_spoken_segments_with(&spoken_b, 30, 55);
    assert!(segments_a.len() > 1);
    assert!(segments_b.len() > 1);

    for index in 0..segments_a.len() {
        let response = request_segment(&router, CHINESE_TEXT, "测试", index as i64).await;
        assert_eq!(response.status, StatusCode::OK);
    }
    for index in 0..segments_b.len() {
        let response = request_segment(&router, input_b, "Beta", index as i64).await;
        assert_eq!(response.status, StatusCode::OK);
    }
    let single = call(
        &router,
        Method::POST,
        "/v1/audio/speech",
        Some(json!({"input": "single", "label": "Single", "response_format": "mp3"})),
        true,
        &[],
    )
    .await;
    assert_eq!(single.status, StatusCode::OK);

    let legacy_total = segments_a.len() + segments_b.len() + 1;
    let legacy = call(
        &router,
        Method::GET,
        "/api/requests?limit=500",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(legacy.json()["total"], legacy_total);

    let grouped = call(
        &router,
        Method::GET,
        "/api/requests?grouped=1&limit=1&offset=0",
        None,
        true,
        &[],
    )
    .await;
    let payload = grouped.json();
    assert_eq!(payload["total"], 3);
    assert_eq!(payload["requests"].as_array().unwrap().len(), 1);

    let beta = call(
        &router,
        Method::GET,
        "/api/requests?grouped=1&q=Beta",
        None,
        true,
        &[],
    )
    .await;
    let beta_payload = beta.json();
    assert_eq!(beta_payload["total"], 1);
    let beta_group = &beta_payload["requests"][0];
    let beta_id = beta_group["id"].as_i64().unwrap();
    assert_eq!(
        beta_group["segment_ids"].as_array().unwrap().len(),
        segments_b.len()
    );

    let deleted = call(
        &router,
        Method::DELETE,
        &format!("/api/requests/group/{beta_id}"),
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.json()["removed"], segments_b.len());
    let deleted_again = call(
        &router,
        Method::DELETE,
        &format!("/api/requests/group/{beta_id}"),
        None,
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(deleted_again.status, StatusCode::NOT_FOUND);

    let remaining = call(
        &router,
        Method::GET,
        "/api/requests?limit=500",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(remaining.json()["total"], legacy_total - segments_b.len());

    let cleared = call(
        &router,
        Method::POST,
        "/api/requests/clear",
        Some(json!({"label": "测试", "grouped": true})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK);
    assert_eq!(cleared.json()["removed"], 1);
    assert_eq!(cleared.json()["removed_segments"], segments_a.len());
    let remaining = call(&router, Method::GET, "/api/requests", None, true, &[]).await;
    assert_eq!(remaining.json()["total"], 1);
    let grouped = call(
        &router,
        Method::GET,
        "/api/requests?grouped=1",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(grouped.json()["total"], 1);
    assert_eq!(grouped.json()["requests"][0]["input_label"], "Single");

    let cleared_all = call(
        &router,
        Method::POST,
        "/api/requests/clear",
        Some(json!({"grouped": true})),
        true,
        &[ADMIN_HEADER, ORIGIN],
    )
    .await;
    assert_eq!(cleared_all.status, StatusCode::OK);
    assert_eq!(cleared_all.json()["removed"], 1);
    let empty = call(
        &router,
        Method::GET,
        "/api/requests?grouped=1",
        None,
        true,
        &[],
    )
    .await;
    assert_eq!(empty.json()["total"], 0);
}

#[tokio::test]
async fn assistant_admin_api_removed_and_weather_proxy_validation() {
    let state = state_with_data_dir(
        FakeEngine::new(2),
        test_settings(2),
        temp_data_dir("assistant-api-removed"),
    );
    let router = app(&state);

    let index = call(&router, Method::GET, "/", None, true, &[]).await;
    assert_eq!(index.status, StatusCode::OK);
    let html = index.text();
    assert!(!html.contains("tab-assistant"));
    assert!(!html.contains("个人助手"));
    assert!(!html.contains("/api/assistant"));

    let app_js = call(&router, Method::GET, "/app.js", None, true, &[]).await;
    assert_eq!(app_js.status, StatusCode::OK);
    let js = app_js.text();
    assert!(!js.contains("/api/assistant"));
    assert!(!js.contains("assistant-"));
    assert!(!js.contains("loadAssistant"));

    for (method, path) in [
        (Method::GET, "/v1/assistant/snapshot"),
        (Method::GET, "/api/assistant/settings"),
        (Method::POST, "/api/assistant/settings"),
        (Method::POST, "/api/assistant/refresh"),
        (Method::POST, "/api/assistant/todos"),
    ] {
        let reply = call(
            &router,
            method,
            path,
            Some(json!({})),
            true,
            &[ADMIN_HEADER, ORIGIN],
        )
        .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }

    let bad_coords = call(
        &router,
        Method::POST,
        "/v1/assistant/weather",
        Some(json!({"latitude": 91.0, "longitude": 10.0})),
        false,
        &[],
    )
    .await;
    assert_eq!(bad_coords.status, StatusCode::BAD_REQUEST);
    let payload = bad_coords.json();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["code"], "invalid_args");
    assert!(payload["message"].is_string());

    let half_coords = call(
        &router,
        Method::POST,
        "/v1/assistant/weather",
        Some(json!({"latitude": 31.2})),
        false,
        &[],
    )
    .await;
    assert_eq!(half_coords.status, StatusCode::BAD_REQUEST);
    assert_eq!(half_coords.json()["code"], "invalid_args");

    let missing_location = call(
        &router,
        Method::POST,
        "/v1/assistant/weather",
        Some(json!({})),
        false,
        &[],
    )
    .await;
    assert_eq!(missing_location.status, StatusCode::BAD_REQUEST);
    assert_eq!(missing_location.json()["code"], "not_configured");

    let malformed = call(
        &router,
        Method::POST,
        "/v1/assistant/weather",
        Some(json!({"location": 123})),
        false,
        &[],
    )
    .await;
    assert_eq!(malformed.status, StatusCode::BAD_REQUEST);
    assert_eq!(malformed.json()["code"], "invalid_args");

    assert!(state.store.get_setting("assistant.settings.v1").is_none());
    assert!(state.store.get_setting("assistant.todos.v1").is_none());
}

#[tokio::test]
async fn assistant_weather_proxy_is_stateless_and_proxies_open_meteo() {
    let geocode_hits = Arc::new(AtomicUsize::new(0));
    let forecast_hits = Arc::new(AtomicUsize::new(0));
    let forecast_status = Arc::new(AtomicUsize::new(200));
    let forecast_params = Arc::new(Mutex::new(Vec::<HashMap<String, String>>::new()));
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
                let seen = forecast_params.clone();
                move |Query(params): Query<HashMap<String, String>>| {
                    let hits = hits.clone();
                    let status = status.clone();
                    let seen = seen.clone();
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        let fahrenheit = params.get("temperature_unit").map(String::as_str)
                            == Some("fahrenheit");
                        seen.lock().unwrap().push(params);
                        if status.load(Ordering::SeqCst) != 200 {
                            return (StatusCode::SERVICE_UNAVAILABLE, "down").into_response();
                        }
                        let unit = if fahrenheit { "°F" } else { "°C" };
                        Json(json!({
                            "current_units": {"temperature_2m": unit},
                            "current": {
                                "temperature_2m": if fahrenheit { 65.7 } else { 18.6 },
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

    let dir = temp_data_dir("assistant-weather-proxy");
    let store = Store::open(std::path::Path::new(":memory:"));
    let assistant = AssistantService::with_urls(
        format!("http://{addr}/search"),
        format!("http://{addr}/forecast"),
    );
    let state = AppState::with_engine_and_assistant(
        dir.clone(),
        5000,
        store,
        test_settings(2),
        FakeEngine::new(2),
        assistant,
    );
    let router = app(&state);

    let reply = call(
        &router,
        Method::POST,
        "/v1/assistant/weather",
        Some(json!({"location": "上海市", "unit": "fahrenheit"})),
        false,
        &[],
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert!(reply.body.len() <= 64 * 1024);
    let payload = reply.json();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["version"], 1);
    assert!(payload["generated_at"].is_u64());
    assert_eq!(payload["weather"]["location"], "上海 上海市");
    assert_eq!(payload["weather"]["temperature"], 65.7);
    assert_eq!(payload["weather"]["condition"], "雨");
    assert_eq!(payload["weather"]["condition_en"], "Rain");
    assert_eq!(payload["weather"]["icon"], "rain");
    assert_eq!(payload["weather"]["unit"], "fahrenheit");
    assert_eq!(payload["weather"]["source"], "open-meteo");
    assert_eq!(payload["weather"]["high"], 70.0);
    assert_eq!(payload["weather"]["low"], 55.0);
    assert_eq!(payload["weather"]["is_day"], true);
    assert_eq!(payload["weather"]["daily"].as_array().unwrap().len(), 2);
    assert_eq!(payload["weather"]["daily"][0]["condition"], "阴");
    assert_eq!(payload["weather"]["daily"][1]["condition"], "晴");
    assert_eq!(geocode_hits.load(Ordering::SeqCst), 1);
    assert_eq!(forecast_hits.load(Ordering::SeqCst), 1);
    {
        let seen = forecast_params.lock().unwrap();
        let params = seen.last().unwrap();
        assert_eq!(params.get("latitude").map(String::as_str), Some("31.23"));
        assert_eq!(params.get("longitude").map(String::as_str), Some("121.47"));
        assert_eq!(
            params.get("temperature_unit").map(String::as_str),
            Some("fahrenheit")
        );
    }

    let direct = call(
        &router,
        Method::POST,
        "/v1/assistant/weather",
        Some(json!({"location": "当前位置", "latitude": 31.2, "longitude": 121.5})),
        false,
        &[],
    )
    .await;
    assert_eq!(direct.status, StatusCode::OK, "{}", direct.text());
    let direct_payload = direct.json();
    assert_eq!(direct_payload["weather"]["location"], "当前位置");
    assert_eq!(direct_payload["weather"]["temperature"], 18.6);
    assert_eq!(direct_payload["weather"]["unit"], "celsius");
    assert_eq!(geocode_hits.load(Ordering::SeqCst), 1);
    assert_eq!(forecast_hits.load(Ordering::SeqCst), 2);

    let not_found = call(
        &router,
        Method::POST,
        "/v1/assistant/weather",
        Some(json!({"location": "不存在"})),
        false,
        &[],
    )
    .await;
    assert_eq!(not_found.status, StatusCode::NOT_FOUND);
    let not_found_payload = not_found.json();
    assert_eq!(not_found_payload["ok"], false);
    assert_eq!(not_found_payload["code"], "not_found");
    assert!(not_found_payload["message"].is_string());
    assert_eq!(geocode_hits.load(Ordering::SeqCst), 2);
    assert_eq!(forecast_hits.load(Ordering::SeqCst), 2);

    forecast_status.store(503, Ordering::SeqCst);
    let http_error = call(
        &router,
        Method::POST,
        "/v1/assistant/weather",
        Some(json!({"location": "上海市"})),
        false,
        &[],
    )
    .await;
    assert_eq!(http_error.status, StatusCode::BAD_GATEWAY);
    let error_payload = http_error.json();
    assert_eq!(error_payload["ok"], false);
    assert_eq!(error_payload["code"], "http_error");
    assert!(error_payload["message"].is_string());

    assert!(state.store.get_setting("assistant.settings.v1").is_none());
    assert!(state.store.get_setting("assistant.todos.v1").is_none());
    assert!(!dir.join("assistant.json").exists());

    server.abort();
    drop(router);
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}
