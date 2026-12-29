# ESP-Claw Reply Viewer

[English](README.md) | [简体中文](README.zh-CN.md)

A standalone project combining ESP-Claw companion components:

- **Reply Page / Personal Assistant** (`reply_viewer/`) — an ESP-Claw DATA-area
  Lua App with four pages: Chat, Weather, Schedule and Todo. Chat is the
  default startup/home page (`start_page` defaults to `chat`; the legacy
  `home` value maps to `chat`). Chat keeps the original reply viewer: Agent
  replies and paired user
  questions on a round screen, configurable history (`history_limit`, default
  1), reply time/history position/label, TTS/Wi-Fi/server status (including
  `思考中`/`Thinking` between an IM question and its Agent reply), compact
  Markdown-preprocessed display, vertical history swipes, long-press replay and
  an optional idle clock/status screensaver. The assistant pages show the LAN
  snapshot fetched in a non-blocking background worker and cached locally for
  offline display. Swipe down from the screen's top edge to open the page menu;
  a new reply automatically brings the page to Chat and starts playback.
- **LAN Service (Edge TTS, assistant data, admin console and device management)**
  (`service/`) — a native Rust/Windows background service that speaks Agent
  replies and scheduled-task pushes for the Reply Page. It is OpenAI-compatible,
  returns WAV by default (pure-Rust in-memory MP3-to-WAV decoding) or MP3 on
  request, and needs no Python, Docker or ffmpeg. An optional segment API lets
  the Reply Page start speaking sooner, queue later chunks and reuse one player;
  the service pre-synthesizes those chunks in parallel and caches them in memory
  or an optional persistent disk cache. Label profiles configure voice, speed,
  summary strategy, priority and interrupt policy, with a lightweight resolve
  endpoint for the device; automatic recoverable retries keep replies speaking
  after transient failures. The service also aggregates personal-assistant data
  — weather (Open-Meteo), a read-only iCalendar feed and todos — into
  `GET /v1/assistant/snapshot`, so devices only contact the LAN service and
  never store third-party API keys. It provides SQLite request history with
  search/filters/deletion and server-side grouping of segmented replies into one
  logical request with merged group audio plus per-segment detail,
  server/device diagnostics and metrics, a LAN-accessible web admin console
  with separate Weather, Schedule, Todo and Snapshot tabs, multi-config
  Skill/MCP management and read-only device backups, tray icon,
  single-instance handling and optional Windows autostart.
- **MCP Skill** (`mcp/custom_mcp/`) — a device DATA Skill that reads the issue
  work orders currently being handled by the logged-in Legacy admin. It exposes
  only `readonly_query`; the Agent calls one Lua workflow that logs
  in on every request, injects `authorization` internally and redacts secrets
  from responses and errors.
- **ITHOT MCP Skill** (`mcp/ithot_mcp/`) — a device DATA Skill for anonymous,
  read-only tech-news queries. The Agent calls one Lua workflow exposing seven
  ITHOT MCP tools: latest briefing, search, hot topics, event timeline,
  daily, weekly and monthly reports. No credentials are required.

The Reply Page does not require a firmware rebuild. It listens to IM/router
events, opens automatically after device boot, stores recent replies (latest 1
by default) with question/label/time sidecars, and talks to the TTS service
over HTTP while it is the foreground App. A new reply marks Chat focus and
returns a running or newly started page to the newest item (while another
foreground App owns the screen, only the marker is kept); high-priority replies
can interrupt normal speech while normal replies queue behind active
high-priority speech. Incoming IM questions mark their chat as thinking until
the matching reply arrives (or the 120-second marker expires);
the Reply Page then temporarily hides the previous reply content and shows
`思考中`/`Thinking` with a centered `Agent 正在思考…`/`Agent is thinking…`
prompt while keeping stored history unchanged. Active TTS states take priority
and questions do not proactively open the page.

## Project layout

| Path | Purpose |
| --- | --- |
| `reply_viewer/` | Reply Page / Personal Assistant App (Chat, Weather, Schedule, Todo), router scripts and documentation |
| `deploy/` | Device deployment and backup helpers: HTTP control-plane deploy/backup scripts and device helper Lua |
| `service/` | Native Rust LAN service (Edge TTS, WAV/MP3, assistant snapshot, web admin console, MCP/Skill management, read-only device backups and Windows tray) |
| `mcp/custom_mcp/` | Device DATA Skill for the current admin's in-progress issue work orders and its workflow script |
| `mcp/ithot_mcp/` | Device DATA Skill for anonymous read-only ITHOT MCP queries and its workflow script |

Each component keeps its own detailed documentation:

- [Reply Page (English)](reply_viewer/README.md) /
  [Reply Page（中文）](reply_viewer/README.zh-CN.md)
- [LAN Service (English)](service/README.md) /
  [LAN Service（中文）](service/README.zh-CN.md)
- [MCP Skill (English)](mcp/custom_mcp/README.md) /
  [MCP Skill（中文）](mcp/custom_mcp/README.zh-CN.md)
- [ITHOT MCP Skill (English)](mcp/ithot_mcp/README.md) /
  [ITHOT MCP Skill（中文）](mcp/ithot_mcp/README.zh-CN.md)
- [Optimization plan (Chinese)](docs/optimization-plan.zh-CN.md)

## Quick start

### 1. Start the LAN TTS service

On a Windows LAN host with Rust 1.88+:

```powershell
cd service
cargo build --release
.\target\release\esp-claw-tts.exe --no-open
curl http://127.0.0.1:5000/health
```

The service uses Edge TTS and needs outbound HTTPS access to Microsoft's
speech service. It listens on TCP `0.0.0.0:5000` by default, stores its SQLite
database and logs under `%LOCALAPPDATA%\esp-claw-tts\`, and opens the admin
console at `http://127.0.0.1:5000`. Allow inbound TCP `5000` in the host
firewall when other devices on the LAN call it. The admin page and admin API
are reachable from loopback and the LAN; mutating admin requests require
`X-Requested-With` and a same-origin `Origin`, so use the console only on a
trusted LAN. The console offers system/light/dark themes, uses in-page
confirmation dialogs for destructive or interrupting actions, and keeps the
Recent requests action column pinned so Expand segments / Details / Delete stay
visible while the table scrolls. Its Weather, Schedule and Todo tabs separately
configure weather location or coordinates, unit and refresh interval; a
read-only iCalendar URL (never echoed back) and event window; and todo items,
while a Snapshot tab provides manual source refresh, cache status and a
snapshot JSON preview. The device reads `GET /v1/assistant/snapshot` from the
same host as its configured `tts_url`; legacy `#assistant` links open the
Weather tab. In Recent requests, all segments of one
segmented reply are grouped into a single logical request (`#first–#last`,
full synthesized sentence, complete/incomplete progress and merged audio only
when complete), while inline expansion and the detail drawer show every
segment attempt, status and per-segment audio; filters, pagination, deletion,
clear and CSV/JSON export operate on those logical groups. The Reply Page
requests short TTS segments by
default (disable with `"tts_segment": false`); callers that omit the optional
`segment` field still receive the complete audio in one response.

### 2. Install the Reply Page on the device

From the repository root, with the device reachable over Wi-Fi:

```bash
python deploy/http_deploy.py http://<device-ip>
python deploy/http_deploy.py http://<device-ip> --status
python deploy/http_deploy.py http://<device-ip> --stop
python deploy/http_deploy.py http://<device-ip> --start
```

Configure the TTS voice and explicit TTS endpoint in
`<DATA>/reply_viewer/config.json` (for example `/fatfs/reply_viewer/config.json`
on the device) or in `launcher.json` arguments. `config.json` takes priority.
The Reply Page no longer discovers the service from the device: `tts_url` is
required and speech stays unavailable until one is configured. In the TTS
admin console's Device tab, scan for the ESP-Claw device and click the scanned
result; the service then automatically writes its own LAN-reachable `tts_url`
(plus the derived `tts_resolve_url`) into the device config while preserving
other keys. The admin console no longer offers manual device address entry;
for another subnet, specify a reachable private CIDR in the optional scan
subnet field. The device re-reads `config.json` periodically while running, so
the automatically written endpoint takes effect without a restart. Leave
`tts_speed` and `tts_max_chars` unset so server label profiles and defaults
apply; explicit device values are sent as overrides. The device derives
`POST /v1/audio/resolve` from `tts_url` or uses `tts_resolve_url`. Other keys
include `tts_retry_cooldown_ms`, `history_limit`, `idle_screensaver`,
`idle_delay_ms`, `start_page` (`chat`/`weather`/`schedule`/`todo`,
default `chat`; legacy `home` maps to `chat`, invalid values fall back to
`chat`) and `assistant_refresh_ms`
(10000–3600000, default 60000); legacy `tts_discovery_*` keys are ignored.
The Weather, Schedule and Todo pages read the service snapshot derived from
the same TTS host; configure their data in the admin console's Weather,
Schedule and Todo tabs.

### 3. Install the MCP Skill on the device

The local OpenCode remote MCP server `custom-mcp` points to the MCP
endpoint configured in the device credentials file and is configured under
`mcp.servers` with `type: "remote"`, `oauth: false` and
`protocol: "legacy"`. The device skill uses the `http` module to speak MCP
Streamable HTTP because the current firmware does not expose `mcp_client`.
Credentials stay on the device and are never printed or stored in the
repository; the local credentials JSON requires `mcp_url`, `phone` and
`password` (and optional `code`):

```bash
python deploy/skill_deploy_common.py http://<device-ip> --credentials <local-credentials-json>
python deploy/skill_deploy_common.py http://<device-ip> --status
python deploy/skill_deploy_common.py http://<device-ip> --verify
```

See [mcp/custom_mcp/README.md](mcp/custom_mcp/README.md) and
[mcp/custom_mcp/README.zh-CN.md](mcp/custom_mcp/README.zh-CN.md) for credential format,
security rules and usage.

The TTS admin Device → MCP configs sub-tab manages multiple named Skill/MCP
configs with arbitrary Skill IDs, package files, device JSON config paths and
verification scripts, including the built-in MCP and ITHOT MCP presets: the
service embeds the Skill files and temporary automation-runner protocol, so no
runtime Python is required. Device config contents/credentials are sent only on
deploy and are never echoed in responses, logged, or persisted.

### 4. Install the ITHOT MCP Skill on the device

ITHOT MCP is anonymous and read-only, so no credentials or device config file
are required. The device Skill also uses the generic `http` module to speak MCP
Streamable HTTP and exposes seven read-only tools: `ithot_get_latest`,
`ithot_search`, `ithot_get_hot_topics`, `ithot_get_story`, `ithot_get_daily`,
`ithot_get_weekly` and `ithot_get_monthly`:

```bash
python deploy/ithot_skill_deploy.py http://<device-ip>
python deploy/ithot_skill_deploy.py http://<device-ip> --status
python deploy/ithot_skill_deploy.py http://<device-ip> --verify
```

See [mcp/ithot_mcp/README.md](mcp/ithot_mcp/README.md) and
[mcp/ithot_mcp/README.zh-CN.md](mcp/ithot_mcp/README.zh-CN.md) for tool parameters,
safety rules and host allowlist requirements. The built-in `ITHOT MCP` preset
in the TTS admin Device → MCP configs sub-tab can also deploy and verify it.

### 5. Back up device data

With the device reachable over Wi-Fi:

```bash
python deploy/device_backup.py http://<device-ip>
python deploy/device_backup.py http://<device-ip> --output D:/esp-backups/before-ota
python deploy/device_backup.py http://<device-ip> --exclude /agent/transcript
```

The backup uses only read-only HTTP endpoints (`GET /api/files`,
`GET /files/...` and `GET /api/status`), creates no temporary rules or
schedules, and does not modify the device. It mirrors the FATFS DATA area into
`~/esp-claw-backups/<host>-<timestamp>/` by default, preserving the original
paths under `files/` and writing `manifest.json` with the device status,
directory list, file sizes and SHA-256 hashes. Use `--output` to choose another
directory and repeat `--exclude PATH` to skip files or directory subtrees.

`/custom_mcp/credentials.json` is excluded by default. Passing
`--include-credentials` backs it up too and refuses to write into a Git working
tree; keep such backups private. The backup also contains Agent transcripts and
other private device data, so store it outside the repository.

The TTS admin Device → Backups sub-tab also offers read-only backups: exclude chosen device
paths, watch job progress, download the zip (with `manifest.json`) and delete
stored backups. Admin backups always exclude `/custom_mcp/credentials.json`
and every configured MCP config path, and have no include-credentials option;
archives are kept under `backups/` in the TTS data directory.

## Requirements

- An ESP-Claw firmware build exposing the router, `display`, `storage`, `time`
  Lua modules plus `audio`, `http`, `thread` and `gpio` for voice playback.
- For the MCP Skill: `http`, `json`, `storage` and `skill` Lua modules, a
  host allowlist permitting the host in the configured `mcp_url`, and network
  access to that MCP endpoint.
- For the ITHOT MCP Skill: `http`, `json` and `skill` Lua modules, a host
  allowlist permitting `ithot.news`, and DNS/TLS access to that host.
- Windows 10/11 LAN host for the TTS service, outbound HTTPS access for Edge
  TTS, and Rust 1.88+ when building from source (no Python, Docker or ffmpeg
  runtime required for the service itself).
- A `/system/fonts/NotoSansSC-Regular-sub.ttf` font on the device for Chinese
  text.

## License

Apache License 2.0. See [LICENSE](LICENSE).
