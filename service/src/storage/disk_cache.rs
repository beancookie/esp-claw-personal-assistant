//! Optional persistent audio cache under `<data_dir>/cache/audio/`.
//!
//! Entries are keyed by the synthesized unit text plus engine, voice,
//! synthesis parameters and format. Files are written atomically and evicted
//! by TTL/LRU. Any file system error is logged and treated as a cache miss so
//! synthesis still works.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::tts::edge::SynthParams;

pub fn disk_cache_key(
    text: &str,
    engine: &str,
    voice: &str,
    params: SynthParams,
    audio_format: &str,
) -> String {
    let mut digest = Sha256::new();
    if params.pitch_hz == 0 && params.volume_percent == 0 {
        digest
            .update(format!("{engine}\0{voice}\0{:.6}\0{audio_format}\0", params.speed).as_bytes());
    } else {
        digest.update(
            format!(
                "{engine}\0{voice}\0{:.6}\0{}\0{}\0{audio_format}\0",
                params.speed, params.pitch_hz, params.volume_percent
            )
            .as_bytes(),
        );
    }
    digest.update(text.as_bytes());
    let output = digest.finalize();
    let mut hex = String::with_capacity(output.len() * 2);
    for byte in output {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskCacheStats {
    pub enabled: bool,
    pub entries: usize,
    pub bytes: u64,
    pub ttl_s: u64,
    pub max_bytes: u64,
    pub hits: u64,
    pub misses: u64,
    pub writes: u64,
    pub evictions: u64,
    pub dir: String,
}

struct Entry {
    size: u64,
    tick: u64,
    modified: SystemTime,
}

struct Inner {
    entries: HashMap<String, Entry>,
    total_bytes: u64,
    tick: u64,
}

pub struct DiskCache {
    dir: PathBuf,
    inner: Mutex<Inner>,
    enabled: AtomicBool,
    ttl_s: AtomicU64,
    max_bytes: AtomicU64,
    hits: AtomicU64,
    misses: AtomicU64,
    writes: AtomicU64,
    evictions: AtomicU64,
}

impl DiskCache {
    pub fn new(dir: PathBuf, enabled: bool, ttl_s: u64, max_bytes: u64) -> Arc<Self> {
        let cache = Arc::new(Self {
            dir,
            inner: Mutex::new(Inner {
                entries: HashMap::new(),
                total_bytes: 0,
                tick: 0,
            }),
            enabled: AtomicBool::new(enabled),
            ttl_s: AtomicU64::new(ttl_s),
            max_bytes: AtomicU64::new(max_bytes),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            writes: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
        });
        cache.load_from_disk();
        cache
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    fn load_from_disk(&self) {
        let _ = std::fs::create_dir_all(&self.dir);
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let mut inner = self.lock();
        let mut files: Vec<(String, u64, SystemTime)> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".part") {
                let _ = std::fs::remove_file(entry.path());
                continue;
            }
            let Some(key) = name.strip_suffix(".audio") else {
                continue;
            };
            if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            files.push((key.to_string(), metadata.len(), modified));
        }
        files.sort_by_key(|(_, _, modified)| *modified);
        for (key, size, modified) in files {
            inner.tick = inner.tick.wrapping_add(1);
            let tick = inner.tick;
            inner.total_bytes = inner.total_bytes.saturating_add(size);
            inner.entries.insert(
                key,
                Entry {
                    size,
                    tick,
                    modified,
                },
            );
        }
        self.trim_locked(&mut inner);
    }

    pub fn set_limits(&self, enabled: bool, ttl_s: u64, max_bytes: u64) {
        self.enabled.store(enabled, Ordering::Relaxed);
        self.ttl_s.store(ttl_s, Ordering::Relaxed);
        self.max_bytes.store(max_bytes, Ordering::Relaxed);
        let mut inner = self.lock();
        self.trim_locked(&mut inner);
    }

    pub fn stats(&self) -> DiskCacheStats {
        let inner = self.lock();
        DiskCacheStats {
            enabled: self.is_enabled(),
            entries: inner.entries.len(),
            bytes: inner.total_bytes,
            ttl_s: self.ttl_s.load(Ordering::Relaxed),
            max_bytes: self.max_bytes.load(Ordering::Relaxed),
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            writes: self.writes.load(Ordering::Relaxed),
            evictions: self.evictions.load(Ordering::Relaxed),
            dir: self.dir.display().to_string(),
        }
    }

    fn path_for(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.audio"))
    }

    fn is_expired(&self, modified: SystemTime) -> bool {
        let ttl = self.ttl_s.load(Ordering::Relaxed);
        SystemTime::now()
            .duration_since(modified)
            .map(|age| age > Duration::from_secs(ttl))
            .unwrap_or(false)
    }

    fn trim_locked(&self, inner: &mut Inner) {
        let now = SystemTime::now();
        let ttl = self.ttl_s.load(Ordering::Relaxed);
        let expired: Vec<String> = inner
            .entries
            .iter()
            .filter(|(_, entry)| {
                now.duration_since(entry.modified)
                    .map(|age| age > Duration::from_secs(ttl))
                    .unwrap_or(false)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in expired {
            if let Some(entry) = inner.entries.remove(&key) {
                inner.total_bytes = inner.total_bytes.saturating_sub(entry.size);
                let _ = std::fs::remove_file(self.path_for(&key));
                self.evictions.fetch_add(1, Ordering::Relaxed);
            }
        }
        let max_bytes = self.max_bytes.load(Ordering::Relaxed);
        while inner.total_bytes > max_bytes {
            let victim = inner
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.tick)
                .map(|(key, _)| key.clone());
            let Some(victim) = victim else {
                break;
            };
            if let Some(entry) = inner.entries.remove(&victim) {
                inner.total_bytes = inner.total_bytes.saturating_sub(entry.size);
                let _ = std::fs::remove_file(self.path_for(&victim));
                self.evictions.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn get_blocking(&self, key: &str) -> Option<Bytes> {
        if !self.is_enabled() {
            return None;
        }
        let mut inner = self.lock();
        self.trim_locked(&mut inner);
        let expired = inner
            .entries
            .get(key)
            .map(|entry| self.is_expired(entry.modified))
            .unwrap_or(false);
        if expired {
            if let Some(entry) = inner.entries.remove(key) {
                inner.total_bytes = inner.total_bytes.saturating_sub(entry.size);
                let _ = std::fs::remove_file(self.path_for(key));
            }
            self.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        if !inner.entries.contains_key(key) {
            self.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let path = self.path_for(key);
        match std::fs::read(&path) {
            Ok(data) if !data.is_empty() => {
                let now = SystemTime::now();
                inner.tick = inner.tick.wrapping_add(1);
                let tick = inner.tick;
                if let Some(entry) = inner.entries.get_mut(key) {
                    entry.tick = tick;
                    entry.modified = now;
                }
                if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&path) {
                    let _ = file.set_modified(now);
                }
                self.hits.fetch_add(1, Ordering::Relaxed);
                Some(Bytes::from(data))
            }
            _ => {
                if let Some(entry) = inner.entries.remove(key) {
                    inner.total_bytes = inner.total_bytes.saturating_sub(entry.size);
                }
                self.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    fn put_blocking(&self, key: &str, data: Bytes) {
        if !self.is_enabled() || data.is_empty() || key.len() != 64 {
            return;
        }
        if !self.dir.exists() && std::fs::create_dir_all(&self.dir).is_err() {
            crate::platform::logging::log(
                "WARN",
                "persistent cache: cannot create cache directory",
            );
            return;
        }
        let path = self.path_for(key);
        let temp = self.dir.join(format!("{key}.{}.part", std::process::id()));
        let write_result = (|| -> std::io::Result<()> {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temp)?;
            file.write_all(&data)?;
            file.sync_all()?;
            drop(file);
            if std::fs::rename(&temp, &path).is_err() {
                let _ = std::fs::remove_file(&path);
                std::fs::rename(&temp, &path)?;
            }
            Ok(())
        })();
        if write_result.is_err() {
            let _ = std::fs::remove_file(&temp);
            crate::platform::logging::log("WARN", "persistent cache: writing audio failed");
            return;
        }
        let mut inner = self.lock();
        let now = SystemTime::now();
        inner.tick = inner.tick.wrapping_add(1);
        let tick = inner.tick;
        let size = data.len() as u64;
        if let Some(previous) = inner.entries.insert(
            key.to_string(),
            Entry {
                size,
                tick,
                modified: now,
            },
        ) {
            inner.total_bytes = inner.total_bytes.saturating_sub(previous.size);
        }
        inner.total_bytes = inner.total_bytes.saturating_add(size);
        self.writes.fetch_add(1, Ordering::Relaxed);
        self.trim_locked(&mut inner);
    }

    pub async fn get(self: &Arc<Self>, key: &str) -> Option<Bytes> {
        if !self.is_enabled() {
            return None;
        }
        let cache = Arc::clone(self);
        let key = key.to_string();
        tokio::task::spawn_blocking(move || cache.get_blocking(&key))
            .await
            .ok()
            .flatten()
    }

    pub async fn put(self: &Arc<Self>, key: String, data: Bytes) {
        if !self.is_enabled() || data.is_empty() {
            return;
        }
        let cache = Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || cache.put_blocking(&key, data)).await;
    }

    pub fn clear(&self) {
        let mut inner = self.lock();
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".audio") || name.ends_with(".part") {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        inner.entries.clear();
        inner.total_bytes = 0;
        inner.tick = 0;
        self.hits.store(0, Ordering::Relaxed);
        self.misses.store(0, Ordering::Relaxed);
        self.writes.store(0, Ordering::Relaxed);
        self.evictions.store(0, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "esp-claw-hub-disk-cache-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn params(speed: f64) -> SynthParams {
        SynthParams {
            speed,
            pitch_hz: 0,
            volume_percent: 0,
        }
    }

    #[test]
    fn key_depends_on_text_and_voice_parameters() {
        let a = disk_cache_key("hello", "edge", "voiceA", params(1.0), "mp3");
        let b = disk_cache_key("hello", "edge", "voiceA", params(1.0), "wav");
        let c = disk_cache_key("hello", "edge", "voiceB", params(1.0), "mp3");
        let d = disk_cache_key("other", "edge", "voiceA", params(1.0), "mp3");
        let e = disk_cache_key(
            "hello",
            "edge",
            "voiceA",
            SynthParams {
                speed: 1.0,
                pitch_hz: 12,
                volume_percent: 0,
            },
            "mp3",
        );
        let f = disk_cache_key(
            "hello",
            "edge",
            "voiceA",
            SynthParams {
                speed: 1.0,
                pitch_hz: 0,
                volume_percent: -10,
            },
            "mp3",
        );
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
        assert_ne!(a, e);
        assert_ne!(a, f);
        assert_ne!(e, f);
        assert_eq!(
            a,
            disk_cache_key("hello", "edge", "voiceA", params(1.0), "mp3")
        );
    }

    #[tokio::test]
    async fn put_get_evict_and_clear() {
        let dir = temp_dir("basic");
        let cache = DiskCache::new(dir.clone(), true, 3600, 1024 * 1024);
        let key = disk_cache_key("测试", "edge", "voice", params(1.0), "mp3");
        assert!(cache.get(&key).await.is_none());
        cache
            .put(key.clone(), Bytes::from_static(b"audio-data"))
            .await;
        assert_eq!(cache.get(&key).await.unwrap().as_ref(), b"audio-data");
        let stats = cache.stats();
        assert_eq!(stats.entries, 1);
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.writes, 1);
        cache.clear();
        assert_eq!(cache.stats().entries, 0);
        assert!(cache.get(&key).await.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn disabled_cache_skips_storage() {
        let dir = temp_dir("disabled");
        let cache = DiskCache::new(dir.clone(), false, 3600, 1024);
        let key = disk_cache_key("x", "edge", "v", params(1.0), "wav");
        cache.put(key.clone(), Bytes::from_static(b"abc")).await;
        assert!(cache.get(&key).await.is_none());
        assert_eq!(cache.stats().writes, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn lru_eviction_respects_max_bytes() {
        let dir = temp_dir("lru");
        let cache = DiskCache::new(dir.clone(), true, 3600, 8);
        let k1 = disk_cache_key("one", "edge", "v", params(1.0), "mp3");
        let k2 = disk_cache_key("two", "edge", "v", params(1.0), "mp3");
        cache.put(k1.clone(), Bytes::from_static(b"12345")).await;
        cache.put(k2.clone(), Bytes::from_static(b"67890")).await;
        let stats = cache.stats();
        assert_eq!(stats.entries, 1);
        assert!(stats.evictions >= 1);
        assert!(cache.get(&k1).await.is_none());
        assert_eq!(cache.get(&k2).await.unwrap().as_ref(), b"67890");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
