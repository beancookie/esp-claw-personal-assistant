# ESP-Claw Personal Assistant

[English](README.md) | [简体中文](README.zh-CN.md)

A standalone ESP-Claw companion project combining a device-side Lua App with a
LAN service for speech, weather, device management and read-only local OpenCode
development monitoring.

## Components

- **Personal Assistant** (`personal_assistant/`) — an ESP-Claw DATA-area Lua
  App with seven pages: Chat (default/home), Weather, Todo, Capsule, Music,
  Coding and GIF. It shows Agent replies on the round screen, supports
  text-to-speech playback, reply history, long-press replay, an idle
  screensaver, an optional idle GIF overlay and a top-edge 3x2 page menu.
  Weather, todo and capsule state is stored only on the device and managed
  through conversation with the Assistant Skill; Music plays `.mp3` files from
  `/sdcard/music`; Coding shows a live read-only overview of the local OpenCode
  project/session and auto-switches to new progress updates while the App is
  running; GIF plays the single Hub-converted frame package under `/gif` both
  from the menu and as an automatic idle screen.
- **ESP-Claw Hub** (`service/`) — a native Rust/Windows LAN background service
  providing Mili/Edge text-to-speech (WAV/MP3), a stateless weather proxy, a
  web admin console, request history and diagnostics, Skill/MCP configuration
  management, read-only device backups, device music management, device GIF
  conversion/upload and read-only local OpenCode development monitoring
  (`GET /v1/coding/status`, monitoring up to 16 active projects while history
  entries keep configuration only).
- **Device Skills** (`mcp/`) — `ithot_mcp` for anonymous, read-only ITHOT news
  queries, `assistant_mcp` for managing device-local weather settings, todos
  and capsules from conversation, and `coding_mcp` for read-only queries of the
  Hub development monitor snapshot.

## Quick start

### 1. Start ESP-Claw Hub

On a Windows LAN host with Rust 1.88+:

```powershell
cd service
cargo build --release
.\target\release\esp-claw-hub.exe --no-open
curl http://127.0.0.1:5000/health
```

Open `http://127.0.0.1:5000` for the admin console. The service listens on
`0.0.0.0:5000` by default and stores its data under
`%LOCALAPPDATA%\esp-claw-hub\`. Allow inbound TCP `5000` when other LAN devices
need to reach it.

### 2. Install the Personal Assistant

With the device reachable over Wi-Fi, run from the repository root:

```bash
python deploy/http_deploy.py http://<device-ip>
python deploy/http_deploy.py http://<device-ip> --status
```

Set `tts_url` in the device's `/data/personal_assistant/config.json` (or select
the device in ESP-Claw Hub's Device tab to configure it automatically).

### 3. Install the device Skills

```bash
python deploy/ithot_skill_deploy.py http://<device-ip>
python deploy/assistant_skill_deploy.py http://<device-ip>
python deploy/coding_skill_deploy.py http://<device-ip>
```

Both Skills can also be deployed and verified from the admin console's
Device → MCP configs tab.

### 4. Back up device data

```bash
python deploy/device_backup.py http://<device-ip>
```

Backups use read-only device endpoints and exclude device credential files and
configured MCP config paths by default.

## Documentation

- [Technical reference (English)](AGENT.md) — architecture, configuration,
  APIs, deployment, backups and testing
- [Personal Assistant (English)](personal_assistant/README.md) /
  [简体中文](personal_assistant/README.zh-CN.md)
- [ESP-Claw Hub (English)](service/README.md) /
  [简体中文](service/README.zh-CN.md)
- [ITHOT MCP Skill (English)](mcp/ithot_mcp/README.md) /
  [简体中文](mcp/ithot_mcp/README.zh-CN.md)
- [Assistant MCP Skill (English)](mcp/assistant_mcp/README.md) /
  [简体中文](mcp/assistant_mcp/README.zh-CN.md)
- [Coding Monitor MCP Skill (English)](mcp/coding_mcp/README.md) /
  [简体中文](mcp/coding_mcp/README.zh-CN.md)

## Requirements

- ESP-Claw firmware exposing the router, `display`, `storage` and `time` Lua
  modules; voice playback additionally needs `audio`, `http`, `thread` and
  `gpio`.
- For `ithot_mcp`: `http`, `json` and `skill` Lua modules plus HTTPS access to
  `ithot.news`.
- For `assistant_mcp`: `personal_assistant` installed plus `http`, `json` and
  `storage` Lua modules.
- For `coding_mcp`: `personal_assistant` installed plus `http`, `json` and
  `storage` Lua modules; on the Hub, enable development monitoring and run a
  local OpenCode server reachable only on loopback (`127.0.0.1`/`::1`).
- `/system/fonts/NotoSansSC-Regular-sub.ttf` on the device for Chinese text.
- Windows 10/11 with Rust 1.88+ to build ESP-Claw Hub; the service needs
  outbound HTTPS access to Hugging Face for Mili models and, when Edge TTS is
  explicitly selected, to Microsoft's speech service.

## License

Apache License 2.0. See [LICENSE](LICENSE).
