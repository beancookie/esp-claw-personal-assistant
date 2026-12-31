//! `/v1/audio/speech` validation, preparation and synthesis orchestration.

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::FutureExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::{
    self, AudioFormat, ENGINE_EDGE, ENGINE_MILI, LEGACY_KOKORO_DEFAULT_VOICE, LEGACY_VOICE_ALIASES,
    RuntimeSettings,
};
use crate::state::AppState;
use crate::storage::disk_cache::disk_cache_key;
use crate::storage::segment_cache::{SegmentSynth, segment_cache_key};
use crate::storage::store::LabelProfile;
use crate::tts::edge::{SynthError, SynthParams};
use crate::tts::text::{self, SummaryStrategy};

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct SpeechRequest {
    #[allow(dead_code)]
    pub model: Option<String>,
    pub input: Option<String>,
    pub voice: Option<String>,
    pub engine: Option<String>,
    pub response_format: Option<String>,
    pub speed: Option<f64>,
    pub label: Option<String>,
    pub max_chars: Option<i64>,
    pub segment: Option<i64>,
    pub summary_strategy: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PreparedSpeech {
    pub engine: String,
    pub voice: String,
    pub audio_format: AudioFormat,
    pub speed: f64,
    pub pitch_hz: i32,
    pub volume_percent: i32,
    pub max_chars: u32,
    pub raw_input: String,
    pub raw_label: String,
    pub spoken_text: String,
    pub synth_text: String,
    pub segments: Option<Vec<String>>,
    pub segment_index: Option<usize>,
    pub summary_strategy: String,
    pub preset: String,
    pub priority: String,
    pub interrupt_policy: String,
}

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub detail: String,
}

impl ApiError {
    pub fn new(status: u16, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
        }
    }

    pub fn bad_request(detail: impl Into<String>) -> Self {
        Self::new(400, detail)
    }
}

impl From<SynthError> for ApiError {
    fn from(error: SynthError) -> Self {
        Self::new(error.status(), error.detail())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, axum::Json(json!({ "detail": self.detail }))).into_response()
    }
}

fn resolve_engine(requested: Option<&str>, default_engine: &str) -> Result<String, ApiError> {
    let raw = requested.unwrap_or("").trim();
    if raw.is_empty() {
        return Ok(config::normalize_engine(default_engine)
            .unwrap_or(config::DEFAULT_ENGINE)
            .to_string());
    }
    config::normalize_engine(raw)
        .map(str::to_string)
        .ok_or_else(|| {
            ApiError::bad_request(format!(
                "engine must be one of: {}",
                config::AVAILABLE_ENGINES.join(", ")
            ))
        })
}

fn engine_default_voice(engine: &str, settings: &RuntimeSettings) -> String {
    if engine == ENGINE_MILI {
        settings.mili_default_voice.clone()
    } else {
        settings.default_voice.clone()
    }
}

fn engine_default_speed(engine: &str, settings: &RuntimeSettings) -> f64 {
    if engine == ENGINE_MILI {
        settings.mili_default_speed
    } else {
        settings.edge_default_speed
    }
}

fn resolve_voice(requested: Option<&str>, engine: &str, settings: &RuntimeSettings) -> String {
    let default_voice = engine_default_voice(engine, settings);
    let raw_voice = requested.unwrap_or("").trim();
    let mut voice_name = if raw_voice.is_empty() {
        default_voice.clone()
    } else {
        raw_voice.to_string()
    };
    if LEGACY_VOICE_ALIASES.contains(&voice_name.as_str()) {
        voice_name = default_voice;
    } else if voice_name == LEGACY_KOKORO_DEFAULT_VOICE {
        crate::platform::logging::log(
            "INFO",
            &format!(
                "replacing Kokoro default voice {voice_name} with {engine} default {default_voice}"
            ),
        );
        voice_name = default_voice;
    } else if engine == ENGINE_MILI
        && let Some(canonical) = crate::tts::mili::canonical_voice_name(&voice_name)
    {
        voice_name = canonical.to_string();
    }
    voice_name
}

fn select_profile<'a>(profiles: &'a [LabelProfile], label: &str) -> Option<&'a LabelProfile> {
    profiles
        .iter()
        .filter(|profile| profile.matches(label))
        .min_by_key(|profile| profile.match_rank())
}

fn parse_strategy(value: &str) -> Option<SummaryStrategy> {
    SummaryStrategy::parse(value)
}

#[derive(Debug, Clone, Serialize)]
pub struct EffectiveProfile {
    pub preset: String,
    pub matched: bool,
    pub priority: String,
    pub interrupt_policy: String,
    pub engine: String,
    pub voice: String,
    pub speed: f64,
    pub max_chars: u32,
    pub summary_strategy: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct ResolveRequest {
    pub label: Option<String>,
    pub engine: Option<String>,
    pub voice: Option<String>,
    pub speed: Option<f64>,
    pub max_chars: Option<i64>,
    pub summary_strategy: Option<String>,
}

/// Resolve explicit request overrides + matching label profile + defaults
/// without synthesizing audio. Shared by `/v1/audio/resolve`, `prepare` and
/// the admin profile preview.
pub fn resolve_effective(
    request: &ResolveRequest,
    settings: &RuntimeSettings,
    profiles: &[LabelProfile],
) -> Result<EffectiveProfile, ApiError> {
    let label = request.label.as_deref().unwrap_or("");
    if label.len() > config::MAX_LABEL_BYTES {
        return Err(ApiError::bad_request(format!(
            "label exceeds {} UTF-8 bytes",
            config::MAX_LABEL_BYTES
        )));
    }
    let profile = select_profile(profiles, label);
    let engine = resolve_engine(request.engine.as_deref(), &settings.default_engine)?;

    let explicit_voice = request
        .voice
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let profile_voice = profile
        .map(|item| item.voice.trim())
        .filter(|value| !value.is_empty());
    let voice = resolve_voice(explicit_voice.or(profile_voice), &engine, settings);

    let speed = match request.speed {
        Some(value) => {
            if !value.is_finite() || !(config::MIN_SPEED..=config::MAX_SPEED).contains(&value) {
                return Err(ApiError::bad_request(format!(
                    "speed must be {:.1}..{:.1}",
                    config::MIN_SPEED,
                    config::MAX_SPEED
                )));
            }
            value
        }
        None => profile
            .and_then(|item| item.speed)
            .filter(|value| {
                value.is_finite() && (config::MIN_SPEED..=config::MAX_SPEED).contains(value)
            })
            .unwrap_or_else(|| engine_default_speed(&engine, settings)),
    };

    let max_chars = match request.max_chars {
        Some(value) => {
            if value < i64::from(config::MIN_MAX_CHARS) || value > i64::from(config::MAX_MAX_CHARS)
            {
                return Err(ApiError::bad_request(format!(
                    "max_chars must be {}..{}",
                    config::MIN_MAX_CHARS,
                    config::MAX_MAX_CHARS
                )));
            }
            value as u32
        }
        None => profile
            .and_then(|item| item.max_chars)
            .filter(|value| *value >= config::MIN_MAX_CHARS && *value <= config::MAX_MAX_CHARS)
            .unwrap_or(settings.default_max_chars),
    };

    let explicit_strategy = request
        .summary_strategy
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let strategy = if let Some(value) = explicit_strategy {
        parse_strategy(value).ok_or_else(|| {
            ApiError::bad_request(
                "summary_strategy must be one of: truncate, head_tail, first_key, items, auto",
            )
        })?
    } else {
        profile
            .map(|item| item.summary_strategy.trim())
            .filter(|value| !value.is_empty())
            .and_then(parse_strategy)
            .or_else(|| parse_strategy(&settings.default_summary_strategy))
            .unwrap_or(SummaryStrategy::Truncate)
    };

    let priority = match profile.map(|item| item.priority.trim()).unwrap_or("") {
        "high" => "high",
        _ => "normal",
    };
    let interrupt_policy = match profile
        .map(|item| item.interrupt_policy.trim())
        .unwrap_or("")
    {
        "queue" => "queue",
        "drop" => "drop",
        _ => "interrupt",
    };

    Ok(EffectiveProfile {
        preset: profile.map(|item| item.name.clone()).unwrap_or_default(),
        matched: profile.is_some(),
        priority: priority.to_string(),
        interrupt_policy: interrupt_policy.to_string(),
        engine,
        voice,
        speed,
        max_chars,
        summary_strategy: strategy.as_str().to_string(),
    })
}

/// Validate and prepare a speech request, matching the legacy Python order of
/// checks and error messages. Defaults to no label profiles.
pub fn prepare(
    request: &SpeechRequest,
    settings: &RuntimeSettings,
) -> Result<PreparedSpeech, ApiError> {
    prepare_with_profiles(request, settings, &[])
}

/// Validate and prepare a speech request using optional label profiles.
pub fn prepare_with_profiles(
    request: &SpeechRequest,
    settings: &RuntimeSettings,
    profiles: &[LabelProfile],
) -> Result<PreparedSpeech, ApiError> {
    let raw_input = match request.input.as_deref() {
        Some(value) if !value.is_empty() => value,
        _ => return Err(ApiError::bad_request("input must be a non-empty string")),
    };
    if raw_input.len() > config::MAX_RAW_INPUT_BYTES {
        return Err(ApiError::bad_request(format!(
            "input exceeds {} UTF-8 bytes",
            config::MAX_RAW_INPUT_BYTES
        )));
    }
    let raw_label = request.label.as_deref().unwrap_or("");
    if raw_label.len() > config::MAX_LABEL_BYTES {
        return Err(ApiError::bad_request(format!(
            "label exceeds {} UTF-8 bytes",
            config::MAX_LABEL_BYTES
        )));
    }

    let engine = resolve_engine(request.engine.as_deref(), &settings.default_engine)?;

    let raw_format = request.response_format.as_deref().unwrap_or("").trim();
    let format_name = if raw_format.is_empty() {
        config::normalize_response_format(&settings.default_response_format)
            .unwrap_or(config::DEFAULT_RESPONSE_FORMAT)
            .to_string()
    } else {
        raw_format.to_lowercase()
    };
    let audio_format = AudioFormat::parse(&format_name)
        .ok_or_else(|| ApiError::bad_request("response_format must be mp3 or wav"))?;

    let override_request = ResolveRequest {
        label: Some(raw_label.to_string()),
        engine: Some(engine),
        voice: request.voice.clone(),
        speed: request.speed,
        max_chars: request.max_chars,
        summary_strategy: request.summary_strategy.clone(),
    };
    let effective = resolve_effective(&override_request, settings, profiles)?;
    let engine = effective.engine;
    let voice = effective.voice;
    let speed = effective.speed;
    let (pitch_hz, volume_percent) = if engine == ENGINE_EDGE {
        (settings.edge_pitch_hz, settings.edge_volume_percent)
    } else {
        (0, 0)
    };
    let max_chars = effective.max_chars;
    let strategy =
        SummaryStrategy::parse(&effective.summary_strategy).unwrap_or(SummaryStrategy::Truncate);

    let spoken_text = text::build_spoken_text_with(raw_input, Some(raw_label), max_chars, strategy);
    if spoken_text.is_empty() {
        return Err(ApiError::bad_request("input has no speakable text"));
    }

    let mut segments = None;
    let mut segment_index = None;
    let mut synth_text = spoken_text.clone();
    if let Some(index) = request.segment {
        if index < 0 {
            return Err(ApiError::bad_request(
                "segment must be a non-negative integer",
            ));
        }
        let split = text::split_spoken_segments_with(
            &spoken_text,
            settings.first_segment_chars as usize,
            settings.segment_chars as usize,
        );
        if index as usize >= split.len() {
            return Err(ApiError::bad_request(format!(
                "segment must be 0..{}",
                split.len().saturating_sub(1)
            )));
        }
        let index = index as usize;
        synth_text = split[index].clone();
        segments = Some(split);
        segment_index = Some(index);
    }

    Ok(PreparedSpeech {
        engine,
        voice,
        audio_format,
        speed,
        pitch_hz,
        volume_percent,
        max_chars,
        raw_input: raw_input.to_string(),
        raw_label: raw_label.to_string(),
        spoken_text,
        synth_text,
        segments,
        segment_index,
        summary_strategy: strategy.as_str().to_string(),
        preset: effective.preset,
        priority: effective.priority,
        interrupt_policy: effective.interrupt_policy,
    })
}

#[derive(Debug, Clone)]
pub struct SynthesisOutcome {
    pub bytes: Bytes,
    pub cache_hit: bool,
}

/// Synthesize a prepared request: unsegmented calls Edge directly; segmented
/// requests go through the memory/disk cache and prefetch scheduler.
pub async fn synthesize(
    state: &AppState,
    prepared: &PreparedSpeech,
) -> Result<SynthesisOutcome, SynthError> {
    let format_name = prepared.audio_format.as_str();
    let params = SynthParams {
        speed: prepared.speed,
        pitch_hz: prepared.pitch_hz,
        volume_percent: prepared.volume_percent,
    };
    if let Some(segments) = &prepared.segments {
        let index = prepared.segment_index.ok_or_else(|| {
            SynthError::Edge("segmented synthesis requires a segment index".into())
        })?;
        let key = segment_cache_key(
            segments,
            &prepared.engine,
            &prepared.voice,
            params,
            format_name,
        );
        let segment_count = segments.len();
        let owned_segments = segments.clone();
        let router = state.synthesis_router();
        let disk_cache = Arc::clone(&state.disk_cache);
        let voice = prepared.voice.clone();
        let engine_name = prepared.engine.clone();
        let format = prepared.audio_format;
        let requested_index = index;
        let disk_hit = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let disk_hit_flag = Arc::clone(&disk_hit);
        let synth: SegmentSynth = Arc::new(move |segment_index: usize| {
            let text = owned_segments[segment_index].clone();
            let router = router.clone();
            let disk_cache = Arc::clone(&disk_cache);
            let voice = voice.clone();
            let engine_name = engine_name.clone();
            let disk_hit_flag = Arc::clone(&disk_hit_flag);
            async move {
                let disk_key = disk_cache_key(&text, &engine_name, &voice, params, format.as_str());
                if let Some(bytes) = disk_cache.get(&disk_key).await {
                    if segment_index == requested_index {
                        disk_hit_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    return Ok(bytes);
                }
                let result = router
                    .synth(&engine_name, &text, &voice, params, format)
                    .await;
                if let Ok(bytes) = &result
                    && !bytes.is_empty()
                {
                    disk_cache.put(disk_key, bytes.clone()).await;
                }
                result
            }
            .boxed()
        });
        let (result, memory_hit) = state
            .cache
            .get_with_hit(&key, segment_count, index, synth)
            .await;
        let bytes = result?;
        Ok(SynthesisOutcome {
            bytes,
            cache_hit: memory_hit || disk_hit.load(std::sync::atomic::Ordering::Relaxed),
        })
    } else {
        let disk_key = disk_cache_key(
            &prepared.synth_text,
            &prepared.engine,
            &prepared.voice,
            params,
            format_name,
        );
        if let Some(bytes) = state.disk_cache.get(&disk_key).await {
            return Ok(SynthesisOutcome {
                bytes,
                cache_hit: true,
            });
        }
        let bytes = state
            .synthesis_router()
            .synth(
                &prepared.engine,
                &prepared.synth_text,
                &prepared.voice,
                params,
                prepared.audio_format,
            )
            .await?;
        if !bytes.is_empty() {
            state.disk_cache.put(disk_key, bytes.clone()).await;
        }
        Ok(SynthesisOutcome {
            bytes,
            cache_hit: false,
        })
    }
}

/// `/health` payload, preserving the legacy keys while reporting the active
/// logical engine and per-engine defaults.
pub fn health_payload(settings: &RuntimeSettings) -> Value {
    let default_engine =
        config::normalize_engine(&settings.default_engine).unwrap_or(config::DEFAULT_ENGINE);
    let default_voice = if default_engine == ENGINE_MILI {
        settings.mili_default_voice.clone()
    } else {
        settings.default_voice.clone()
    };
    let (model, voices) = if default_engine == ENGINE_MILI {
        ("mili-tts", json!(config::MILI_VOICES))
    } else {
        ("edge-tts", json!([settings.default_voice]))
    };
    json!({
        "status": "ok",
        "engine": default_engine,
        "model": model,
        "default_voice": default_voice,
        "voices": voices,
        "sample_rate": config::EDGE_SAMPLE_RATE,
        "formats": ["mp3", "wav"],
        "default_max_chars": settings.default_max_chars,
        "default_engine": default_engine,
        "available_engines": config::AVAILABLE_ENGINES,
        "engine_defaults": {
            ENGINE_MILI: settings.mili_default_voice,
            ENGINE_EDGE: settings.default_voice,
        },
    })
}

/// Default max chars used by the admin test form (kept here for reuse).
pub fn default_test_max_chars(settings: &RuntimeSettings) -> u32 {
    settings.default_max_chars
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> RuntimeSettings {
        let mut settings = RuntimeSettings::defaults_from_env().normalized();
        settings.default_engine = "edge".into();
        settings.default_voice = "zh-CN-XiaoxiaoNeural".into();
        settings.default_max_chars = 300;
        settings.first_segment_chars = 30;
        settings.segment_chars = 55;
        settings
    }

    fn request(input: &str) -> SpeechRequest {
        SpeechRequest {
            input: Some(input.to_string()),
            ..SpeechRequest::default()
        }
    }

    #[test]
    fn validates_input_and_limits_in_legacy_order() {
        let settings = settings();
        let err = prepare(&SpeechRequest::default(), &settings).unwrap_err();
        assert_eq!(err.status, 400);
        assert!(err.detail.contains("input"));

        let too_long = "a".repeat(config::MAX_RAW_INPUT_BYTES + 1);
        let err = prepare(&request(&too_long), &settings).unwrap_err();
        assert_eq!(err.detail, "input exceeds 32768 UTF-8 bytes");

        let mut req = request("hello");
        req.label = Some("x".repeat(config::MAX_LABEL_BYTES + 1));
        assert_eq!(
            prepare(&req, &settings).unwrap_err().detail,
            "label exceeds 1024 UTF-8 bytes"
        );

        let mut req = request("hello");
        req.engine = Some("kokoro".into());
        assert_eq!(
            prepare(&req, &settings).unwrap_err().detail,
            "engine must be one of: mili, edge"
        );

        let mut req = request("hello");
        req.response_format = Some("ogg".into());
        assert_eq!(
            prepare(&req, &settings).unwrap_err().detail,
            "response_format must be mp3 or wav"
        );

        let mut req = request("hello");
        req.speed = Some(2.5);
        assert_eq!(
            prepare(&req, &settings).unwrap_err().detail,
            "speed must be 0.5..2.0"
        );

        let mut req = request("hello");
        req.max_chars = Some(10);
        assert_eq!(
            prepare(&req, &settings).unwrap_err().detail,
            "max_chars must be 20..2000"
        );
    }

    #[test]
    fn defaults_and_voice_aliases() {
        let settings = settings();
        let mut req = request("**你好**，世界");
        req.voice = Some("zf_001".into());
        let prepared = prepare(&req, &settings).unwrap();
        assert_eq!(prepared.engine, "edge");
        assert_eq!(prepared.voice, "zh-CN-XiaoxiaoNeural");
        assert_eq!(prepared.audio_format, AudioFormat::Wav);
        assert_eq!(prepared.speed, 1.0);
        assert_eq!(prepared.spoken_text, "你好，世界");
        assert!(prepared.segments.is_none());

        let mut req = request("你好");
        req.voice = Some("zh_CN-huayan-medium".into());
        let prepared = prepare(&req, &settings).unwrap();
        assert_eq!(prepared.voice, "zh-CN-XiaoxiaoNeural");

        let mut req = request("你好");
        req.response_format = Some(" MP3 ".into());
        let prepared = prepare(&req, &settings).unwrap();
        assert_eq!(prepared.audio_format, AudioFormat::Mp3);
    }

    #[test]
    fn engine_speech_defaults_apply_and_explicit_values_win() {
        let mut settings = settings();
        settings.mili_default_speed = 0.8;
        settings.edge_default_speed = 1.25;
        settings.edge_pitch_hz = -12;
        settings.edge_volume_percent = 15;
        settings.default_summary_strategy = "head_tail".into();
        settings.default_response_format = "mp3".into();

        let edge = prepare(&request("你好世界"), &settings).unwrap();
        assert_eq!(edge.engine, "edge");
        assert_eq!(edge.speed, 1.25);
        assert_eq!(edge.audio_format, AudioFormat::Mp3);
        assert_eq!(edge.summary_strategy, "head_tail");
        assert_eq!(edge.pitch_hz, -12);
        assert_eq!(edge.volume_percent, 15);

        let mut mili_req = request("你好世界");
        mili_req.engine = Some("mili".into());
        let mili = prepare(&mili_req, &settings).unwrap();
        assert_eq!(mili.engine, "mili");
        assert_eq!(mili.speed, 0.8);
        assert_eq!(mili.pitch_hz, 0);
        assert_eq!(mili.volume_percent, 0);

        let mut explicit = request("你好世界");
        explicit.speed = Some(1.5);
        explicit.response_format = Some("wav".into());
        explicit.summary_strategy = Some("items".into());
        let explicit = prepare(&explicit, &settings).unwrap();
        assert_eq!(explicit.speed, 1.5);
        assert_eq!(explicit.audio_format, AudioFormat::Wav);
        assert_eq!(explicit.summary_strategy, "items");
    }

    #[test]
    fn segment_validation_and_split() {
        let settings = settings();
        let long_text = "市场早报：今天的重点新闻包括多个板块的变化，投资者需要关注成交量与政策消息。科技板块表现活跃，消费板块走势平稳，能源板块小幅调整。分析师建议保持关注，并根据自身情况谨慎决策。";
        let mut req = request(long_text);
        req.segment = Some(0);
        let first = prepare(&req, &settings).unwrap();
        let segments = first.segments.clone().unwrap();
        assert!(segments.len() > 1);
        assert_eq!(first.synth_text, segments[0]);
        assert_eq!(first.segment_index, Some(0));

        let mut req = request(long_text);
        req.segment = Some(segments.len() as i64);
        assert_eq!(
            prepare(&req, &settings).unwrap_err().detail,
            format!("segment must be 0..{}", segments.len() - 1)
        );

        let mut req = request(long_text);
        req.segment = Some(-1);
        assert_eq!(
            prepare(&req, &settings).unwrap_err().detail,
            "segment must be a non-negative integer"
        );
    }
}
