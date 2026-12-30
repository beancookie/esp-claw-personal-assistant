# ESP-Claw Personal Assistant

[English](README.md) | [简体中文](README.zh-CN.md)

A standalone project combining ESP-Claw companion components:

- **Personal Assistant** (`personal_assistant/`) — an ESP-Claw DATA-area
  Lua App with four pages: Chat, Weather, Todo and Capsule. Chat is the default
  startup/home page (`start_page` defaults to `chat`; legacy `home` and
  `schedule` values map to `chat`). Chat keeps the original reply display: Agent
  replies and paired user
  questions on a round screen, configurable history (`history_limit`, default
  1), history position/label, TTS/Wi-Fi/server status (including
  `思考中`/`Thinking` between an IM question and its Agent reply), compact
  Markdown-preprocessed display, vertical history swipes, long-press replay and
  an optional idle clock/status screensaver. Weather, todo and capsule settings/data are
  stored only on the device in `<DATA>/data/personal_assistant/assistant.json`; all edits
  happen through conversation with the device Agent (`assistant_mcp` Skill)
  (plus direct checkbox/card taps on the Todo and Capsule pages),
  and the pages refresh automatically when the local file changes. Weather
  refresh uses a non-blocking background worker that asks the LAN service's
  stateless proxy (`POST /v1/assistant/weather`, same host as `tts_url`) so the
  device never stores third-party API keys. Swipe down from the screen's top
  edge to open the page menu; a new reply automatically brings the page to
  Chat and starts playback.
- **ESP-Claw Hub — LAN Service (Mili/Edge TTS, weather proxy, admin console and device management)**
  (`service/`) — a native Rust/Windows background service that speaks Agent
  replies and scheduled-task pushes for the Personal Assistant. It defaults to
  the pure-Rust Mandarin Mili TTS engine and automatically falls back to Edge
  TTS, keeps the OpenAI-compatible contract, returns WAV by default (pure-Rust
  encoding/decoding) or MP3 on request, and needs no Python, Docker or ffmpeg.
  Mili GGUF models are downloaded from Hugging Face with SHA-256 verification
  into the data directory (override with `MILI_MODEL_DIR`). An optional segment API lets
  the Personal Assistant start speaking sooner, queue later chunks and reuse one player;
  the service pre-synthesizes those chunks in parallel and caches them in memory
  or an optional persistent disk cache. Label profiles configure voice, speed,
  summary strategy, priority and interrupt policy, with a lightweight resolve
  endpoint for the device; automatic recoverable retries keep replies speaking
  after transient failures. The service also exposes a stateless weather proxy
  (`POST /v1/assistant/weather`) that queries Open-Meteo on behalf of the device
  without persisting assistant settings or todos. It provides SQLite request
  history with
  search/filters/deletion and server-side grouping of segmented replies into one
  logical request with merged group audio plus per-segment detail,
  server/device diagnostics and metrics, a LAN-accessible web admin console,
  multi-config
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
- **Assistant MCP Skill** (`mcp/assistant_mcp/`) — a device DATA Skill that lets
  the Agent manage the device-local weather configuration/cache, todo items and
  capsules through conversation (`status`, `weather_set`, `weather_get`,
  `todo_list`, `todo_add`, `todo_update`, `todo_delete`, `todo_clear_done`,
  `todo_set_enabled`, `capsule_list`, `capsule_add`, `capsule_update`,
  `capsule_delete`, `capsule_clear_processed`). It reuses the device's
  `assistant/store.lua`, `assistant/weather_data.lua`,
  `assistant/todo_data.lua` and `assistant/capsule_data.lua` modules;
  destructive actions require confirmation before `confirm=true`.

The Personal Assistant does not require a firmware rebuild. It listens to IM/router
events, opens automatically after device boot, stores recent replies (latest 1
by default) with question/label/time sidecars, and talks to ESP-Claw Hub
over HTTP while it is the foreground App. A new reply marks Chat focus and
returns a running or newly started page to the newest item (while another
foreground App owns the screen, only the marker is kept); high-priority replies
can interrupt normal speech while normal replies queue behind active
high-priority speech. Incoming IM questions mark their chat as thinking until
the matching reply arrives (or the 120-second marker expires);
the Personal Assistant then temporarily hides the previous reply content and shows
`思考中`/`Thinking` with a centered `Agent 正在思考…`/`Agent is thinking…`
prompt while keeping stored history unchanged. Active TTS states take priority
and questions do not proactively open the page.

## Project layout

| Path | Purpose |
| --- | --- |
| `personal_assistant/` | Personal Assistant App (Chat, Weather, Todo, Capsule), router scripts and documentation |
| `deploy/` | Device deployment and backup helpers: HTTP control-plane deploy/backup scripts and device helper Lua |
| `service/` | ESP-Claw Hub native Rust LAN service (Mili/Edge TTS, WAV/MP3, stateless weather proxy, web admin console, MCP/Skill management, read-only device backups and Windows tray) |
| `mcp/custom_mcp/` | Device DATA Skill for the current admin's in-progress issue work orders and its workflow script |
| `mcp/ithot_mcp/` | Device DATA Skill for anonymous read-only ITHOT MCP queries and its workflow script |
| `mcp/assistant_mcp/` | Device DATA Skill for device-local weather, todo and capsule management through conversation |

Each component keeps its own detailed documentation:

- [Personal Assistant (English)](personal_assistant/README.md) /
  [Personal Assistant（中文）](personal_assistant/README.zh-CN.md)
- [ESP-Claw Hub (English)](service/README.md) /
  [ESP-Claw Hub（中文）](service/README.zh-CN.md)
- [MCP Skill (English)](mcp/custom_mcp/README.md) /
  [MCP Skill（中文）](mcp/custom_mcp/README.zh-CN.md)
- [ITHOT MCP Skill (English)](mcp/ithot_mcp/README.md) /
  [ITHOT MCP Skill（中文）](mcp/ithot_mcp/README.zh-CN.md)
- [Assistant MCP Skill (English)](mcp/assistant_mcp/README.md) /
  [Assistant MCP Skill（中文）](mcp/assistant_mcp/README.zh-CN.md)
- [Optimization plan (Chinese)](docs/optimization-plan.zh-CN.md)

## Quick start

### 1. Start ESP-Claw Hub

On a Windows LAN host with Rust 1.88+:

```powershell
cd service
cargo build --release
.\target\release\esp-claw-hub.exe --no-open
curl http://127.0.0.1:5000/health
```

The service uses Mili TTS by default (downloading SHA-256-verified models from
Hugging Face on first use) and falls back to Edge TTS, so it needs outbound
HTTPS access to `huggingface.co` for Mili models and to Microsoft's speech
service for Edge. It listens on TCP `0.0.0.0:5000` by default, stores its SQLite
database and logs under `%LOCALAPPDATA%\esp-claw-hub\` (Mili models in
`models\mili\`, override with `MILI_MODEL_DIR`; the legacy
`%LOCALAPPDATA%\esp-claw-tts\` data directory is migrated automatically
on first start when the new directory is missing), and opens the admin
console at `http://127.0.0.1:5000`. Allow inbound TCP `5000` in the host
firewall when other devices on the LAN call it. The admin page and admin API
are reachable from loopback and the LAN; mutating admin requests require
`X-Requested-With` and a same-origin `Origin`, so use the console only on a
trusted LAN. The console offers system/light/dark themes, uses in-page
confirmation dialogs for destructive or interrupting actions, and keeps the
Recent requests action column pinned so Expand segments / Details / Delete stay
visible while the table scrolls. Personal-assistant weather, todo and capsule
settings are not configured in the web console; they live on the device and are
managed through conversation. The web console has no personal-assistant tab. In
Recent requests, all segments of one
segmented reply are grouped into a single logical request (`#first–#last`,
full synthesized sentence, complete/incomplete progress and merged audio only
when complete), while inline expansion and the detail drawer show every
segment attempt, status and per-segment audio; filters, pagination, deletion,
clear and CSV/JSON export operate on those logical groups. The Personal Assistant
requests short TTS segments by
default (disable with `"tts_segment": false`); callers that omit the optional
`segment` field still receive the complete audio in one response.

### 2. Install the Personal Assistant on the device

From the repository root, with the device reachable over Wi-Fi:

```bash
python deploy/http_deploy.py http://<device-ip>
python deploy/http_deploy.py http://<device-ip> --status
python deploy/http_deploy.py http://<device-ip> --stop
python deploy/http_deploy.py http://<device-ip> --start
```

Configure the TTS voice and explicit TTS endpoint in
`<DATA>/data/personal_assistant/config.json` (for example `/fatfs/data/personal_assistant/config.json`
on the device) or in `launcher.json` arguments. `config.json` takes priority.
The Personal Assistant no longer discovers the service from the device: `tts_url` is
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
`idle_delay_ms`, `start_page` (`chat`/`weather`/`todo`/`capsule`,
default `chat`; legacy `home`/`schedule` map to `chat`, invalid values fall
back to `chat`) and `assistant_refresh_ms`
(10000–3600000; optional override). When `assistant_refresh_ms` is absent the
device uses `weather.refresh_minutes` from its local `assistant.json` (5–360,
default 15); legacy `tts_discovery_*` keys are ignored. The Weather, Todo and
Capsule pages read the local device-only state file `<DATA>/data/personal_assistant/assistant.json`
and refresh automatically when it changes. Manage that state through
conversation with the Assistant MCP Skill below; weather refresh calls the
same-host `POST /v1/assistant/weather` proxy derived from `tts_url`.

### 3. Install the MCP Skill on the device

The local OpenCode remote MCP server `custom-mcp` points to the MCP
endpoint configured in the device credentials file and is configured under
`mcp.servers` with `type: "remote"`, `oauth: false` and
`protocol: "legacy"`. The device skill uses the `http` module to speak MCP
Streamable HTTP because the current firmware does not expose `mcp_client`.
Credentials stay on the device at `/data/mcp/custom_mcp/credentials.json` and are
never printed or stored in the repository; the local credentials JSON requires
`mcp_url`, `phone` and `password` (and optional `code`):

```bash
python deploy/skill_deploy_common.py http://<device-ip> --credentials <local-credentials-json>
python deploy/skill_deploy_common.py http://<device-ip> --status
python deploy/skill_deploy_common.py http://<device-ip> --verify
python deploy/skill_deploy_common.py http://<device-ip> --cleanup-legacy
```

Deploying without `--credentials` automatically migrates an existing legacy
`/custom_mcp/credentials.json` to the new path on the device; `--cleanup-legacy`
removes the legacy file only after verifying both files are byte-identical.

See [mcp/custom_mcp/README.md](mcp/custom_mcp/README.md) and
[mcp/custom_mcp/README.zh-CN.md](mcp/custom_mcp/README.zh-CN.md) for credential format,
security rules and usage.

The TTS admin Device → MCP configs sub-tab manages multiple named Skill/MCP
configs with arbitrary Skill IDs, package files, device JSON config paths and
verification scripts, including the built-in MCP, ITHOT MCP and Assistant
MCP presets: the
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

### 5. Install the Assistant MCP Skill on the device

The Assistant MCP Skill lets the device Agent manage weather settings/cache,
todos and capsules in `<DATA>/data/personal_assistant/assistant.json` through
ordinary conversation (for example “帮我把天气设为上海，每 30 分钟刷新”,
“添加待办：明天交周报”, “把买牛奶标记为完成”, “记个闪念：周五前问问供应商报价”).
It reuses `personal_assistant`'s `assistant/store.lua`,
`assistant/weather_data.lua`, `assistant/todo_data.lua` and
`assistant/capsule_data.lua`, so validation, limits (up to 30 capsules of 160
characters), atomic section writes and legacy migration match the device page.
Deleting or clearing capsules and deleting or clearing completed todos require
explicit user confirmation before the script accepts `confirm=true`:

```bash
python deploy/assistant_skill_deploy.py http://<device-ip>
python deploy/assistant_skill_deploy.py http://<device-ip> --status
python deploy/assistant_skill_deploy.py http://<device-ip> --verify
```

The device must already have `personal_assistant` installed and the `http`, `json`
and `storage` Lua modules. Weather refresh uses the same-host
`POST /v1/assistant/weather` proxy derived from `tts_url`; the device never
stores third-party API keys. The built-in “个人助手” preset in the TTS admin
Device → MCP configs sub-tab can also deploy and verify it. See
[mcp/assistant_mcp/README.md](mcp/assistant_mcp/README.md) and
[mcp/assistant_mcp/README.zh-CN.md](mcp/assistant_mcp/README.zh-CN.md).

### 6. Back up device data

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

`/data/mcp/custom_mcp/credentials.json` and the legacy
`/custom_mcp/credentials.json` are excluded by default. Passing
`--include-credentials` backs them up too and refuses to write into a Git working
tree; keep such backups private. The backup also contains Agent transcripts and
other private device data, so store it outside the repository.

The TTS admin Device → Backups sub-tab also offers read-only backups: exclude chosen device
paths, watch job progress, download the zip (with `manifest.json`) and delete
stored backups. Admin backups always exclude `/data/mcp/custom_mcp/credentials.json`,
`/custom_mcp/credentials.json` and every configured MCP config path, and have
no include-credentials option; archives are kept under `backups/` in the TTS
data directory.

## Requirements

- An ESP-Claw firmware build exposing the router, `display`, `storage`, `time`
  Lua modules plus `audio`, `http`, `thread` and `gpio` for voice playback.
- For the MCP Skill: `http`, `json`, `storage` and `skill` Lua modules, a
  host allowlist permitting the host in the configured `mcp_url`, and network
  access to that MCP endpoint.
- For the ITHOT MCP Skill: `http`, `json` and `skill` Lua modules, a host
  allowlist permitting `ithot.news`, and DNS/TLS access to that host.
- For the Assistant MCP Skill: `personal_assistant` installed, plus `http`, `json`
  and `storage` Lua modules.
- Windows 10/11 LAN host for ESP-Claw Hub, outbound HTTPS access to Hugging
  Face for Mili models and (when using Edge TTS explicitly) to Microsoft Edge
  TTS, and Rust 1.88+ when building from source (no Python, Docker or ffmpeg
  runtime required for the service itself).
- A `/system/fonts/NotoSansSC-Regular-sub.ttf` font on the device for Chinese
  text.

## License

Apache License 2.0. See [LICENSE](LICENSE).
