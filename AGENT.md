# Technical Reference

This document collects the implementation, configuration, API, deployment and
testing details for ESP-Claw Personal Assistant. Component-level guides live in
`personal_assistant/README*.md`, `service/README*.md` and `mcp/*/README*.md`.

## Architecture

- `personal_assistant/`: ESP-Claw DATA-area Lua App. It listens to IM/router
  events, auto-starts after boot, stores replies and sidecar files, and talks to
  ESP-Claw Hub over HTTP while the App is running (the Coding monitor keeps
  polling in the background).
- `service/`: Native Rust LAN service (`esp-claw-hub`). It embeds the web admin
  console, Mili/Edge TTS engines, weather proxy, SQLite history, diagnostics,
  Skill/MCP config management, device backup jobs, device music management
  (streamed MP3 upload/list/delete under `/sdcard/music`, never persisted or
  logged by the Hub), device GIF management (in-memory GIF-to-JPEG frame
  conversion and list/replace/delete under `/sdcard/gif`, original GIF never
  persisted or logged by the Hub) and read-only local OpenCode development monitoring
  (`GET /v1/coding/status`, in-memory snapshots from loopback OpenCode).
- `mcp/ithot_mcp/`, `mcp/assistant_mcp/` and `mcp/coding_mcp/`: Device Skills
  deployed to `/skills/<skill_id>/`. Their package files are embedded into the
  service binary with `include_str!`.
- `deploy/`: HTTP control-plane helpers (`http_deploy.py`), Skill deploy
  scripts (`skill_deploy_common.py`, `ithot_skill_deploy.py`,
  `assistant_skill_deploy.py`, `coding_skill_deploy.py`), read-only backup CLI
  (`device_backup.py`) and device-side helper Lua (`skill_helper.lua`,
  `device_runner.lua`, `deploy_helper.lua`).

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
- The read-only development monitor is `GET /v1/coding/status` (same origin as
  `tts_url`, public, no CSRF header). It returns the latest in-memory snapshot
  collected from a loopback-only OpenCode server (`127.0.0.1`/`::1` HTTP Basic
  auth `opencode:<password>`); it never calls a model and stores no source,
  diffs, full conversations, shell commands or secrets. Snapshots keep project
  branch/change stats, up to 12 changed files, the latest session status, up to
  6 tool names with file/URL targets, a cleaned 160-character progress snippet
  and pending permission summary. `monitor.state` is one of
  `disabled`/`starting`/`connected`/`disconnected`/`stale`/`error`; snapshots
  older than 20 s or offline are stale, and sessions idle for 30 minutes show
  `no_activity`. A session is `running` when listed active, when its
  `time.busy` is newer than `time.idle` (including model thinking/streaming),
  or when a recent tool is running/streaming; active sessions are preferred
  during selection. `session.agent` carries the current work mode (`plan`,
  `build`, custom agents). The monitor refreshes on relevant OpenCode SSE events
  (300 ms debounce, ignoring streaming delta events) plus an 8-second baseline.
  The OpenCode password comes from `OPENCODE_PASSWORD` or
  `%USERPROFILE%\.config\opencode\service.json` (`password`), in memory only.
  Admin connectivity test: `POST /api/coding/test` (optional `opencode_url` /
  `project_dir` overrides). Named monitor configurations (up to 50, stored in
  SQLite `coding_configs`) are managed from the Coding monitor tab via
  `GET/POST /api/coding/configs`, `DELETE /api/coding/configs/{id}` and
  `POST /api/coding/configs/{id}/activate`; activation applies and persists
  the configuration live.
- Admin console: embedded Tailwind CSS 4 + DaisyUI 5 page at
  `http://<host>:5000`. Tabs: Overview, Settings, Coding monitor, Preview,
  Recent requests, Diagnostics, Device. Mutating admin requests require header
  `X-Requested-With: esp-claw-hub` (legacy `esp-claw-tts` accepted) and a
  same-origin `Origin` header. Use only on a trusted LAN. The Device tab has
  five sub-tabs: Device page / MCP configs / Backups / Music / GIF, preserving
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
| `TTS_MILI_DEFAULT_SPEED` | `1.0` | Default Mili speed (0.5–2.0) |
| `TTS_EDGE_DEFAULT_SPEED` | `1.0` | Default Edge speed (0.5–2.0) |
| `EDGE_DEFAULT_PITCH` | `0` | Default Edge pitch offset (-100–100 Hz) |
| `EDGE_DEFAULT_VOLUME` | `0` | Default Edge volume offset (-100–100%) |
| `TTS_DEFAULT_SUMMARY_STRATEGY` | `truncate` | Default summary strategy (`truncate`/`head_tail`/`first_key`/`items`/`auto`) |
| `TTS_DEFAULT_FORMAT` | `wav` | Default output format (`wav`/`mp3`) |
| `MILI_MODEL_DIR` | `<data_dir>/models/mili/` | Mili model directory |
| `CODING_ENABLED` | `false` | Enable read-only local OpenCode monitoring |
| `CODING_OPENCODE_URL` | `http://127.0.0.1:4096` | Loopback-only OpenCode server origin |
| `CODING_PROJECT_DIR` | repository root | Default monitored project directory |
| `OPENCODE_PASSWORD` | unset | OpenCode Basic auth password (memory only; falls back to `~/.config/opencode/service.json`) |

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
- `start_page`: `chat`/`weather`/`todo`/`capsule`/`music`/`coding`/`gif`
  (default `chat`; legacy `home`/`schedule` map to `chat`).
- `idle_screensaver`, `idle_delay_ms`, `gif_idle_delay_ms` (default `60000`,
  `1000..3600000`; independent GIF idle overlay timer), `tts_segment` (set
  `false` to disable segmented playback), `tts_retry_cooldown_ms`,
  `assistant_refresh_ms` (10000–3600000; otherwise uses `assistant.json`
  `weather.refresh_minutes`, 5–360, default 15).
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
playing (manual pauses stay paused). GIF frames live under `<DATA>/gif` (on the
device `/sdcard/gif`) as a single active JPEG frame package plus manifest,
validated by `assistant/gif_library.lua` and played by
`assistant/page_gif.lua` (one frame loaded and immediately released per
draw). The GIF page is a normal non-cycling menu page; when a valid GIF exists
it also takes part in a separate idle timer (`gif_idle_delay_ms`, default
60000 ms) that suppresses the clock screensaver. An idle GIF is drawn as a
temporary overlay without changing page/menu/question state or stopping
music/TTS; its first touch only exits and restores the previous view. New
replies and Coding progress still preempt it, and a manually opened GIF page
never auto-returns. For the lifetime of the assistant App, the
Coding page polls `GET /v1/coding/status` (derived from `tts_url` on the same
origin) every about 2.5 s using a short-lived child job; it shows the
development overview, keeps the snapshot in memory only, and does not modify
`assistant.json` or write result files. Leaving the page does not stop
background polling; only closing the page/App cancels in-flight requests and
stops polling. New non-empty per-project `session.progress` updates
auto-switch to the Coding page from any page, close the menu and exit the
screensaver, with Chat taking priority if a new reply and a Coding update
arrive in the same round. The `coding_mcp` Skill exposes the read-only `status`
action for conversation queries using the same endpoint.

## Admin and device HTTP APIs

Public speech and device-facing endpoints include:

- `GET /health`
- `POST /v1/audio/speech`, `POST /v1/audio/resolve`
- `POST /v1/assistant/weather`
- `GET /v1/coding/status` (read-only in-memory development snapshot; the device
  App keeps polling it in the background while running and auto-switches to new
  project progress)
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
- Development monitoring: `POST /api/coding/test` (read-only OpenCode
  connectivity check, optional `opencode_url`/`project_dir`).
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
- Device GIF: `GET /api/device/gif` (returns
  `{device_url, gif:{package,source_name,source_bytes,width,height,frame_count,duration_ms,size}|null,
  total_bytes, free_bytes}`), `POST /api/device/gif/upload` (raw GIF body;
  query `device_url`, `name`, `size`, optional `overwrite=1`; 409 on existing
  active GIF without `overwrite=1`; max 20 MiB original, 1024 px max edge,
  120 source frames, about 8 fps sampling, 10 MiB converted), and
  `DELETE /api/device/gif` (recursively removes `/gif` packages and marker).
  The Hub decodes in two passes in memory: validate limits and accumulate
  delays, then sample frames at ~8 fps, merge consecutive identical sampled
  frames, blend transparency over `#F2EFE7`, downscale longest edge to 360
  without upscaling, and encode JPEG quality 82. Device layout is
  `/gif/<package>/fNNNN.jpg` plus `manifest.json`, with `/gif/active` written
  last; replacements keep the old package if any step fails. The original GIF
  is never persisted or logged.

See `service/README.md` for request/response schemas and all settings.

## MCP/Skill management

- Config metadata and Skill package text are stored in
  `<data_dir>/mcp/configs.json` (schema 1, atomic replacement; limits: 32
  configs, 32 files per config, 96 KiB total, safe relative paths).
- Built-in presets are `ithot_mcp`, `assistant_mcp` and `coding_mcp`; they are
  always present on load and cannot be deleted. `coding_mcp` (`开发监控`) has
  no `config_path`, requires `http`, `json` and `storage`, and verifies with the
  read-only `{"action":"status"}` call. Custom configs can define arbitrary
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
python deploy/coding_skill_deploy.py http://<device-ip> [--status|--verify]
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
  ../deploy/coding_skill_deploy.py ../deploy/device_backup.py \
  ../deploy/http_deploy.py
git diff --check
```

Integration tests in `service/tests/http_api.rs` use a mock ESP-Claw device to
cover chunk uploads/retries, rule/schedule conflicts, MCP config CRUD,
deploy/status/verify, credential/config backup exclusions, zip/manifest
validation, persistence/reload, cleanup, CSRF and URL/path validation.
`service/src/coding.rs` also has mock OpenCode tests covering URL/directory
validation, Basic auth, VCS/session/tool/progress mapping, pending permissions,
401 handling without leaking the password and snapshot redaction.
