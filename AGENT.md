# Technical Reference

This document collects the implementation, configuration, API, deployment and
testing details for ESP-Claw Personal Assistant. Component-level guides live in
`personal_assistant/README*.md`, `service/README*.md` and `mcp/*/README*.md`.

## Architecture

- `personal_assistant/`: ESP-Claw DATA-area Lua App. It listens to IM/router
  events, auto-starts after boot, stores replies and sidecar files, and talks to
  ESP-Claw Hub over HTTP while it is the foreground App.
- `service/`: Native Rust LAN service (`esp-claw-hub`). It embeds the web admin
  console, Mili/Edge TTS engines, weather proxy, SQLite history, diagnostics,
  Skill/MCP config management, device backup jobs and device music management
  (streamed MP3 upload/list/delete under `/sdcard/music`, never persisted or
  logged by the Hub).
- `mcp/ithot_mcp/` and `mcp/assistant_mcp/`: Device Skills deployed to
  `/skills/<skill_id>/`. Their package files are embedded into the service
  binary with `include_str!`.
- `deploy/`: HTTP control-plane helpers (`http_deploy.py`), Skill deploy
  scripts (`skill_deploy_common.py`, `ithot_skill_deploy.py`,
  `assistant_skill_deploy.py`), read-only backup CLI (`device_backup.py`) and
  device-side helper Lua (`skill_helper.lua`, `device_runner.lua`,
  `deploy_helper.lua`).

## ESP-Claw Hub runtime

- Binary: `service/target/release/esp-claw-hub.exe` (package name
  `esp-claw-hub`). Build with `cargo build --release` from `service/`.
- Listen address: `0.0.0.0:5000` by default. Health check: `GET /health`.
- Data directory: `%LOCALAPPDATA%\esp-claw-hub\` (legacy
  `%LOCALAPPDATA%\esp-claw-tts\` is migrated on first start when the new
  directory is missing). The SQLite database is `tts.db`, logs are under
  `logs\`, optional persistent audio cache under `cache\audio\`, downloads for
  Mili models under `models\mili\` (override with `MILI_MODEL_DIR`), and admin
  backups under `backups\`.
- Mili TTS is the default engine (`TTS_DEFAULT_ENGINE=mili`); Edge TTS is used
  only when explicitly selected. Mili models are downloaded from Hugging Face
  (`kevinzhow/mili-tts`) with fixed SHA-256 verification. There is no automatic
  fallback to Edge.
- The OpenAI-compatible speech endpoint is `POST /v1/audio/speech` and returns
  WAV by default; `response_format: "mp3"` returns MP3. Optional segmented
  speech uses the segment API; clients omitting `segment` receive one complete
  audio response. `POST /v1/audio/resolve` resolves label profiles/priority.
- The stateless weather proxy is `POST /v1/assistant/weather` (same origin as
  `tts_url`). It queries Open-Meteo on behalf of the device and does not persist
  assistant settings or todos. Device logs are posted to `POST /v1/device/logs`.
- Admin console: embedded Tailwind CSS 4 + DaisyUI 5 page at
  `http://<host>:5000`. Tabs: Overview, Settings, Preview, Recent requests,
  Diagnostics, Device. Mutating admin requests require header
  `X-Requested-With: esp-claw-hub` (legacy `esp-claw-tts` accepted) and a
  same-origin `Origin` header. Use only on a trusted LAN. The Device tab has
  four sub-tabs: Device page / MCP configs / Backups / Music, preserving
  existing subtab IDs, hash routing, keyboard navigation and lazy iframe load.
- Windows integration: tray icon, single-instance behavior, `--restart`, and
  optional autostart via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
  The legacy `EspClawTts` autostart entry migrates to `EspClawHub`.

### Environment defaults

Runtime defaults are read from environment variables on first run, then
persisted in SQLite and editable in the admin UI:

| Variable | Default | Meaning |
| --- | --- | --- |
| `TTS_DEFAULT_ENGINE` | `mili` | Default engine (`mili` or `edge`) |
| `TTS_MILI_DEFAULT_VOICE` | `suqing` | Default Mili voice (`suqing`, `linxi`, `luchuan`) |
| `TTS_MILI_CONCURRENCY` | `1` | Max concurrent Mili syntheses (1–8) |
| `MILI_MODEL_DIR` | `<data_dir>/models/mili/` | Mili model directory |

## Device configuration

The Personal Assistant reads `<DATA>/data/personal_assistant/config.json`
(usually `/fatfs/data/personal_assistant/config.json`); `launcher.json` args
are used as a fallback. `config.json` takes priority and is re-read periodically
while the App runs.

Key settings:

- `tts_url` (required): explicit ESP-Claw Hub base URL; speech stays unavailable
  until configured. `tts_resolve_url` optionally overrides the derived
  `/v1/audio/resolve` endpoint. Legacy `tts_discovery_*` keys and cached
  `tts_endpoint.json` are ignored.
- `history_limit` (default 1): number of reply groups kept.
- `start_page`: `chat`/`weather`/`todo`/`capsule`/`music` (default `chat`;
  legacy `home`/`schedule` map to `chat`).
- `idle_screensaver`, `idle_delay_ms`, `tts_segment` (set `false` to disable
  segmented playback), `tts_retry_cooldown_ms`, `assistant_refresh_ms`
  (10000–3600000; otherwise uses `assistant.json` `weather.refresh_minutes`,
  5–360, default 15).
- `tts_speed` and `tts_max_chars` should stay unset so server label profiles
  apply; explicit values are sent as overrides.

Weather, todo and capsule data lives in
`<DATA>/data/personal_assistant/assistant.json`. The App pages refresh when the
file changes, and `assistant_mcp` manages it through conversation. Weather
refresh uses `<tts origin>/v1/assistant/weather`, so the device stores no
third-party API keys. Music tracks are plain `.mp3` files under `<DATA>/music`
(`/sdcard/music` on the device), listed by `assistant/music_library.lua` and
played by `assistant/page_music.lua`; the Music page never edits
`assistant.json`. TTS and Music share the GPIO4 amplifier singleton
`voice/amplifier.lua`; TTS activity pauses music (saving position, closing the
player and releasing the amplifier) and idle TTS resumes only tracks that were
playing (manual pauses stay paused).

## Admin and device HTTP APIs

Public speech and device-facing endpoints include:

- `GET /health`
- `POST /v1/audio/speech`, `POST /v1/audio/resolve`
- `POST /v1/assistant/weather`
- `POST /v1/device/logs`

Admin/API endpoints (LAN + loopback unless noted) include:

- Requests: `GET /api/requests` (supports filters, pagination and `grouped=1`),
  `GET /api/requests/{id}`, `DELETE /api/requests/{id}`,
  `POST /api/requests/delete`, `POST /api/requests/clear`,
  `GET /api/requests/{id}/audio`, `GET /api/requests/group/{id}/audio`
  (409 when incomplete), `DELETE /api/requests/group/{id}`.
- Profiles: `GET/POST /api/profiles`, `DELETE /api/profiles/{id}`,
  `POST /api/profiles/resolve`.
- Diagnostics: `GET /api/logs`, `GET /api/device-logs`, `GET /api/metrics`,
  `GET /api/status`.
- Device discovery/configuration: `POST /api/devices/scan` (optional
  `{"subnet":"192.168.1.0/24"}`), `POST /api/device/configure`.
- Skill/MCP config management: `GET/POST /api/device/mcp/configs`,
  `GET/PUT/DELETE /api/device/mcp/configs/{id}`,
  `GET /api/device/mcp/configs/{id}/status`,
  `POST /api/device/mcp/configs/{id}/deploy`,
  `POST /api/device/mcp/configs/{id}/verify`.
- Device backups: `POST /api/device/backups`,
  `GET /api/device/backups`, `GET /api/device/backups/jobs/{id}`,
  `GET /api/device/backups/{id}/download`,
  `DELETE /api/device/backups/{id}`.
- Device music: `GET /api/device/music` (returns
  `{device_url, files:[{name,path,size}], total_bytes, free_bytes}`),
  `POST /api/device/music/upload` (raw MP3 stream; query `device_url`, `name`,
  `size`, optional `overwrite=1`; 409 on same-name conflict, 64 MiB max,
  streamed in 32 KiB chunks through device `/api/files/upload`, never stored
  or logged by the Hub), `DELETE /api/device/music/{name}` (idempotent).
  Filenames are strictly validated (single `.mp3` base name, no path
  separators/traversal/control or Windows-illegal characters, not dot-prefixed,
  UTF-8 <= 200 bytes, no Windows reserved device names).

See `service/README.md` for request/response schemas and all settings.

## MCP/Skill management

- Config metadata and Skill package text are stored in
  `<data_dir>/mcp/configs.json` (schema 1, atomic replacement; limits: 32
  configs, 32 files per config, 96 KiB total, safe relative paths).
- Built-in presets are `ithot_mcp` and `assistant_mcp`; they are always present
  on load and cannot be deleted. Custom configs can define arbitrary
  `skill_id`, `entry_script`, `doc_path`, optional `config_path`,
  `required_modules`, `package_files` and `verify` settings.
- Deployment accepts `{"device_url":"...","config":{...}}` (`credentials` is an
  alias for `config`; only one may be provided). Package files upload to
  `/skills/<skill_id>/...`; an optional JSON config (max 64 KiB) uploads to
  `config_path`. Omitting `config` preserves the existing device file. Device
  config contents are sent only on deploy; responses expose booleans/statistics
  and never echo, log or persist config contents.
- `device_url` must be an `http`/`https` origin (rejecting userinfo, path, query
  and fragment). Device requests disable redirects/proxies; uploads use 32 KiB
  chunks with retries. Status and verification use temporary automation
  rules/schedules that are cleaned up without altering existing rules.

## Deployment scripts

Run from the repository root with the device reachable over Wi-Fi:

```bash
python deploy/http_deploy.py http://<device-ip> [--status|--stop|--start]
python deploy/ithot_skill_deploy.py http://<device-ip> [--status|--verify]
python deploy/assistant_skill_deploy.py http://<device-ip> [--status|--verify]
python deploy/device_backup.py http://<device-ip> [--output DIR] [--exclude PATH]...
```

- `skill_deploy_common.py` holds shared packaging/helper logic for Skill deploy
  scripts (`package_files`, `ensure_parent_directory`, `run_device_lua`,
  `run_helper`; temporary keys use the `skilld_` prefix).
- `deploy/skill_helper.lua` requires `skill_id` and `entry_script`; `doc_path`
  defaults to `SKILL.md`. It publishes uploaded Skill files and supports
  validation/status through temporary automation tasks.
- `deploy/device_backup.py` mirrors the FATFS DATA area into
  `~/esp-claw-backups/<host>-<timestamp>/` using only read-only endpoints
  (`GET /api/status`, `GET /api/files`, `GET /files/...`). It writes
  `manifest.json` with device status, directory listing, sizes and SHA-256.
  Credential files matching `/data/mcp/*/credentials.json` are excluded by
  default; `--include-credentials` includes them and refuses to write inside a
  Git working tree. Admin backups always exclude `/data/mcp/*/credentials.json`
  and every configured `config_path`, and provide no include-credentials option.
- Backups use a Stored (uncompressed) zip containing `files/...` and
  `manifest.json` (schema 1: device status, excluded paths, skipped entries,
  sizes and SHA-256). Temporary data lives under `backups/.tmp-<id>/` and is
  cleaned up on success or failure.

## Testing and verification

Run from the repository root unless noted:

```bash
cd service
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

node --check web/app.js
python -m py_compile ../deploy/skill_deploy_common.py \
  ../deploy/ithot_skill_deploy.py ../deploy/assistant_skill_deploy.py \
  ../deploy/device_backup.py ../deploy/http_deploy.py
git diff --check
```

Integration tests in `service/tests/http_api.rs` use a mock ESP-Claw device to
cover chunk uploads/retries, rule/schedule conflicts, MCP config CRUD,
deploy/status/verify, credential/config backup exclusions, zip/manifest
validation, persistence/reload, cleanup, CSRF and URL/path validation.
