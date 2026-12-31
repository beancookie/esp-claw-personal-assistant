//! Library crate for the ESP-Claw Hub LAN service (`esp-claw-hub`).
//!
//! The `esp-claw-hub` binary embeds the admin web UI, runs a native Windows
//! tray icon and serves the legacy `/health` + `/v1/audio/speech` contract for
//! the personal assistant devices. Synthesis defaults to the native Rust Mili TTS
//! engine (Edge TTS remains available when explicitly requested); audio
//! encoding stays in pure Rust without Python or ffmpeg.

pub mod api;
pub mod assistant;
pub mod coding;
pub mod config;
pub mod device;
pub mod platform;
pub mod state;
pub mod storage;
pub mod tts;
