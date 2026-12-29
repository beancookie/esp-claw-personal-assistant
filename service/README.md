# ESP-Claw LAN Service (Rust)

[English](README.md) | [简体中文](README.zh-CN.md)

A native Rust LAN background service for the ESP-Claw Reply Page and device
management. Its TTS side uses Microsoft Edge TTS only, keeps the existing
OpenAI-compatible `/v1/audio/speech` contract, and converts Edge's MP3 chunks
to 16-bit mono 24 kHz WAV entirely in memory with pure Rust (Symphonia +
hound). No Python, Docker, ffmpeg or temporary audio files are needed. The
same service also provides the LAN web admin console, Skill/MCP configuration
management, diagnostics and read-only device backups.

## Features

- **Edge TTS only**: streams MP3 chunks from Edge TTS; transient websocket
  failures are retried automatically (up to 3 attempts).
- **WAV by default, MP3 optional**: `response_format: "wav"` returns WAV;
  `response_format: "mp3"` returns Edge's original MP3. Legacy voices
  (`zf_001`, `zh_CN-huayan-medium`) resolve to the configured default voice.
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
- **Personal assistant data and snapshot**: the server aggregates weather from
  Open-Meteo (city geocoding or explicit latitude/longitude, Celsius/Fahrenheit,
  current conditions plus up to four daily forecasts), upcoming events from a
  read-only iCalendar URL (`webcal://` is normalized to `https://`, downloads
  capped at 1 MiB, up to 30 events, folding/escapes/all-day and simple
  DAILY/WEEKLY/MONTHLY/YEARLY `RRULE`s with `INTERVAL`/`COUNT`/`UNTIL`) and
  server-side todos. `GET /v1/assistant/snapshot` returns one bounded JSON
  document for LAN devices; provider responses are cached in memory with
  configurable refresh intervals and 15–30 second failure retry, keeping the
  last good data marked `stale` on later errors. Third-party URLs and keys stay
  on the server; devices only contact the same host as their configured
  `tts_url` and store no third-party credentials. Settings and todos persist in
  the SQLite `settings` table (`assistant.settings.v1`, `assistant.todos.v1`);
  the calendar URL is never echoed back (only
  `schedule_ics_url_set`/`schedule_ics_url_host`).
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
  `/reply_viewer/config.json`, preserving all other keys (including
  `tts_api_key`, voice and speed). The console intentionally has no manual
  device address input; use the optional scan subnet field for reachable
  private CIDRs. Remote API callers can trigger the same flow with
  `POST /api/devices/scan` and `POST /api/device/configure`, both protected by
  the admin CSRF/Origin checks.
- **Admin console**: a built-in Chinese web UI and admin API at
  `http://<host>:5000` (Tailwind CSS 4 + DaisyUI 5, embedded in the binary),
  reachable from loopback and the LAN. The page is organized into tabs
  (Overview / Settings / Weather / Schedule / Todo / Snapshot / Preview /
  Recent requests / Diagnostics / Device) and embeds the device management
  page, preserving existing tab IDs, hash routing (legacy `#assistant` opens
  Weather), keyboard navigation and lazy iframe loading. It also supports
  system/light/dark themes, unsaved-settings leave warnings, independent
  server/device log auto-follow, pause, copy and download, separate Weather,
  Schedule and Todo tabs that save only their own settings section, a Snapshot
  tab for forced source refresh, cache status and a snapshot JSON preview, and
  a LAN device scanner with click-to-select device storage and automatic TTS
  configuration.
  The Device tab is split into three sub-tabs — Device
  page / MCP configs / Backups — keeping the embedded device admin page and
  providing multi-config Skill/MCP CRUD plus status/deploy/verify controls
  (including built-in MCP and ITHOT MCP presets; ITHOT needs no device
  config file), and read-only device backups with
  progress, download and delete; backups always exclude
  `/custom_mcp/credentials.json` and every configured MCP config path, and
  offer no include-credentials option.
  Mutating admin requests require `X-Requested-With: esp-claw-tts` and a
  same-origin `Origin`; use it only on a trusted LAN.
- **Windows desktop integration**: tray icon, single-instance behavior,
  left click opens the admin page, tray menu can open the data folder, restart
  or exit. `--restart` replaces a running instance; optional autostart uses
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (disabled by default).
- **Local persistence**: settings, label profiles and recent request records
  are stored in `tts.db` (SQLite); server logs go to `logs\tts.log` and
  device-reported logs go to `logs\device.log`, each rotating to a `.1` file.

## Build

Requires Rust 1.88+ (edition 2024) on Windows. `windres` (MinGW) is used by
`build.rs` to embed `assets/esp-claw-tts.ico`; if it is missing the build still
succeeds with the runtime icon fallback.

```powershell
cd service
cargo build --release
.\target\release\esp-claw-tts.exe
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
.\target\release\esp-claw-tts.exe

# Background start without opening the browser, custom port/data folder
.\target\release\esp-claw-tts.exe --no-open --port 5000 --data-dir D:\tts-data

# Console debugging (attaches console output)
.\target\release\esp-claw-tts.exe --console --no-open
```

Options:

| Option | Description |
| --- | --- |
| `--console` | Attach to the parent console for debugging |
| `--no-open` | Do not open the admin page in the browser |
| `--port <PORT>` | Listen port, default `5000` |
| `--data-dir <DIR>` | Data directory, default `%LOCALAPPDATA%\esp-claw-tts\` |
| `--restart` | Ask an existing instance to exit before starting (internal) |

Default data directory layout:

- `tts.db` (plus WAL/SHM files) — SQLite settings (including assistant
  settings and todos), label profiles and recent request records (raw input and
  TTS audio)
- `logs\tts.log`, `logs\tts.log.1` — rotating server logs (about 2 MiB per file)
- `logs\device.log`, `logs\device.log.1` — rotating device-reported logs (about 2 MiB per file)
- `cache\audio\` — audio files when the persistent cache is enabled
- `backups\` — admin device backups as `<id>.zip` plus `<id>.json` metadata and active temp folders
- `mcp\configs.json` — non-sensitive MCP/Skill config metadata and package file text (never device credentials or JSON config payloads)

## HTTP API

Binding is `0.0.0.0:<port>` so LAN devices and browsers can reach the service.
Mutating admin POSTs require `X-Requested-With: esp-claw-tts` and, when present,
an `Origin` matching the request host or a loopback origin; other cross-origin
requests are rejected with HTTP 403. Use the admin console only on a trusted
LAN.

| Endpoint | Access | Purpose |
| --- | --- | --- |
| `GET /health` | LAN + loopback | Health and capability info (`engine: "edge"`, `formats: ["mp3","wav"]`) |
| `POST /v1/audio/resolve` | LAN + loopback | Resolve label profile, effective parameters and priority without synthesis |
| `POST /v1/audio/speech` | LAN + loopback | OpenAI-compatible speech synthesis |
| `POST /v1/device/logs` | LAN + loopback | Ingest bounded device log batches (no admin header required) |
| `GET /v1/assistant/snapshot` | LAN + loopback | Aggregated weather/schedule/todo snapshot for devices (read-only, bounded JSON) |
| `GET /` | LAN + loopback | Embedded admin page |
| `GET /api/status`, `GET/POST /api/settings` | LAN + loopback | Runtime status, storage stats, settings read/write |
| `GET/POST /api/assistant/settings` | LAN + loopback | Read/write assistant settings (weather, read-only ICS URL, todo switch); never echoes the ICS URL |
| `POST /api/assistant/refresh` | LAN + loopback | Force-refresh weather/calendar sources and return the snapshot |
| `POST /api/assistant/todos` | LAN + loopback | Add/update/delete/clear completed todos (`action`: `add`/`update`/`delete`/`clear_done`) |
| `GET /api/voices` | LAN + loopback | Edge voice catalog |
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
| `POST /api/device/configure` | LAN + loopback | Verify `device_url` via `/api/status` and write this service's LAN `tts_url` into device `/reply_viewer/config.json` |
| `GET /api/device/mcp/configs` | LAN + loopback | List MCP/Skill configs (always includes the built-in `custom_mcp` and `ithot_mcp` presets) |
| `POST /api/device/mcp/configs` | LAN + loopback | Create an MCP/Skill config |
| `GET/PUT/DELETE /api/device/mcp/configs/{id}` | LAN + loopback | Read, update or delete a config (built-in preset cannot be deleted) |
| `GET /api/device/mcp/configs/{id}/status` | LAN + loopback | Deployment status of a config on the device (`device_url`) |
| `POST /api/device/mcp/configs/{id}/deploy` | LAN + loopback | Upload that config's Skill package and publish it, optionally updating the device JSON config |
| `POST /api/device/mcp/configs/{id}/verify` | LAN + loopback | Run the config's verification script/arguments |
| `GET /api/device/mcp/status` | LAN + loopback | Legacy alias: MCP Skill deployment status (`device_url`) |
| `POST /api/device/mcp/deploy` | LAN + loopback | Legacy alias: upload the Legacy Skill and publish it, optionally updating device credentials |
| `POST /api/device/mcp/verify` | LAN + loopback | Legacy alias: run a read-only `readonly_query` check via a temporary task |
| `POST /api/device/backups` | LAN + loopback | Start a read-only device backup job (202 + job status; one job at a time) |
| `GET /api/device/backups` | LAN + loopback | List backup jobs and persisted backup metadata |
| `GET /api/device/backups/jobs/{id}` | LAN + loopback | Poll backup job progress/result |
| `GET /api/device/backups/{id}/download` | LAN + loopback | Download the backup zip (`files/...` plus `manifest.json`) |
| `DELETE /api/device/backups/{id}` | LAN + loopback | Delete a stored backup (running jobs cannot be deleted) |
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
`summary_strategy`, `engine` / `model` (`edge` only). Invalid
`summary_strategy` values return 400; errors are JSON `{"detail":"..."}`
(400/502/503).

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

`POST /v1/audio/resolve` accepts `label` plus optional `voice`/`speed`/
`max_chars`/`summary_strategy` and returns:

```json
{
  "status": "ok",
  "preset": "urgent",
  "matched": true,
  "priority": "high",
  "interrupt_policy": "interrupt",
  "engine": "edge",
  "voice": "zh-CN-YunxiNeural",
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

### Personal assistant snapshot

`GET /v1/assistant/snapshot` is public (no admin CSRF header) so LAN devices
can poll it. It returns:

```json
{
  "ok": true,
  "version": 1,
  "generated_at": 1798500000000,
  "weather": {
    "enabled": true, "available": true, "stale": false,
    "updated_at": 1798499990000, "error_code": null,
    "location": "Shanghai", "temperature": 21.5, "apparent_temperature": 20.8,
    "humidity": 55, "wind_kmh": 8, "condition": "晴", "condition_en": "Clear",
    "icon": "sun", "unit": "celsius", "high": 24, "low": 15,
    "daily": [{"date": "2026-12-29", "condition": "晴", "condition_en": "Clear",
               "icon": "sun", "high": 24, "low": 15, "precip_probability": 10}]
  },
  "schedule": {
    "enabled": true, "available": true, "stale": false,
    "updated_at": 1798499990000, "error_code": null,
    "events": [{"uid": "abc", "title": "Team Sync", "location": "Room A",
                "start_date": "2026-12-29", "start_time": "09:30",
                "end_date": "2026-12-29", "end_time": "10:00", "all_day": false}]
  },
  "todo": {
    "enabled": true, "available": true, "updated_at": 1798500000000,
    "open_count": 1, "done_count": 0,
    "items": [{"id": 1, "title": "Buy milk", "done": false, "due": "2026-12-30"}],
    "truncated": false
  }
}
```

- Settings defaults: weather and schedule disabled, todo enabled; weather uses
  a location string (geocoded by Open-Meteo) or explicit latitude/longitude
  (set either coordinate to `null` to clear both, and a location label is
  optional), refresh every 15 minutes (5–360), and `celsius`/`fahrenheit`.
  Schedule refresh defaults to 10 minutes (5–360) and look-ahead to 14 days
  (1–60). `schedule_ics_url` only accepts `http`/`https`/`webcal`; leaving the
  field empty on update preserves the stored URL, while
  `clear_schedule_ics_url: true` removes it. Todo titles are capped at 120
  characters and due labels at 32; at most 100 todos are stored and 30 appear
  in a snapshot (`truncated` reports omitted items), sorted open-first by due
  date.
- Caching and degradation: weather and schedule are fetched concurrently and
  cached in memory. Provider failures keep the previous good data and mark it
  `stale: true` with `error_code`; failures retry after 15–30 seconds instead
  of on every device poll. Snapshot shaping limits text and event counts fixed
  above so responses stay small for embedded clients. Provider error codes
  include `not_configured`, `timeout`, `network_error`, `http_error`,
  `parse_error`, `too_large` and `not_found`.
- Security and device scope: weather uses keyless Open-Meteo; the calendar feed
  has no write access and is downloaded with a 1 MiB cap. Admin responses only
  report `schedule_ics_url_set` and `schedule_ics_url_host`, never the URL or
  path. Device scripts derive `GET /v1/assistant/snapshot` from the configured
  `tts_url`/`tts_resolve_url` host (same scheme, host and port), so no extra
  endpoint setting or third-party credential is required on the device.

### Device scanning and reply_viewer TTS auto-configuration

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
  devices use `127.0.0.1`), then reads `/reply_viewer/config.json` (falling
  back to the storage-root path when needed) and rewrites only `tts_url` and
  `tts_resolve_url`. All other keys (for example `tts_api_key`, `tts_voice`,
  `tts_speed`, `tts_format`, font/history settings) are preserved. Existing
  non-JSON or oversized config files are rejected rather than overwritten;
  responses never echo config contents or secrets. The device reloads its TTS
  configuration every few seconds, so the new URL takes effect without
  restarting the device.
- The Reply Page no longer performs device-side discovery: it requires an
  explicit `tts_url` and shows speech as unavailable until one is written
  (normally by selecting the device in the admin console). Legacy
  `tts_discovery_*` keys and cached `tts_endpoint.json` files are simply
  ignored.

### Embedded device MCP/Skill configuration management and read-only backups

The service embeds `mcp/custom_mcp/SKILL.md`, `mcp/custom_mcp/scripts/main.lua`,
`mcp/ithot_mcp/SKILL.md`, `mcp/ithot_mcp/scripts/ithot_call.lua`,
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
  `ok == true` requirement and message) and `builtin`. The built-in `custom_mcp`
  and `ithot_mcp` presets are always ensured on load and cannot be deleted.
  The `ithot_mcp` preset has no `config_path` (anonymous read-only, no device
  config or credentials needed), requires only `http` and `json` modules, and
  verifies with a read-only `ithot_get_latest` call (`limit: 1`). Device config
  payloads and credentials are never persisted.
- Generic deploy `POST /api/device/mcp/configs/{id}/deploy` accepts
  `{"device_url":"...","config":{...}}` (`credentials` remains an alias, but
  only one of the two may be provided). Package files are uploaded under
  `/skills/<skill_id>/...`, the optional JSON config (max 64 KiB) is uploaded
  to `config_path`, then `deploy/skill_helper.lua` runs `publish`. Omitting
  the config preserves the existing device file. Responses expose only
  booleans/statistics; config contents and secrets are never echoed, logged or
  persisted.
- The legacy `POST /api/device/mcp/deploy` remains for the `custom_mcp` preset
  and accepts
  `{"device_url":"...","credentials":{"mcp_url":"https://...","phone":"...","password":"...","code":"..."}}`.
  `mcp_url` is required, must be an `http`/`https` URL without embedded
  credentials or a fragment, and becomes the device's MCP endpoint.
  Responses expose only booleans/statistics; `mcp_url`, phone, password and
  code are never echoed, logged or persisted. The Legacy verification script
  performs a read-only `readonly_query` call (`page: 1`,
  `per_page: 1`) and returns only success plus a message, never Legacy data.
- `POST /api/device/backups` accepts `device_url` and an optional `exclude`
  array of device paths. It only uses `GET /api/status`, `GET /api/files` and
  `GET /files/...`. Temporary data lives in `backups/.tmp-<id>/`; successful
  jobs produce a Stored (uncompressed) zip with `files/...` and `manifest.json`
  (schema 1: device status, excluded paths, skipped entries, sizes and
  SHA-256). `/custom_mcp/credentials.json` and every configured `config_path`
  are always excluded first and no include-credentials option exists;
  failures clean up the temp directory. Backups still contain private data
  such as Agent transcripts—store them accordingly.

## Defaults and environment variables

Runtime defaults are read from the legacy environment variables on first run,
and can then be changed in the admin UI (persisted in SQLite):

| Variable | Default | Meaning |
| --- | --- | --- |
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
| `TTS_ENGINE` | `edge` | Accepted for compatibility; only `edge` is supported |

Request retention and persistent caching can also be adjusted under Settings
(the UI displays request retention in MiB and persistent cache in hours/MiB):

| Setting | Default | Range/notes |
| --- | --- | --- |
| `requests_max_count` | `100` | 10–10000 records; oldest trimmed first |
| `requests_max_bytes` | `67108864` (64 MiB) | 8 MiB–4 GiB; keeps at least the newest record |
| `persistent_cache_enabled` | `false` | Persistent cache switch, off by default |
| `persistent_cache_ttl_s` | `604800` (7 days) | 60 s–365 days |
| `persistent_cache_max_bytes` | `268435456` (256 MiB) | 1 MiB–16 GiB, LRU eviction |

## Device configuration

The Reply Page requires an explicit TTS endpoint in `/reply_viewer/config.json`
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
running. Leave `tts_speed` and `tts_max_chars` unset so server label profiles
and defaults apply; explicit device values are sent as overrides. Whole-reply
automatic retry cooldown is configured with `tts_retry_cooldown_ms` (default
15000 ms). The same `tts_url` host is used for `GET /v1/assistant/snapshot`;
page settings include `start_page` (default `chat`; legacy `home` maps to
`chat`) and `assistant_refresh_ms` (default 60000). Legacy `tts_discovery_*` keys are
ignored. See [`../reply_viewer/README.md`](../reply_viewer/README.md) for all
device keys.

## License

This component follows the repository license; see the root `LICENSE`.
