# ESP-Claw Personal Assistant 优化计划

本文记录本轮功能的实施范围、兼容约束、设计决策与分步验收项。默认保持现有协议、默认 WAV、长按重播、SQLite 最近请求结构、管理台现有 tab/元素 ID/hash 路由/键盘导航/设备 iframe 懒加载不变。

## 兼容性约束

- 保留现有 OpenAI 兼容 `/v1/audio/speech` 协议；新增请求字段、响应头和管理接口均为可选或增量。
- TTS 运行时保持纯 Rust（默认 Mili TTS，Edge TTS 仅在显式选择时使用），不引入 Python、ffmpeg 或临时音频文件。
- 保留设备端默认 WAV（`tts_format = "wav"`）、PSRAM `/ramfs` 分段 MP3 缓存、长按重播和 `tts_spoken` 语义。
- 保留管理台已有 `overview`、`settings`、`preview`、`requests`、`device` tab 及元素 ID、hash 命名、键盘切换和设备 iframe 懒加载；新增 `diagnostics`（诊断）tab。标签/标签配置仅保留后端兼容 API，管理台不提供入口。
- SQLite 最近请求继续保存原始输入、标签、播报文本、音频 BLOB 与 `has_audio`，并新增 `synth_text` 与 `segments_json`；删除或裁剪只移除最旧记录。
- 设备端新增脚本模块需要同步更新 `deploy/deploy_helper.lua` 的脚本校验列表。
- 设备端单个 Lua 脚本需满足固件 `CLAW_LUA_MAX_SCRIPT_BYTES` 编译预算（默认 64 KiB）；`main.lua`、`tts.lua` 等超限会导致部署报 `too_large` / `cannot read script within compile budget`。

## 分步实施与验收

### 阶段 1：设备语音最终失败自动重试

- [x] `tts.lua` 在最终失败后保留待重试目标，按 `tts_retry_cooldown_ms` 冷却后自动重试同一条未播回复。
- [x] 新回复、手动长按重播、关闭页面取消待重试任务；重试成功并完整播放后才写入 `tts_spoken`。
- [x] 仅对可恢复失败自动重试：网络/超时/5xx/空音频/worker 丢失；HTTP 4xx 不自动重试。
- [x] `Controller:status()` 暴露语音状态、待重试原因与时间，供页面显示。
- [x] 保留现有分段内 3 次指数退避重试。

### 阶段 2：最近请求管理、存储治理与服务端基础

- [x] SQLite schema v5：为最近请求增加查询索引以及 `summary_strategy`、`preset`、`cache_hit`、`synth_text`、`segments_json` 字段，兼容迁移旧库。
- [x] `GET /api/requests` 支持文本搜索、标签、格式、成功/失败、时间范围与分页，同时保持返回 `{ requests }`；附加 `total`。
- [x] 新增单条删除、批量删除、按条件/全部清空接口。
- [x] 新增 `requests_max_count`（默认 100）与 `requests_max_bytes`（默认 64 MiB）设置，按最旧记录裁剪；清理/启动时回收 SQLite 空间。
- [x] `/api/status` 增加数据库、WAL/SHM、日志和持久化缓存目录大小。
- [x] 管理台请求页支持筛选、选择/批量删除和清空确认；概览显示数据库/日志大小；设置页支持请求保留上限。
- [x] 管理台诊断页支持日志尾部读取、级别过滤（WARN/ERROR）、关键词过滤和刷新/跟随。
- [x] 提供请求量、失败率、平均合成耗时与缓存命中率指标。
- [x] 管理台请求列表仅显示完整合成语句 `synth_text`，将同一条分段播报合并为一条逻辑请求并支持行内/移动端卡片展开查看分段与每次尝试明细；新增 `GET /api/requests/{id}` 返回保存的分段列表，历史记录缺少分段明细时明确提示无法精确还原。

### 阶段 3：长文本摘要策略、标签策略/优先级与持久化缓存

- [x] `text.rs` 新增 `truncate`（默认）、`head_tail`、`first_key`、`items`、`auto` 摘要策略，保持默认截断行为不变。
- [x] 请求字段 `summary_strategy` 可选；非法值返回 400；`POST /api/text/preview` 返回实际播报文本与分段。
- [x] 管理台预览页支持选择摘要策略、查看实际播报文本并试听不同策略。
- [x] 新增 `label_profiles` SQLite 表与管理 API；按标签精确/包含匹配，配置 voice、speed、max_chars、summary_strategy、priority、interrupt_policy。
- [x] 请求中显式 voice/speed/max_chars 优先于标签策略；设备默认配置未显式设置 speed/max_chars 时不再发送默认值，以便服务端标签策略生效。
- [x] 新增公共轻量接口 `POST /v1/audio/resolve` 返回匹配策略与优先级；合成响应头增加 `X-TTS-Preset`、`X-TTS-Priority`。
- [x] 设备在已有播放/重试时先解析新回复策略：高优先级可打断普通播报；普通回复不打断播放中的高优先级，排队最新普通回复，紧急播报结束后再播。
- [x] 可选持久化音频缓存：默认关闭，目录 `<data_dir>/cache/audio/`，TTL 默认 7 天，容量默认 256 MiB；键包含文本、engine、voice、speed、format；LRU 淘汰、原子写入、失败自动降级。
- [x] 管理台设置持久化缓存开关/TTL/容量，展示统计并支持清空；现有“清空缓存”按钮同时清理内存与持久化缓存。

### 阶段 4：设备端显示优化、元信息、历史与屏保

- [x] 新增 `markdown.lua` 轻量显示预处理：强调标记、标题、列表、链接、代码块与表格紧凑显示；保留圆屏 chord 换行、分页和 TTS 原文请求。
- [x] 回复发布时写入时间 sidecar；页面显示回复时间、来源标签、语音状态、Wi-Fi 与服务状态。
- [x] 新增 `history_limit` 配置（默认 1）；保留最近 N 组回复及 question/label/time sidecar。
- [x] 支持上下滑动浏览历史（避开底部 `max(24px, 高度 12%)` 系统退出手势区域，浏览历史不自动播放）；点击左右半屏或左右滑动翻页、点击顶部提问栏展开/关闭提问（提问视图内左右翻页作用于提问分页）、长按约 600 ms 重播当前查看回复（移动容差 `max(12px, min(宽, 高) 8%)`，触发后忽略松手点击与本次滑动）；手动翻动助手页暂停本条 TTS 自动跟随；新回复自动关闭提问、回到最新第 1 页并播放。
- [x] 新增可选空闲屏保（默认关闭，`idle_delay_ms` 默认 60000，页面打开及新回复时读取配置）：显示时钟/日期/Wi-Fi/服务/电量，未同步时钟显示 `--:--` 与提示；时钟每秒刷新；屏保不关闭背光、不停止 TTS，期间跳过自动翻页；首次触摸整次手势（按下/移动/抬起/点击/滑动）仅唤醒并被消费，下一次按下才恢复交互；新回复到达自动退出，配置变更在重新打开页面或下一条回复到达时生效。
- [x] 设备端优先策略短路：通过 resolve 获取高优先级时立即打断；普通回复在紧急播报期间排队。
- [x] 更新中英文 README、部署脚本及自动化验证（Lua 模拟与 Rust 集成测试）。

### 阶段 5：诊断页设备端日志采集

- [x] 设备端新增 `device_log.lua` / `device_log_worker.lua`：包装 `print`（保留控制台输出），有界队列（200 行 / 24 KiB），主循环非阻塞轮询，经 `thread.start` 子任务批量 `POST` 到 `<tts_url 基地址>/v1/device/logs`，失败按 5–60 秒指数退避，不阻塞显示/播放，不发送凭据或 API key。
- [x] 服务端新增公共 `POST /v1/device/logs`（每次最多 200 条、消息规范并截断至 2048 字符），规范化 `[INFO]`/`[WARN]`/`[ERROR]` 级别后写入 `logs/device.log` 并约 2 MiB 轮转；新增 `GET /api/device-logs`（支持 `lines`/`level`/`q`）；状态与存储统计包含设备日志大小。
- [x] 管理台诊断页拆分为“服务端日志”和“设备端日志”两个面板；设备日志支持独立过滤、自动跟随、暂停、复制和下载，仅在诊断页可见时轮询。
- [x] 更新中英文 README、部署脚本脚本校验列表及自动化测试。

### 阶段 6：管理台内置 MCP Skill 管理与只读备份

- [x] 新增 `service/src/device/mod.rs`：在 Rust 服务端内置 `SKILL.md`、`main.lua`、`skill_helper.lua` 与 `device_runner.lua`，复用设备 HTTP 控制面与临时自动化规则/调度任务协议，无需运行时 Python 或仓库文件。
- [x] `device_url` 仅接受 `http`/`https` 源地址（拒绝 userinfo/路径/查询/片段）；设备请求禁用重定向与代理，上传按 32 KiB 分片并在失败时重试，规则写入处理 409 版本冲突，临时任务/文件/调度在结束后清理且不改动已有规则。
- [x] 新增 `GET /api/device/mcp/status`、`POST /api/device/mcp/deploy`、`POST /api/device/mcp/verify`；凭据仅在显式部署时发送到设备，响应仅返回布尔/状态/统计，不回显、不记录、不持久化；验证仅执行只读 `readonly_query` 并只返回成功提示。
- [x] 新增后台备份任务与 `POST /api/device/backups`、`GET /api/device/backups`、`GET /api/device/backups/jobs/{id}`、`GET /api/device/backups/{id}/download`、`DELETE /api/device/backups/{id}`；同一时间仅允许一个运行中任务，临时目录成功/失败后均清理。
- [x] 备份仅使用只读接口，支持 `exclude` 路径（规范化并校验，跳过项写入 manifest）；`/data/mcp/custom_mcp/credentials.json` 与旧路径 `/custom_mcp/credentials.json` 始终最先排除且无包含凭据选项；zip 以 Stored 方式包含 `files/...` 与 schema 1 `manifest.json`（设备状态、排除路径、大小、SHA-256），保存在 `<data_dir>/backups/` 并持久化元数据。
- [x] 管理台“设备管理”页分为“设备页面 / MCP 配置 / 数据备份”三个子标签：设备页面保留原有设备地址与 iframe，MCP 配置提供多配置切换/新建/编辑/删除与状态/刷新/部署更新/验证（凭据/JSON 配置仅在部署时发送、提交后清空、不写 localStorage），数据备份提供排除路径、进度轮询、列表、下载、删除；请求列表按逻辑请求分组展示完整合成语句与完整/不完整进度，仅在展开/详情中显示分段明细。
- [x] 将原 Legacy 专用 MCP 配置泛化为多配置 Skill/MCP 管理器：非敏感元数据与包文件文本保存在 `<data_dir>/mcp/configs.json`（原子写入，schema 1，上限 32 配置 / 32 文件 / 96 KiB，安全相对路径校验）；内置 `custom_mcp` 预设始终存在且不可删除；`deploy/skill_helper.lua` 支持 `skill_id`/`entry_script`/`doc_path`/`config_path`/`required_modules` 参数。
- [x] 新增 `GET/POST /api/device/mcp/configs`、`GET/PUT/DELETE /api/device/mcp/configs/{id}`、`GET /api/device/mcp/configs/{id}/status`、`POST /api/device/mcp/configs/{id}/deploy`、`POST /api/device/mcp/configs/{id}/verify`；旧 Legacy 接口保持兼容；通用 JSON 配置（上限 64 KiB）与凭据仅在部署请求中发送到设备，不写入数据库、配置元数据、日志或响应；备份额外排除所有已配置的 `config_path`。
- [x] 新增 Rust 集成测试（mock 设备分片上传与重试、规则/调度 409 冲突、排除凭据与通用配置路径、分页遍历、zip/manifest 校验、持久化与重载、失败清理、CSRF、非法 URL/路径、通用配置 CRUD/deploy/verify 与凭据不落盘），并更新中英文 README。
- [x] 新增设备端 ITHOT MCP Skill（`mcp/ithot_mcp/` 与 `deploy/ithot_skill_deploy.py`）：通过固件 `http`/`json` 模块实现匿名只读 MCP Streamable HTTP（`initialize` → `notifications/initialized` → `tools/call`，`protocolVersion: 2025-06-18`，SSE 与可选会话），白名单限定 7 个只读工具（最新简报、搜索、热点 Top10、事件时间线、日/周/月报）；响应上限 96 KiB、最终结果上限 48 KiB，外部标题/摘要按不可信数据传递。管理台新增内置 `ithot_mcp` 预设（无设备配置路径、仅需 `http`/`json`、验证调用只读 `ithot_get_latest`），并支持内置预设的免配置展示、部署、状态与验证。
- [x] 简化 MCP Skill：删除 91 个远程只读工具白名单及 `current_user`/`query_list`/`readonly_get` 等公开入口，仅保留 `readonly_query`；脚本内部仍依次执行 `login`、`current_user` 和 `query_list` 并强制 `params.handler_name` 与 `params.state=handling`。部署脚本、管理台内置预设及旧验证接口统一改为调用 `readonly_query`（`page: 1`、`per_page: 1`），并同步更新文档与测试。

### 阶段 7：最近请求分段播报逻辑分组

- [x] SQLite 保留每分段一行原始记录；服务端按相同输入/标签/播报文本/分段文本、音色/格式/引擎/语速、摘要策略、preset、字符数与分段数等身份字段，以及连续分段序号、重试归组、30 分钟间隔上限和“已有成功首段后新首段另起一组”规则构建逻辑请求。未分段记录单独成组；失败/中断保留并标记缺失分段。
- [x] `GET /api/requests?grouped=1` 在筛选/排序/分页前分组，`total` 为逻辑组数；组包含稳定首段 `id`、`detail_id`、`segment_ids`、`members`（分段状态/音频/错误/合成文本）、`started_at`/`created_at`、`complete`、`successful_segments`、`received_segments`、`has_audio`/`has_full_audio` 等字段；筛选与排序按组聚合字段执行。旧 `GET /api/requests` 默认响应保持不变。
- [x] 新增 `DELETE /api/requests/group/{id}` 删除整组、`POST /api/requests/clear` 支持 `grouped: true` 按匹配组整组清空（返回组数 `removed` 与记录数 `removed_segments`）、`GET /api/requests/group/{id}/audio` 合并完整组音频（MP3 去除 ID3v2/ID3v1 标签后拼接，WAV 校验 PCM 格式并重写 RIFF 头；不完整返回 409）。
- [x] 管理台最近请求每个逻辑请求仅显示一行/一张卡片与完整合成语句，显示 `#首段–#末段`、完整/不完整进度；完整时显示合并音频，否则提示查看分段音频。展开与详情列出各分段及每次尝试的状态、错误、最终采用标记和分段音频（重试/缺失/历史无明细均有提示），不再高亮“本次合成”。选择、批量删除、单条删除、清空、筛选分页与 CSV/JSON 导出均按逻辑请求分组；CSV 增加分段进度与分段记录 ID，JSON 标记 `grouped: true` 并保留成员明细；标签字段仍不展示。
- [x] 轮询刷新时按分组稳定首段 ID 复用节点并保留播放中的 `<audio data-audio-key>`；操作列保持固定可见；新增 store/http_api 分组单元与集成测试及桌面 1440px、移动 390px 浏览器验证。

### 阶段 8：Agent 思考中状态

- [x] `question.lua` 在保存待配对提问后按通道和会话写入思考标记；`relay.lua` 收到对应 Agent 文本回复时清除该会话标记，不同会话互不影响；标记写入失败不阻塞提问保存。
- [x] `reply_store.lua` 统一管理 `<DATA>/data/personal_assistant/thinking/` 标记目录、原子替换、按会话清理与 120 秒超时；标记使用设备共享运行毫秒时间戳，页面轮询时移除过期或损坏标记。
- [x] 助手页每 400 ms 检查思考标记；TTS 播放、排队、等待、合成、重试状态保持语音状态优先，旧语音错误不阻止思考态；空闲或语音不可用时非屏保页面进入临时思考态：隐藏旧回复正文、旧提问预览、回复时间、历史位置、来源标签、页码和翻页箭头，保留标题、状态行与电量，正文居中显示“Agent 正在思考…”/`Agent is thinking…`（空状态同样替代原空提示）；思考态下点击、滑动、历史切换、提问展开与长按重播均被忽略但仍刷新活动计时；新回复清除标记后直接显示并播报，120 秒超时恢复原回复/页码/历史且不删除历史文件；思考期间打开页面不自动播报旧回复；空闲屏保保持原布局只在状态行显示“思考中”/`Thinking`；收到提问不主动拉起页面。
- [x] 将页面共用的 UTF-8 文本规范化、换行、字宽测量与适配函数拆分至 `scripts/reply_text.lua`，并加入 `deploy/deploy_helper.lua` 的 `action_start` 校验清单；`main.lua` 降至 61574 B、`reply_text.lua` 5317 B，均低于 64 KiB 预算。
- [x] 更新 `personal_assistant/README.md`、`personal_assistant/README.zh-CN.md` 与根目录中英文 README；补充 Lua 模拟测试覆盖提问/回复配对、多会话、超时清理、思考态隐藏旧回复与交互屏蔽、TTS 播放/合成/排队/重试优先、旧错误不阻止思考态、新回复替换、超时恢复、屏保状态行、无 TTS 与英文回退及 64 KiB 脚本大小检查。

### 阶段 9：个人助手脚本模块拆分

- [x] 将 `main.lua` 按职责拆分：`reply_config.lua` 负责配置读取/校验，`reply_layout.lua` 负责自适应布局，`reply_monitor.lua` 负责电池/Wi-Fi/TTS 状态采集，`reply_render.lua` 负责状态文案、元信息/屏保行与全部绘制；`reply_text.lua` 增加单行规范化与 `fit_text`，`main.lua` 保留入口、生命周期、回复历史、TTS 播报、轮询与输入协调。
- [x] 拆分保持原有界面、思考态规则、手势、TTS 优先级/重试、配置热刷新、可选模块降级、屏保及存储格式不变；各模块不保存跨页面实例状态，`reply_monitor.lua` 的电池/Wi-Fi/TTS 对象按页面创建并在退出时关闭。
- [x] 更新 `deploy/deploy_helper.lua` 的 `action_start` 校验清单与中英文文档脚本表，补充 Lua 模拟测试覆盖正常翻页/提问展开/历史切换/长按重播与无效配置回退。
- [x] 拆分后脚本大小：`main.lua` 25949 B、`reply_render.lua` 19555 B、`reply_text.lua` 6707 B、`reply_layout.lua` 6364 B、`reply_monitor.lua` 6341 B、`reply_config.lua` 5522 B，全部低于 64 KiB 预算。

### 阶段 10：目录重构

- [x] 将 `tts_rs/` 重命名为 `service/`，并将 `custom_mcp/`、`ithot_mcp/` 统一移入 `mcp/`（`mcp/custom_mcp/`、`mcp/ithot_mcp/`），Git 历史随目录移动保留。
- [x] 同步更新 `service/src/device/mod.rs`、`service/tests/http_api.rs` 的嵌入路径，`deploy/skill_deploy_common.py`、`deploy/ithot_skill_deploy.py` 的包路径，以及根/子项目 README、`personal_assistant` 文档链接与优化计划。
- [x] 保持 Cargo 包名与可执行文件名 `esp-claw-tts`、Skill ID、设备路径 `/skills/custom_mcp` / `/skills/ithot_mcp`、MCP 配置 ID、HTTP API 路由、服务端数据目录及开机自启名称不变。
- [x] （后续重命名）局域网服务包名、可执行文件和品牌已从 `esp-claw-tts` 改为 `esp-claw-hub`；默认数据目录与 `EspClawTts` 开机自启项启动时自动迁移到 `esp-claw-hub` / `EspClawHub`，管理台写请求头改为 `X-Requested-With: esp-claw-hub` 并兼容旧 `esp-claw-tts`。

## 验证

- [x] `cargo test`（含新增摘要、策略、请求筛选/裁剪、最近请求分组/合并音频/整组删除清空、缓存、日志、指标及内置设备 MCP/备份 mock 设备集成测试）。
- [x] `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`node --check service/web/app.js`、前端 Tailwind 构建与 `cargo build --release`。
- [x] 目录重构后重新执行 `cargo test`、`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check`、`node --check service/web/app.js`、`python -m py_compile deploy/skill_deploy_common.py deploy/ithot_skill_deploy.py` 与 `git diff --check`。
- [x] 已使用 `python deploy/http_deploy.py http://<device-ip>` 部署并验证页面启动、TTS、resolve 标签策略应用、普通回复在高优先级期间排队及高优先级插播；精简 `main.lua` 注释以满足 64 KiB 编译预算后已重新部署，路由规则、页面前台运行与历史状态确认正常。
- [x] Lua 脚本语法加载与模拟测试通过（覆盖初始化、历史滑动、长按重播、新回复、屏保首触唤醒与渲染基础流程）。
- [x] 已重新部署设备脚本至 `http://<device-ip>`（`main.lua` 64533 B、`tts.lua` 62981 B 等均低于 64 KiB 预算）；真机页面启动日志已通过 `POST /v1/device/logs` 上报，并可在 `GET /api/device-logs` 与 `logs/device.log` 中查看。
- [x] 阶段 8 Lua 语法加载与模拟测试通过：覆盖提问/回复配对、跨会话标记隔离、120 秒过期清理、损坏标记清理、思考态隐藏旧回复与交互屏蔽、TTS 播放/合成/等待/重试/排队状态优先、旧错误不阻止思考态、新回复替换与播报、超时恢复旧回复/历史/页码、屏保仅状态行显示思考中、无 TTS 与英文回退及 64 KiB 脚本大小检查；修改后 `main.lua` 61574 B、`reply_text.lua` 5317 B、`tts.lua` 62981 B、`reply_store.lua` 17950 B、`question.lua` 1680 B、`relay.lua` 956 B，均低于 64 KiB 预算。
- [x] 已重新执行 `python deploy/http_deploy.py http://<device-ip>` 更新设备脚本并启动页面，三条路由规则与页面运行状态确认正常。
- [x] 思考态视图实现后已再次部署至 `http://<device-ip>`，新增上传 `scripts/reply_text.lua`（5317 B）并重启页面；`--status` 确认页面前台运行、三条路由规则保持安装且脚本校验通过。
- [x] 模块拆分后 Lua 语法加载与模拟测试全部通过：覆盖原思考态/语音优先级/超时/屏保/无 TTS/英文回退用例，以及正常多页翻页、提问展开/收起、历史上下切换、长按重播和无效配置回退；所有脚本均低于 64 KiB，`git diff --check` 通过。
- [x] 模块拆分后已重新部署至 `http://<device-ip>`，上传 `reply_config.lua`、`reply_layout.lua`、`reply_monitor.lua`、`reply_render.lua` 及更新的 `main.lua`/`reply_text.lua` 并重启页面；`--status` 确认页面前台可见运行、三条路由规则安装且脚本校验通过。
- [ ] 真机手动触摸确认：上下滑动历史及底部区域屏蔽、点击/滑动翻页、长按重播、屏保首触仅唤醒且下一次触摸恢复正常、新回复退出屏保。
