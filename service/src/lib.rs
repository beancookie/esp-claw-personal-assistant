//! Library crate for the ESP-Claw LAN TTS web service (`esp-claw-tts`).
//!
//! The `esp-claw-tts` binary embeds the admin web UI, runs a native Windows
//! tray icon and serves the legacy `/health` + `/v1/audio/speech` contract for
//! the personal assistant devices. Synthesis defaults to the native Rust Mili TTS
//! engine with automatic Edge TTS fallback; audio encoding stays in pure Rust
//! without Python or ffmpeg.

pub mod admin;
pub mod assistant;
pub mod audio;
pub mod autostart;
pub mod browser;
pub mod config;
pub mod device;
pub mod device_scan;
pub mod disk_cache;
pub mod edge;
pub mod http;
pub mod instance;
pub mod logging;
pub mod mili;
pub mod segment_cache;
pub mod speech;
pub mod state;
pub mod store;
pub mod text;
pub mod tray;
