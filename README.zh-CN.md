# ESP-Claw 个人助手与局域网语音播报

[English](README.md) | [简体中文](README.zh-CN.md)

独立项目，合并三个 ESP-Claw 配套组件：

- **个人助手 App（Personal Assistant）**（`personal_assistant/`）：运行在 ESP-Claw DATA 分区的 Lua App，提供对话、天气、待办、闪念胶囊四个页面，其中对话页同时作为默认首页（`start_page` 默认 `chat`，旧配置中的值 `home` 和 `schedule` 都会映射为 `chat`）。对话页保留原有回复显示与播报能力：在圆屏上显示 Agent 回复及对应提问，支持可配置的回复历史（`history_limit`，默认 1），显示历史位置、来源标签、语音/Wi-Fi/服务状态（包括 IM 提问后到 Agent 回复前的 `思考中`/`Thinking` 状态），显示时对 Markdown 做轻量预处理而语音仍使用原始文本，支持上下滑动浏览历史、长按重播，以及可选的空闲时钟/状态屏保。天气、待办与闪念胶囊的配置和数据只保存在设备本地 `<DATA>/data/personal_assistant/assistant.json`，通过设备 Agent 对话（`assistant_mcp` Skill）管理（待办页与闪念页也可直接点击勾选框/卡片切换状态），文件变化后页面自动刷新；天气刷新由非阻塞后台 worker 向与 `tts_url` 同主机的无状态代理接口 `POST /v1/assistant/weather` 查询，设备不保存第三方 API Key。从屏幕顶部边缘下滑打开页面菜单，收到新回复时自动切回对话页并开始播报。
- **ESP-Claw Hub 局域网服务（Mili/Edge TTS、天气代理、管理台与设备管理）**（`service/`）：原生 Rust/Windows 后台服务，在个人助手位于前台时播报 Agent 回复和定时任务推送。默认使用纯 Rust 的普通话 Mili TTS 引擎（也可显式选择 Edge TTS，不自动回退）；兼容 OpenAI 语音接口，默认返回 WAV（纯 Rust 编码/解码），也可按请求返回 MP3，无需 Python、Docker 或 ffmpeg。Mili GGUF 模型按需从 Hugging Face 下载并以固定 SHA-256 校验，保存在数据目录的 `models/mili/`（可用 `MILI_MODEL_DIR` 覆盖）。服务提供可选的分段接口，个人助手可更早开始播报、按队列播放并复用同一播放器，服务端会并行预合成后续分段并缓存在内存中，也可开启可选持久化磁盘缓存。标签策略可配置音色、语速、摘要策略、优先级和打断策略，并提供轻量的 resolve 接口；可恢复故障会自动重试。服务还提供无状态天气代理 `POST /v1/assistant/weather`（由服务端代设备查询 Open-Meteo，不持久化助手设置或待办）。另提供可搜索/筛选/删除的 SQLite 请求记录（分段播报按逻辑请求分组展示，支持合并音频与逐分段明细）、服务端/设备端诊断与指标、局域网 Web 管理台、多配置 Skill/MCP 管理和只读设备备份、托盘图标、单实例运行和可选的 Windows 开机自启。
- **MCP Skill**（`mcp/custom_mcp/`）：运行在设备 DATA 分区的 Skill，只读查询当前登录 Legacy 管理员正在处理的问题工单。仅提供 `readonly_query` 一个工具；Agent 通过 Lua 工作流每次自动登录、在内部注入 `authorization`，并对响应和错误中的敏感信息进行脱敏。
- **ITHOT MCP Skill**（`mcp/ithot_mcp/`）：运行在设备 DATA 分区的匿名只读资讯 Skill，让 Agent 通过 Lua 工作流调用 ITHOT MCP 的最新简报、搜索、热点榜、事件时间线和日/周/月报共 7 个工具，无需任何凭据。
- **Assistant MCP Skill**（`mcp/assistant_mcp/`）：运行在设备 DATA 分区的 Skill，让 Agent 通过对话管理设备本地的天气设置/缓存、待办事项与闪念胶囊（`status`、`weather_set`、`weather_get`、`todo_list`、`todo_add`、`todo_update`、`todo_delete`、`todo_clear_done`、`todo_set_enabled`、`capsule_list`、`capsule_add`、`capsule_update`、`capsule_delete`、`capsule_clear_processed`）。脚本复用设备端 `assistant/store.lua`、`assistant/weather_data.lua`、`assistant/todo_data.lua` 与 `assistant/capsule_data.lua`，删除或清空等危险操作必须在用户确认后才传 `confirm=true`。

个人助手 App 无需重新编译固件，监听 IM/路由器事件，开机后自动进入本页面，默认保存最新 1 条回复（可在配置中调整）及提问/标签/时间附属文件，并通过 HTTP 调用 ESP-Claw Hub 局域网服务。新回复到达时写入对话焦点标记：运行中的页面会自动切回对话页并回到最新一条，未运行时启动页面后进入对话页；若其他前台 App 占用屏幕则只保留标记、不抢占。高优先级回复可打断普通播报，普通回复不会打断正在播放的高优先级回复，而是在其结束后播放排队的最新普通回复。收到 IM 提问后按会话标记思考状态，直到对应回复到达或 120 秒超时；思考期间对话页会临时隐藏上一条回复内容并显示 `思考中`/`Thinking` 与居中的 `Agent 正在思考…`/`Agent is thinking…` 提示，不删除已保存历史；语音活动状态优先，收到提问不会主动拉起页面。

## 目录结构

| 路径 | 用途 |
| --- | --- |
| `personal_assistant/` | 个人助手 App（对话、天气、待办、闪念胶囊）、路由脚本和说明文档 |
| `deploy/` | 设备部署与备份辅助代码：HTTP 控制面部署/备份脚本和设备端辅助 Lua |
| `service/` | ESP-Claw Hub 原生 Rust 局域网服务（Mili/Edge TTS、WAV/MP3、无状态天气代理、Web 管理台、MCP/Skill 管理、只读设备备份和 Windows 托盘） |
| `mcp/custom_mcp/` | 设备端 Legacy“我的处理中问题工单”只读 Skill 及其工作流脚本 |
| `mcp/ithot_mcp/` | 设备端 ITHOT MCP 匿名只读资讯 Skill 及其工作流脚本 |
| `mcp/assistant_mcp/` | 设备端对话式天气、待办与闪念管理 Skill |

各组件详细说明：

- [个人助手 App（中文）](personal_assistant/README.zh-CN.md) /
  [Personal Assistant (English)](personal_assistant/README.md)
- [ESP-Claw Hub（中文）](service/README.zh-CN.md) /
  [ESP-Claw Hub (English)](service/README.md)
- [MCP Skill（中文）](mcp/custom_mcp/README.zh-CN.md) /
  [MCP Skill (English)](mcp/custom_mcp/README.md)
- [ITHOT MCP Skill（中文）](mcp/ithot_mcp/README.zh-CN.md) /
  [ITHOT MCP Skill (English)](mcp/ithot_mcp/README.md)
- [Assistant MCP Skill（中文）](mcp/assistant_mcp/README.zh-CN.md) /
  [Assistant MCP Skill (English)](mcp/assistant_mcp/README.md)
- [优化计划（中文）](docs/optimization-plan.zh-CN.md)

## 快速开始

### 1. 启动 ESP-Claw Hub 服务

在安装 Rust 1.88+ 的 Windows 局域网主机上执行：

```powershell
cd service
cargo build --release
.\target\release\esp-claw-hub.exe --no-open
curl http://127.0.0.1:5000/health
```

服务默认使用 Mili TTS（首次使用时从 Hugging Face 下载并校验 SHA-256 的模型），不会自动回退到 Edge TTS；
如需 Edge 需在请求或默认引擎中显式选择。主机需要能够访问 `huggingface.co` 的 HTTPS（Mili 模型），
使用 Edge 时还需访问微软在线语音服务。默认监听
`0.0.0.0:5000`，SQLite 数据库和日志保存在 `%LOCALAPPDATA%\esp-claw-hub\`（Mili 模型位于
`models\mili\`，可用 `MILI_MODEL_DIR` 覆盖；首次启动时若新数据目录不存在且旧 `%LOCALAPPDATA%\esp-claw-tts\` 存在会自动迁移），管理台地址为
`http://127.0.0.1:5000`。其他设备调用时需在主机防火墙放行 TCP `5000` 入站连接。管理页面和管理
API 支持本机与局域网访问；管理写操作会校验 `X-Requested-With` 和同源 `Origin`，请仅在可信局域网中使用。管理台支持跟随系统/浅色/深色主题；删除、清空、重启、退出、部署和备份等操作使用页内确认对话框；最近请求表格的操作列固定在右侧，横向滚动时“展开分段 / 详情 / 删除”始终可见。最近请求页将同一条分段播报合并为一条逻辑请求（显示 `#首段–#末段`、完整合成语句、完整/不完整进度，仅完整时提供合并音频），展开与详情可查看每个分段及每次尝试的状态、错误和分段音频；筛选、分页、删除、清空和 CSV/JSON 导出均按逻辑请求进行。个人助手的天气、待办与闪念配置不在 Web 管理台提供，只保存在设备端并通过对话管理；管理台没有“个人助手”页签。个人助手默认按短分段请求语音（可通过
`"tts_segment": false` 关闭）；不传可选 `segment` 字段的调用方仍会一次收到完整音频。

### 2. 安装个人助手 App

在仓库根目录且设备可通过 Wi-Fi 访问时：

```bash
python deploy/http_deploy.py http://<device-ip>
python deploy/http_deploy.py http://<device-ip> --status
python deploy/http_deploy.py http://<device-ip> --stop
python deploy/http_deploy.py http://<device-ip> --start
```

在设备 `<DATA>/data/personal_assistant/config.json`（设备存储根目录下通常为 `/fatfs/data/personal_assistant/config.json`）或 `launcher.json` 的 `args` 中配置 TTS 音色与显式 TTS 地址，`config.json` 优先。个人助手不再在设备端自动发现服务：必须显式配置 `tts_url`，否则语音保持不可用。在 ESP-Claw Hub 管理台“设备管理”页扫描局域网 ESP-Claw 设备并点击选中后，服务会自动把本机局域网可达的 `tts_url`（以及推导的 `tts_resolve_url`）写入设备配置并保留其他键；管理台不再提供手动填写设备地址，跨网段时可在可选扫描网段输入框指定可达的内网 CIDR。设备端会在运行期间周期性重新读取配置，自动写入后无需重启即可生效。建议保持 `tts_speed`、`tts_max_chars` 未设置，使服务端默认值和标签策略生效；显式设置时设备会发送覆盖值。设备会从 `tts_url` 推导 `POST /v1/audio/resolve`，也可用 `tts_resolve_url` 显式指定。其他键包括 `tts_retry_cooldown_ms`、`history_limit`、`idle_screensaver`、`idle_delay_ms`、`start_page`（`chat`/`weather`/`todo`/`capsule`，默认 `chat`，旧值 `home`/`schedule` 映射为 `chat`，非法值回退 `chat`）和 `assistant_refresh_ms`（10000–3600000，可选覆盖）；旧配置中的 `tts_discovery_*` 键会被忽略。未显式配置 `assistant_refresh_ms` 时，使用设备本地 `assistant.json` 中的 `weather.refresh_minutes`（5–360 分钟，默认 15）。天气页、待办页和闪念页直接读取设备本地 `<DATA>/data/personal_assistant/assistant.json` 并在文件变化后自动刷新；请通过下方 Assistant MCP Skill 在对话中管理这些数据，天气刷新请求发送到与 `tts_url` 同主机的 `POST /v1/assistant/weather` 代理接口。

显示行为、触控翻页、电量指示、语音配置、服务端 API 与故障排查详见各组件 README。

### 3. 在设备安装 MCP Skill

本地 OpenCode 远程 MCP 服务 `custom-mcp` 指向设备凭据文件中配置的 MCP
地址，配置在 `mcp.servers` 下，使用 `type: "remote"`、`oauth: false` 和
`protocol: "legacy"`。当前设备固件没有 `mcp_client` 模块，因此设备端 Skill
使用通用 `http` 模块实现 MCP Streamable HTTP。凭据只保存在设备本地
`/data/mcp/custom_mcp/credentials.json`，不会输出到命令行或写入仓库；本地凭据 JSON
必须包含 `mcp_url`、`phone` 和 `password`，可选 `code`：

```bash
python deploy/skill_deploy_common.py http://<device-ip> --credentials <本地凭据JSON路径>
python deploy/skill_deploy_common.py http://<device-ip> --status
python deploy/skill_deploy_common.py http://<device-ip> --verify
python deploy/skill_deploy_common.py http://<device-ip> --cleanup-legacy
```

不带 `--credentials` 部署时会把设备上旧的 `/custom_mcp/credentials.json`
自动迁移到新路径；确认新路径有效后，可用 `--cleanup-legacy` 在字节一致性校验通过后删除旧文件。

凭据格式、安全规则和使用方式详见
[mcp/custom_mcp/README.zh-CN.md](mcp/custom_mcp/README.zh-CN.md) /
[mcp/custom_mcp/README.md](mcp/custom_mcp/README.md)。

也可以在 ESP-Claw Hub 管理台“设备管理 → MCP 配置”子页管理多个命名 Skill/MCP 配置：支持任意 Skill ID、
包文件、设备 JSON 配置路径与验证脚本，并内置 MCP、ITHOT MCP 与“个人助手”预设；服务端内置 Skill 文件与
临时自动化任务协议，无需运行时 Python。设备配置内容/凭据仅在部署时发送，响应不回显、不记录、
不持久化。

### 4. 在设备安装 ITHOT MCP Skill

ITHOT MCP 为匿名只读服务，不需要凭据或设备配置文件。设备端 Skill 同样使用通用 `http` 模块
实现 MCP Streamable HTTP，提供 `ithot_get_latest`、`ithot_search`、`ithot_get_hot_topics`、
`ithot_get_story`、`ithot_get_daily`、`ithot_get_weekly` 和 `ithot_get_monthly` 7 个只读工具：

```bash
python deploy/ithot_skill_deploy.py http://<device-ip>
python deploy/ithot_skill_deploy.py http://<device-ip> --status
python deploy/ithot_skill_deploy.py http://<device-ip> --verify
```

工具参数、安全规则与设备白名单要求详见
[mcp/ithot_mcp/README.zh-CN.md](mcp/ithot_mcp/README.zh-CN.md) /
[mcp/ithot_mcp/README.md](mcp/ithot_mcp/README.md)。也可以在 ESP-Claw Hub 管理台“设备管理 → MCP 配置”中选择
内置预设 `ITHOT MCP` 直接部署与验证。

### 5. 在设备安装 Assistant MCP Skill

Assistant MCP Skill 让设备 Agent 通过日常对话管理设备本地
`<DATA>/data/personal_assistant/assistant.json` 中的天气设置/缓存、待办事项与闪念胶囊（例如“把天气设为上海，
每 30 分钟刷新”“添加待办：明天交周报”“把买牛奶标记为完成”“记个闪念：周五前问问供应商报价”）。脚本复用 `personal_assistant`
的 `assistant/store.lua`、`assistant/weather_data.lua`、`assistant/todo_data.lua` 与 `assistant/capsule_data.lua`，
校验、限制（最多 30 条闪念、单条最多 160 字符）、按模块原子写入与旧快照迁移均与设备页面一致。删除或
清空闪念、删除待办或清空已完成待办必须在对话中先获得用户确认，脚本要求传入 `confirm=true`：

```bash
python deploy/assistant_skill_deploy.py http://<device-ip>
python deploy/assistant_skill_deploy.py http://<device-ip> --status
python deploy/assistant_skill_deploy.py http://<device-ip> --verify
```

设备需已安装 `personal_assistant`，并具备 `http`、`json`、`storage` Lua 模块。天气刷新通过
`tts_url` 同主机推导的 `POST /v1/assistant/weather` 代理接口完成，设备不保存第三方 API Key。
也可以在 ESP-Claw Hub 管理台“设备管理 → MCP 配置”中选择内置预设“个人助手”部署与验证。详见
[mcp/assistant_mcp/README.zh-CN.md](mcp/assistant_mcp/README.zh-CN.md) /
[mcp/assistant_mcp/README.md](mcp/assistant_mcp/README.md)。

### 6. 备份设备数据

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

默认同时排除 `/data/mcp/custom_mcp/credentials.json` 与旧路径
`/custom_mcp/credentials.json`。传入 `--include-credentials` 时才会备份这些凭据文件，
并且脚本会拒绝把备份写入 Git 工作区；此类备份必须妥善保管。备份还包含 Agent 历史会话等
私有设备数据，请保存在仓库之外。

ESP-Claw Hub 管理台“设备管理 → 数据备份”子页也提供只读备份：可排除指定设备路径、查看任务进度、下载 zip（含
`manifest.json`）并删除备份；管理员备份始终排除 `/data/mcp/custom_mcp/credentials.json`、
`/custom_mcp/credentials.json` 与所有已配置的 MCP 设备配置路径，不提供包含凭据选项，
文件保存在 ESP-Claw Hub 数据目录的 `backups/` 下。

## 要求

- ESP-Claw 固件提供路由器以及 `display`、`storage`、`time` Lua 模块；语音播报还需要 `audio`、`http`、`thread` 和 `gpio` 模块。
- MCP Skill 需要设备的 `http`、`json`、`storage` 和 `skill` Lua 模块，HTTP 主机白名单允许 `mcp_url` 配置的主机，并可访问该 MCP 端点。
- ITHOT MCP Skill 需要设备的 `http`、`json` 和 `skill` Lua 模块，HTTP 主机白名单允许 `ithot.news`，并可通过 DNS/TLS 访问该主机。
- Assistant MCP Skill 需要设备已安装 `personal_assistant`，并具备 `http`、`json` 和 `storage` Lua 模块。
- Windows 10/11 局域网主机用于运行 TTS 服务，并需能够通过 HTTPS 访问 Hugging Face（下载 Mili 模型），使用 Edge TTS 时还需访问微软在线语音服务；从源码构建时需安装 Rust 1.88+（服务自身无需 Python、Docker 或 ffmpeg 运行时）。
- 设备存在 `/system/fonts/NotoSansSC-Regular-sub.ttf` 字体以显示中文。

## 许可证

Apache License 2.0，详见 [LICENSE](LICENSE)。
