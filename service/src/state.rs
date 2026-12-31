//! Shared application state for the HTTP server, tray and admin page.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Instant;

use anyhow::Context;
use bytes::Bytes;
use edge_tts_rust::Voice;
use tokio::sync::Notify;

use crate::assistant::AssistantService;
use crate::coding::{CodingMonitor, CodingTarget};
use crate::config::{self, AudioFormat, RuntimeSettings};
use crate::device::DeviceManager;
use crate::storage::disk_cache::DiskCache;
use crate::storage::segment_cache::SegmentCache;
use crate::storage::store::{self, Store};
use crate::tts::edge::{Edge, SynthError, SynthParams, TtsBackend};
use crate::tts::mili::MiliEngine;

pub struct AppState {
    settings: RwLock<RuntimeSettings>,
    pub store: Arc<Store>,
    pub assistant: AssistantService,
    /// Backing engine for explicit Edge requests.
    pub edge_engine: Arc<dyn TtsBackend>,
    /// Backing engine for logical Mili requests.
    pub mili_engine: Arc<dyn TtsBackend>,
    /// Legacy alias for the primary engine (`mili_engine` for real state;
    /// both backends when built through `with_engine` in tests).
    pub engine: Arc<dyn TtsBackend>,
    pub cache: Arc<SegmentCache>,
    pub disk_cache: Arc<DiskCache>,
    pub device: DeviceManager,
    /// Read-only local OpenCode monitor snapshot for the coding page.
    pub coding: Arc<CodingMonitor>,
    pub quit: Arc<Notify>,
    pub data_dir: PathBuf,
    pub port: u16,
    pub started: Instant,
    pub started_ms: u64,
    /// Per-engine cached voice catalogs keyed by engine name.
    pub voices: tokio::sync::Mutex<HashMap<String, (Instant, Vec<Voice>)>>,
}

pub type SharedState = Arc<AppState>;

/// Cloneable handle used inside segmented prefetch closures. It captures the
/// Edge/Mili backends without borrowing `AppState`.
#[derive(Clone)]
pub struct SynthesisRouter {
    edge: Arc<dyn TtsBackend>,
    mili: Arc<dyn TtsBackend>,
}

impl SynthesisRouter {
    pub async fn synth(
        &self,
        engine: &str,
        text: &str,
        voice: &str,
        params: SynthParams,
        format: AudioFormat,
    ) -> Result<Bytes, SynthError> {
        if engine != config::ENGINE_MILI {
            return self.edge.synth(text, voice, params, format).await;
        }

        let requested_voice = voice.trim();
        let canonical = if requested_voice.is_empty() {
            Some(config::DEFAULT_MILI_VOICE)
        } else {
            crate::tts::mili::canonical_voice_name(requested_voice)
        };
        let Some(voice_name) = canonical else {
            return Err(SynthError::InvalidVoice(format!(
                "no voice '{requested_voice}'; available voices: {}",
                config::MILI_VOICES.join(",")
            )));
        };

        if !crate::tts::mili::contains_hanzi(text) {
            crate::platform::logging::log(
                "INFO",
                &format!(
                    "mili rejected input reason=no_hanzi chars={} format={}",
                    text.chars().count(),
                    format.as_str()
                ),
            );
            return Err(SynthError::InvalidInput(format!(
                "input has no Hanzi characters (chars={})",
                text.chars().count()
            )));
        }

        match self.mili.synth(text, voice_name, params, format).await {
            Ok(bytes) if !bytes.is_empty() => Ok(bytes),
            Ok(_) => {
                crate::platform::logging::log(
                    "WARN",
                    &format!(
                        "mili synth failed reason=empty_audio chars={} format={}",
                        text.chars().count(),
                        format.as_str()
                    ),
                );
                Err(SynthError::Mili(format!(
                    "Mili TTS produced empty audio (chars={})",
                    text.chars().count()
                )))
            }
            Err(SynthError::InvalidVoice(message)) => Err(SynthError::InvalidVoice(message)),
            Err(error) => {
                let reason = error.message().replace(['\r', '\n'], " ");
                crate::platform::logging::log(
                    "WARN",
                    &format!(
                        "mili synth failed reason={reason} chars={} format={}",
                        text.chars().count(),
                        format.as_str()
                    ),
                );
                Err(error)
            }
        }
    }
}

impl AppState {
    pub fn new(data_dir: PathBuf, port: u16, store: Store) -> anyhow::Result<SharedState> {
        let defaults = RuntimeSettings::defaults_from_env().normalized();
        let settings = store.load_runtime_settings(defaults).normalized();
        let edge = Arc::new(
            Edge::new(settings.edge_concurrency).context("initializing Edge TTS client failed")?,
        );
        let mili = Arc::new(
            MiliEngine::new(&data_dir, settings.mili_concurrency)
                .context("initializing Mili TTS engine failed")?,
        );
        Ok(Self::with_engines_and_assistant(
            data_dir,
            port,
            store,
            settings,
            edge,
            mili,
            AssistantService::new(),
        ))
    }

    /// Build state around a single injected engine used for every logical
    /// engine. Kept for deterministic HTTP tests that do not touch the network
    /// or load GGUF models.
    pub fn with_engine(
        data_dir: PathBuf,
        port: u16,
        store: Store,
        settings: RuntimeSettings,
        engine: Arc<dyn TtsBackend>,
    ) -> SharedState {
        Self::with_engines(data_dir, port, store, settings, Arc::clone(&engine), engine)
    }

    /// Build state around separate Edge and Mili injected backends.
    pub fn with_engines(
        data_dir: PathBuf,
        port: u16,
        store: Store,
        settings: RuntimeSettings,
        edge: Arc<dyn TtsBackend>,
        mili: Arc<dyn TtsBackend>,
    ) -> SharedState {
        Self::with_engines_and_assistant(
            data_dir,
            port,
            store,
            settings,
            edge,
            mili,
            AssistantService::new(),
        )
    }

    /// Build state around an injected engine and assistant service. Used by
    /// integration tests that point the weather proxy at a local mock.
    #[doc(hidden)]
    pub fn with_engine_and_assistant(
        data_dir: PathBuf,
        port: u16,
        store: Store,
        settings: RuntimeSettings,
        engine: Arc<dyn TtsBackend>,
        assistant: AssistantService,
    ) -> SharedState {
        Self::with_engines_and_assistant(
            data_dir,
            port,
            store,
            settings,
            Arc::clone(&engine),
            engine,
            assistant,
        )
    }

    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn with_engines_and_assistant(
        data_dir: PathBuf,
        port: u16,
        store: Store,
        settings: RuntimeSettings,
        edge: Arc<dyn TtsBackend>,
        mili: Arc<dyn TtsBackend>,
        assistant: AssistantService,
    ) -> SharedState {
        let settings = settings.normalized();
        let cache = SegmentCache::new(settings.cache_ttl_s, settings.cache_max_bytes);
        let disk_cache = DiskCache::new(
            data_dir.join("cache").join("audio"),
            settings.persistent_cache_enabled,
            settings.persistent_cache_ttl_s,
            settings.persistent_cache_max_bytes,
        );
        store.set_retention(settings.requests_max_count, settings.requests_max_bytes);
        let device = DeviceManager::new(&data_dir);
        let store = Arc::new(store);
        let coding =
            CodingMonitor::new_with_targets(&settings, coding_targets_for(&store, &settings));
        let engine = Arc::clone(&mili);
        Arc::new(Self {
            settings: RwLock::new(settings),
            store,
            assistant,
            edge_engine: edge,
            mili_engine: mili,
            engine,
            cache,
            disk_cache,
            device,
            coding,
            quit: Arc::new(Notify::new()),
            data_dir,
            port,
            started: Instant::now(),
            started_ms: store::now_ms(),
            voices: tokio::sync::Mutex::new(HashMap::new()),
        })
    }

    pub fn settings(&self) -> RuntimeSettings {
        self.settings
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn backend_for(&self, engine: &str) -> Arc<dyn TtsBackend> {
        if engine == config::ENGINE_MILI {
            Arc::clone(&self.mili_engine)
        } else {
            Arc::clone(&self.edge_engine)
        }
    }

    pub fn synthesis_router(&self) -> SynthesisRouter {
        SynthesisRouter {
            edge: Arc::clone(&self.edge_engine),
            mili: Arc::clone(&self.mili_engine),
        }
    }

    /// Persist and apply new runtime settings live.
    pub fn update_settings(&self, settings: RuntimeSettings) {
        let settings = settings.normalized();
        self.store.save_runtime_settings(&settings);
        self.store
            .set_retention(settings.requests_max_count, settings.requests_max_bytes);
        self.edge_engine.set_concurrency(settings.edge_concurrency);
        self.mili_engine.set_concurrency(settings.mili_concurrency);
        self.cache
            .set_limits(settings.cache_ttl_s, settings.cache_max_bytes);
        self.disk_cache.set_limits(
            settings.persistent_cache_enabled,
            settings.persistent_cache_ttl_s,
            settings.persistent_cache_max_bytes,
        );
        let targets = coding_targets_for(&self.store, &settings);
        self.coding.update_config_with_targets(&settings, targets);
        *self
            .settings
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = settings;
    }

    /// Rebuild the monitored target list from the stored configurations after
    /// any coding-configuration change.
    pub fn sync_coding(&self) {
        let settings = self.settings();
        let targets = coding_targets_for(&self.store, &settings);
        self.coding.update_config_with_targets(&settings, targets);
    }

    pub fn uptime_s(&self) -> u64 {
        self.started.elapsed().as_secs()
    }
}

/// Build the active monitoring targets. Saved configurations take precedence
/// once any configuration exists; otherwise fall back to the legacy runtime
/// settings as a single project with id 0.
fn coding_targets_for(store: &Store, settings: &RuntimeSettings) -> Vec<CodingTarget> {
    if store.count_coding_configs() > 0 {
        return store
            .list_coding_configs()
            .into_iter()
            .filter(|config| config.monitored)
            .take(config::MAX_MONITORED_CODING_CONFIGS)
            .map(|config| CodingTarget {
                id: config.id,
                name: config.name,
                enabled: true,
                opencode_url: config.opencode_url,
                project_dir: config.project_dir,
            })
            .collect();
    }
    vec![CodingTarget {
        id: 0,
        name: String::new(),
        enabled: true,
        opencode_url: settings.coding_opencode_url.clone(),
        project_dir: settings.coding_project_dir.clone(),
    }]
}
