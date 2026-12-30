# Assistant MCP Skill (device-local weather, todos and capsules)

[English](README.md) | [简体中文](README.zh-CN.md)

`mcp/assistant_mcp/` is an ESP-Claw DATA Skill that lets the device Agent read
and update the device-local personal assistant state through conversation.
Weather settings/cache, todo items and quick capsules live only in
`<DATA>/data/personal_assistant/assistant.json`; nothing is stored in the LAN service's
SQLite database.

## Requirements

The device must have:

- updated `personal_assistant` installed (its `scripts/assistant/store.lua`,
  `scripts/assistant/weather_data.lua`, `scripts/assistant/todo_data.lua` and
  `scripts/assistant/capsule_data.lua` modules provide validation, limits,
  atomic section writes and legacy migration). Deploy the App before updating
  this Skill.
- `http`, `json` and `storage` Lua modules.
- For `weather_get` refresh: `<DATA>/data/personal_assistant/config.json` with `tts_url` pointing
  at the LAN service so the script can derive the same-host
  `POST /v1/assistant/weather` endpoint. The device never stores third-party
  API keys and never talks to Open-Meteo directly.

## Actions

See [SKILL.md](SKILL.md) for the full parameter list. In short:

- `status` — weather config/cache state, todo counts and capsule counts.
- `weather_set` — update enabled flag, location or coordinates, unit and
  refresh interval (5–360 minutes, default 15).
- `weather_get` — fetch current weather through the LAN weather proxy and merge
  it into the local cache (or return the cache with `refresh=false`).
- `todo_list`, `todo_add`, `todo_update`, `todo_set_enabled`.
- `todo_delete`, `todo_clear_done` — require `confirm=true` after explicit user
  confirmation in the conversation.
- `capsule_list`, `capsule_add`, `capsule_update` — read, capture and organize
  quick capsules (unprocessed first, newest first).
- `capsule_delete`, `capsule_clear_processed` — require `confirm=true` after
  explicit user confirmation in the conversation.

## Device usage

```json
{"path":"{CUR_SKILL_DIR}/scripts/assistant_call.lua","args":{"action":"status"},"timeout_ms":20000}
```

Success returns `{ "ok": true, "action": "...", ... }`; failure returns
`nil, { "code": "...", "message": "..." }`. Timestamp results keep the numeric
millisecond `updated_at` field for compatibility and also include
`updated_at_exact` as an exact decimal string, because the device's
single-precision floats cannot represent current millisecond epochs precisely.

## Install and verify

From the repository root, with the device reachable over Wi-Fi:

```bash
python deploy/assistant_skill_deploy.py http://<device-ip>
python deploy/assistant_skill_deploy.py http://<device-ip> --status
python deploy/assistant_skill_deploy.py http://<device-ip> --verify
```

- Deployment uploads the package to `/skills/assistant_mcp/` and calls
  `skill.publish("assistant_mcp")` through the temporary helper runner.
- `--status` reports only Skill file/script/module presence, not data.
- `--verify` runs the read-only `status` action and reports success only.
- Temporary automation rules, schedules, helper scripts and result files are
  cleaned up; `personal_assistant` data, router rules and unrelated files are not
  modified.

The TTS admin console also includes a built-in preset (`设备管理 → MCP 配置`)
for deploying and verifying this Skill.

## Limitations

- `assistant.json` is capped at 64 KiB; up to 100 todos and 30 capsules. Todo
  titles are up to 120 characters with due text up to 32 characters; capsule
  text is up to 160 characters.
- Item ids must come from `todo_list` / `todo_add` or `capsule_list` /
  `capsule_add`; do not invent them.
- Destructive actions require explicit `confirm=true` after user confirmation.
- Common error codes: `invalid_argument`, `invalid_args`, `invalid_tool`,
  `not_found`, `confirmation_required`, `not_configured`, `not_available`,
  `disabled`, `config_changed`, `limit_reached`, `invalid_response`, `timeout`,
  `network_error`, `http_error`, `request_failed`, `too_large`,
  `store_unavailable`, `storage_error`, `no_json`, `http_unavailable`,
  `internal_error`.
