# ESP-Claw 回复展示与局域网语音播报

[English](README.md) | [简体中文](README.zh-CN.md)

独立项目，合并三个 ESP-Claw 配套组件：

- **回复展示 App**（`reply_viewer/`）：运行在 ESP-Claw DATA 分区的 Lua App，在圆屏上显示 Agent 回复及对应提问。支持可配置的回复历史（`history_limit`，默认 1），显示回复时间、历史位置、来源标签、语音/Wi-Fi/服务状态（包括 IM 提问后到 Agent 回复前的 `思考中`/`Thinking` 状态），显示时对 Markdown 做轻量预处理而语音仍使用原始文本；支持上下滑动浏览历史、长按重播，以及可选的空闲时钟/状态屏保。
- **局域网 TTS（Edge TTS）**（`tts_rs/`）：原生 Rust/Windows 后台语音服务，在回复页位于前台时播报 Agent 回复和定时任务推送。兼容 OpenAI 语音接口，默认返回 WAV（纯 Rust 内存中完成 MP3→WAV 解码），也可按请求返回 MP3，无需 Python、Docker 或 ffmpeg。服务提供可选的分段接口，回复页可更早开始播报、按队列播放并复用同一播放器，服务端会并行预合成后续分段并缓存在内存中，也可开启可选持久化磁盘缓存。标签策略可配置音色、语速、摘要策略、优先级和打断策略，并提供轻量的 resolve 接口；可恢复故障会自动重试。另提供可搜索/筛选/删除的 SQLite 请求记录（分段播报按逻辑请求分组展示，支持合并音频与逐分段明细）、服务端/设备端诊断与指标、带多配置 Skill/MCP 管理和只读设备备份的局域网 Web 管理台、托盘图标、单实例运行和可选的 Windows 开机自启。
- **MCP Skill**（`custom_mcp/`）：运行在设备 DATA 分区的 Skill，用于只读查询 MCP 服务。Agent 通过 Lua 工作流每次自动登录、把 `authorization` 注入目标只读工具，并对响应和错误中的敏感信息进行脱敏。

回复展示 App 无需重新编译固件，监听 IM/路由器事件，开机后自动进入回复页，默认保存最新 1 条回复（可在配置中调整）及提问/标签/时间附属文件，并通过 HTTP 调用局域网 TTS 服务。新回复到达时自动回到最新一条；高优先级回复可打断普通播报，普通回复不会打断正在播放的高优先级回复，而是在其结束后播放排队的最新普通回复。收到 IM 提问后按会话标记思考状态，直到对应回复到达或 120 秒超时；思考期间回复页会临时隐藏上一条回复内容并显示 `思考中`/`Thinking` 与居中的 `Agent 正在思考…`/`Agent is thinking…` 提示，不删除已保存历史；语音活动状态优先，收到提问不会主动拉起页面。

## 目录结构

| 路径 | 用途 |
| --- | --- |
| `reply_viewer/` | 回复展示 App、路由脚本和说明文档 |
| `deploy/` | 设备部署与备份辅助代码：HTTP 控制面部署/备份脚本和设备端辅助 Lua |
| `tts_rs/` | 原生 Rust 局域网 TTS 服务（Edge TTS、WAV/MP3、Web 管理台和 Windows 托盘） |
| `custom_mcp/` | 设备端 MCP 只读查询 Skill 及其工作流脚本 |

各组件详细说明：

- [回复展示 App（中文）](reply_viewer/README.zh-CN.md) /
  [Reply Page (English)](reply_viewer/README.md)
- [局域网 TTS（中文）](tts_rs/README.zh-CN.md) /
  [LAN TTS (English)](tts_rs/README.md)
- [MCP Skill（中文）](custom_mcp/README.zh-CN.md) /
  [MCP Skill (English)](custom_mcp/README.md)
- [优化计划（中文）](docs/optimization-plan.zh-CN.md)

## 快速开始

### 1. 启动局域网 TTS 服务

在安装 Rust 1.88+ 的 Windows 局域网主机上执行：

```powershell
cd tts_rs
cargo build --release
.\target\release\esp-claw-tts.exe --no-open
curl http://127.0.0.1:5000/health
```

服务使用 Edge TTS，需要主机能够访问微软在线语音服务的 HTTPS。默认监听
`0.0.0.0:5000`，SQLite 数据库和日志保存在 `%LOCALAPPDATA%\esp-claw-tts\`，管理台地址为
`http://127.0.0.1:5000`。其他设备调用时需在主机防火墙放行 TCP `5000` 入站连接。管理页面和管理
API 支持本机与局域网访问；管理写操作会校验 `X-Requested-With` 和同源 `Origin`，请仅在可信局域网中使用。管理台支持跟随系统/浅色/深色主题；删除、清空、重启、退出、部署和备份等操作使用页内确认对话框；最近请求表格的操作列固定在右侧，横向滚动时“展开分段 / 详情 / 删除”始终可见。最近请求页将同一条分段播报合并为一条逻辑请求（显示 `#首段–#末段`、完整合成语句、完整/不完整进度，仅完整时提供合并音频），展开与详情可查看每个分段及每次尝试的状态、错误和分段音频；筛选、分页、删除、清空和 CSV/JSON 导出均按逻辑请求进行。回复页默认按短分段请求语音（可通过
`"tts_segment": false` 关闭）；不传可选 `segment` 字段的调用方仍会一次收到完整音频。

### 2. 安装回复展示 App

在仓库根目录且设备可通过 Wi-Fi 访问时：

```bash
python deploy/http_deploy.py http://<device-ip>
python deploy/http_deploy.py http://<device-ip> --status
python deploy/http_deploy.py http://<device-ip> --stop
python deploy/http_deploy.py http://<device-ip> --start
```

在设备 `<DATA>/reply_viewer/config.json`（设备存储根目录下通常为 `/fatfs/reply_viewer/config.json`）或 `launcher.json` 的 `args` 中配置 TTS 音色或可选的显式地址，`config.json` 优先。默认不在设备端硬编码 TTS 地址：设备在启动和 Wi-Fi 重连后通过服务端的 mDNS 主机 `esp-claw-tts.local` / `_esp-claw-tts._tcp.local` 与 TCP 探测，或可选的 UDP 发现响应（默认端口 `53535`）自动发现局域网 TTS 服务，并把发现结果缓存到 `<DATA>/reply_viewer/tts_endpoint.json`。显式配置的 `tts_url` 始终优先于自动发现。建议保持 `tts_speed`、`tts_max_chars` 未设置，使服务端默认值和标签策略生效；显式设置时设备会发送覆盖值。设备会从 `tts_url` 推导 `POST /v1/audio/resolve`，也可用 `tts_resolve_url` 显式指定。其他键包括 `tts_discovery_enabled`、`tts_discovery_host`、`tts_discovery_port`、`tts_discovery_timeout_ms`、`tts_discovery_udp_port`、`tts_retry_cooldown_ms`、`history_limit`、`idle_screensaver` 和 `idle_delay_ms`。

显示行为、触控翻页、电量指示、语音配置、服务端 API 与故障排查详见各组件 README。

### 3. 在设备安装 MCP Skill

本地 OpenCode 远程 MCP 服务 `custom-mcp` 指向设备凭据文件中配置的 MCP
地址，配置在 `mcp.servers` 下，使用 `type: "remote"`、`oauth: false` 和
`protocol: "legacy"`。当前设备固件没有 `mcp_client` 模块，因此设备端 Skill
使用通用 `http` 模块实现 MCP Streamable HTTP。凭据只保存在设备本地，不会输出到
命令行或写入仓库；本地凭据 JSON 必须包含 `mcp_url`、`phone` 和 `password`，可选
`code`：

```bash
python deploy/skill_deploy_common.py http://<device-ip> --credentials <本地凭据JSON路径>
python deploy/skill_deploy_common.py http://<device-ip> --status
python deploy/skill_deploy_common.py http://<device-ip> --verify
```

凭据格式、安全规则和使用方式详见
[custom_mcp/README.zh-CN.md](custom_mcp/README.zh-CN.md) /
[custom_mcp/README.md](custom_mcp/README.md)。

也可以在 TTS 管理台“设备管理 → MCP 配置”子页管理多个命名 Skill/MCP 配置：支持任意 Skill ID、
包文件、设备 JSON 配置路径与验证脚本，并内置 MCP 预设；服务端内置 Skill 文件与临时自动化
任务协议，无需运行时 Python。设备配置内容/凭据仅在部署时发送，响应不回显、不记录、不持久化。

### 4. 备份设备数据

设备可通过 Wi-Fi 访问时，在仓库根目录执行：

```bash
python deploy/device_backup.py http://<device-ip>
python deploy/device_backup.py http://<device-ip> --output D:/esp-backups/before-ota
python deploy/device_backup.py http://<device-ip> --exclude /agent/transcript
```

备份仅使用现有只读 HTTP 接口（`GET /api/files`、`GET /files/...` 和
`GET /api/status`），不会创建临时规则或调度任务，也不会修改设备数据。默认会把
FATFS DATA 区完整保存到 `~/esp-claw-backups/<设备地址>-<时间戳>/`，保留原始目录
并在 `files/` 下存放文件，同时生成 `manifest.json` 记录设备状态、目录列表、文件
大小和 SHA-256。可用 `--output` 指定其他目录，也可重复使用 `--exclude PATH`
排除文件或整个目录子树。

默认排除 `/custom_mcp/credentials.json`。传入 `--include-credentials` 时才会备份
该凭据文件，并且脚本会拒绝把备份写入 Git 工作区；此类备份必须妥善保管。备份还
包含 Agent 历史会话等私有设备数据，请保存在仓库之外。

TTS 管理台“设备管理 → 数据备份”子页也提供只读备份：可排除指定设备路径、查看任务进度、下载 zip（含
`manifest.json`）并删除备份；管理员备份始终排除 `/custom_mcp/credentials.json` 与所有已配置的
MCP 设备配置路径，不提供包含凭据选项，文件保存在 TTS 数据目录的 `backups/` 下。

## 要求

- ESP-Claw 固件提供路由器以及 `display`、`storage`、`time` Lua 模块；语音播报还需要 `audio`、`http`、`thread` 和 `gpio` 模块。
- MCP Skill 需要设备的 `http`、`json`、`storage` 和 `skill` Lua 模块，HTTP 主机白名单允许 `mcp_url` 配置的主机，并可访问该 MCP 端点。
- Windows 10/11 局域网主机用于运行 TTS 服务，并需能够通过 HTTPS 访问 Edge TTS；从源码构建时需安装 Rust 1.88+（服务自身无需 Python、Docker 或 ffmpeg 运行时）。
- 设备存在 `/system/fonts/NotoSansSC-Regular-sub.ttf` 字体以显示中文。

## 许可证

Apache License 2.0，详见 [LICENSE](LICENSE)。
