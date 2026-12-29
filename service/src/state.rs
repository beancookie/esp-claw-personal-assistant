//! Shared application state for the HTTP server, tray and admin page.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Instant;

use anyhow::Context;
use edge_tts_rust::Voice;
use tokio::sync::Notify;

use crate::assistant::AssistantService;
use crate::config::RuntimeSettings;
use crate::device::DeviceManager;
use crate::disk_cache::DiskCache;
use crate::edge::{Edge, TtsBackend};
use crate::segment_cache::SegmentCache;
use crate::store::{self, Store};

pub struct AppState {
    settings: RwLock<RuntimeSettings>,
    pub store: Arc<Store>,
    pub assistant: AssistantService,
    pub engine: Arc<dyn TtsBackend>,
    pub cache: Arc<SegmentCache>,
    pub disk_cache: Arc<DiskCache>,
    pub device: DeviceManager,
    pub quit: Arc<Notify>,
    pub data_dir: PathBuf,
    pub port: u16,
    pub started: Instant,
    pub started_ms: u64,
    pub voices: tokio::sync::Mutex<Option<(Instant, Vec<Voice>)>>,
}

pub type SharedState = Arc<AppState>;

impl AppState {
    pub fn new(data_dir: PathBuf, port: u16, store: Store) -> anyhow::Result<SharedState> {
        let defaults = RuntimeSettings::defaults_from_env().normalized();
        let settings = store.load_runtime_settings(defaults).normalized();
        let edge = Arc::new(
            Edge::new(settings.edge_concurrency).context("initializing Edge TTS client failed")?,
        );
        Ok(Self::with_engine(data_dir, port, store, settings, edge))
    }

    /// Build state around an injected engine. `settings` is normalized before
    /// use and persisted overrides are intentionally not loaded again.
    pub fn with_engine(
        data_dir: PathBuf,
        port: u16,
        store: Store,
        settings: RuntimeSettings,
        engine: Arc<dyn TtsBackend>,
    ) -> SharedState {
        Self::with_engine_and_assistant(
            data_dir,
            port,
            store,
            settings,
            engine,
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
        Arc::new(Self {
            settings: RwLock::new(settings),
            store,
            assistant,
            engine,
            cache,
            disk_cache,
            device,
            quit: Arc::new(Notify::new()),
            data_dir,
            port,
            started: Instant::now(),
            started_ms: store::now_ms(),
            voices: tokio::sync::Mutex::new(None),
        })
    }

    pub fn settings(&self) -> RuntimeSettings {
        self.settings
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Persist and apply new runtime settings live.
    pub fn update_settings(&self, settings: RuntimeSettings) {
        let settings = settings.normalized();
        self.store.save_runtime_settings(&settings);
        self.store
            .set_retention(settings.requests_max_count, settings.requests_max_bytes);
        self.engine.set_concurrency(settings.edge_concurrency);
        self.cache
            .set_limits(settings.cache_ttl_s, settings.cache_max_bytes);
        self.disk_cache.set_limits(
            settings.persistent_cache_enabled,
            settings.persistent_cache_ttl_s,
            settings.persistent_cache_max_bytes,
        );
        *self
            .settings
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = settings;
    }

    pub fn uptime_s(&self) -> u64 {
        self.started.elapsed().as_secs()
    }
}
