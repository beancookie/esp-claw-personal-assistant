//! Native-Rust Mili TTS engine (Mandarin only).
//!
//! Uses the `zh_frontend` pure-Rust frontend, the optional `mili-yomi-zh`
//! neural polyphone/prosody model, and `chibi-tts` GGUF acoustic models. Models
//! live in `<data_dir>/models/mili/` (overridable via `MILI_MODEL_DIR`) and are
//! downloaded lazily from Hugging Face with fixed SHA-256 verification and
//! atomic writes. Output is encoded to WAV or MP3 entirely in Rust.

use std::alloc::{Layout, alloc, dealloc};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::Context;
use bytes::Bytes;
use chibi_tts::model::{Model as TtsModel, Options as TtsOptions};
use edge_tts_rust::{Voice, VoiceTag};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::config::{self, AudioFormat};
use crate::tts::audio;
use crate::tts::edge::{SynthError, SynthParams, TtsBackend};

const PAD: &str = "<pad>";
const BOS: &str = "<bos>";
const EOS: &str = "<eos>";
const SP: &str = "<sp>";
const UNK: &str = "<unk>";

const LAYOUT_JA_L1_1: &str = "ja-l1-1";
const LAYOUT_ZH_L1_1: &str = "zh-l1-1";
const DEVOICE_V2: &str = "devoice-v2";
const DEVOICE_NONE: &str = "none";

const HIGH: u8 = 2;
const FALL: u8 = 3;

const MODEL_BASE_URL: &str = "https://huggingface.co/kevinzhow/mili-tts/resolve/main";

#[derive(Clone, Copy)]
struct ModelSpec {
    file_name: &'static str,
    remote_path: &'static str,
    size: u64,
    sha256: &'static str,
}

const YOMI_MODEL: ModelSpec = ModelSpec {
    file_name: "mili-yomi-zh-q4_1.gguf",
    remote_path: "mili-yomi-zh/mili-yomi-zh-q4_1.gguf",
    size: 1_969_088,
    sha256: "7dc78a5d8e5f6b6b7859f724ca53c3cd6666f760fd0d9bf8d4330fc971e34476",
};

const VOICE_MODELS: &[(&str, ModelSpec)] = &[
    (
        "suqing",
        ModelSpec {
            file_name: "mili-tts-zh-suqing-q8_0.gguf",
            remote_path: "mili-tts-zh/mili-tts-zh-suqing-q8_0.gguf",
            size: 5_054_720,
            sha256: "4bb9cca9b5d9ebbce627920893adddd4f0a4cd34e7c550fa536871c3f342db2b",
        },
    ),
    (
        "linxi",
        ModelSpec {
            file_name: "mili-tts-zh-linxi-q8_0.gguf",
            remote_path: "mili-tts-zh/mili-tts-zh-linxi-q8_0.gguf",
            size: 5_054_688,
            sha256: "da0a7b9c4b30d4b363b5b02187fe316e71d80d660d1d8cbb46a58a53bbb7bc97",
        },
    ),
    (
        "luchuan",
        ModelSpec {
            file_name: "mili-tts-zh-luchuan-q8_0.gguf",
            remote_path: "mili-tts-zh/mili-tts-zh-luchuan-q8_0.gguf",
            size: 5_054_720,
            sha256: "52a472d3fd8bb9e5ace8933175054f165fe993551ee9b67573cf2f334b129ddc",
        },
    ),
];

fn voice_spec(voice: &str) -> Option<ModelSpec> {
    VOICE_MODELS
        .iter()
        .find(|(name, _)| *name == voice)
        .map(|(_, spec)| *spec)
}

/// Resolve a user-supplied Mili voice name to its canonical lowercase id.
pub fn canonical_voice_name(value: &str) -> Option<&'static str> {
    let lowered = value.trim().to_ascii_lowercase();
    VOICE_MODELS
        .iter()
        .find(|(name, _)| *name == lowered)
        .map(|(name, _)| *name)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// True when the text contains at least one CJK Han ideograph. Mili only
/// reads Mandarin, so text without Hanzi is routed to Edge.
pub fn contains_hanzi(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch as u32,
            0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xF900..=0xFAFF
                | 0x20000..=0x2EBEF
                | 0x2F800..=0x2FA1F
                | 0x30000..=0x323AF
        )
    })
}

struct AlignedBytes {
    ptr: NonNull<u8>,
    len: usize,
    layout: Layout,
}

// SAFETY: the allocation is exclusively owned and never mutated after construction.
unsafe impl Send for AlignedBytes {}
unsafe impl Sync for AlignedBytes {}

impl AlignedBytes {
    const ALIGN: usize = 32;

    fn from_slice(data: &[u8]) -> Result<Self, String> {
        let alloc_size = data.len().max(1);
        let layout = Layout::from_size_align(alloc_size, Self::ALIGN)
            .map_err(|error| format!("invalid allocation layout: {error}"))?;
        // SAFETY: layout has non-zero size.
        let raw = unsafe { alloc(layout) };
        let ptr = NonNull::new(raw)
            .ok_or_else(|| format!("out of memory allocating {alloc_size} bytes"))?;
        if !data.is_empty() {
            // SAFETY: `ptr` points to `alloc_size >= data.len()` writable bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.as_ptr(), data.len());
            }
        }
        Ok(Self {
            ptr,
            len: data.len(),
            layout,
        })
    }

    /// SAFETY: the returned slice borrows this owned buffer and callers must
    /// not outlive it.
    unsafe fn as_static_slice(&self) -> &'static [u8] {
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for AlignedBytes {
    fn drop(&mut self) {
        // SAFETY: matches the allocation from `from_slice`.
        unsafe {
            dealloc(self.ptr.as_ptr(), self.layout);
        }
    }
}

// ---- Layer-1 frontend (ported from upstream chibi/rust/src/frontend.rs) ----

fn is_ja_punctuation(s: &str) -> bool {
    matches!(s, "_" | "?" | "!")
}

fn is_zh_non_phone(s: &str) -> bool {
    matches!(s, "#1" | "#2" | "," | "." | "?" | "!" | "—" | "…")
}

fn is_punctuation(s: &str) -> bool {
    is_ja_punctuation(s)
}

fn is_final(s: &str) -> bool {
    matches!(s, "_" | "?" | "!" | "<eos>")
}

fn is_mora_end(s: &str) -> bool {
    matches!(
        s,
        "a" | "i" | "u" | "e" | "o" | "A" | "I" | "U" | "E" | "O" | "N" | "cl"
    )
}

fn is_voiceless_onset(s: &str) -> bool {
    matches!(
        s,
        "k" | "s"
            | "t"
            | "h"
            | "p"
            | "f"
            | "sh"
            | "ch"
            | "ts"
            | "ky"
            | "hy"
            | "py"
            | "fy"
            | "ty"
            | "kw"
    )
}

fn is_fricative(s: &str) -> bool {
    matches!(s, "s" | "sh" | "h" | "f" | "hy" | "fy")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ModelInput {
    #[allow(dead_code)]
    symbols: Vec<String>,
    ids: Vec<usize>,
    stress: Vec<usize>,
    #[allow(dead_code)]
    unknown: Vec<String>,
}

struct Frontend {
    id_map: HashMap<String, usize>,
    phones: HashSet<String>,
    unk_id: usize,
    layout: String,
    devoice_rule: String,
}

impl Frontend {
    fn for_layout(symbols: &[String], layout: &str, devoice_rule: &str) -> Result<Self, String> {
        if !matches!(devoice_rule, DEVOICE_V2 | DEVOICE_NONE) {
            return Err(format!(
                "unsupported devoice rule '{devoice_rule}'; expected '{DEVOICE_V2}' or '{DEVOICE_NONE}'"
            ));
        }
        let id_map: HashMap<String, usize> = symbols
            .iter()
            .enumerate()
            .map(|(idx, sym)| (sym.clone(), idx))
            .collect();
        let unk_id = *id_map
            .get(UNK)
            .ok_or_else(|| format!("model symbol inventory lacks {UNK}"))?;
        let phones = symbols
            .iter()
            .filter(|s| {
                let sym = s.as_str();
                if matches!(sym, PAD | BOS | EOS | SP | UNK) {
                    return false;
                }
                match layout {
                    LAYOUT_ZH_L1_1 => !is_zh_non_phone(sym),
                    _ => !is_ja_punctuation(sym),
                }
            })
            .cloned()
            .collect();
        Ok(Self {
            id_map,
            phones,
            unk_id,
            layout: layout.to_owned(),
            devoice_rule: devoice_rule.to_owned(),
        })
    }

    fn layer1_input(
        &self,
        layer_symbols: &[String],
        pitch: &[u8],
        pitch_values: usize,
    ) -> Result<Option<ModelInput>, String> {
        if layer_symbols.len() != pitch.len() {
            return Err(format!(
                "layer 1 needs as many pitch values as symbols; got {} symbols and {} pitch values",
                layer_symbols.len(),
                pitch.len()
            ));
        }
        if layer_symbols.is_empty() {
            return Ok(None);
        }
        if layer_symbols.first().map(String::as_str) != Some(BOS)
            || layer_symbols.last().map(String::as_str) != Some(EOS)
        {
            return Err("layer 1 must start with <bos> and end with <eos>".into());
        }
        if pitch_values == 0 {
            return Err("model pitch_values must be positive".into());
        }

        let is_ja = self.layout == LAYOUT_JA_L1_1;
        if is_ja {
            if let Some(&wrong) = pitch.iter().find(|&&v| v > FALL) {
                return Err(format!(
                    "layer 1 has pitch value {wrong}; expected 0, 1, 2 or 3"
                ));
            }
        } else if let Some(&wrong) = pitch.iter().find(|&&v| (v as usize) >= pitch_values) {
            return Err(format!(
                "layer 1 has pitch value {wrong}; expected 0..{}",
                pitch_values - 1
            ));
        }

        let mut unknown = Vec::new();
        let mut named = Vec::with_capacity(layer_symbols.len());
        let mut has_pronounceable = false;
        for sym in layer_symbols {
            if self.id_map.contains_key(sym) {
                if self.phones.contains(sym) || sym == UNK {
                    has_pronounceable = true;
                }
                named.push(sym.clone());
            } else {
                unknown.push(sym.clone());
                has_pronounceable = true;
                named.push(UNK.to_string());
            }
        }
        if !has_pronounceable {
            return Ok(None);
        }

        let devoiced = if self.devoice_rule == DEVOICE_V2 {
            self.devoice(&named, pitch)
        } else {
            named
        };
        let stress: Vec<usize> = if is_ja && pitch_values != 4 {
            pitch
                .iter()
                .map(|&p| if p == FALL { HIGH as usize } else { p as usize })
                .collect()
        } else {
            pitch.iter().map(|&p| p as usize).collect()
        };
        let ids: Vec<usize> = devoiced
            .iter()
            .map(|s| self.id_map.get(s).copied().unwrap_or(self.unk_id))
            .collect();

        Ok(Some(ModelInput {
            symbols: devoiced,
            ids,
            stress,
            unknown,
        }))
    }

    /// Rule `devoice-v2` ported line-for-line from the upstream frontend.
    fn devoice(&self, symbols: &[String], stress: &[u8]) -> Vec<String> {
        struct Mora<'a> {
            onset: Vec<&'a str>,
            end: usize,
            pitch: u8,
            after: &'a str,
        }

        let mut morae: Vec<Mora<'_>> = Vec::new();
        let mut onset: Vec<&str> = Vec::new();
        for (i, sym) in symbols.iter().enumerate() {
            let s = sym.as_str();
            if s == SP || s == EOS || is_punctuation(s) {
                if let Some(last) = morae.last_mut()
                    && (last.after.is_empty() || last.after == SP)
                {
                    last.after = s;
                }
                continue;
            }
            if is_mora_end(s) {
                morae.push(Mora {
                    onset: std::mem::take(&mut onset),
                    end: i,
                    pitch: stress[i],
                    after: "",
                });
            } else if self.phones.contains(s) {
                onset.push(s);
            }
        }

        let mut out = symbols.to_vec();
        let mut done = vec![false; morae.len()];

        let candidate = |m: &Mora<'_>, out: &[String]| -> bool {
            let vowel = out[m.end].as_str();
            (vowel == "i" || vowel == "u") && m.onset.last().is_some_and(|&o| is_voiceless_onset(o))
        };

        let can_go = |k: usize, out: &[String]| -> bool {
            let m = &morae[k];
            if is_final(m.after) || k + 1 == morae.len() {
                return m.onset.last().copied() == Some("s") && out[m.end] == "u";
            }
            let next = &morae[k + 1];
            m.pitch != FALL
                && symbols[next.end] != "cl"
                && next.onset.first().is_some_and(|&o| is_voiceless_onset(o))
        };

        let mut k = 0;
        while k < morae.len() {
            if !candidate(&morae[k], &out) || (k > 0 && done[k - 1]) || !can_go(k, &out) {
                k += 1;
                continue;
            }
            if k + 1 < morae.len() {
                let next = &morae[k + 1];
                if !is_final(morae[k].after)
                    && next.onset.first().is_some_and(|&o| is_fricative(o))
                    && candidate(next, &out)
                    && can_go(k + 1, &out)
                {
                    done[k + 1] = true;
                    k += 2;
                    continue;
                }
            }
            done[k] = true;
            k += 1;
        }

        for (j, m) in morae.iter().enumerate() {
            if done[j] {
                out[m.end] = out[m.end].to_ascii_uppercase();
            }
        }
        out
    }
}

/// Gives every symbol of a word the word's whole span.
fn span_whole_words(symbols: &[String], spans: &mut [Option<zh_frontend::TextSpan>]) {
    let is_word = |i: usize, spans: &[Option<zh_frontend::TextSpan>]| {
        spans[i].is_some() && !matches!(symbols[i].as_str(), "," | "." | "?" | "!" | "—" | "…")
    };
    let mut start = 0;
    while start < spans.len() {
        let mut end = start;
        while end < spans.len() && is_word(end, spans) {
            end += 1;
        }
        if let Some(word) = spans[start..end]
            .iter()
            .flatten()
            .copied()
            .reduce(zh_frontend::TextSpan::merge)
        {
            spans[start..end].fill(Some(word));
        }
        start = end + 1;
    }
}

fn split_sentence_slice_in_half(
    slice: &zh_frontend::splitter::SentenceSlice,
) -> Option<(
    zh_frontend::splitter::SentenceSlice,
    zh_frontend::splitter::SentenceSlice,
)> {
    let chars: Vec<char> = slice.text.chars().collect();
    if chars.len() < 2 {
        return None;
    }

    let mut utf16_prefix = Vec::with_capacity(chars.len() + 1);
    let mut u16_acc = slice.span.utf16_start;
    utf16_prefix.push(u16_acc);
    for &ch in &chars {
        u16_acc += ch.len_utf16();
        utf16_prefix.push(u16_acc);
    }

    let make_sub = |start: usize, end: usize| -> Option<zh_frontend::splitter::SentenceSlice> {
        let mut s = start;
        let mut e = end;
        while s < e && chars[s].is_whitespace() {
            s += 1;
        }
        while e > s && chars[e - 1].is_whitespace() {
            e -= 1;
        }
        if s == e {
            return None;
        }
        Some(zh_frontend::splitter::SentenceSlice {
            text: chars[s..e].iter().collect(),
            span: zh_frontend::TextSpan {
                char_start: slice.span.char_start + s,
                char_end: slice.span.char_start + e,
                utf16_start: utf16_prefix[s],
                utf16_end: utf16_prefix[e],
            },
        })
    };

    let mid = chars.len() / 2;
    let left = make_sub(0, mid)?;
    let right = make_sub(mid, chars.len())?;
    Some((left, right))
}

// ---- Loaded models and orchestration ----

struct SharedFrontend {
    zh: zh_frontend::ZhFrontend,
    yomi: zh_frontend::MiliYomiZh,
}

struct LoadedVoice {
    model: ManuallyDrop<TtsModel<'static>>,
    _bytes: AlignedBytes,
    frontend: Frontend,
    voices_csv: String,
    voice_names: Vec<String>,
    sample_rate: u32,
    max_tokens: usize,
    pitch_values: usize,
}

impl Drop for LoadedVoice {
    fn drop(&mut self) {
        // SAFETY: `model` borrows `_bytes`; drop it before the buffer is freed.
        unsafe {
            ManuallyDrop::drop(&mut self.model);
        }
    }
}

impl LoadedVoice {
    fn from_bytes(data: &[u8], label: &str) -> Result<Self, String> {
        let bytes = AlignedBytes::from_slice(data)?;
        // SAFETY: `bytes` is owned by the returned struct and outlives `model`.
        let slice = unsafe { bytes.as_static_slice() };
        let gguf = chibi_core::gguf::read(slice)
            .map_err(|error| format!("invalid TTS GGUF {label}: {error}"))?;
        let model = TtsModel::new(&gguf)
            .map_err(|error| format!("failed to load Mili TTS model {label}: {error}"))?;
        if model.config.input_layout != LAYOUT_ZH_L1_1 {
            return Err(format!(
                "expected zh-l1-1 model for Mandarin synthesis, got '{}'",
                model.config.input_layout
            ));
        }
        let frontend = Frontend::for_layout(
            &model.config.symbols,
            &model.config.input_layout,
            &model.config.input_devoice,
        )?;
        let sample_rate = model.config.sample_rate.round() as u32;
        if sample_rate == 0 {
            return Err("Mili model sample rate must be positive".into());
        }
        let voices_csv = model.config.voices.join(",");
        let voice_names = model.config.voices.clone();
        let max_tokens = model.config.max_tokens;
        let pitch_values = model.config.pitch_values;
        Ok(Self {
            model: ManuallyDrop::new(model),
            _bytes: bytes,
            frontend,
            voices_csv,
            voice_names,
            sample_rate,
            max_tokens,
            pitch_values,
        })
    }

    fn resolve_options(
        &self,
        voice_name: &str,
        speed: f64,
        pitch_shift: f32,
        seed: u32,
    ) -> Result<TtsOptions, String> {
        if !speed.is_finite() || !(0.25..=4.0).contains(&speed) {
            return Err(format!(
                "speed {speed} must be finite and between 0.25 and 4.0"
            ));
        }
        if !pitch_shift.is_finite() {
            return Err("pitch_shift must be finite".into());
        }
        let voice = match voice_name.trim() {
            "" => 0,
            name => self
                .voice_names
                .iter()
                .position(|voice| voice == name)
                .ok_or_else(|| {
                    format!("no voice '{name}'; available voices: {}", self.voices_csv)
                })?,
        };
        Ok(TtsOptions {
            voice,
            speed: speed as f32,
            pitch_shift,
            pitch_range: 1.0,
            seed,
        })
    }
}

fn collect_mandarin_utterances(
    frontend: &SharedFrontend,
    voice: &LoadedVoice,
    slice: &zh_frontend::splitter::SentenceSlice,
    out: &mut Vec<ModelInput>,
) -> Result<(), String> {
    let mut fo = frontend
        .zh
        .to_zh_l1_with_spans_and_neural(&slice.text, &frontend.yomi);
    if fo.symbols.is_empty() {
        return Ok(());
    }

    let token_limit = voice.max_tokens.saturating_sub(12);
    if fo.symbols.len() > token_limit {
        let Some((left, right)) = split_sentence_slice_in_half(slice) else {
            return Err(format!(
                "Mandarin utterance exceeds max_tokens ({}) and cannot be split: {}",
                voice.max_tokens, slice.text
            ));
        };
        collect_mandarin_utterances(frontend, voice, &left, out)?;
        collect_mandarin_utterances(frontend, voice, &right, out)?;
        return Ok(());
    }

    fo.offset_spans(slice.span.char_start, slice.span.utf16_start);
    span_whole_words(&fo.symbols, &mut fo.symbol_spans);
    let Some(input) = voice
        .frontend
        .layer1_input(&fo.symbols, &fo.tones, voice.pitch_values)?
    else {
        return Ok(());
    };
    out.push(input);
    Ok(())
}

fn validate_mili_audio(samples: &[f32]) -> Result<(), String> {
    let mut peak = 0f32;
    for &sample in samples {
        if !sample.is_finite() {
            return Err("synthesized audio contained a non-finite sample".into());
        }
        peak = peak.max(sample.abs());
    }
    if peak <= config::SILENCE_PEAK {
        return Err("synthesized audio is silent".into());
    }
    Ok(())
}

fn synthesize_loaded(
    frontend: &SharedFrontend,
    voice: &LoadedVoice,
    text: &str,
    voice_name: &str,
    speed: f64,
    format: AudioFormat,
) -> Result<Vec<u8>, String> {
    let options = voice.resolve_options(voice_name, speed, 0.0, 0)?;

    let mut utterances = Vec::new();
    for slice in frontend.zh.split_sentences_with_spans(text, 60) {
        collect_mandarin_utterances(frontend, voice, &slice, &mut utterances)?;
    }
    if utterances.is_empty() {
        return Err("input contains no speakable Mandarin text".into());
    }

    let mut audio = Vec::new();
    for input in utterances {
        let out = voice
            .model
            .synthesize::<String>(&input.ids, &input.stress, &options, None, None, Ok)
            .map_err(|error| format!("Mili synthesis failed: {error}"))?;
        if out.audio.iter().any(|sample| !sample.is_finite()) {
            return Err("synthesized audio contained a non-finite sample".into());
        }
        audio.extend_from_slice(&out.audio);
    }

    audio::limit_peak(&mut audio)?;
    let sample_rate = voice.sample_rate;
    if sample_rate != config::EDGE_SAMPLE_RATE {
        audio = audio::resample_linear(&audio, sample_rate, config::EDGE_SAMPLE_RATE);
    }
    validate_mili_audio(&audio)?;

    match format {
        AudioFormat::Wav => audio::encode_pcm16_mono_wav(&audio, config::EDGE_SAMPLE_RATE),
        AudioFormat::Mp3 => audio::encode_mp3_mono(&audio, config::EDGE_SAMPLE_RATE),
    }
}

#[derive(Debug, Clone)]
pub enum MiliError {
    InvalidVoice(String),
    Failed(String),
}

pub struct MiliEngine {
    model_dir: PathBuf,
    base_url: String,
    client: reqwest::Client,
    semaphore: RwLock<Arc<Semaphore>>,
    frontend: tokio::sync::Mutex<Option<Arc<SharedFrontend>>>,
    voices: tokio::sync::Mutex<HashMap<String, Arc<LoadedVoice>>>,
    download_lock: tokio::sync::Mutex<()>,
}

impl MiliEngine {
    pub fn new(data_dir: &Path, concurrency: u32) -> anyhow::Result<Self> {
        Self::with_model_dir(config::mili_model_dir(data_dir), concurrency)
    }

    pub fn with_model_dir(model_dir: PathBuf, concurrency: u32) -> anyhow::Result<Self> {
        Self::with_options(model_dir, MODEL_BASE_URL.to_string(), concurrency)
    }

    fn with_options(
        model_dir: PathBuf,
        base_url: String,
        concurrency: u32,
    ) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(180))
            .user_agent(format!("esp-claw-hub/{}", config::VERSION))
            .build()
            .context("creating Mili download client failed")?;
        let concurrency =
            concurrency.clamp(config::MIN_MILI_CONCURRENCY, config::MAX_MILI_CONCURRENCY);
        Ok(Self {
            model_dir,
            base_url,
            client,
            semaphore: RwLock::new(Arc::new(Semaphore::new(concurrency as usize))),
            frontend: tokio::sync::Mutex::new(None),
            voices: tokio::sync::Mutex::new(HashMap::new()),
            download_lock: tokio::sync::Mutex::new(()),
        })
    }

    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    pub fn set_concurrency(&self, concurrency: u32) {
        let concurrency =
            concurrency.clamp(config::MIN_MILI_CONCURRENCY, config::MAX_MILI_CONCURRENCY);
        if let Ok(mut guard) = self.semaphore.write() {
            *guard = Arc::new(Semaphore::new(concurrency as usize));
        }
    }

    fn current_semaphore(&self) -> Arc<Semaphore> {
        self.semaphore
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    async fn ensure_model_file(&self, spec: ModelSpec) -> Result<PathBuf, String> {
        tokio::fs::create_dir_all(&self.model_dir)
            .await
            .map_err(|error| {
                format!(
                    "failed to create Mili model directory {}: {error}",
                    self.model_dir.display()
                )
            })?;
        let dest = self.model_dir.join(spec.file_name);
        let _guard = self.download_lock.lock().await;
        if verify_file(&dest, spec).await? {
            return Ok(dest);
        }

        let url = format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            spec.remote_path
        );
        crate::platform::logging::log(
            "INFO",
            &format!(
                "mili model download start name={} url={url}",
                spec.file_name
            ),
        );
        let response =
            self.client.get(&url).send().await.map_err(|error| {
                format!("download Mili model {} failed: {error}", spec.remote_path)
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!(
                "download Mili model {} failed: HTTP {status}",
                spec.remote_path
            ));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|error| format!("read Mili model {} failed: {error}", spec.remote_path))?;
        if bytes.len() as u64 != spec.size {
            return Err(format!(
                "Mili model {} size mismatch: expected {}, got {}",
                spec.file_name,
                spec.size,
                bytes.len()
            ));
        }
        let actual = sha256_hex(&bytes);
        if actual != spec.sha256 {
            return Err(format!(
                "Mili model {} SHA-256 mismatch: expected {}, got {actual}",
                spec.file_name, spec.sha256
            ));
        }

        let temp = self.model_dir.join(format!("{}.part", spec.file_name));
        tokio::fs::write(&temp, &bytes).await.map_err(|error| {
            format!(
                "write temporary Mili model {} failed: {error}",
                temp.display()
            )
        })?;
        if tokio::fs::try_exists(&dest).await.unwrap_or(false) {
            let _ = tokio::fs::remove_file(&dest).await;
        }
        if let Err(error) = tokio::fs::rename(&temp, &dest).await {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(format!(
                "install Mili model {} failed: {error}",
                dest.display()
            ));
        }
        crate::platform::logging::log(
            "INFO",
            &format!(
                "mili model installed name={} bytes={}",
                spec.file_name,
                bytes.len()
            ),
        );
        Ok(dest)
    }

    async fn ensure_frontend(&self) -> Result<Arc<SharedFrontend>, MiliError> {
        let mut guard = self.frontend.lock().await;
        if let Some(frontend) = guard.as_ref() {
            return Ok(Arc::clone(frontend));
        }
        let path = self
            .ensure_model_file(YOMI_MODEL)
            .await
            .map_err(MiliError::Failed)?;
        let data = tokio::fs::read(&path)
            .await
            .map_err(|error| MiliError::Failed(format!("read Mili yomi model failed: {error}")))?;
        let frontend = tokio::task::spawn_blocking(move || -> Result<SharedFrontend, String> {
            let yomi = zh_frontend::MiliYomiZh::from_bytes(&data)?;
            let zh = zh_frontend::ZhFrontend::new();
            Ok(SharedFrontend { zh, yomi })
        })
        .await
        .map_err(|error| MiliError::Failed(format!("load Mili yomi task failed: {error}")))?
        .map_err(MiliError::Failed)?;
        let frontend = Arc::new(frontend);
        *guard = Some(Arc::clone(&frontend));
        Ok(frontend)
    }

    async fn ensure_voice(&self, voice_name: &str) -> Result<Arc<LoadedVoice>, MiliError> {
        let mut guard = self.voices.lock().await;
        if let Some(model) = guard.get(voice_name) {
            return Ok(Arc::clone(model));
        }
        let spec = voice_spec(voice_name).ok_or_else(|| {
            MiliError::InvalidVoice(format!(
                "no voice '{voice_name}'; available voices: {}",
                config::MILI_VOICES.join(",")
            ))
        })?;
        let path = self
            .ensure_model_file(spec)
            .await
            .map_err(MiliError::Failed)?;
        let data = tokio::fs::read(&path).await.map_err(|error| {
            MiliError::Failed(format!(
                "read Mili model {} failed: {error}",
                path.display()
            ))
        })?;
        let label = path.display().to_string();
        let model = tokio::task::spawn_blocking(move || LoadedVoice::from_bytes(&data, &label))
            .await
            .map_err(|error| MiliError::Failed(format!("load Mili model task failed: {error}")))?
            .map_err(MiliError::Failed)?;
        let model = Arc::new(model);
        guard.insert(voice_name.to_string(), Arc::clone(&model));
        Ok(model)
    }

    pub async fn synthesize(
        &self,
        text: &str,
        voice: &str,
        speed: f64,
        format: AudioFormat,
    ) -> Result<Vec<u8>, MiliError> {
        let requested_voice = voice.trim();
        let voice_name = if requested_voice.is_empty() {
            config::DEFAULT_MILI_VOICE
        } else {
            canonical_voice_name(requested_voice).ok_or_else(|| {
                MiliError::InvalidVoice(format!(
                    "no voice '{requested_voice}'; available voices: {}",
                    config::MILI_VOICES.join(",")
                ))
            })?
        };
        if voice_spec(voice_name).is_none() {
            return Err(MiliError::InvalidVoice(format!(
                "no voice '{requested_voice}'; available voices: {}",
                config::MILI_VOICES.join(",")
            )));
        }

        let semaphore = self.current_semaphore();
        let _permit = semaphore
            .acquire_owned()
            .await
            .map_err(|error| MiliError::Failed(format!("synthesis semaphore closed: {error}")))?;

        crate::platform::logging::log(
            "INFO",
            &format!(
                "mili synth request voice={voice_name} speed={speed:.2} chars={}",
                text.chars().count()
            ),
        );

        let frontend = self.ensure_frontend().await?;
        let model = self.ensure_voice(voice_name).await?;
        let text = text.to_string();
        let voice_name = voice_name.to_string();
        tokio::task::spawn_blocking(move || {
            synthesize_loaded(&frontend, &model, &text, &voice_name, speed, format)
        })
        .await
        .map_err(|error| MiliError::Failed(format!("Mili synthesis task failed: {error}")))?
        .map_err(MiliError::Failed)
    }

    /// Bundled Mili voice metadata for `/api/voices` and the admin page.
    pub fn catalog() -> Vec<Voice> {
        [
            ("suqing", "Suqing", "Female"),
            ("linxi", "Linxi", "Female"),
            ("luchuan", "Luchuan", "Male"),
        ]
        .into_iter()
        .map(|(short_name, friendly, gender)| Voice {
            name: format!("mili-tts-zh-{short_name}"),
            short_name: short_name.to_string(),
            gender: gender.to_string(),
            locale: "zh-CN".to_string(),
            suggested_codec: None,
            friendly_name: Some(friendly.to_string()),
            status: None,
            voice_tag: VoiceTag::default(),
            extra: BTreeMap::new(),
        })
        .collect()
    }
}

async fn verify_file(path: &Path, spec: ModelSpec) -> Result<bool, String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || verify_file_sync(&path, spec))
        .await
        .map_err(|error| format!("verify Mili model task failed: {error}"))?
}

fn verify_file_sync(path: &Path, spec: ModelSpec) -> Result<bool, String> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "read Mili model metadata {} failed: {error}",
                path.display()
            ));
        }
    };
    if metadata.len() != spec.size {
        return Ok(false);
    }
    let bytes = std::fs::read(path)
        .map_err(|error| format!("read Mili model {} failed: {error}", path.display()))?;
    Ok(sha256_hex(&bytes) == spec.sha256)
}

impl TtsBackend for MiliEngine {
    fn synth<'a>(
        &'a self,
        text: &'a str,
        voice: &'a str,
        params: SynthParams,
        format: AudioFormat,
    ) -> BoxFuture<'a, Result<Bytes, SynthError>> {
        async move {
            match self.synthesize(text, voice, params.speed, format).await {
                Ok(bytes) => Ok(Bytes::from(bytes)),
                Err(MiliError::InvalidVoice(message)) => Err(SynthError::InvalidVoice(message)),
                Err(MiliError::Failed(message)) => Err(SynthError::Mili(message)),
            }
        }
        .boxed()
    }

    fn set_concurrency(&self, concurrency: u32) {
        MiliEngine::set_concurrency(self, concurrency);
    }

    fn voices<'a>(&'a self) -> BoxFuture<'a, Result<Vec<Voice>, SynthError>> {
        async move { Ok(MiliEngine::catalog()) }.boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zh_inventory() -> Vec<String> {
        [
            "<pad>", "<bos>", "<eos>", "<sp>", "<unk>", "#1", "#2", ",", ".", "?", "!", "—", "…",
            "n", "h", "sh", "j", "s", "i", "ao", "u", "ir", "ie", "a",
        ]
        .into_iter()
        .map(String::from)
        .collect()
    }

    #[test]
    fn zh_layout_supports_pitch_values_and_punctuation() {
        let fe = Frontend::for_layout(&zh_inventory(), "zh-l1-1", "none").unwrap();
        let syms: Vec<String> = [
            "<bos>", "n", "i", "h", "ao", ",", "s", "u", "a", ".", "<eos>",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let pitch = [0, 2, 2, 3, 3, 0, 1, 1, 5, 0, 0];
        let out = fe.layer1_input(&syms, &pitch, 6).unwrap().unwrap();
        assert_eq!(out.ids.len(), syms.len());
        assert_eq!(out.stress, vec![0, 2, 2, 3, 3, 0, 1, 1, 5, 0, 0]);
        assert!(
            fe.layer1_input(&syms, &[0, 6, 2, 3, 3, 0, 1, 1, 5, 0, 0], 6)
                .is_err()
        );
        let punct: Vec<String> = ["<bos>", ",", "#1", ".", "<eos>"]
            .into_iter()
            .map(String::from)
            .collect();
        assert!(fe.layer1_input(&punct, &[0; 5], 6).unwrap().is_none());
    }

    #[test]
    fn hanzi_detection_matches_cjk_ranges() {
        assert!(contains_hanzi("你好"));
        assert!(!contains_hanzi("hello 123"));
        assert!(!contains_hanzi("，。！"));
        assert!(contains_hanzi("hello 世界"));
    }

    #[test]
    fn catalog_lists_three_mili_voices() {
        let voices = MiliEngine::catalog();
        let names: Vec<&str> = voices
            .iter()
            .map(|voice| voice.short_name.as_str())
            .collect();
        assert_eq!(names, vec!["suqing", "linxi", "luchuan"]);
        assert_eq!(voices[0].locale, "zh-CN");
    }

    #[test]
    fn frontend_split_half_preserves_offsets() {
        let zh = zh_frontend::ZhFrontend::new();
        let slices = zh.split_sentences_with_spans("你好世界", 60);
        assert_eq!(slices.len(), 1);
        let (left, right) = split_sentence_slice_in_half(&slices[0]).unwrap();
        assert_eq!(left.text, "你好");
        assert_eq!(right.text, "世界");
        assert_eq!(left.span.char_start, 0);
        assert_eq!(left.span.utf16_start, 0);
        assert_eq!(right.span.char_start, 2);
        assert_eq!(right.span.utf16_start, 2);
    }
}
