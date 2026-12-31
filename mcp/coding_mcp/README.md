# Coding Monitor MCP Skill

[English](README.md) | [简体中文](README.zh-CN.md)

Read-only device Skill for querying the ESP-Claw Hub development monitor
snapshot from Agent conversation. It talks only to the public
`GET /v1/coding/status` endpoint derived from the device's configured `tts_url`
(or `tts_resolve_url`) origin, so it needs no extra device configuration,
credentials or API keys.

## Actions

- `status`: returns a whitelisted summary of the latest in-memory Hub snapshot:
  Hub monitor state/connection/staleness/age, project name/branch and
  changed-file stats (up to 8 files), session status/title/agent/model,
  cleaned progress snippet (160 characters) or the newer bounded user prompt
  when it supersedes the old progress, current/recent tool targets (up to 5),
  and pending permission summary (up to 4 resources). It does not call a
  model, write device files, change Hub settings or return source code, diffs,
  full conversations, shell commands or secrets.

Invocation from the Agent uses `lua_exec`:

```json
{"path":"{CUR_SKILL_DIR}/scripts/coding_call.lua","args":{"action":"status"},"timeout_ms":15000}
```

Success returns `{ "ok": true, "action": "status", ... }`; failures return
`nil, { "code": "...", "message": "..." }`.

## Requirements

- `personal_assistant` installed on the device with `assistant/store.lua`,
  `assistant/weather_data.lua` and `core/common.lua`.
- Device Lua modules `http`, `json` and `storage`.
- ESP-Claw Hub reachable on the configured `tts_url` host with the
  development monitor enabled under Settings; the Hub must be able to reach a
  loopback-only local OpenCode server.

## Deployment

From the repository root with the device reachable over Wi-Fi:

```bash
python deploy/coding_skill_deploy.py http://<device-ip>
python deploy/coding_skill_deploy.py http://<device-ip> --status
python deploy/coding_skill_deploy.py http://<device-ip> --verify
```

The same Skill is embedded in ESP-Claw Hub as the built-in `coding_mcp`
(`开发监控`) preset and can be deployed or verified from the admin console's
Device -> MCP configs sub-tab.

## Security and privacy

- Only the `status` action exists; all other actions are rejected.
- The script never reads, stores, logs or sends device credentials, and only
  contacts the same-origin Hub endpoint derived from `tts_url`.
- The Hub snapshot keeps only bounded project/session/permission summaries and
  never includes source code, diffs, full conversations, command text or
  secrets.
