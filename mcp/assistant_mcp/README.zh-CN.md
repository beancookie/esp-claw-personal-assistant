# 个人助手 MCP Skill（设备本地天气、待办与闪念）

[English](README.md) | [简体中文](README.zh-CN.md)

`mcp/assistant_mcp/` 是 ESP-Claw 的设备端 DATA Skill，让设备上的 Agent 通过对话
读写设备本地的个人助手数据。天气设置/缓存、待办事项与闪念胶囊只保存在
`<DATA>/data/personal_assistant/assistant.json`，不会持久化到局域网服务的 SQLite 数据库。

## 适用环境

设备需要满足：

- 已安装新版 `personal_assistant`（脚本直接复用 `scripts/assistant/store.lua`、
  `scripts/assistant/weather_data.lua`、`scripts/assistant/todo_data.lua` 与
  `scripts/assistant/capsule_data.lua` 完成校验、限制、按模块原子写入和旧快照迁移；
  请先更新 App 再更新 Skill）。
- 固件包含 `http`、`json`、`storage` 模块。
- 使用 `weather_get` 刷新天气时：`<DATA>/data/personal_assistant/config.json` 中的 `tts_url`
  指向局域网服务，脚本据此推导同主机 `POST /v1/assistant/weather` 代理接口。
  设备不保存第三方 API Key，也不直接访问 Open-Meteo。

## 操作

完整参数见 [SKILL.md](SKILL.md)，概览：

- `status`：读取天气配置/缓存状态、待办数量与闪念数量。
- `weather_set`：修改天气启用状态、地点或坐标、温标与刷新间隔（5–360 分钟，默认 15）。
- `weather_get`：通过局域网天气代理立即查询并写入本地缓存（`refresh=false` 时只读缓存）。
- `todo_list`、`todo_add`、`todo_update`、`todo_set_enabled`。
- `todo_delete`、`todo_clear_done`：必须在对话中向用户确认后传入 `confirm=true`。
- `capsule_list`、`capsule_add`、`capsule_update`：读取、记录和整理闪念胶囊
  （未整理优先、新建时间倒序）。
- `capsule_delete`、`capsule_clear_processed`：必须在对话中向用户确认后传入 `confirm=true`。

## 设备端调用

```json
{"path":"{CUR_SKILL_DIR}/scripts/assistant_call.lua","args":{"action":"status"},"timeout_ms":20000}
```

成功返回 `{ "ok": true, "action": "...", ... }`，失败返回
`nil, { "code": "...", "message": "..." }`。时间戳结果保留数值型毫秒字段
`updated_at` 以兼容旧调用，同时附带精确十进制字符串 `updated_at_exact`，
因为设备单精度浮点无法精确表示当前毫秒时间戳。

## 安装与验证

在仓库根目录且设备可通过 Wi-Fi 访问时执行：

```bash
python deploy/assistant_skill_deploy.py http://<device-ip>
python deploy/assistant_skill_deploy.py http://<device-ip> --status
python deploy/assistant_skill_deploy.py http://<device-ip> --verify
```

- 部署命令通过现有临时辅助任务 runner 将包上传到 `/skills/assistant_mcp/`
  并调用 `skill.publish("assistant_mcp")`。
- `--status` 只输出 Skill 文档/脚本是否存在、脚本是否通过校验以及所需模块是否
  齐全，不读取或输出助手数据。
- `--verify` 执行一次只读 `status` 动作并只报告是否成功。
- 临时自动化规则、调度任务、辅助脚本和结果文件会自动清理；不会改动
  `personal_assistant` 数据、路由规则和其他文件。

ESP-Claw Hub 管理台“设备管理 → MCP 配置”也内置了“个人助手”预设，可直接查看状态、部署
和验证。

## 限制与错误处理

- `assistant.json` 上限 64 KiB；最多 100 条待办、30 条闪念；待办标题最多
  120 个字符、截止日期文本最多 32 个字符，闪念文本最多 160 个字符。
- 待办 `id` 必须来自 `todo_list` / `todo_add` 的返回结果，闪念 `id` 必须来自
  `capsule_list` / `capsule_add` 的返回结果，不要猜测或编造。
- 删除、清空已完成等危险操作必须获得用户明确确认后再传 `confirm=true`。
- 常见错误码：`invalid_argument`、`invalid_args`、`invalid_tool`、`not_found`、
  `confirmation_required`、`not_configured`、`not_available`、`disabled`、
  `config_changed`、`limit_reached`、`invalid_response`、`timeout`、
  `network_error`、`http_error`、`request_failed`、`too_large`、
  `store_unavailable`、`storage_error`、`no_json`、`http_unavailable`、
  `internal_error`。
