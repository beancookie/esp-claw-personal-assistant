# 开发监控 MCP Skill

[English](README.md) | [简体中文](README.zh-CN.md)

用于在设备 Agent 对话中只读查询 ESP-Claw Hub 开发监控快照的设备端 Skill。它只访问由设备已配置的 `tts_url`（或 `tts_resolve_url`）同源推导出的公开接口 `GET /v1/coding/status`，无需额外设备配置、凭据或 API Key。

## 操作

- `status`：返回 Hub 最新内存快照的白名单摘要：监控状态/连接/过期/年龄、项目名称/分支与改动统计（最多 8 个文件）、会话状态/标题/Agent/模型、清洗后的进展摘要（160 字符）或在它晚于旧进展时显示的最近用户输入（160 字符）、当前或最近工具目标（最多 5 个），以及待确认权限摘要（最多 4 个资源）。不调用模型、不写设备文件、不修改 Hub 设置，也不返回源码、diff、完整对话、Shell 命令或密钥。

Agent 通过 `lua_exec` 调用：

```json
{"path":"{CUR_SKILL_DIR}/scripts/coding_call.lua","args":{"action":"status"},"timeout_ms":15000}
```

成功返回 `{ "ok": true, "action": "status", ... }`；失败返回 `nil, { "code": "...", "message": "..." }`。

## 要求

- 设备已安装 `personal_assistant`（含 `assistant/store.lua`、`assistant/weather_data.lua` 与 `core/common.lua`）。
- 设备具备 `http`、`json` 和 `storage` Lua 模块。
- ESP-Claw Hub 在 `tts_url` 主机上可达，且已在管理台“运行参数”中启用开发监控；Hub 需能访问仅监听本机回环地址的 OpenCode 服务。

## 部署

在仓库根目录且设备可通过 Wi-Fi 访问时：

```bash
python deploy/coding_skill_deploy.py http://<device-ip>
python deploy/coding_skill_deploy.py http://<device-ip> --status
python deploy/coding_skill_deploy.py http://<device-ip> --verify
```

同一 Skill 也内嵌于 ESP-Claw Hub，作为内置 `coding_mcp`（“开发监控”）预设，可在管理台“设备管理 → MCP 配置”中部署与验证。

## 安全与隐私

- 仅提供 `status` 一个动作，拒绝其他动作。
- 脚本不读取、保存、记录或发送设备凭据，只访问由 `tts_url` 同源推导的 Hub 接口。
- Hub 快照只保留有界的项目/会话/权限摘要，绝不包含源码、diff、完整对话、命令文本或密钥。
