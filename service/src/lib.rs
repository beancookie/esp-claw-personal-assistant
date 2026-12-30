//! Library crate for the ESP-Claw LAN TTS web service (`esp-claw-tts`).
//!
//! The `esp-claw-tts` binary embeds the admin web UI, runs a native Windows
//! tray icon and serves the legacy `/health` + `/v1/audio/speech` contract for
//! the personal assistant devices. Synthesis defaults to the native Rust Mili TTS
//! engine with automatic Edge TTS fallback; audio encoding stays in pure Rust
//! without Python or ffmpeg.

pub mod api;
pub mod assistant;
pub mod config;
pub mod device;
pub mod platform;
pub mod state;
pub mod storage;
pub mod tts;
