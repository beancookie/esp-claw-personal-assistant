# ESP-Claw Hub LAN Service (Rust)

[English](README.md) | [简体中文](README.zh-CN.md)

ESP-Claw Hub is a native Rust LAN background service for the ESP-Claw Personal
Assistant and device management. Its TTS side defaults to the native-Rust Mili TTS engine (Mandarin),
offers Microsoft Edge TTS when explicitly requested, and keeps the existing
OpenAI-compatible `/v1/audio/speech` contract. Mili runs GGUF models with
`zh_frontend` and `chibi-tts` and encodes WAV or MP3 in pure Rust; Edge returns
MP3 or WAV decoded/re-encoded in memory with Symphonia + hound. No Python,
Docker, ffmpeg or temporary audio files are needed. The same service also
provides the LAN web admin console, Skill/MCP configuration management,
diagnostics and read-only device backups.

## Features

- **Mili TTS by default, optional Edge**: `default_engine` defaults to `mili`
  with Mandarin voices `suqing` (default), `linxi` and `luchuan`; `edge`
  selects Microsoft Edge TTS. Mili models come from Hugging Face
  `kevinzhow/mili-tts`, are stored under `<data_dir>/models/mili/` (override
  with `MILI_MODEL_DIR`), and are downloaded lazily with fixed SHA-256
  verification and atomic writes. Mili never falls back to Edge: text without
  Hanzi returns 400, and Mili synthesis failures return 502. Invalid Mili
  voices also return 400. Edge streams MP3 chunks and retries transient
  websocket failures automatically (up to 3 attempts).
- **WAV by default, MP3 optional**: `response_format: "wav"` returns 16-bit
  mono 24 kHz WAV; `response_format: "mp3"` returns Mili's pure-Rust MP3 or
  Edge's original MP3. Legacy Edge voices (`zf_001`,
  `zh_CN-huayan-medium`) resolve to the configured Edge default voice. Mili
  voice names are case-insensitive.
- **Segmented playback and caching**: supports `segment`, `label`, and the
  legacy `X-TTS-Segment-*` / `X-TTS-Total-Chars` / `X-Spoken-Chars` response
  headers. Segments are de-duplicated in flight, prefetched concurrently with
  a configurable limit, and cached in memory with TTL + LRU eviction; failed
  segments are not cached. An optional persistent audio cache (off by default)
  stores results under `<data_dir>/cache/audio/` keyed by text, engine, voice,
  speed and format, with a 7-day default TTL and 256 MiB cap, LRU eviction and
  atomic temp-file + rename writes; disk failures silently fall back to direct
  synthesis.
- **Summary strategies**: `summary_strategy` supports `truncate` (default,
  legacy behavior), `head_tail`, `first_key`, `items` and `auto`. The preview
  page shows the effective spoken text and segments before synthesis.
- **Label profiles and priority (backend compatibility API)**: the SQLite
  `label_profiles` table matches labels exactly or by substring and configures
  `voice`, `speed`, `max_chars`, `summary_strategy`, `priority` (`normal`/`high`)
  and `interrupt_policy` (`interrupt`/`queue`/`drop`). Explicit request fields
  override profile values. The lightweight public `POST /v1/audio/resolve`
  endpoint returns the match and priority; speech responses add `X-TTS-Preset`,
  `X-TTS-Priority` and `X-TTS-Max-Chars`. The admin UI does not expose label or
  label-profile management.
- **Recent requests and storage governance**: SQLite schema v5 adds query
  indexes plus `summary_strategy`, `preset`, `cache_hit`, `synth_text` and
  `segments_json` columns while keeping raw per-segment input, label, spoken
  text, audio BLOB and `has_audio`. Supports text search,
  label/format/status/time filters, sorting, paging, single/batch delete,
  filtered or full clear, and trims oldest records to configurable row count
  (default 100) and byte caps (default 64 MiB), reclaiming SQLite space after
  cleanup and at startup. The admin requests list groups a segmented reply into
  one logical request (`GET /api/requests?grouped=1`, server-side before
  filtering/sorting/pagination while per-segment storage stays unchanged):
  each row/card shows the `#first–#last` ID range, only the full synthesized
  sentence, a complete/incomplete progress badge, and merged group audio only
  when all segments have audio. Inline expansion and the detail drawer list
  every segment with each attempt's status, error and per-segment audio
  (including retries and missing segments, without a “current synthesis”
  highlight; legacy rows without saved segment details show an explicit
  notice). Filters, sorting, pagination, selection/delete, filtered/full clear
  and CSV/JSON export operate on logical groups; CSV adds segment progress and
  member segment IDs and neither format shows label fields. The legacy
  ungrouped API remains unchanged.
- **Stateless weather proxy**: `POST /v1/assistant/weather` queries Open-Meteo
  on behalf of a LAN device with the request's own `location` string (geocoded
  by Open-Meteo) or explicit `latitude`/`longitude`, and `celsius`/`fahrenheit`
  unit. It returns current conditions plus up to four daily forecasts as one
  bounded JSON document. The service keeps no assistant settings, todos,
  capsules, calendar data or weather result cache and stores nothing for this
  feature in SQLite; weather configuration, todos and capsules live only on the
  device. Devices only
  contact the same host as their configured `tts_url` and store no third-party
  API keys.
- **Read-only OpenCode development monitor**: when enabled in the dedicated
  Coding monitor tab (`coding_enabled`, loopback-only `coding_opencode_url`,
  `coding_project_dir`), the Hub collects project/branch/change stats, current
  or latest OpenCode session status/work mode, progress summary or the latest
  bounded user prompt while it is newer than assistant progress, recent
  tool/file targets and pending permission requests from a local loopback
  OpenCode server using Basic auth (`opencode:<password>` from
  `OPENCODE_PASSWORD` or `%USERPROFILE%\.config\opencode\service.json`).
  Each actively monitored project runs its own connection, event-stream and
  reconnect task, with up to 16 projects monitored concurrently. Snapshots are
  bounded and kept in memory only; source code, diffs, full conversations, shell
  command text and secrets are never stored, logged or exposed. The tab also
  maintains up to 50 named monitor configurations (name, enabled flag,
  `monitored` flag, OpenCode URL and project directory) in SQLite, split into
  two side-by-side sections—history on the left and monitored on the right—with
  `←`/`→` buttons to move projects between them; moving into a full 16-project
  monitored set is rejected with a notice. History entries keep configuration
  only and are neither collected nor
  pushed. The device Coding page polls the public `GET /v1/coding/status`
  endpoint (all monitored projects in the `projects` summary array, or full
  detail for one project via `?project=<id>`), and the built-in `coding_mcp`
  Skill queries the same endpoint read-only.
- **Diagnostics and metrics**: server (`tts.log`) and device-reported
  (`device.log`) log tail reading with level/keyword filters, request
  count/failure rate/average synthesis time/cache hit rate metrics, and
  database, WAL/SHM, server/device log and persistent cache directory size
  statistics.
- **LAN device scanning and TTS auto-configuration (service finds device)**:
  the Device tab scans private IPv4 ranges for ESP-Claw devices (by default
  each local LAN interface's `/24`, with address count, concurrency and
  timeout caps), probes `GET http://<ip>/api/status` and validates the
  ESP-Claw status fields (`firmware_version`, `storage_base_path`,
  `runtime_ready`). Selecting a scanned device applies its address in the
  admin console and automatically writes this service's LAN-reachable speech
  URL (`tts_url` and derived `tts_resolve_url`) into the device's
  `/data/personal_assistant/config.json`, preserving all other keys (including
  `tts_api_key`, voice and speed). The console intentionally has no manual
  device address input; use the optional scan subnet field for reachable
  private CIDRs. Remote API callers can trigger the same flow with
  `POST /api/devices/scan` and `POST /api/device/configure`, both protected by
  the admin CSRF/Origin checks.
- **Admin console**: a built-in Chinese web UI and admin API at
  `http://<host>:5000` (Tailwind CSS 4 + DaisyUI 5, embedded in the binary),
  reachable from loopback and the LAN. The page is organized into tabs
  (Overview / Settings / Coding monitor / Preview / Recent requests /
  Diagnostics / Device) and embeds the device management page, preserving
  existing tab IDs, hash routing, keyboard navigation and lazy iframe loading.
  It also supports system/light/dark themes, unsaved-settings leave warnings
  (independent for Settings and Coding monitor), independent
  server/device log auto-follow, pause, copy and download, and a LAN device
  scanner with click-to-select device storage and automatic TTS configuration.
  Personal-assistant weather, todos and capsules are intentionally not
  configured in the admin console.
  The Device tab is split into five sub-tabs — Device
  page / MCP configs / Backups / Music / GIF — keeping the embedded device admin page and
  providing multi-config Skill/MCP CRUD plus status/deploy/verify controls
  (including built-in ITHOT MCP, Assistant MCP and Coding Monitor presets;
  none needs a device config file), read-only device backups with
  progress, download and delete (backups always exclude
  `/data/mcp/*/credentials.json` and every configured MCP config path, and offer
  no include-credentials option), and device music management for `.mp3` files
  under `/sdcard/music` with multi-select sequential upload, per-file
  progress/success/failure status, refresh, overwrite and delete confirmations,
  empty state and device storage usage from `/api/status`. Uploaded music is
  streamed to the device only and never stored in the Hub database/disk or
  logged. The GIF sub-tab uploads one animated GIF at a time, replaces or
  deletes it, and shows the converted frame package metadata and device
  storage; conversion happens in Hub memory and the original GIF is never
  persisted or logged.
  Mutating admin requests require `X-Requested-With: esp-claw-hub` (legacy
  `esp-claw-tts` is still accepted) and a
  same-origin `Origin`; use it only on a trusted LAN.
- **Windows desktop integration**: tray icon, single-instance behavior,
  left click opens the admin page, tray menu can open the data folder, restart
  or exit. `--restart` replaces a running instance; optional autostart uses
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (disabled by default).
- **Local persistence**: settings, label profiles, named coding monitor
  configurations and recent request records are stored in `tts.db` (SQLite);
  server logs go to `logs\tts.log` and
  device-reported logs go to `logs\device.log`, each rotating to a `.1` file.

## Build

Requires Rust 1.88+ (edition 2024) on Windows. `windres` (MinGW) is used by
`build.rs` to embed `assets/esp-claw-hub.ico`; if it is missing the build still
succeeds with the runtime icon fallback.

```powershell
cd service
cargo build --release
.\target\release\esp-claw-hub.exe
```

The frontend is already built and `web/styles.css` is committed, so `cargo
build` does not need Node. Only after editing `web/` or `tailwind.css`:

```powershell
npm ci
npm run build
```

Run checks:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
node --check web/app.js
```

## Usage

```powershell
# Normal launch: tray icon + opens http://127.0.0.1:5000
.\target\release\esp-claw-hub.exe

# Background start without opening the browser, custom port/data folder
.\target\release\esp-claw-hub.exe --no-open --port 5000 --data-dir D:\tts-data

# Console debugging (attaches console output)
.\target\release\esp-claw-hub.exe --console --no-open
```

Options:

| Option | Description |
| --- | --- |
| `--console` | Attach to the parent console for debugging |
| `--no-open` | Do not open the admin page in the browser |
| `--port <PORT>` | Listen port, default `5000` |
| `--data-dir <DIR>` | Data directory, default `%LOCALAPPDATA%\esp-claw-hub\` |
| `--restart` | Ask an existing instance to exit before starting (internal) |

Default data directory layout (on first start the legacy
`%LOCALAPPDATA%\esp-claw-tts\` directory is moved here when the new
directory does not exist yet):

- `tts.db` (plus WAL/SHM files) — SQLite settings, label profiles and recent
  request records (raw input and TTS audio)
- `logs\tts.log`, `logs\tts.log.1` — rotating server logs (about 2 MiB per file)
- `logs\device.log`, `logs\device.log.1` — rotating device-reported logs (about 2 MiB per file)
- `cache\audio\` — audio files when the persistent cache is enabled
- `models\mili\` — lazily downloaded, SHA-256-verified Mili yomi/voice GGUF models (override with `MILI_MODEL_DIR`)
- `backups\` — admin device backups as `<id>.zip` plus `<id>.json` metadata and active temp folders
- `mcp\configs.json` — non-sensitive MCP/Skill config metadata and package file text (never device credentials or JSON config payloads)

## HTTP API

Binding is `0.0.0.0:<port>` so LAN devices and browsers can reach the service.
Mutating admin POSTs require `X-Requested-With: esp-claw-hub` (legacy
`esp-claw-tts` is still accepted) and, when present,
an `Origin` matching the request host or a loopback origin; other cross-origin
requests are rejected with HTTP 403. Use the admin console only on a trusted
LAN.

| Endpoint | Access | Purpose |
| --- | --- | --- |
| `GET /health` | LAN + loopback | Health and capability info (`engine`, `default_engine`, `available_engines`, `engine_defaults`, `formats: ["mp3","wav"]`) |
| `POST /v1/audio/resolve` | LAN + loopback | Resolve label profile, effective parameters and priority without synthesis |
| `POST /v1/audio/speech` | LAN + loopback | OpenAI-compatible speech synthesis |
| `POST /v1/device/logs` | LAN + loopback | Ingest bounded device log batches (no admin header required) |
| `POST /v1/assistant/weather` | LAN + loopback | Stateless weather proxy to Open-Meteo using request parameters; no assistant data is stored |
| `GET /v1/coding/status` | LAN + loopback | Read-only in-memory OpenCode snapshot for the default/current or requested monitored project, always including all monitored projects in `projects`; `?project=<id>` returns that project's full detail and 404 JSON when unknown (no CSRF header, never calls OpenCode) |
| `GET /` | LAN + loopback | Embedded admin page |
| `GET /api/status`, `GET/POST /api/settings` | LAN + loopback | Runtime status, storage stats, settings read/write (including `coding_enabled`/`coding_opencode_url`/`coding_project_dir`) |
| `POST /api/coding/test` | LAN + loopback | Read-only OpenCode connectivity test; optional `opencode_url`/`project_dir` overrides |
| `GET /api/coding/configs` | LAN + loopback | List saved named coding monitor configurations plus `max_configs`, `max_monitored` (16) and `monitored_count` |
| `POST /api/coding/configs` | LAN + loopback | Create (`id <= 0`) or update a named coding monitor configuration, optionally with `monitored` (400 when exceeding the 16-project monitored cap) |
| `DELETE /api/coding/configs/{id}` | LAN + loopback | Delete a single named coding monitor configuration |
| `POST /api/coding/configs/{id}/monitor` | LAN + loopback | Move a configuration between monitored and history using `{"monitored": true/false}`; rejects moving into a full 16-project monitored set |
| `POST /api/coding/configs/{id}/activate` | LAN + loopback | Apply a saved coding monitor configuration live and persist it as current settings |
| `GET /api/voices?engine=mili\|edge` | LAN + loopback | Voice catalog and default voice for the selected engine (defaults to the server default engine) |
| `POST /api/test` | LAN + loopback | Admin audio preview |
| `POST /api/text/preview` | LAN + loopback | Effective spoken text and segments for a strategy |
| `GET /api/requests` | LAN + loopback | Recent requests with filters/search/paging (`requests`, `total`, `limit`, `offset`; each item includes `synth_text`). `grouped=1` returns one logical request per segmented reply group (`grouped: true`, group fields plus `segment_ids`/`members`) |
| `GET /api/requests/{id}` | LAN + loopback | One request with its saved full segment list (`segments`; `null` for legacy rows without saved details) |
| `DELETE /api/requests/{id}` | LAN + loopback | Delete one legacy per-segment recent request |
| `DELETE /api/requests/group/{id}` | LAN + loopback | Delete a logical group (every segment row) by its leader ID |
| `POST /api/requests/delete` | LAN + loopback | Batch delete by `{"ids":[...]}` (per-segment IDs) |
| `POST /api/requests/clear` | LAN + loopback | Clear by filters; empty object clears all. `{"grouped":true,...}` clears matching logical groups and returns `removed` (groups) and `removed_segments` (rows) |
| `GET /api/requests/{id}/audio` | LAN + loopback | Stored TTS audio file for one segment row |
| `GET /api/requests/group/{id}/audio` | LAN + loopback | Merged audio for a complete logical group (concatenated MP3 or rewritten PCM WAV; 409 when incomplete) |
| `GET /api/profiles` | LAN + loopback | List label profiles |
| `POST /api/profiles` | LAN + loopback | Create (`id <= 0`) or update a label profile |
| `DELETE /api/profiles/{id}` | LAN + loopback | Delete a label profile |
| `POST /api/profiles/resolve` | LAN + loopback | Preview label match and effective parameters |
| `GET /api/logs` | LAN + loopback | Rotating server log tail with `lines`/`level`/`q` |
| `GET /api/device-logs` | LAN + loopback | Rotating device-reported log tail with `lines`/`level`/`q` |
| `POST /api/devices/scan` | LAN + loopback | Scan private IPv4 ranges for ESP-Claw devices (optional `{"subnet":"192.168.1.0/24"}`, default local `/24`s) |
| `POST /api/device/configure` | LAN + loopback | Verify `device_url` via `/api/status` and write this service's LAN `tts_url` into device `/data/personal_assistant/config.json` |
| `GET /api/device/mcp/configs` | LAN + loopback | List MCP/Skill configs (always includes the built-in `ithot_mcp`, `assistant_mcp` and `coding_mcp` presets) |
| `POST /api/device/mcp/configs` | LAN + loopback | Create an MCP/Skill config |
| `GET/PUT/DELETE /api/device/mcp/configs/{id}` | LAN + loopback | Read, update or delete a config (built-in preset cannot be deleted) |
| `GET /api/device/mcp/configs/{id}/status` | LAN + loopback | Deployment status of a config on the device (`device_url`) |
| `POST /api/device/mcp/configs/{id}/deploy` | LAN + loopback | Upload that config's Skill package and publish it, optionally updating the device JSON config |
| `POST /api/device/mcp/configs/{id}/verify` | LAN + loopback | Run the config's verification script/arguments |
| `POST /api/device/backups` | LAN + loopback | Start a read-only device backup job (202 + job status; one job at a time) |
| `GET /api/device/backups` | LAN + loopback | List backup jobs and persisted backup metadata |
| `GET /api/device/backups/jobs/{id}` | LAN + loopback | Poll backup job progress/result |
| `GET /api/device/backups/{id}/download` | LAN + loopback | Download the backup zip (`files/...` plus `manifest.json`) |
| `DELETE /api/device/backups/{id}` | LAN + loopback | Delete a stored backup (running jobs cannot be deleted) |
| `GET /api/device/music` | LAN + loopback | List `.mp3` files under device `/music` as `{device_url, files:[{name,path,size}], total_bytes, free_bytes}` |
| `POST /api/device/music/upload` | LAN + loopback | Stream one MP3 request body to the device (`device_url`, `name`, `size`, optional `overwrite=1`); returns 409 on same-name conflict without confirmation |
| `DELETE /api/device/music/{name}` | LAN + loopback | Delete one MP3 from device `/music` (idempotent when missing) |
| `GET /api/device/gif` | LAN + loopback | Inspect the active GIF frame package and device storage |
| `POST /api/device/gif/upload` | LAN + loopback | Convert one raw GIF request body in memory and upload the JPEG frame package (`device_url`, `name`, `size`, optional `overwrite=1`); 409 if an active GIF exists without confirmation |
| `DELETE /api/device/gif` | LAN + loopback | Recursively delete `/gif` packages and the active marker (idempotent when missing) |
| `GET /api/metrics` | LAN + loopback | Request, cache and storage metrics |
| `POST /api/cache/reset` | LAN + loopback | Clear both memory segment cache and persistent audio cache |
| `GET/POST /api/autostart` | LAN + loopback | Read/update Windows autostart |
| `POST /api/open-data` | LAN + loopback | Open the data folder |
| `POST /api/restart`, `POST /api/shutdown` | LAN + loopback | Restart or stop the service |

Example synthesis request:

```powershell
$body = '{"input":"你好，这是语音播报测试。","response_format":"wav","label":"测试"}'
Invoke-WebRequest -UseBasicParsing -Method POST `
  -Uri http://127.0.0.1:5000/v1/audio/speech `
  -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes($body)) `
  -OutFile hello.wav
```

Request fields preserve the legacy contract: `input` (required, max 32 KiB
UTF-8), `response_format` (`wav` default, or `mp3`), `voice`, `speed`
(0.5–2.0), `max_chars` (20–2000, default 300), `segment`, `label`,
`summary_strategy`, `engine` (`mili` default or `edge`; legacy `model` is
accepted for compatibility). Mili requests with pure-English/no-Hanzi text or
synthesis failures fall back to Edge while keeping the logical `mili` engine
and requested voice in headers, cache keys and history. Invalid
`summary_strategy`, engine or voice values return 400; errors are JSON
`{"detail":"..."}` (400/502/503).

Summary strategies operate on cleaned body text; the label prefix is added
separately (up to 80 chars):

| Strategy | Behavior |
| --- | --- |
| `truncate` | Default; sentence/word-aware truncation within the budget, legacy behavior |
| `head_tail` | Keeps roughly the first 60% and the tail joined by `……`, within `max_chars` |
| `first_key` | Keeps opening sentences and selects sentences containing keywords, numbers, percentages or earlier positions |
| `items` | Extracts list, numbered, heading, quote or table lines, truncates each and joins with `；`; falls back to `first_key` without list structure |
| `auto` | Uses `items` when list structure exists, otherwise `first_key` |

For segmented playback request `segment: 0`, `1`, ... until
`X-TTS-Segment-Count`; responses include `X-TTS-Segment-Index`,
`X-TTS-Segment-Count`, `X-TTS-Total-Chars`, `X-Audio-Format`, `X-TTS-Engine`,
`X-TTS-Voice`, `X-TTS-Max-Chars`, `X-TTS-Priority`, `X-Spoken-Chars` and
`Cache-Control: no-store`, plus `X-TTS-Preset` when a label profile matched.

### Label profiles and resolution

`POST /api/profiles` fields are `id`, `name`, `match_kind` (`exact`/`contains`),
`pattern`, `enabled`, `voice`, `speed`, `max_chars`, `summary_strategy`,
`priority`, `interrupt_policy` and `sort_order`. Matching is case-insensitive;
when several profiles match, the order is exact over contains, longer pattern,
smaller `sort_order`, smaller `id`. Explicit request `voice`/`speed`/
`max_chars`/`summary_strategy` override profile values; `priority` and
`interrupt_policy` come from the matched profile, defaulting to
`normal`/`interrupt`.

`POST /v1/audio/resolve` accepts `label` plus optional `engine`/`voice`/
`speed`/`max_chars`/`summary_strategy` and returns:

```json
{
  "status": "ok",
  "preset": "urgent",
  "matched": true,
  "priority": "high",
  "interrupt_policy": "interrupt",
  "engine": "mili",
  "voice": "suqing",
  "speed": 1.1,
  "max_chars": 80,
  "summary_strategy": "first_key"
}
```

Devices use `priority`/`interrupt_policy` to interrupt, queue or drop replies;
older services without this endpoint should fall back to normal priority.

### Recent request filters and diagnostics

`GET /api/requests` supports `q` (case-insensitive search across `input_text`,
`spoken_text` and `input_label`), `label` (substring), `format` (`wav`/`mp3`),
`status` (`success`/`ok`/`2xx`, `failed`/`failure`/`error` or an HTTP code),
`from_ms`/`to_ms` (inclusive), `sort` (`time`/`created_at`/`id`/`elapsed_ms`/
`elapsed`/`bytes`/`status`), `order` (`asc`/`desc`, default newest first),
`limit` (default 100, max 500), `offset` and `grouped=1`. Invalid `sort`/`order`
values return 400. Each listed item includes the full synthesized sentence
`synth_text`. `GET /api/requests/{id}` returns that item plus the saved segment
list `segments` (empty array when unsegmented, `null` for legacy records
without saved segment details). `POST /api/requests/clear` accepts the same
filters; no filters deletes all.

With `grouped=1`, rows are grouped server-side before filter/sort/pagination
and `total` counts logical groups. Segmented rows join a group when their
`input_text`, `input_label`, `spoken_text`, `segments_json`, voice/format/engine/
speed, `summary_strategy`, `preset`, character counts and `segment_count`
match, their segment indexes progress contiguously (retries and failed attempts
attach to the same segment), and the gap since the previous member is at most
30 minutes; a new segment 0 after an existing successful segment 0 starts a new
group, and unsegmented rows stay standalone. Each group uses the earliest
member row ID as stable leader `id`, lists all member row IDs in `segment_ids`,
uses the representative successful member ID as `detail_id` for the existing
`GET /api/requests/{id}` detail endpoint, and exposes `members` (per-segment
ID, status, timing, bytes, cache hit, audio flag, error and `synth_text`),
`started_at` (earliest), `created_at` (latest), `complete` (all segments
`0..segment_count-1` have successful audio), `successful_segments`,
`received_segments`, `segment_count`, `has_audio` and `has_full_audio`.
Filtering and sorting use group aggregates (time range matches any member).
`DELETE /api/requests/group/{id}` removes the whole group and returns
`removed` segment-row count; `GET /api/requests/group/{id}/audio` returns the
concatenated final-segment audio (MP3 concatenates payloads with ID3v2/ID3v1
tags stripped; WAV validates matching PCM format and rewrites the RIFF header)
and returns 409 for incomplete or format-mismatched groups so the UI falls back
to per-segment audio. Legacy ungrouped endpoints and responses remain
unchanged.

`GET /api/logs` supports `lines` (default 200, 1–5000), `level` (minimum level
such as `WARN`) and `q`, tails the current and rotated server logs and returns
`lines`, `file_bytes`, `rotated_bytes` and `truncated`.

Device-side logs are collected through the public LAN endpoint
`POST /v1/device/logs`. It accepts JSON such as
`{"device":"kitchen","entries":[{"level":"INFO","message":"..."}]}` (at most
200 entries per request; blank messages are ignored and messages are
normalized/truncated to 2048 characters). The server prefixes each line with
its receive timestamp and a normalized `[INFO]`/`[WARN]`/`[ERROR]` level and
appends it to `logs\device.log`, rotating at about 2 MiB. Device clients send
only log text and must never include credentials or tokens. The endpoint does
not require the admin CSRF header so LAN devices can post directly.
`GET /api/device-logs` uses the same `lines`/`level`/`q` filters and response
shape as `/api/logs`. The Diagnostics tab shows separate “服务端日志” (server)
and “设备端日志” (device) panels with independent filters, auto-follow, pause,
copy and download; storage statistics include `device_log_bytes` and
`device_log_rotated_bytes`.

`GET /api/metrics` returns retained-request `total`, `succeeded`, `failed`,
`failure_rate`, `avg_elapsed_ms`, `max_elapsed_ms`, `cache_hits`,
`cache_hit_rate`, plus memory cache, persistent cache and storage statistics.

### Personal assistant weather proxy

`POST /v1/assistant/weather` is public (no admin CSRF header) so LAN devices
can query current weather with their local settings. The request body is a
JSON object:

```json
{"location": "Shanghai", "unit": "celsius"}
```

`location` is a city/place string (maximum 80 characters, geocoded by
Open-Meteo) and/or an explicit `latitude`/`longitude` pair (both must be
provided; `-90..90` and `-180..180`). A location label is optional when using
coordinates. `unit` is `celsius` (default) or `fahrenheit`. On success the
response is:

```json
{
  "ok": true,
  "version": 1,
  "generated_at": 1798500000000,
  "weather": {
    "location": "Shanghai", "temperature": 21.5, "apparent_temperature": 20.8,
    "humidity": 55, "wind_kmh": 8, "condition": "晴", "condition_en": "Clear",
    "icon": "sun", "unit": "celsius", "high": 24, "low": 15, "is_day": true,
    "daily": [{"date": "2026-12-29", "condition": "晴", "condition_en": "Clear",
               "icon": "sun", "high": 24, "low": 15, "precip_probability": 10}]
  }
}
```

On failure the response is `{"ok":false,"code":"...","message":"..."}` with
HTTP 400 for `invalid_args`/`not_configured`, 404 for `not_found`, 504 for
`timeout`, 413 for `too_large` and 502 for upstream/format
errors (`http_error`, `network_error`, `parse_error`, `request_error`). The
proxy is fully stateless: it keeps no weather cache, does not persist settings,
todos or capsules, and has no `/api/assistant/*` endpoints or admin tab. Device scripts
derive `POST /v1/assistant/weather` from the configured `tts_url` (or
`tts_resolve_url`) host (same scheme, host and port), so no extra endpoint
setting or third-party credential is required on the device. Weather
configuration, todos and capsules live only in the device's local
`assistant.json` and are managed through the device Agent with the
`assistant_mcp` Skill.

### Development monitor (OpenCode)

`GET /v1/coding/status` is public (no admin CSRF header) and returns the latest
in-memory snapshot without contacting OpenCode. Each monitored configuration is
collected independently; `?project=<id>` returns that monitored project's full
detail (keeping the legacy top-level fields and the `projects` summary array),
while an unknown id returns 404 JSON with `status: "error"` and the current
`projects` summaries. `POST /api/coding/test` is an
admin endpoint that performs a read-only connectivity check using the saved
settings or optional `{"opencode_url":"...","project_dir":"..."}` overrides and
returns `ok`, `opencode_version`, `opencode_url`, `project_dir`,
`project_exists`, `branch`, `changed_files`, `auth_configured` and `message`.
OpenCode URLs must be `http`/`https` loopback origins (`127.0.0.1` or `::1`)
with no path, query, fragment or credentials. The Basic auth password is read
from `OPENCODE_PASSWORD`, falling back to `password` in
`%USERPROFILE%\.config\opencode\service.json`, and is kept in memory only.

Snapshot shape:

```json
{
  "status": "ok",
  "enabled": true,
  "project_id": 7,
  "project_name": "demo-project",
  "server_time_ms": 1798500000000,
  "monitor": {
    "state": "connected",
    "connected": true,
    "stale": false,
    "updated_at_ms": 1798500000000,
    "age_ms": 500,
    "last_error": "",
    "opencode_version": "2.6.7",
    "opencode_url": "http://127.0.0.1:4096",
    "project_dir": "/work/demo-project"
  },
  "project": {
    "name": "demo-project",
    "directory": "/work/demo-project",
    "branch": "main",
    "default_branch": "main",
    "branches": ["main", "origin/main"],
    "changed_files": 2,
    "additions": 34,
    "deletions": 5,
    "files": [{"file": "src/lib.rs", "additions": 30, "deletions": 5, "status": "modified"}]
  },
  "session": {
    "id": "ses_...",
    "title": "Implement monitor",
    "status": "running",
    "status_label": "运行中",
    "agent": "build",
    "model": "provider/model",
    "created_at_ms": 1798490000000,
    "updated_at_ms": 1798499990000,
    "progress": "Cleaned latest assistant progress snippet",
    "user_input": "Latest user prompt (kept only while newer than progress)",
    "current_tool": "edit",
    "current_tool_status": "running",
    "current_file": "src/lib.rs",
    "tools": [{"name": "edit", "status": "running", "target": "src/lib.rs"}]
  },
  "permission": {
    "pending": false,
    "count": 0,
    "action": "",
    "resources": [],
    "message": ""
  },
  "projects": [
    {
      "id": 7,
      "name": "demo-project",
      "monitor": {"state": "connected", "connected": true, "stale": false, "updated_at_ms": 1798500000000, "age_ms": 500, "last_error": ""},
      "project": {"name": "demo-project", "branch": "main", "changed_files": 2, "additions": 34, "deletions": 5},
      "session": {"status": "running", "status_label": "运行中", "title": "Implement monitor", "progress": "Cleaned latest assistant progress snippet", "user_input": "", "updated_at_ms": 1798499990000},
      "permission": {"pending": false, "count": 0}
    }
  ]
}
```

- `monitor.state` is `disabled`, `starting`, `connected`, `disconnected`,
  `stale` or `error`. A snapshot older than 20 s or offline is stale. Session
  status is `running`, `idle`, `waiting_permission`, `error` or `no_activity`
  (no session update for 30 minutes); pending permissions take priority. A
  session counts as `running` while OpenCode lists it as active, its
  `time.busy` is newer than `time.idle` (covering model thinking/streaming), or
  a recent tool is running/streaming; active sessions are preferred when
  choosing the session. `session.agent` carries the current work mode such as
  `plan` or `build`.
- The Hub runs collection tasks only for configurations with `monitored` set
  (up to 16); history entries keep configuration only and are never collected or
  pushed. The top-level fields describe the project selected by `?project=<id>`
  or the default monitored project, while `projects` lists compact summaries for
  all monitored projects (`id`, `name`, `monitor`, partial `project` fields,
  session summary and permission state, without file/tool lists). Responses stay
  bounded.
- Collection listens to OpenCode SSE events (ignoring streaming delta events,
  debouncing relevant events by 300 ms) and refreshes on an 8-second baseline.
  When the latest user message is newer than the current assistant progress
  text, `progress` is empty and `user_input` carries the cleaned user prompt;
  a newer assistant text restores `progress`. Changed files are capped at 12,
  tools at 6, and the Markdown/control-cleaned progress snippet and user input
  at 160 characters each. Tool targets only use known file/pattern/URL fields,
  never shell commands. Snapshots are memory-only and never include source
  code, diffs, full conversations, commands or secrets.

### Device scanning and Personal Assistant TTS auto-configuration

- `POST /api/devices/scan` scans private IPv4 subnets only (`10/8`, `172.16/12`,
  `192.168/16`, loopback); public ranges are rejected. By default it scans
  each local private LAN interface's `/24`, capped at 512 addresses, 64
  concurrent probes, short per-connection/request timeouts and a 15-second
  overall timeout. Each target is probed with `GET http://<ip>/api/status`
  (proxies and redirects disabled) and accepted only when the JSON contains
  ESP-Claw `firmware_version`, `storage_base_path` and `runtime_ready` fields.
  The response lists non-sensitive device metadata (`device_url`, `ip`,
  `firmware_version`, `storage_base_path`, `runtime_ready`, `elapsed_ms`).
- `POST /api/device/configure` accepts `{"device_url":"..."}`, verifies the
  target with `GET /api/status`, derives a LAN-reachable speech URL for the
  device's subnet from the service host's interfaces and port (loopback
  devices use `127.0.0.1`), then reads `/data/personal_assistant/config.json`
  (falling back to the storage-root path and the legacy
  `/reply_viewer/config.json` when needed) and rewrites only `tts_url` and
  `tts_resolve_url`. All other keys (for example `tts_api_key`, `tts_voice`,
  `tts_speed`, `tts_format`, font/history settings) are preserved. Existing
  non-JSON or oversized config files are rejected rather than overwritten;
  responses never echo config contents or secrets. The device reloads its TTS
  configuration every few seconds, so the new URL takes effect without
  restarting the device.
- The Personal Assistant no longer performs device-side discovery: it requires an
  explicit `tts_url` and shows speech as unavailable until one is written
  (normally by selecting the device in the admin console). Legacy
  `tts_discovery_*` keys and cached `tts_endpoint.json` files are simply
  ignored.

### Device music management

- `GET /api/device/music?device_url=<url>` paginates the device `/music`
  directory through `GET /api/files` and returns only regular `.mp3` files
  (case-insensitive extension, same strict filename validation as uploads).
  A missing `/music` directory yields an empty list. Storage figures come from
  `GET /api/status?fresh=1` (`disk.total_bytes` / `disk.free_bytes`, 0 when
  absent).
- `POST /api/device/music/upload?device_url=<url>&name=<name>&size=<bytes>[&overwrite=1]`
  accepts the raw MP3 bytes as its request body. `size` must be a positive
  integer no larger than 64 MiB and must match `Content-Length` when provided.
  The Hub ensures `/music` exists and streams 32 KiB chunks (with retries) to
  the device `/api/files/upload?path=...&offset=...&total=...`, verifying the
  real byte count equals `size`. Buffering is bounded to 32 KiB and the Hub
  never persists payload contents to its database/disk or logs them. A
  same-name file (case-insensitive) returns 409 unless `overwrite=1`, in which
  case the old file is deleted first; failed uploads attempt to delete any
  partial file.
- `DELETE /api/device/music/{name}?device_url=<url>` validates the filename and
  deletes the device file, treating a missing file as success.
- Filenames must be non-empty, at most 200 UTF-8 bytes, contain no `/`, `\`,
  `..`, control characters or `< > : " | ? *`, not start with `.`, end in
  `.mp3` (case-insensitive), have a non-empty trimmed stem that is unchanged,
  and not be a Windows reserved device name. Listing filters by the same rules.
- Music mutations require the admin `X-Requested-With` and same-origin
  `Origin` checks and normalize the device URL before forwarding. Statuses
  400 (invalid input/mismatch), 409 (conflict), 413 (too large) and 507
  (device storage full) are preserved; other device errors map to 502.

### Device GIF management

- `GET /api/device/gif?device_url=<url>` reads `/gif/active`, the package
  manifest and frame file sizes, returning `{device_url, gif: {package,
  source_name, source_bytes, width, height, frame_count, duration_ms, size} |
  null, total_bytes, free_bytes}`. Missing marker, invalid manifest or missing
  frames are treated as no valid GIF. Storage figures come from
  `GET /api/status?fresh=1`.
- `POST /api/device/gif/upload?device_url=<url>&name=<name>&size=<bytes>[&overwrite=1]`
  accepts the raw GIF body (route limit 21 MiB). The first pass validates the
  source GIF (at most 20 MiB, max edge 1024 px, at most 120 source frames) and
  accumulates frame delays; the second decodes and samples about 8 frames per
  second, merges consecutive identical sampled frames, blends transparent
  pixels onto `#F2EFE7`, downscales so the longest edge is at most 360 px
  without upscaling, and encodes JPEG quality 82. Converted output is capped
  at 10 MiB. The Hub writes `/gif/<package>/fNNNN.jpg` and `manifest.json`,
  writes `/gif/active` last, and only then removes old packages; failures
  delete the new package and keep the old GIF. The original GIF exists only in
  memory and is never persisted or logged. An existing active GIF returns 409
  unless `overwrite=1`. GIF filenames accept a single `.gif` base name with
  the same traversal/control/reserved-name checks as music uploads.
- `DELETE /api/device/gif?device_url=<url>` recursively removes all `/gif`
  packages and the active marker; subsequent device idle entry and the GIF
  page show the empty state.
- GIF mutations require the admin `X-Requested-With` and same-origin `Origin`
  checks and preserve 400/409/413/507 device/validation statuses (others map
  to 502).

### Embedded device MCP/Skill configuration management and read-only backups

The service embeds `mcp/ithot_mcp/SKILL.md`,
`mcp/ithot_mcp/scripts/ithot_call.lua`,
`mcp/assistant_mcp/SKILL.md`, `mcp/assistant_mcp/scripts/assistant_call.lua`,
`mcp/coding_mcp/SKILL.md`, `mcp/coding_mcp/scripts/coding_call.lua`,
`deploy/skill_helper.lua` and `deploy/device_runner.lua`, so these flows
need neither Python nor repository files at runtime. `device_url` accepts only
an `http`/`https` origin (userinfo, path, query and fragment are rejected);
device requests disable redirects and proxies, and uploads use 32 KiB chunks
with retries. Status and verification run through temporary automation
rules/schedules that are removed afterwards without altering existing rules.

- Config management supports multiple named configs stored as non-sensitive
  metadata plus Skill text in `<data_dir>/mcp/configs.json` (schema 1, atomic
  replacement). Fields are `id`, `name`, `skill_id`, `entry_script`,
  `doc_path`, optional `config_path`, `required_modules`, text
  `package_files` (at most 32 files / 96 KiB total, safe relative paths),
  `verify` (script, JSON-object arguments, 1–30 s timeout, optional
  `ok == true` requirement and message) and `builtin`. The built-in
  `ithot_mcp`, `assistant_mcp` and `coding_mcp` presets are always ensured on
  load and cannot be deleted.
  The `ithot_mcp` preset has no `config_path` (anonymous read-only, no device
  config or credentials needed), requires only `http` and `json` modules, and
  verifies with a read-only `ithot_get_latest` call (`limit: 1`). The
  `assistant_mcp` preset (`个人助手`) also has no `config_path`, requires
  `http`, `json` and `storage`, reuses the device's `personal_assistant` scripts and
  verifies with the read-only `{ "action": "status" }` call. The `coding_mcp`
  preset (`开发监控`) also has no `config_path`, requires `http`, `json` and
  `storage`, and verifies with the read-only `{ "action": "status" }` call
  against `GET /v1/coding/status`. Device config payloads and credentials are
  never persisted.
- Generic deploy `POST /api/device/mcp/configs/{id}/deploy` accepts
  `{"device_url":"...","config":{...}}` (`credentials` remains an alias, but
  only one of the two may be provided). Package files are uploaded under
  `/skills/<skill_id>/...`, the optional JSON config (max 64 KiB) is uploaded
  to `config_path`, then `deploy/skill_helper.lua` runs `publish`. Omitting
  the config preserves the existing device file. Responses expose only
  booleans/statistics; config contents and secrets are never echoed, logged or
  persisted.
- `POST /api/device/backups` accepts `device_url` and an optional `exclude`
  array of device paths. It only uses `GET /api/status`, `GET /api/files` and
  `GET /files/...`. Temporary data lives in `backups/.tmp-<id>/`; successful
  jobs produce a Stored (uncompressed) zip with `files/...` and `manifest.json`
  (schema 1: device status, excluded paths, skipped entries, sizes and
  SHA-256). `/data/mcp/*/credentials.json` and every configured `config_path`
  are always excluded first and no include-credentials option exists;
  failures clean up the temp directory. Backups still contain private data
  such as Agent transcripts—store them accordingly.

## Defaults and environment variables

Runtime defaults are read from the legacy environment variables on first run,
and can then be changed in the admin UI (persisted in SQLite):

| Variable | Default | Meaning |
| --- | --- | --- |
| `TTS_DEFAULT_ENGINE` | `mili` | Default logical engine (`mili` or `edge`) |
| `TTS_MILI_DEFAULT_VOICE` | `suqing` | Default Mili voice (`suqing`, `linxi` or `luchuan`); `MILI_DEFAULT_VOICE` is also read as a fallback |
| `TTS_MILI_CONCURRENCY` | `1` | Max concurrent Mili syntheses (1–8) |
| `TTS_MILI_DEFAULT_SPEED` | `1.0` | Default Mili speed (0.5–2.0) when neither request nor label profile sets `speed` |
| `TTS_EDGE_DEFAULT_SPEED` | `1.0` | Default Edge speed (0.5–2.0) when neither request nor label profile sets `speed` |
| `EDGE_DEFAULT_PITCH` | `0` | Default Edge pitch offset (-100–100 Hz, global default only) |
| `EDGE_DEFAULT_VOLUME` | `0` | Default Edge volume offset (-100–100%, global default only) |
| `TTS_DEFAULT_SUMMARY_STRATEGY` | `truncate` | Default summary strategy (`truncate`, `head_tail`, `first_key`, `items` or `auto`) |
| `TTS_DEFAULT_FORMAT` | `wav` | Default output format (`wav` or `mp3`) when the request omits `response_format` |
| `MILI_MODEL_DIR` | `<data_dir>/models/mili/` | Directory for Mili GGUF models |
| `CODING_ENABLED` | `false` | Enable read-only OpenCode development monitoring |
| `CODING_OPENCODE_URL` | `http://127.0.0.1:4096` | Loopback-only OpenCode server origin |
| `CODING_PROJECT_DIR` | repository root | Default monitored project directory |
| `OPENCODE_PASSWORD` | unset | OpenCode Basic auth password (memory only; falls back to `~/.config/opencode/service.json`) |
| `EDGE_DEFAULT_VOICE` | `zh-CN-XiaoxiaoNeural` | Default Edge voice |
| `EDGE_PROXY` | unset | Proxy URL mapped to `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` |
| `KOKORO_MAX_CHARS` | `300` | Default `max_chars` (20–2000) |
| `TTS_FIRST_SEGMENT_CHARS` | `30` | First segment length (10–300, <= normal segment length) |
| `TTS_SEGMENT_CHARS` | `55` | Normal segment length (20–300) |
| `TTS_EDGE_CONCURRENCY` | `3` | Max concurrent Edge syntheses (1–8) |
| `TTS_CACHE_TTL_S` | `120` | Segment cache idle TTL in seconds (5–3600) |
| `TTS_CACHE_MAX_BYTES` | `33554432` | Segment cache size cap (1 MiB–512 MiB) |
| `TTS_REQUESTS_MAX_COUNT` | `100` | Retained recent request count (10–10000) |
| `TTS_REQUESTS_MAX_BYTES` | `67108864` | Retained recent request byte cap (8 MiB–4 GiB) |
| `TTS_ENGINE` | unset | Compatibility fallback for `TTS_DEFAULT_ENGINE` when it is unset; accepts `mili` or `edge` |

Settings are grouped into Global defaults, Mili local engine, Edge online
engine, Segmentation and text, In-memory segment cache, Persistent audio
cache, and Recent request retention (the UI displays persistent cache in
hours/MiB and request retention in MiB). Speed priority is request `speed` >
label profile > engine default speed; summary strategy is request > label
profile > global default; output format is request > global default. Edge
pitch/volume use global defaults only, and Mili ignores both parameters.
Coding monitor settings live in the dedicated Coding monitor tab, which also
stores up to 50 named configurations in the SQLite `coding_configs` table for
one-click switching:

| Setting | Default | Range/notes |
| --- | --- | --- |
| `default_engine` | `mili` | `mili` (default) or `edge`; Mili never falls back to Edge |
| `default_voice` | `zh-CN-XiaoxiaoNeural` | Edge voice used by explicit Edge requests |
| `mili_default_voice` | `suqing` | `suqing`, `linxi` or `luchuan` |
| `mili_concurrency` | `1` | 1–8 concurrent Mili syntheses |
| `mili_default_speed` | `1.0` | Default Mili speed (0.5–2.0) |
| `edge_default_speed` | `1.0` | Default Edge speed (0.5–2.0) |
| `edge_pitch_hz` | `0` | Default Edge pitch offset (-100–100 Hz) |
| `edge_volume_percent` | `0` | Default Edge volume offset (-100–100%) |
| `default_summary_strategy` | `truncate` | `truncate`, `head_tail`, `first_key`, `items` or `auto` |
| `default_response_format` | `wav` | `wav` or `mp3`; explicit request value wins |
| `requests_max_count` | `100` | 10–10000 records; oldest trimmed first |
| `requests_max_bytes` | `67108864` (64 MiB) | 8 MiB–4 GiB; keeps at least the newest record |
| `persistent_cache_enabled` | `false` | Persistent cache switch, off by default |
| `persistent_cache_ttl_s` | `604800` (7 days) | 60 s–365 days |
| `persistent_cache_max_bytes` | `268435456` (256 MiB) | 1 MiB–16 GiB, LRU eviction |
| `coding_enabled` | `false` | Enable read-only OpenCode development monitoring |
| `coding_opencode_url` | `http://127.0.0.1:4096` | Loopback-only OpenCode origin (`127.0.0.1`/`::1`, http/https, no path/query/credentials) |
| `coding_project_dir` | repository root | Absolute monitored project directory; blank falls back to the default |

The Coding monitor tab stores up to 50 named configurations in the SQLite
`coding_configs` table, with `monitored` marking entries in the actively
monitored section (maximum 16). The two sections are side by side, with history
on the left and monitored on the right, and each project card has `←`/`→`
buttons to move it between them (left moves to history, right moves to
monitored). Moving into a full monitored set is rejected with a notice (the
save API also returns 400 for an explicit `monitored: true` beyond the cap).
Global
`coding_enabled` is the master switch; monitored projects are collected
independently and summarized by `GET /v1/coding/status`, while history entries
keep configuration only. `POST /api/coding/configs/{id}/activate` remains for
compatibility and applies/persists `coding_enabled`, `coding_opencode_url` and
`coding_project_dir` immediately. Older databases are migrated by adding the
`monitored` column; if more than 16 rows exist, the 16 most recently updated are
kept monitored and the rest become history.

## Device configuration

The Personal Assistant requires an explicit TTS endpoint in `/data/personal_assistant/config.json`
(`tts_url`, with `tts_format` kept as `"wav"` default or `"mp3"`). The intended
flow is service-driven: scan for the device in the admin console's Device tab,
click the discovered device, and the service writes its own LAN-reachable
`http://<service-lan-ip>:<port>/v1/audio/speech` (plus the derived
`POST /v1/audio/resolve` URL) into the device config automatically, preserving
all other keys. The admin console offers no manual device address entry; for
another subnet, enter a reachable private CIDR in the optional scan subnet
field. The device derives
`tts_resolve_url` from `tts_url` unless explicitly set, and re-reads
`config.json` periodically so updated endpoints take effect while it is
running. Device `tts_engine` may be empty, `auto` or `server` to follow the
server default (`mili`), or explicitly `mili` or `edge`. Leave `tts_speed` and `tts_max_chars` unset so server label profiles
and defaults apply; explicit device values are sent as overrides. Whole-reply
automatic retry cooldown is configured with `tts_retry_cooldown_ms` (default
15000 ms). The same `tts_url` host is used for the stateless weather proxy
`POST /v1/assistant/weather` and the read-only development snapshot
`GET /v1/coding/status`; page settings include `start_page` (`chat`,
`weather`, `todo`, `capsule`, `music`, `coding` or `gif`; default `chat`; legacy
`home`/`schedule` map to `chat`), `gif_idle_delay_ms` (default 60000 ms) and
`assistant_refresh_ms`
(optional override; when absent the device uses local
`assistant.json` `weather.refresh_minutes`, 5–360 minutes, default 15). Legacy
`tts_discovery_*` keys are ignored. See
[`../personal_assistant/README.md`](../personal_assistant/README.md) for all device keys.

## License

This component follows the repository license; see the root `LICENSE`.
