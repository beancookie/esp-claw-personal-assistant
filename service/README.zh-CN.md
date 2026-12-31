# ESP-Claw Hub 局域网服务（Rust 原生版）

[English](README.md) | [简体中文](README.zh-CN.md)

ESP-Claw Hub 是面向 ESP-Claw 个人助手与设备管理的原生 Rust 局域网后台服务。TTS 部分默认使用原生 Rust 的 Mili TTS
引擎（仅普通话），也可显式选择微软 Edge TTS，保持原有 OpenAI 兼容 `/v1/audio/speech` 协议。Mili 通过
`zh_frontend` 与 `chibi-tts` 运行 GGUF 模型，并用纯 Rust 输出 WAV 或 MP3；Edge 则返回 MP3 或用纯 Rust
（Symphonia + hound）在内存中解码/重编码为 16-bit 单声道 24 kHz WAV。运行时不依赖 Python、Docker、
ffmpeg，也不会写入临时音频文件。同一服务还提供局域网 Web 管理台、Skill/MCP 配置管理、诊断与只读设备备份。

## 功能

- **默认 Mili TTS，可选 Edge**：`default_engine` 默认 `mili`，支持普通话音色 `suqing`（默认）、
  `linxi` 与 `luchuan`；`edge` 则选择微软 Edge TTS。Mili 模型来自 Hugging Face
  `kevinzhow/mili-tts`，保存在 `<data_dir>/models/mili/`（可用 `MILI_MODEL_DIR` 覆盖），首次使用时按需下载，
  使用固定 SHA-256 校验并以临时文件+重命名原子写入。Mili 不会回退到 Edge：不含汉字的文本返回 400，
  Mili 合成失败返回 502，无效的 Mili 音色同样返回 400。Edge 流式接收 MP3 分片；遇到偶发 WebSocket
  断开会自动重试（最多 3 次）。
- **默认 WAV，可选 MP3**：`response_format: "wav"` 返回 16-bit 单声道 24 kHz WAV；`"mp3"` 返回
  Mili 的纯 Rust MP3 或 Edge 原始 MP3；旧 Edge 别名（`zf_001`、`zh_CN-huayan-medium`）会解析到当前
  配置的 Edge 默认音色。Mili 音色名不区分大小写。
- **分段播报与缓存**：支持 `segment`、`label` 以及原有的 `X-TTS-Segment-*` /
  `X-TTS-Total-Chars` / `X-Spoken-Chars` 响应头。分段请求支持在途去重、按限制并发预取，以及带
  TTL + LRU 淘汰的内存缓存；失败的分段不会被缓存。可选的持久化音频缓存默认关闭，开启后按文本、
  引擎、音色、语速和格式缓存到 `<data_dir>/cache/audio/`，默认 TTL 7 天、容量 256 MiB，LRU 淘汰并
  以临时文件+重命名原子写入，磁盘失败时自动降级为直接合成。
- **摘要策略**：`summary_strategy` 支持 `truncate`（默认，保持旧截断行为）、`head_tail`、
  `first_key`、`items` 与 `auto`；可在预览页比较实际播报文本和分段，再试听。
- **标签策略与优先级（后端兼容 API）**：SQLite `label_profiles` 表按标签精确/包含匹配，配置
  `voice`、`speed`、`max_chars`、`summary_strategy`、`priority`（`normal`/`high`）与
  `interrupt_policy`（`interrupt`/`queue`/`drop`）。请求中显式字段优先于策略值。公共轻量接口
  `POST /v1/audio/resolve` 返回匹配结果与优先级；合成响应头增加 `X-TTS-Preset`、
  `X-TTS-Priority` 与 `X-TTS-Max-Chars`。管理台不提供标签/标签配置入口。
- **最近请求与存储治理**：SQLite schema v5 为最近请求增加查询索引以及 `summary_strategy`、
  `preset`、`cache_hit`、`synth_text`、`segments_json` 字段，继续按分段保存原始输入、标签、播报文本、
  音频 BLOB 与 `has_audio`。支持文本搜索、标签/格式/状态/时间范围筛选、排序分页、单条/批量删除、
  按筛选或全部清空，并按最旧记录裁剪到可配置的条数（默认 100）与字节上限（默认 64 MiB）；清理和
  启动时回收 SQLite 空间。管理台请求列表将同一条分段播报合并为一条逻辑请求（
  `GET /api/requests?grouped=1`，在筛选/排序/分页前于服务端分组，底层仍保留每分段一行存储）：每行/
  卡片显示 `#首段–#末段` ID 范围、仅显示已保存的完整合成语句、完整/不完整进度徽标，并仅在所有分段
  都有音频时提供合并音频。行内展开和详情抽屉列出每个分段及每次尝试的状态、错误和分段音频（包括重试
  与缺失分段，不再标出“本次合成”；历史记录缺少分段明细时明确提示无法精确还原）。筛选、排序、分页、
  选择/删除、按筛选/全部清空与 CSV/JSON 导出均按逻辑请求分组进行；CSV 增加分段进度和各分段记录 ID，
  两种格式均不展示标签字段。旧的未分组接口保持兼容不变。
- **无状态天气代理**：`POST /v1/assistant/weather` 根据请求自带的 `location` 地名（由 Open-Meteo
  地理编码）或显式 `latitude`/`longitude`，以及 `celsius`/`fahrenheit` 温标，代替局域网设备查询
  Open-Meteo，并返回当前天气与最多 4 天预报组成的有界 JSON。服务端不保存助手设置、待办、闪念、日程或
  天气结果缓存，也不在 SQLite 中为该功能持久化任何内容；天气配置、待办与闪念只保存在设备端。设备仅访问
  与 `tts_url` 同主机的服务，不保存第三方 API Key。
- **只读 OpenCode 开发监控**：在管理台“开发监控”页签启用（`coding_enabled`、仅回环的
  `coding_opencode_url`、`coding_project_dir`）后，Hub 使用 Basic 认证
  （`opencode:<password>`，密码来自 `OPENCODE_PASSWORD` 或
  `%USERPROFILE%\.config\opencode\service.json`）从本机回环 OpenCode 服务只读采集项目/分支/改动统计、
  当前或最近会话状态/工作模式、进展摘要或晚于当前进展的最近用户输入、最近工具/文件目标与待确认权限。
  每个正在监控的项目独立运行连接、事件流与重连任务，最多同时监控 16 个项目。快照有界且仅保存在内存中，
  不存储、记录或暴露源码、diff、完整对话、Shell 命令文本和密钥。该页签还可在 SQLite 中维护最多 50 个
  命名配置（名称、启用开关、`monitored` 标记、OpenCode 地址与项目目录），并分为左右两个并排区域：左侧“历史记录”、右侧“正在监控”，使用 `←`/`→` 在左右两框间移动项目；达到 16 个上限时会提示并拒绝移入，历史记录只保存配置、
  不参与采集。设备“开发”页轮询公开接口 `GET /v1/coding/status`（返回全部监控项目的 `projects` 摘要，
  可用 `?project=<id>` 获取指定项目的完整详情），内置 `coding_mcp` Skill 也通过同一接口只读查询。
- **诊断与指标**：提供服务端日志（`tts.log`）与设备端上报日志（`device.log`）的尾部读取与级别/关键词
  过滤、请求量/失败率/平均合成耗时/缓存命中率指标，以及数据库、WAL/SHM、服务端/设备日志和持久化缓存
  目录大小统计。
- **局域网设备扫描与 TTS 自动配置（服务找设备）**：设备管理页可扫描内网 IPv4 网段（默认每个本机内网接口的 `/24`，限制地址数、并发与超时），通过 `GET http://<ip>/api/status` 并校验 ESP-Claw 设备字段（`firmware_version`、`storage_base_path`、`runtime_ready`）识别设备。点击扫描结果会应用设备地址并自动把本服务局域网可达的语音地址（`tts_url` 及推导的 `tts_resolve_url`）写入设备 `/data/personal_assistant/config.json`，同时保留其他所有键（包括 `tts_api_key`、音色和语速）。管理台不提供手动设备地址输入，跨网段时可在可选扫描网段输入框指定可达的内网 CIDR。也可通过同样受管理台 CSRF/Origin 校验保护的 `POST /api/devices/scan` 与 `POST /api/device/configure` 触发。
- **管理台**：内置中文 Web 管理页面和管理 API，地址 `http://<主机>:5000`
  （Tailwind CSS 4 + DaisyUI 5，已嵌入可执行文件），本机和局域网均可访问。页面按“概览 / 运行参数 /
  开发监控 / 试听合成 / 最近请求 / 诊断 / 设备管理”多标签组织，并内嵌设备管理页面；保留已有 tab
  元素 ID、hash 路由、键盘切换和懒加载 iframe。管理台支持系统/浅色/深色主题、运行参数与开发监控各自独立的
  设置改动未保存离开提醒、服务端/设备端日志独立自动跟随/暂停/复制/下载，另有局域网设备扫描（点击结果即可选择当前设备并自动配置 TTS，不再提供手动设备地址输入）。个人助手的天气、待办与闪念不在 Web 管理台配置，管理台没有“个人助手”页签。设备管理页在保留
  嵌入式设备管理页面的同时，分为“设备页面 / MCP 配置 / 数据备份 / 音乐 / 动图”五个子标签：MCP 配置子页提供
  多个命名 Skill/MCP 配置的增删改、状态查看/部署更新/验证，并保留内置 ITHOT MCP、
  “个人助手”与“开发监控”预设（三者均无需设备配置文件）；数据备份
  子页提供设备数据只读备份的启动、进度、下载和删除；备份始终排除
  `/data/mcp/*/credentials.json` 与所有已配置的 MCP 设备配置路径，且不提供包含凭据的选项；
  音乐子页管理设备 `/sdcard/music` 下的 `.mp3` 文件，支持多选依次上传、逐文件进度/成功/失败状态、
  刷新、同名覆盖前确认、删除前确认、空状态与设备存储空间显示（由 `/api/status` 获取）。上传内容只在
  请求期间流式转发到设备，不写入 Hub 数据库或磁盘，也不记录内容。动图子页一次管理一张 GIF，支持上传、替换、删除并显示转换后的帧包元数据与设备存储空间；转换只在 Hub 内存中进行，原始 GIF 不落盘也不记录。
  管理写操作会校验 `X-Requested-With: esp-claw-hub`（兼容旧 `esp-claw-tts`）与同源 `Origin`，请仅在可信局域网中使用。
- **Windows 桌面集成**：系统托盘图标、单实例运行、左键打开管理页；托盘菜单可打开数据目录、重启或退出。
  支持 `--restart` 重启替换旧实例；可选开机自启写入
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`（默认关闭）。
- **本地持久化**：设置、标签策略、命名开发监控配置与最近请求记录保存在 `tts.db`（SQLite）；服务端日志写入
  `logs\tts.log`，设备端上报日志写入 `logs\device.log`，两者均轮转到同名 `.1` 文件。

## 构建

Windows 上需要 Rust 1.88+（edition 2024）。`build.rs` 使用 MinGW 的 `windres` 把
`assets/esp-claw-hub.ico` 嵌入 exe；找不到时构建仍会成功，托盘图标回退到外部 ico 或系统默认图标。

```powershell
cd service
cargo build --release
.\target\release\esp-claw-hub.exe
```

前端已预编译并提交了 `web/styles.css`，因此 `cargo build` 不需要 Node。仅修改 `web/` 或
`tailwind.css` 后才需要重新构建前端：

```powershell
npm ci
npm run build
```

检查命令：

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
node --check web/app.js
```

## 使用

```powershell
# 常规启动：托盘图标 + 自动打开 http://127.0.0.1:5000
.\target\release\esp-claw-hub.exe

# 后台启动，不打开浏览器，可指定端口和数据目录
.\target\release\esp-claw-hub.exe --no-open --port 5000 --data-dir D:\tts-data

# 控制台调试模式
.\target\release\esp-claw-hub.exe --console --no-open
```

参数：

| 参数 | 说明 |
| --- | --- |
| `--console` | 附加父控制台输出，便于调试 |
| `--no-open` | 启动时不自动打开管理页 |
| `--port <PORT>` | 监听端口，默认 `5000` |
| `--data-dir <DIR>` | 数据目录，默认 `%LOCALAPPDATA%\esp-claw-hub\` |
| `--restart` | 等待旧实例退出后启动（内部使用） |

默认数据目录内容（首次启动时若新目录不存在且旧 `%LOCALAPPDATA%\esp-claw-tts\` 存在，会自动迁移旧目录）：

- `tts.db`（及 WAL/SHM 文件）：SQLite 设置、标签策略与最近请求记录（含文本原文与 TTS 音频）
- `logs\tts.log`、`logs\tts.log.1`：轮转服务端日志（约 2 MiB/文件）
- `logs\device.log`、`logs\device.log.1`：轮转设备端上报日志（约 2 MiB/文件）
- `cache\audio\`：启用持久化缓存后的音频文件目录
- `models\mili\`：按需下载并校验 SHA-256 的 Mili yomi/音色 GGUF 模型（可用 `MILI_MODEL_DIR` 覆盖）
- `backups\`：管理台设备备份生成的 `<id>.zip`、`<id>.json` 元数据及运行中临时目录
- `mcp\configs.json`：MCP/Skill 配置的非敏感元数据与包文件文本（不含设备凭据或 JSON 配置内容）

## HTTP 接口

服务默认绑定 `0.0.0.0:<port>`，方便局域网设备和浏览器访问。管理写操作需要
`X-Requested-With: esp-claw-hub`（兼容旧 `esp-claw-tts`），并在携带 `Origin` 时要求其与请求 Host 同源（或为本机回环
Origin），其他跨站来源会返回 HTTP 403。请仅在可信局域网中使用管理台。

| 接口 | 访问范围 | 说明 |
| --- | --- | --- |
| `GET /health` | 局域网 + 本机 | 健康检查与能力信息（`engine`、`default_engine`、`available_engines`、`engine_defaults`、`formats: ["mp3","wav"]`） |
| `POST /v1/audio/resolve` | 局域网 + 本机 | 解析标签策略、有效参数与优先级，不合成音频 |
| `POST /v1/audio/speech` | 局域网 + 本机 | OpenAI 兼容语音合成 |
| `POST /v1/device/logs` | 局域网 + 本机 | 接收设备端日志批次（无需管理台 CSRF 头） |
| `POST /v1/assistant/weather` | 局域网 + 本机 | 无状态天气代理，按请求参数查询 Open-Meteo，不保存助手数据 |
| `GET /v1/coding/status` | 局域网 + 本机 | 当前或默认监控项目的只读 OpenCode 开发监控内存快照，始终附带全部监控项目的 `projects` 摘要；`?project=<id>` 返回指定监控项目的完整详情，未命中返回 404 JSON（无需 CSRF 头，不访问 OpenCode） |
| `GET /` | 局域网 + 本机 | 内置管理页面 |
| `GET /api/status`、`GET/POST /api/settings` | 局域网 + 本机 | 运行状态、存储统计、参数读取/保存（含 `coding_enabled`/`coding_opencode_url`/`coding_project_dir`） |
| `POST /api/coding/test` | 局域网 + 本机 | 只读测试 OpenCode 连通性，可传 `opencode_url`/`project_dir` 覆盖 |
| `GET /api/coding/configs` | 局域网 + 本机 | 列出已保存的命名开发监控配置，以及 `max_configs`、`max_monitored`（16）与 `monitored_count` |
| `POST /api/coding/configs` | 局域网 + 本机 | 新建（`id <= 0`）或更新命名开发监控配置，可选 `monitored`（超过 16 个监控上限时返回 400） |
| `DELETE /api/coding/configs/{id}` | 局域网 + 本机 | 删除单个命名开发监控配置 |
| `POST /api/coding/configs/{id}/monitor` | 局域网 + 本机 | 以 `{"monitored": true/false}` 在“正在监控”和“历史记录”间移动配置；达到 16 个上限时拒绝移入 |
| `POST /api/coding/configs/{id}/activate` | 局域网 + 本机 | 应用已保存的开发监控配置并立即生效、持久化为当前设置 |
| `GET /api/voices?engine=mili\|edge` | 局域网 + 本机 | 所选引擎的音色列表与默认音色（省略 `engine` 时使用服务端默认引擎） |
| `POST /api/test` | 局域网 + 本机 | 管理台试听合成 |
| `POST /api/text/preview` | 局域网 + 本机 | 按策略生成实际播报文本与分段预览 |
| `GET /api/requests` | 局域网 + 本机 | 最近请求（筛选/搜索/分页，返回 `requests`、`total`、`limit`、`offset`，每条含 `synth_text`）。`grouped=1` 时按分段播报分组返回逻辑请求（`grouped: true`，组字段及 `segment_ids`/`members`） |
| `GET /api/requests/{id}` | 局域网 + 本机 | 单条请求详情与保存的完整分段列表（`segments`；历史缺失时为 `null`） |
| `DELETE /api/requests/{id}` | 局域网 + 本机 | 按旧接口删除单条分段记录 |
| `DELETE /api/requests/group/{id}` | 局域网 + 本机 | 按分组首段 ID 删除整个逻辑请求（所有分段记录） |
| `POST /api/requests/delete` | 局域网 + 本机 | 按 `{"ids":[...]}`（分段记录 ID）批量删除 |
| `POST /api/requests/clear` | 局域网 + 本机 | 按筛选条件清空，空对象表示清空全部；`{"grouped":true,...}` 按逻辑请求整组清空并返回 `removed`（组数）与 `removed_segments`（记录数） |
| `GET /api/requests/{id}/audio` | 局域网 + 本机 | 获取单条分段记录保存的 TTS 音频文件 |
| `GET /api/requests/group/{id}/audio` | 局域网 + 本机 | 获取完整分组的合并音频（拼接 MP3 或重写 PCM WAV；不完整时返回 409） |
| `GET /api/profiles` | 局域网 + 本机 | 列出标签策略 |
| `POST /api/profiles` | 局域网 + 本机 | 新建（`id <= 0`）或更新标签策略 |
| `DELETE /api/profiles/{id}` | 局域网 + 本机 | 删除标签策略 |
| `POST /api/profiles/resolve` | 局域网 + 本机 | 预览标签匹配与有效参数 |
| `GET /api/logs` | 局域网 + 本机 | 读取轮转服务端日志尾部，支持 `lines`/`level`/`q` |
| `GET /api/device-logs` | 局域网 + 本机 | 读取轮转设备端日志尾部，支持 `lines`/`level`/`q` |
| `POST /api/devices/scan` | 局域网 + 本机 | 扫描内网 IPv4 网段寻找 ESP-Claw 设备（可选 `{"subnet":"192.168.1.0/24"}`，默认本机各 `/24`） |
| `POST /api/device/configure` | 局域网 + 本机 | 校验 `device_url` 的 `/api/status`，把本服务局域网 `tts_url` 写入设备 `/data/personal_assistant/config.json` |
| `GET /api/device/mcp/configs` | 局域网 + 本机 | 列出 MCP/Skill 配置（始终包含内置 `ithot_mcp`、`assistant_mcp` 与 `coding_mcp` 预设） |
| `POST /api/device/mcp/configs` | 局域网 + 本机 | 新建 MCP/Skill 配置 |
| `GET/PUT/DELETE /api/device/mcp/configs/{id}` | 局域网 + 本机 | 读取、更新或删除配置（内置预设不可删除） |
| `GET /api/device/mcp/configs/{id}/status` | 局域网 + 本机 | 查询指定配置在设备上的部署状态（`device_url`） |
| `POST /api/device/mcp/configs/{id}/deploy` | 局域网 + 本机 | 上传该配置的 Skill 包并发布，可选更新设备端 JSON 配置 |
| `POST /api/device/mcp/configs/{id}/verify` | 局域网 + 本机 | 按该配置的验证脚本/参数执行校验 |
| `POST /api/device/backups` | 局域网 + 本机 | 启动设备只读备份任务（202 + 任务状态；同一时间仅一个任务） |
| `GET /api/device/backups` | 局域网 + 本机 | 列出备份任务与已保存备份元数据 |
| `GET /api/device/backups/jobs/{id}` | 局域网 + 本机 | 查询备份任务进度/结果 |
| `GET /api/device/backups/{id}/download` | 局域网 + 本机 | 下载备份 zip（`files/...` + `manifest.json`） |
| `DELETE /api/device/backups/{id}` | 局域网 + 本机 | 删除已保存备份（运行中的任务不可删除） |
| `GET /api/device/music` | 局域网 + 本机 | 列出设备 `/music` 下的 `.mp3` 文件，返回 `{device_url, files:[{name,path,size}], total_bytes, free_bytes}` |
| `POST /api/device/music/upload` | 局域网 + 本机 | 以原始请求体流式上传单个 MP3（查询参数 `device_url`、`name`、`size`，可选 `overwrite=1`）；同名文件未确认时返回 409 |
| `DELETE /api/device/music/{name}` | 局域网 + 本机 | 删除设备 `/music` 下的指定 MP3（不存在时按幂等成功处理） |
| `GET /api/device/gif` | 局域网 + 本机 | 读取设备当前动图帧包信息与存储空间 |
| `POST /api/device/gif/upload` | 局域网 + 本机 | 在内存中把原始请求体 GIF 转为 JPEG 帧包并上传（`device_url`、`name`、`size`，可选 `overwrite=1`）；已有动图且未确认时返回 409 |
| `DELETE /api/device/gif` | 局域网 + 本机 | 递归删除设备 `/gif` 下的帧包与 active 标记（不存在时幂等成功） |
| `GET /api/metrics` | 局域网 + 本机 | 请求指标、缓存统计与存储统计 |
| `POST /api/cache/reset` | 局域网 + 本机 | 同时清空内存分段缓存与持久化音频缓存 |
| `GET/POST /api/autostart` | 局域网 + 本机 | 读取/修改 Windows 开机自启 |
| `POST /api/open-data` | 局域网 + 本机 | 打开数据目录 |
| `POST /api/restart`、`POST /api/shutdown` | 局域网 + 本机 | 重启或退出服务 |

合成示例：

```powershell
$body = '{"input":"你好，这是语音播报测试。","response_format":"wav","label":"测试"}'
Invoke-WebRequest -UseBasicParsing -Method POST `
  -Uri http://127.0.0.1:5000/v1/audio/speech `
  -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes($body)) `
  -OutFile hello.wav
```

请求字段兼容旧协议：`input`（必填，最多 32 KiB UTF-8）、`response_format`（默认 `wav`，或
`mp3`）、`voice`、`speed`（0.5–2.0）、`max_chars`（20–2000，默认 300）、`segment`、`label`、
`summary_strategy`、`engine`（默认 `mili`，或 `edge`；旧字段 `model` 为兼容保留）。Mili 请求遇到纯英文/
不含汉字的文本时返回 400，合成失败返回 502，不会回退到 Edge；显式 `engine=edge` 的请求不受影响。
非法 `summary_strategy`、引擎或音色返回 400；错误统一为 JSON `{"detail":"..."}`（400/502/503）。

摘要策略作用于清理后的正文，标签前缀另行添加（最多 80 字符）：

| 策略 | 行为 |
| --- | --- |
| `truncate` | 默认；在预算内尽量按句末/词边界截断，保持原有行为 |
| `head_tail` | 取正文头部约 60% 与尾部，以 `……` 连接并受 `max_chars` 限制 |
| `first_key` | 保留开头句子并选择包含关键词、数字、百分比或靠前的句子组成摘要 |
| `items` | 提取列表、编号、标题、引用或表格行，按条目截短并用 `；` 连接；无列表结构时回退 `first_key` |
| `auto` | 有列表结构时等同 `items`，否则等同 `first_key` |

分段播报从 `segment: 0` 开始依次请求 `1`、`2`…直到 `X-TTS-Segment-Count`；响应头包含
`X-TTS-Segment-Index`、`X-TTS-Segment-Count`、`X-TTS-Total-Chars`、`X-Audio-Format`、
`X-TTS-Engine`、`X-TTS-Voice`、`X-TTS-Max-Chars`、`X-TTS-Priority`、`X-Spoken-Chars`
以及 `Cache-Control: no-store`；匹配到标签策略时还会返回 `X-TTS-Preset`。

### 标签策略与策略解析

`POST /api/profiles` 的字段为：`id`、`name`、`match_kind`（`exact`/`contains`）、`pattern`、
`enabled`、`voice`、`speed`、`max_chars`、`summary_strategy`、`priority`、`interrupt_policy`、
`sort_order`。匹配不区分大小写；多个策略同时匹配时按“精确优先于包含、更长 pattern 优先、
更小 `sort_order`、更小 `id`”排序。请求中显式 `voice`/`speed`/`max_chars`/`summary_strategy`
覆盖策略中的对应值；`priority` 与 `interrupt_policy` 来自匹配策略，未匹配时为
`normal`/`interrupt`。

`POST /v1/audio/resolve` 接收 `label` 以及可选的 `engine`/`voice`/`speed`/`max_chars`/
`summary_strategy`，返回：

```json
{
  "status": "ok",
  "preset": "urgent",
  "matched": true,
  "priority": "high",
  "interrupt_policy": "interrupt",
  "engine": "mili",
  "voice": "suqing",
  "speed": 1.1,
  "max_chars": 80,
  "summary_strategy": "first_key"
}
```

设备端根据 `priority`/`interrupt_policy` 决定高优先级打断、普通排队或丢弃；旧服务不提供该接口时
调用方应回退为普通优先级。

### 最近请求筛选与诊断

`GET /api/requests` 支持 `q`（在 `input_text`、`spoken_text`、`input_label` 中不区分大小写搜索）、
`label`（标签包含匹配）、`format`（`wav`/`mp3`）、`status`（`success`/`ok`/`2xx`、
`failed`/`failure`/`error` 或具体 HTTP 状态码）、`from_ms`/`to_ms`（包含边界）、`sort`
（`time`/`created_at`/`id`/`elapsed_ms`/`elapsed`/`bytes`/`status`）、`order`（`asc`/`desc`，
默认按最新排序）、`limit`（默认 100，最大 500）、`offset` 与 `grouped=1`。非法 `sort`/`order`
返回 400。列表每条记录包含本次实际合成的完整语句 `synth_text`。`GET /api/requests/{id}` 返回同一条
记录及保存的分段列表 `segments`（未分段为空数组；旧记录未保存分段时为 `null`）。
`POST /api/requests/clear` 接受相同筛选字段；不传筛选条件时删除全部。

传入 `grouped=1` 时，服务端先分组再执行筛选/排序/分页，`total` 为逻辑组数量。满足以下条件的分段记录
合并为同一组：`input_text`、`input_label`、`spoken_text`、`segments_json`、音色/格式/引擎/语速、
`summary_strategy`、`preset`、字符数和 `segment_count` 相同，分段序号连续递增（重试与失败记录归入同一
分段），且与上一成员的间隔不超过 30 分钟；在已有成功首段后再次出现新的第 0 段会开始新组；未分段记录
单独成组。每组使用最早的成员记录 ID 作为稳定首段 `id`，`segment_ids` 列出全部成员记录 ID，
`detail_id` 指向代表性成功成员供现有 `GET /api/requests/{id}` 获取分段明细，`members` 提供每段的
ID、状态、耗时、字节数、缓存命中、是否有音频、错误和 `synth_text`；聚合字段包括 `started_at`
（最早）、`created_at`（最新）、`complete`（`0..segment_count-1` 全部分段都有成功音频）、
`successful_segments`、`received_segments`、`segment_count`、`has_audio` 与 `has_full_audio`。
筛选和排序按组聚合字段执行（时间范围匹配任一成员）。`DELETE /api/requests/group/{id}` 删除整组并返回
`removed`（删除的记录数）；`GET /api/requests/group/{id}/audio` 按分段顺序拼接最终采用分段的音频
（MP3 去除 ID3v2/ID3v1 标签后拼接；WAV 校验 PCM 格式一致并重写 RIFF 头），分组不完整或格式不一致时
返回 409，由前端回退到各分段音频。旧接口及未分组响应保持不变。

`GET /api/logs` 支持 `lines`（默认 200，限制 1–5000）、`level`（最低级别，如 `WARN` 包含
`WARN`/`ERROR`）和 `q` 关键词，读取当前与轮转服务端日志尾部，返回 `lines`、`file_bytes`、
`rotated_bytes`、`truncated`。

设备端日志通过公共局域网接口 `POST /v1/device/logs` 采集，请求体形如
`{"device":"kitchen","entries":[{"level":"INFO","message":"..."}]}`；每次最多 200 条，空消息会被
忽略，消息会规范并截断到 2048 字符。服务端为每条日志添加接收时间戳和规范化后的
`[INFO]`/`[WARN]`/`[ERROR]` 级别后写入 `logs\device.log`（约 2 MiB 轮转）。设备端只发送日志文本，
不得包含凭据或令牌；该接口不要求管理台 CSRF 头，便于局域网设备直接上报。
`GET /api/device-logs` 支持与 `/api/logs` 相同的 `lines`/`level`/`q` 过滤并返回相同字段。管理台
“诊断”页分别显示“服务端日志”和“设备端日志”面板，各自支持过滤、自动跟随、暂停、复制和下载；
存储统计额外包含 `device_log_bytes` 与 `device_log_rotated_bytes`。

`GET /api/metrics` 返回保留请求的 `total`、`succeeded`、`failed`、`failure_rate`、
`avg_elapsed_ms`、`max_elapsed_ms`、`cache_hits`、`cache_hit_rate`，以及内存缓存、持久化缓存和
存储统计。

### 个人助手天气代理

`POST /v1/assistant/weather` 为公开接口（无需管理台 CSRF 头），供局域网设备携带本地天气设置查询当前
天气。请求体为 JSON 对象：

```json
{"location": "Shanghai", "unit": "celsius"}
```

`location` 为城市/地点字符串（最多 80 字符，由 Open-Meteo 地理编码），也可提供显式
`latitude`/`longitude`（必须同时提供，范围分别为 -90–90、-180–180；提供坐标时地点名称可省略），
也可同时提供以作为显示标签。`unit` 为 `celsius`（默认）或 `fahrenheit`。成功响应：

```json
{
  "ok": true,
  "version": 1,
  "generated_at": 1798500000000,
  "weather": {
    "location": "Shanghai", "temperature": 21.5, "apparent_temperature": 20.8,
    "humidity": 55, "wind_kmh": 8, "condition": "晴", "condition_en": "Clear",
    "icon": "sun", "unit": "celsius", "high": 24, "low": 15, "is_day": true,
    "daily": [{"date": "2026-12-29", "condition": "晴", "condition_en": "Clear",
               "icon": "sun", "high": 24, "low": 15, "precip_probability": 10}]
  }
}
```

失败响应为 `{"ok":false,"code":"...","message":"..."}`，HTTP 状态码：`invalid_args`/`not_configured`
返回 400，`not_found` 返回 404，`timeout` 返回 504，`too_large` 返回 413，上游或格式错误
（`http_error`、`network_error`、`parse_error`、`request_error`）返回 502。代理完全无状态：不缓存天气
结果，不持久化设置、待办或闪念，也不再提供 `/api/assistant/*` 接口或管理台的“个人助手”页签。设备端从已配置的
`tts_url`（或 `tts_resolve_url`）推导同协议、同主机、同端口的 `POST /v1/assistant/weather`，无需额外
配置接口地址或第三方凭据。天气配置、待办与闪念只保存在设备本地 `assistant.json`，通过设备 Agent 的
`assistant_mcp` Skill 在对话中管理。

### 开发监控（OpenCode）

`GET /v1/coding/status` 为公开接口（无需管理台 CSRF 头），只返回内存中的最近快照，不访问 OpenCode。
每个正在监控的配置独立采集并保存在内存；`?project=<id>` 返回该监控项目的完整详情（包含兼容旧调用的
顶层字段与 `projects` 摘要），未命中返回 404 JSON（`status: "error"` 与当前 `projects` 摘要）。
`POST /api/coding/test` 为管理接口，使用已保存设置或可选的
`{"opencode_url":"...","project_dir":"..."}` 覆盖执行只读连通性测试，返回 `ok`、
`opencode_version`、`opencode_url`、`project_dir`、`project_exists`、`branch`、
`changed_files`、`auth_configured` 与 `message`。OpenCode URL 仅允许 `http`/`https` 回环地址
（`127.0.0.1` 或 `::1`），不得带路径、查询、片段或凭据。Basic 认证密码优先读取
`OPENCODE_PASSWORD`，否则读取 `%USERPROFILE%\.config\opencode\service.json` 中的 `password`，
仅保存在内存中。

快照结构：

```json
{
  "status": "ok",
  "enabled": true,
  "project_id": 7,
  "project_name": "demo-project",
  "server_time_ms": 1798500000000,
  "monitor": {
    "state": "connected",
    "connected": true,
    "stale": false,
    "updated_at_ms": 1798500000000,
    "age_ms": 500,
    "last_error": "",
    "opencode_version": "2.6.7",
    "opencode_url": "http://127.0.0.1:4096",
    "project_dir": "/work/demo-project"
  },
  "project": {
    "name": "demo-project",
    "directory": "/work/demo-project",
    "branch": "main",
    "default_branch": "main",
    "branches": ["main", "origin/main"],
    "changed_files": 2,
    "additions": 34,
    "deletions": 5,
    "files": [{"file": "src/lib.rs", "additions": 30, "deletions": 5, "status": "modified"}]
  },
  "session": {
    "id": "ses_...",
    "title": "Implement monitor",
    "status": "running",
    "status_label": "运行中",
    "agent": "build",
    "model": "provider/model",
    "created_at_ms": 1798490000000,
    "updated_at_ms": 1798499990000,
    "progress": "清洗后的最近助手进展摘要",
    "user_input": "最近用户输入（仅当它晚于当前进展时保留）",
    "current_tool": "edit",
    "current_tool_status": "running",
    "current_file": "src/lib.rs",
    "tools": [{"name": "edit", "status": "running", "target": "src/lib.rs"}]
  },
  "permission": {
    "pending": false,
    "count": 0,
    "action": "",
    "resources": [],
    "message": ""
  },
  "projects": [
    {
      "id": 7,
      "name": "demo-project",
      "monitor": {"state": "connected", "connected": true, "stale": false, "updated_at_ms": 1798500000000, "age_ms": 500, "last_error": ""},
      "project": {"name": "demo-project", "branch": "main", "changed_files": 2, "additions": 34, "deletions": 5},
      "session": {"status": "running", "status_label": "运行中", "title": "Implement monitor", "progress": "清洗后的最近助手进展摘要", "user_input": "", "updated_at_ms": 1798499990000},
      "permission": {"pending": false, "count": 0}
    }
  ]
}
```

- `monitor.state` 为 `disabled`、`starting`、`connected`、`disconnected`、`stale` 或
  `error`；最后成功采集超过 20 秒或离线时为过期。会话状态为 `running`、`idle`、
  `waiting_permission`、`error` 或 `no_activity`（30 分钟无更新）；待确认权限优先显示。
  OpenCode 将会话列为活动、会话 `time.busy` 晚于 `time.idle`（覆盖模型思考/流式输出阶段），
  或最近工具处于 running/streaming 时均视为 `running`；选择会话时优先选择活动会话。
  `session.agent` 表示当前工作模式，例如 `plan` 或 `build`。
- Hub 只对 `monitored` 为真的项目（最多 16 个）运行采集任务；历史记录只保留配置，不采集也不推送。
  顶层字段为 `?project=<id>` 指定项目或默认监控项目的完整详情；`projects` 数组为全部监控项目的紧凑摘要
  （每个项目包含 `id`、`name`、`monitor`、部分 `project` 字段、`session` 摘要与 `permission` 状态，
  不包含文件/工具列表等详情）。响应保持有界。
- 采集器监听 OpenCode SSE 事件（忽略流式 delta 事件，相关事件 300 ms 去抖刷新）并每 8 秒
  基线刷新。最近用户消息晚于当前助手进展文本时，`progress` 为空并在 `user_input` 显示清洗后的用户输入；
  新的助手文本出现后再恢复 `progress`。改动文件最多 12 条、工具最多 6 条、清洗 Markdown/控制字符后的
  进展摘要与用户输入各最多 160 字符；工具目标只取已知文件/pattern/URL 字段，绝不保存 Shell 命令。
  快照仅驻留内存，不包含源码、diff、完整对话、命令文本或密钥。

### 设备扫描与个人助手 TTS 自动配置

- `POST /api/devices/scan` 仅扫描内网 IPv4 网段（`10/8`、`172.16/12`、`192.168/16`
  及回环地址），公网网段会被拒绝。默认扫描本机每个内网接口的 `/24`，最多 512 个地址、
  64 并发探测，单次连接/请求超时较短且总超时 15 秒。每个地址探测
  `GET http://<ip>/api/status`（禁用代理与重定向），仅当 JSON 包含 ESP-Claw 的
  `firmware_version`、`storage_base_path` 与 `runtime_ready` 字段时视为设备；结果只返回
  `device_url`、`ip`、固件版本、存储根路径、是否就绪与响应耗时等非敏感信息。
- `POST /api/device/configure` 接受 `{"device_url":"..."}`，先通过 `GET /api/status`
  校验设备身份，再按设备所在子网从服务主机接口与端口推导局域网可达的语音地址（回环设备使用
  `127.0.0.1`），读取 `/data/personal_assistant/config.json`（必要时兼容存储根路径与旧
  `/reply_viewer/config.json`），仅改写
  `tts_url` 与 `tts_resolve_url`，保留其他所有键（如 `tts_api_key`、`tts_voice`、
  `tts_speed`、`tts_format`、字体/历史配置等）。现有配置若不是 JSON 对象或超过大小限制会
  直接报错而不会覆盖；响应不回显配置内容或凭据。设备端会周期性重新读取配置，通常数秒内自动
  生效，无需重启设备。
- 个人助手不再执行设备端发现：必须显式配置 `tts_url`，否则语音保持不可用；正常流程是在管理台
  扫描并选择设备后由服务自动写入。旧配置中的 `tts_discovery_*` 键和缓存文件
  `tts_endpoint.json` 会被直接忽略。

### 设备音乐管理

- `GET /api/device/music?device_url=<url>` 通过设备 `GET /api/files` 分页列出 `/music` 目录，
  仅保留扩展名为 `.mp3`（不区分大小写）且符合文件名校验的普通文件；`/music` 不存在时返回空列表。
  存储空间来自 `GET /api/status?fresh=1` 的 `disk.total_bytes`/`disk.free_bytes`（缺失时为 0）。
- `POST /api/device/music/upload?device_url=<url>&name=<name>&size=<bytes>[&overwrite=1]` 的请求体
  即原始 MP3 字节流。`size` 必须为正整数且不超过 64 MiB，若请求带 `Content-Length` 则必须与 `size`
  一致；Hub 以 32 KiB 分块（带重试）调用设备 `/api/files/upload?path=...&offset=...&total=...`，
  上传前确保 `/music` 目录存在，并校验真实读取字节数等于 `size`。服务端按 32 KiB 有界缓冲，不把完整
  文件读入内存、不写入 Hub 磁盘或数据库、不记录文件内容。设备上已存在同名文件（不区分大小写）时默认
  返回 409，仅在 `overwrite=1` 时先删除旧文件再上传；上传失败会尽力删除残留文件。
- `DELETE /api/device/music/{name}?device_url=<url>` 校验文件名后调用设备删除接口，文件不存在视为成功。
- 文件名严格校验：非空、UTF-8 字节长度不超过 200、不得包含 `/`、`\`、`..`、控制字符或
  `< > : " | ? *`，不得以 `.` 开头，扩展名必须为 `.mp3`，主体去除首尾空白后非空且不变，并拒绝
  Windows 保留设备名。列表过滤使用同一规则，因此隐藏文件和目录不会出现在列表中。
- 上传与删除遵守管理台 `X-Requested-With` 与同源 `Origin` 校验；设备 URL 规范化后再转发。
  `400`（参数/文件名/大小不一致）、`409`（同名冲突）、`413`（超过大小限制）与 `507`（设备空间不足）
  保留对应状态码，其余设备错误映射为 `502`。

### 设备动图管理

- `GET /api/device/gif?device_url=<url>` 读取 `/gif/active`、对应帧包清单及各帧文件大小，返回
  `{device_url, gif: {package, source_name, source_bytes, width, height, frame_count, duration_ms, size} | null, total_bytes, free_bytes}`；标记缺失、清单无效或帧文件缺失/损坏视为无有效动图。存储空间来自 `GET /api/status?fresh=1`。
- `POST /api/device/gif/upload?device_url=<url>&name=<name>&size=<bytes>[&overwrite=1]` 的请求体为原始 GIF（路由上限 21 MiB）。第一遍校验原始 GIF（不超过 20 MiB、最大边长 1024 px、最多 120 源帧）并累计帧延迟；第二遍解码后按约 8 帧/秒采样，合并连续相同的采样帧，透明像素按设备背景色 `#F2EFE7` 混合，最长边缩到 360 px 以内且不放大，并以 JPEG 质量 82 编码，转换后上限 10 MiB。Hub 依次写入 `/gif/<package>/fNNNN.jpg`、`manifest.json`，最后写入 `/gif/active` 后才清理旧包；任何步骤失败都会删除新包并保留旧动图。原始 GIF 仅在内存中转换，不持久化也不记录内容。已有有效动图时未带 `overwrite=1` 返回 409。动图文件名仅接受单个 `.gif` 基础名，并沿用音乐上传的路径穿越/控制字符/保留设备名校验。
- `DELETE /api/device/gif?device_url=<url>` 递归删除 `/gif` 下的全部帧包及 active 标记；之后设备空闲不再自动进入动图页，手动动图页显示空状态。
- 动图写操作遵守管理台 `X-Requested-With` 与同源 `Origin` 校验，并保留 400/409/413/507 状态码，其余设备错误映射为 502。

### 设备 MCP/Skill 配置管理与只读备份

服务内置 `mcp/ithot_mcp/SKILL.md`、
`mcp/ithot_mcp/scripts/ithot_call.lua`、`mcp/assistant_mcp/SKILL.md`、
`mcp/assistant_mcp/scripts/assistant_call.lua`、`mcp/coding_mcp/SKILL.md`、
`mcp/coding_mcp/scripts/coding_call.lua`、`deploy/skill_helper.lua` 与 `deploy/device_runner.lua`，
无需安装 Python 或访问仓库文件即可操作设备。`device_url` 仅允许
`http`/`https` 源地址（拒绝 userinfo、路径、查询和片段）；设备请求禁用重定向与代理，上传按
32 KiB 分片并自动重试。状态查看与校验通过临时自动化规则/调度任务执行并清理，不修改已有规则。

- 配置管理支持多个命名配置，元数据保存在 `<data_dir>/mcp/configs.json`（schema 1，原子写入）；
  字段包括 `id`、`name`、`skill_id`、`entry_script`、`doc_path`、可选 `config_path`、
  `required_modules`、文本 `package_files`（最多 32 个、总计 96 KiB，路径必须为安全相对路径）、
  `verify`（脚本、JSON 对象参数、1–30 秒超时、是否要求 `ok == true`、提示信息）与 `builtin`。
  首次运行和每次读取都会确保内置 `ithot_mcp`、`assistant_mcp` 与 `coding_mcp` 预设存在，内置预设不可删除。
  `ithot_mcp` 预设的 `config_path` 为空（匿名只读，无需设备配置或凭据），仅要求 `http`、`json`
  模块，验证脚本执行只读 `ithot_get_latest`（`limit: 1`）。`assistant_mcp` 预设（“个人助手”）的
  `config_path` 也为空，要求 `http`、`json`、`storage` 模块，复用设备端 `personal_assistant` 脚本并以只读
  `{ "action": "status" }` 调用验证。`coding_mcp` 预设（“开发监控”）的 `config_path` 同样为空，
  要求 `http`、`json`、`storage` 模块，并以只读 `{ "action": "status" }` 调用验证
  `GET /v1/coding/status`。服务端只持久化非敏感元数据与 Skill 文本，绝不持久化设备配置内容。
- 通用部署 `POST /api/device/mcp/configs/{id}/deploy` 请求体为
  `{"device_url":"...","config":{...}}`（旧字段 `credentials` 仍作为别名接受，且两者只能提供一个）；
  Skill 文件上传到 `/skills/<skill_id>/...`，可选 JSON 配置（最多 64 KiB）上传到该配置的
  `config_path`，随后调用 `deploy/skill_helper.lua` 的 `publish`。省略配置会保留设备现有内容。
  响应只返回布尔与统计字段，绝不回显、记录或持久化配置内容或凭据。
- 备份 `POST /api/device/backups` 接受 `device_url` 与可选 `exclude` 设备路径数组；只用只读接口
  `GET /api/status`、`GET /api/files`、`GET /files/...`。临时文件写入 `backups/.tmp-<id>/`，完成后
  打包为不压缩（Stored）zip，包含 `files/...` 与 `manifest.json`（schema 1，记录设备状态、排除路径、
  跳过项、文件大小与 SHA-256）。`/data/mcp/*/credentials.json` 与所有已配置的 `config_path`
  始终最先排除，无包含凭据选项；失败或取消时清理临时目录。备份内容仍含 Agent 历史等私有数据，
  请妥善保管。

## 默认值与环境变量

首次运行时从旧版环境变量读取默认值，之后可在管理台修改并持久化到 SQLite：

| 环境变量 | 默认值 | 说明 |
| --- | --- | --- |
| `TTS_DEFAULT_ENGINE` | `mili` | 默认逻辑引擎（`mili` 或 `edge`） |
| `TTS_MILI_DEFAULT_VOICE` | `suqing` | 默认 Mili 音色（`suqing`、`linxi` 或 `luchuan`）；未设置时也会读取 `MILI_DEFAULT_VOICE` |
| `TTS_MILI_CONCURRENCY` | `1` | Mili 并发合成上限（1–8） |
| `TTS_MILI_DEFAULT_SPEED` | `1.0` | Mili 默认语速（0.5–2.0）；请求与标签策略未指定 `speed` 时使用 |
| `TTS_EDGE_DEFAULT_SPEED` | `1.0` | Edge 默认语速（0.5–2.0）；请求与标签策略未指定 `speed` 时使用 |
| `EDGE_DEFAULT_PITCH` | `0` | Edge 默认音高（-100–100 Hz，仅全局默认） |
| `EDGE_DEFAULT_VOLUME` | `0` | Edge 默认音量（-100–100%，仅全局默认） |
| `TTS_DEFAULT_SUMMARY_STRATEGY` | `truncate` | 默认摘要策略（`truncate`、`head_tail`、`first_key`、`items` 或 `auto`） |
| `TTS_DEFAULT_FORMAT` | `wav` | 默认输出格式（`wav` 或 `mp3`）；请求未传 `response_format` 时使用 |
| `MILI_MODEL_DIR` | `<data_dir>/models/mili/` | Mili GGUF 模型目录 |
| `CODING_ENABLED` | `false` | 是否启用只读 OpenCode 开发监控 |
| `CODING_OPENCODE_URL` | `http://127.0.0.1:4096` | 仅回环的 OpenCode 服务源地址 |
| `CODING_PROJECT_DIR` | 仓库根目录 | 默认监控的项目目录 |
| `OPENCODE_PASSWORD` | 未设置 | OpenCode Basic 认证密码（仅内存；未设置时读取 `~/.config/opencode/service.json`） |
| `EDGE_DEFAULT_VOICE` | `zh-CN-XiaoxiaoNeural` | 默认 Edge 音色 |
| `EDGE_PROXY` | 未设置 | 代理地址，映射到 `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` |
| `KOKORO_MAX_CHARS` | `300` | 默认 `max_chars`（20–2000） |
| `TTS_FIRST_SEGMENT_CHARS` | `30` | 首段最大长度（10–300，且不大于普通分段长度） |
| `TTS_SEGMENT_CHARS` | `55` | 普通分段最大长度（20–300） |
| `TTS_EDGE_CONCURRENCY` | `3` | Edge 并发合成上限（1–8） |
| `TTS_CACHE_TTL_S` | `120` | 内存分段缓存闲置 TTL（秒，5–3600） |
| `TTS_CACHE_MAX_BYTES` | `33554432` | 内存分段缓存上限（1 MiB–512 MiB） |
| `TTS_REQUESTS_MAX_COUNT` | `100` | 最近请求保留条数（10–10000） |
| `TTS_REQUESTS_MAX_BYTES` | `67108864` | 最近请求保留字节上限（8 MiB–4 GiB） |
| `TTS_ENGINE` | 未设置 | 未设置 `TTS_DEFAULT_ENGINE` 时的兼容回退，接受 `mili` 或 `edge` |

管理台“运行参数”按“全局默认 / Mili 本地引擎 / Edge 在线引擎 / 分段与文本 / 内存分段缓存 /
持久化音频缓存 / 最近请求保留”分区；语速优先级为请求 `speed` > 标签策略 > 对应引擎默认语速，
摘要策略为请求 > 标签策略 > 全局默认，输出格式为请求 > 全局默认；Edge 音高/音量只使用全局默认，
Mili 忽略这两个参数。持久化缓存界面以小时/MiB 显示，请求保留界面以 MiB 显示：

| 设置 | 默认值 | 范围/说明 |
| --- | --- | --- |
| `default_engine` | `mili` | `mili`（默认）或 `edge`；Mili 不会回退到 Edge |
| `default_voice` | `zh-CN-XiaoxiaoNeural` | 显式 Edge 请求使用的 Edge 音色 |
| `mili_default_voice` | `suqing` | `suqing`、`linxi` 或 `luchuan` |
| `mili_concurrency` | `1` | Mili 并发合成上限（1–8） |
| `mili_default_speed` | `1.0` | Mili 默认语速（0.5–2.0） |
| `edge_default_speed` | `1.0` | Edge 默认语速（0.5–2.0） |
| `edge_pitch_hz` | `0` | Edge 默认音高（-100–100 Hz） |
| `edge_volume_percent` | `0` | Edge 默认音量（-100–100%） |
| `default_summary_strategy` | `truncate` | `truncate`、`head_tail`、`first_key`、`items` 或 `auto` |
| `default_response_format` | `wav` | `wav` 或 `mp3`；请求显式传入优先 |
| `requests_max_count` | `100` | 10–10000 条，超出按最旧记录裁剪 |
| `requests_max_bytes` | `67108864`（64 MiB） | 8 MiB–4 GiB，至少保留最新 1 条 |
| `persistent_cache_enabled` | `false` | 持久化缓存开关，默认关闭 |
| `persistent_cache_ttl_s` | `604800`（7 天） | 60 秒–365 天 |
| `persistent_cache_max_bytes` | `268435456`（256 MiB） | 1 MiB–16 GiB，LRU 淘汰 |
| `coding_enabled` | `false` | 启用只读 OpenCode 开发监控（管理台“开发监控”页签） |
| `coding_opencode_url` | `http://127.0.0.1:4096` | 仅回环 OpenCode 源地址（`127.0.0.1`/`::1`，http/https，无路径/查询/凭据） |
| `coding_project_dir` | 仓库根目录 | 绝对监控项目目录；留空回退默认目录 |

“开发监控”页签支持将当前配置保存为命名配置（最多 50 个，保存在 SQLite `coding_configs` 表），
可编辑、删除，并分为左侧“历史记录”和右侧“正在监控”两个并排区域，每个项目卡片用 `←`/`→` 在左右两框间移动；
最多同时监控 16 个项目，达到上限时提示并拒绝移入（保存接口显式传 `monitored: true` 同样返回 400）。
全局 `coding_enabled` 是开发监控总开关；正在监控的项目独立采集并汇总到 `GET /v1/coding/status`，
历史记录只保存配置、不参与采集也不推送到设备。`POST /api/coding/configs/{id}/activate` 仍会立即更新并持久化
`coding_enabled`、`coding_opencode_url` 与 `coding_project_dir` 以兼容旧调用。启动迁移旧库时会自动补充
`monitored` 列，超过 16 个时按最近更新保留最新 16 个为监控，其余降为历史记录。

## 设备端配置

个人助手需要在 `/data/personal_assistant/config.json` 中显式配置 TTS 地址（`tts_url`，
`tts_format` 保持默认 `"wav"` 或 `"mp3"`）。推荐流程由服务端驱动：在管理台“设备管理”页扫描
局域网设备，点击扫描到的设备后，服务会自动把本机局域网可达的
`http://<服务局域网 IP>:<端口>/v1/audio/speech`（以及推导的 `POST /v1/audio/resolve` 地址）
写入设备配置，并保留其他所有键。管理台不提供手动设备地址输入，跨网段时可在可选扫描网段输入框指定可达的内网 CIDR。
设备会由 `tts_url` 自动推导 `tts_resolve_url`（也可显式配置），并周期性重新读取
`config.json`，因此自动写入的地址无需重启设备即可生效。设备端 `tts_engine` 可留空、设为 `auto` 或
`server` 跟随服务端默认引擎（默认 `mili`），也可显式指定 `mili` 或 `edge`。建议不要在设备端设置 `tts_speed`、
`tts_max_chars`（保持未设置），这样服务端标签策略和默认值才能生效；显式设置时设备会在请求中
发送这些覆盖值。整条回复自动重试冷却由 `tts_retry_cooldown_ms` 配置（默认 15000 ms）。
同一 `tts_url` 主机也用于无状态天气代理 `POST /v1/assistant/weather` 与只读开发监控快照
`GET /v1/coding/status`；页面相关键还包括 `start_page`（`chat`、
`weather`、`todo`、`capsule`、`music`、`coding` 或 `gif`，默认 `chat`，旧值 `home`/`schedule` 映射为 `chat`）、`gif_idle_delay_ms`（默认 60000 ms）与 `assistant_refresh_ms`（可选覆盖；未设置时使用设备本地
`assistant.json` 的 `weather.refresh_minutes`，5–360 分钟，默认 15）。旧 `tts_discovery_*` 键会被忽略。完整设备配置键见
[`../personal_assistant/README.zh-CN.md`](../personal_assistant/README.zh-CN.md)。

## 许可证

本组件遵循仓库许可证，详见根目录 `LICENSE`。
