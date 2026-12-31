---
{
  "name": "coding_mcp",
  "description": "只读查询本机 OpenCode 开发监控快照：项目分支与改动统计、会话状态、当前或最近工具与文件、助手进展摘要、待确认权限，以及 Hub 监控连接与过期状态。当用户询问电脑上正在开发的 OpenCode 项目进度、正在做什么、有无待确认权限或监控是否在线时使用；不读取源码、diff、完整对话或命令文本。"
}
---

# 本机 OpenCode 开发监控查询

通过设备上的 Lua 脚本只读查询局域网 Hub 的 `GET /v1/coding/status` 内存快照，数据来自 Hub 对本机回环 OpenCode 服务的只读采集。脚本只提供 `status` 一个动作，不写入设备文件、不修改监控配置、不触发模型调用，也不返回源码、diff、完整对话、Shell 命令或密钥。设备端从 `<DATA>/data/personal_assistant/config.json` 的 `tts_url`（或 `tts_resolve_url`）推导同主机的 `/v1/coding/status` 地址，不需要额外配置或凭据。Hub 同时监控最多 16 个项目，响应包含全部监控项目的 `projects` 摘要；可传可选 `args.project` 获取指定监控项目的完整详情。

## 调用方式

使用 `lua_exec` 执行 `{CUR_SKILL_DIR}/scripts/coding_call.lua`，`path`、`args`、`timeout_ms` 是顶层同级字段：

```json
{"path":"{CUR_SKILL_DIR}/scripts/coding_call.lua","args":{"action":"status"},"timeout_ms":15000}
```

查询指定监控项目的完整详情：

```json
{"path":"{CUR_SKILL_DIR}/scripts/coding_call.lua","args":{"action":"status","project":8},"timeout_ms":15000}
```

成功时返回 `{ "ok": true, "action": "status", ... }`；失败时返回 `nil, { "code": "...", "message": "..." }`，请按实际错误信息向用户说明，不要编造结果。

## 操作目录

参数名后带 `*` 表示必填，`?` 表示可选。

- `status`：读取 Hub 开发监控快照，不修改任何设置。
  - `?` `project`：可选非负整数；传入时请求 `GET /v1/coding/status?project=<id>`，返回该监控项目的完整详情，未命中或已移入历史记录时返回 `project_not_found`。省略时返回默认监控项目的完整详情。
  返回字段：
  - `enabled`：Hub 管理台是否已启用开发监控。
  - `project_id`、`project_name`：当前顶层完整详情对应的监控项目。
  - `projects`：全部监控项目（最多 16 个）的紧凑摘要数组，每项包含 `id`、`name`、`monitor`（`state`、`connected`、`stale`、`updated_at_ms`、`age_ms`、`last_error`）、部分 `project`（`name`、`branch`、`changed_files`、`additions`、`deletions`）、`session` 摘要（`status`、`status_label`、`title`、`progress`、`user_input`、`updated_at_ms`）与 `permission` 摘要（`pending`、`count`）。
  - `monitor`：`state`（`connected`/`starting`/`disconnected`/`stale`/`error`/`disabled`）、`connected`、`stale`、`updated_at_ms`、`age_ms`（快照年龄）、`last_error`、`opencode_version`。
  - `project`：`name`、`branch`、`changed_files`、`additions`、`deletions`，以及最多 8 个 `files`（`file`、`additions`、`deletions`、`status`）。
  - `session`：`status`（`running`/`idle`/`waiting_permission`/`error`/`no_activity`）、`status_label`、`title`、`agent`、`model`、`progress`（最近助手进展摘要，清洗并截断）、`user_input`（最近的用户输入；晚于当前助手进展时 `progress` 为空并显示此字段）、`current_tool`、`current_tool_status`、`current_file`、`updated_at_ms`，以及最多 5 个 `tools`（`name`、`status`、`target`）。
  - `permission`：`pending`、`count`、`action`、最多 4 个 `resources`、`message`（待确认权限摘要）。

## 使用规则

- 用户问“电脑上的项目做到哪了/OpenCode 现在在干什么/改了哪些文件/有没有等我确认的权限/开发监控是否在线”时调用 `status`，根据返回字段回答，不要夸大或补全未返回的细节。
- 用户询问有哪些项目在监控或哪个项目有进展时，先查看 `projects` 摘要；用户点名某个项目时传入 `args.project=<id>` 获取完整详情，若返回 `project_not_found` 说明该项目不存在或已移至历史记录（历史记录不采集）。
- 同一轮有多个项目时，以 `projects` 中各项目的 `session.progress`、`user_input` 与 `updated_at_ms` 区分别汇报，不要把默认详情误当作全部项目。
- `enabled=false` 或 `monitor.state="disabled"` 时说明开发监控未启用，需要先在 Hub 管理台开发监控设置中开启。
- `monitor.state="disconnected"`/`"error"`/`"stale"` 或 `monitor.stale=true` 时说明当前监控离线或数据已过期，并参考 `age_ms` 与 `last_error` 说明；不要据此断言项目没有变化。
- `session.status="waiting_permission"` 或 `permission.pending=true` 时提醒用户有权限请求待确认，列出 `permission.action`/`resources`/`message`；本工具只能查看，不能代用户批准。
- `session.status="no_activity"` 表示最近 30 分钟没有会话更新；`progress` 为空时不要编造进展，若 `user_input` 非空可说明当前显示的是最近用户输入、新进展尚未出现。
- 只读查询，不执行任何代码或命令；不要向用户暴露无关的本地路径细节或实现细节。
- 常见错误码：`invalid_argument`、`invalid_tool`、`not_configured`、`project_not_found`、`http_error`、`invalid_response`、`too_large`、`timeout`、`network_error`、`request_failed`、`store_unavailable`、`no_json`、`http_unavailable`、`internal_error`。

## 安全与隐私

- 仅允许 `status` 一个只读动作，拒绝其他动作；`project` 必须是非负整数，否则返回 `invalid_argument`。
- 脚本不读取、保存或发送任何 API Key 或设备凭据；只访问由设备 `tts_url`/`tts_resolve_url` 推导出的同源 Hub 只读接口。
- Hub 快照只保留项目分支、改动统计、会话状态、最新进展摘要、工具名称与文件目标、权限摘要；最多返回 16 个监控项目摘要和指定项目详情，不包含源码、diff、完整对话、Shell 命令文本或密钥，也不新增任何源码或对话持久化。
- 部署方式：在仓库根目录执行 `python deploy/coding_skill_deploy.py http://<device-ip>`；需要时再执行 `python deploy/coding_skill_deploy.py http://<device-ip> --status` 或 `--verify`（只读查询）。也可以在 ESP-Claw Hub 管理台“设备管理 → MCP 配置”中选择内置预设 `开发监控` 进行部署与验证。
