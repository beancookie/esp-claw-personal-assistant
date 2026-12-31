# ESP-Claw 个人助手 MP3 音乐播放与 Hub 音乐管理计划

本文记录新增 MP3 音乐播放页面、设备端播放控制、TTS 共存协调以及 ESP-Claw Hub 音乐管理功能的实施范围、设计决策与分步验收项。

## 目标与已确认交互

- 在个人助手内新增 **音乐** 页面，可通过顶部页面菜单进入，并加入天气 / 待办 / 闪念 / 音乐的左右滑动循环。
- 音乐页包含两个子视图：
  - **音乐列表视图（默认）**：分页显示 `/sdcard/music/` 下的 MP3 文件，当前播放歌曲高亮；点击歌曲播放，点击当前歌曲切换播放 / 暂停；上下滑动翻页歌单；左右滑动切换功能页。
  - **播放控制视图**：点击顶部当前播放栏或当前歌曲行进入；显示大号曲名、播放状态、进度条、已播 / 总时长以及上一首 / 播放暂停 / 下一首触控区；点击顶部返回列表。
- 歌曲播放结束后自动播放下一首，列表循环。
- 切到天气 / 待办 / 对话等个人助手内其他页面时，音乐继续播放。
- 新回复到达、TTS 开始播报时：保存音乐进度，暂停并释放音乐播放器和功放；TTS 播报结束后从原位置自动续播。
- 在音乐页手动暂停后，不会被 TTS 自动恢复播放。
- App 退出或页面关闭时停止音乐并释放音频资源、功放资源。
- MP3 文件通过 **ESP-Claw Hub 管理台 → 设备管理 → 音乐** 子页上传、查看列表和删除。
- 第一阶段曲名显示文件名（去掉 `.mp3`）；暂不解析 ID3 标签，不提供随机播放、倍速、EQ 或独立音量 UI，沿用设备全局音量。

## 兼容性约束

- 保留现有四个页面（对话、天气、待办、闪念）的布局、手势与数据文件格式不变；音乐页只做增量注册。
- 保留现有页面菜单位置与点击逻辑，新增“音乐 / Music”菜单项；360 圆屏下需确认 5 个菜单项仍完整可点击。
- 保留现有 `start_page` 语义，新增 `music` 为合法值；旧配置兼容不变。
- 保留现有 TTS 语音播报、分段播放、`tts_spoken`、长按重播、思考态等行为；TTS 只新增与音乐播放的协调钩子，不改变播报内容与流程。
- 保留 ESP-VoCat GPIO4 功放控制行为；抽取为共享模块后仍需兼容 v1.0 与 v1.2 板型。
- 设备端单个 Lua 脚本需满足固件 64 KiB 编译预算。
- 设备端新增脚本必须同步加入 `deploy/deploy_helper.lua` 的启动校验列表。
- Hub 管理台保留现有 tab / 子 tab、元素 ID、hash 路由、键盘导航与设备 iframe 懒加载行为；只新增“音乐”子 tab。
- Hub 上传接口必须遵守管理台 CSRF / Origin 校验与设备 URL 规范化；不得把 MP3 内容写入服务端数据库或日志。
- 复用现有设备 HTTP 文件接口（`/api/files`、`/api/files/upload`、`/api/files/mkdir`），不要求升级固件。

## 架构与模块设计

### 设备端模块

新增：

- `personal_assistant/scripts/assistant/music_library.lua`
  - 音乐目录：`storage.join_path(storage.get_root_dir(), "music")`，即 `/sdcard/music`。
  - 使用 `storage.listdir` 扫描目录，只保留 `.mp3`（大小写不敏感）普通文件；忽略隐藏文件和临时文件。
  - 返回稳定排序的曲目列表：`{ name, path, title }`，`title` 为去掉扩展名的文件名。
  - 目录不存在、读取失败或为空时返回空列表，不抛错阻塞页面。
  - 负责列表刷新与当前曲目按文件名重新定位。

- `personal_assistant/scripts/assistant/page_music.lua`
  - 页面元信息：`id = "music"`、`label = { zh = "音乐", en = "Music" }`、`cycle = true`。
  - 生命周期：`new`、`on_enter`、`on_leave`、`poll`、`on_tap`、`turn_page`、`draw`、`close`。
  - 状态：曲目列表、列表页码、当前曲目索引、当前子视图（`list` / `player`）、播放器句柄、播放状态、进度、中断标记、通知文案。
  - 列表视图：
    - 分页行布局，按可用高度显示约 3～4 首；当前曲目使用强调色高亮与播放状态标记。
    - 点击某行：不同曲目则切换并播放；当前曲目则切换播放 / 暂停。
    - 上下滑动：调用 `turn_page` 翻页歌单。
    - 左右滑动：沿用 `main.lua` 现有 `navigation:cycle_page` 行为。
    - 顶部栏显示“音乐 / 共 N 首”或当前播放状态；点击进入播放控制视图。
    - 空状态显示“暂无音乐”，并提示通过 Hub 上传。
  - 播放控制视图：
    - 显示大号曲名、播放状态、进度条、已播时长 / 总时长。
    - 点击左侧 / 中间 / 右侧分别执行上一首 / 播放暂停 / 下一首。
    - 点击顶部栏返回列表视图。
  - 播放状态机：
    - 首次播放时创建 `audio.player`，通过 `player:play(path)` 播放。
    - 轮询 `player:status()` / `player:poll()` 更新 `state`、`position_ms`、`duration_ms`、错误状态。
    - 结束状态自动切换下一首；单曲播放失败显示错误并允许重试或切歌。
    - 手动暂停调用 `pause()`；手动继续调用 `resume()`。
    - 为 TTS 让路时记录 `resume_position_ms`，停止并关闭播放器，释放功放引用；播报结束后重新创建播放器，使用 `start_ms` 从原位置继续。
  - 列表刷新：
    - 进入页面时刷新；在音乐页期间按固定间隔（如 2 秒）或 poll 中低频检查目录变化。
    - Hub 上传 / 删除后列表自动更新；保留当前曲目；当前曲目文件被删除时停止当前播放并切到下一首或空状态。
  - 关闭页面：`stop` / `close` 播放器，释放功放，清理本地状态。

- `personal_assistant/scripts/voice/amplifier.lua`
  - 统一管理 GPIO4 扬声器功放，提供引用计数式 `acquire` / `release`、`poll` 与 `close`。
  - 最后一个持有者释放后延迟约 100 ms 关闭，避免破音；新播放请求会取消待关闭状态。
  - 模块不可用或 GPIO 操作失败时记录一次警告，不影响播放流程。
  - `voice/tts.lua` 改为使用该共享模块，保持原有日志语义与 GPIO4 行为。
  - `page_music.lua` 开始播放前获取功放，暂停 / 停止 / 关闭时释放。

修改：

- `personal_assistant/scripts/assistant/pages.lua`：引入并注册 `page_music`。
- `personal_assistant/scripts/chat/config.lua`：`VALID_START_PAGES` 增加 `music = true`。
- `personal_assistant/scripts/main.lua`：
  - 创建并传递共享功放模块（或在模块内单例共享，由 `main` 统一轮询）。
  - 监听 TTS 活动状态变化，在 TTS 开始前调用音乐页 `pause_for_tts()`，TTS 空闲后调用 `resume_after_tts()`。
  - 新回复切换对话页时保留上述暂停逻辑；不改变现有回复自动切页行为。
  - 页面关闭时按现有 `navigation:close()` 链路释放音乐页资源。
- `personal_assistant/scripts/voice/tts.lua`
  - 将私有 `_enable_pa` / `_disable_pa` / `_schedule_pa_disable` / `_poll_pa` 迁移到共享功放模块。
  - 暴露或复用现有状态查询，供 `main.lua` 判断 TTS 是否处于等待 / 合成 / 播放 / 重试状态。
- `deploy/deploy_helper.lua`：启动校验列表加入 `assistant/music_library.lua`、`assistant/page_music.lua`、`voice/amplifier.lua`。

### Hub 后端接口

新增/扩展 `service/src/device/` 与 `service/src/api/`：

- `GET /api/device/music?device_url=<url>`
  - 校验并规范化设备地址。
  - 读取设备 `/api/files?path=/music` 分页列表，过滤 `.mp3` 并返回 `{ device_url, files: [{ name, path, size }], total_bytes, free_bytes }`。
  - `/music` 不存在时返回空文件列表而不是错误。

- `POST /api/device/music/upload?device_url=<url>&name=<文件名>&size=<字节数>`
  - 请求体为原始 MP3 二进制流；流式分批转发到设备 `/api/files/upload?path=/music/<name>&offset=...&total=...`。
  - 不将完整文件缓存到内存，不写入 Hub 磁盘，不记录内容。
  - 先确保设备 `/music` 目录存在（`/api/files/mkdir`）。
  - 严格校验文件名校验：仅允许基础文件名、禁止 `/`、`\`、`..`、控制字符；扩展名必须为 `.mp3`（大小写不敏感）；限制单文件最大字节数并做真实写入字节数校验。
  - 同名文件默认返回冲突错误；确认覆盖时使用覆盖参数先删除旧文件再上传，或返回明确状态由前端确认后重试。
  - 为该上传路由设置独立、更高的请求体限制，避免受 Hub 默认 256 KiB 限制影响。

- `DELETE /api/device/music/{name}?device_url=<url>`
  - 校验文件名后调用设备 `DELETE /api/files?path=/music/<name>`。
  - 文件不存在按幂等成功或明确 404，按现有错误风格实现。

- 新增 Rust 测试：文件名校验、MP3 过滤、缺失目录空列表、上传转发流程、删除流程；如现有测试基础设施允许，使用本地 mock HTTP 设备验证分块上传与冲突处理。

### Hub 管理台前端

- `service/web/index.html`
  - 在“设备管理”子 tab 增加“音乐”按钮与面板：
    - 多文件选择（`accept=".mp3,audio/mpeg"`，支持多选）。
    - 上传按钮、刷新按钮、连接/错误提示。
    - 当前上传进度与每个文件状态。
    - 设备文件列表（歌名、大小、删除按钮）与空状态。
    - 设备存储占用 / 可用空间显示。

- `service/web/app.js`
  - `DEVICE_SUBTAB_NAMES` 增加 `music`，接入子 tab 切换、键盘方向键和面板显隐。
  - 新增音乐状态变量、`loadDeviceMusic`、`uploadDeviceMusic`、`deleteDeviceMusic`。
  - 使用当前设备地址 `deviceBaseUrl()` 作为 `device_url`；上传采用 XHR / fetch 并按文件依次上传，显示逐文件进度与失败重试。
  - 删除前确认；覆盖同名文件前提示确认。
  - 上传 / 删除完成后刷新列表；保持现有 `X-Requested-With: esp-claw-hub` 等管理台请求头。

### 文档与部署

- 更新 `service/README.md`、`service/README.zh-CN.md`：新增音乐接口说明与上传限制。
- 更新 `personal_assistant/README.md`、`personal_assistant/README.zh-CN.md`、`AGENT.md`：
  - 五个页面与音乐页手势；
  - 音乐目录 `/sdcard/music`；
  - Hub 音乐管理入口；
  - TTS / 音乐共存与功放行为。
- 更新 `deploy/deploy_helper.lua` 校验列表。
- 构建并重启 Hub 服务，部署个人助手到 `http://172.16.1.54` 验证。

## 分步实施任务与验收

### 阶段 1：设备端基础模块

- [ ] 新增 `assistant/music_library.lua`，完成目录扫描、`.mp3` 过滤、排序与空目录处理。
- [ ] 新增 `voice/amplifier.lua`，实现引用计数功放控制与延迟关闭。
- [ ] 重构 `voice/tts.lua` 使用共享功放模块，保持既有 TTS 行为与日志。
- [ ] 更新 `deploy/deploy_helper.lua` 脚本校验列表。
- [ ] 设备 `runtime.check` 验证所有新增及修改脚本语法通过。

### 阶段 2：音乐页与主循环集成

- [ ] 新增 `assistant/page_music.lua`，实现列表视图、播放视图、分页与点击区域。
- [ ] 注册到 `assistant/pages.lua`，确认 5 项页面菜单在 360 圆屏正常显示。
- [ ] `chat/config.lua` 支持 `start_page = "music"`。
- [ ] `main.lua` 接入 TTS 开始暂停音乐、TTS 结束后自动续播、页面关闭释放资源。
- [ ] 验证：播放、暂停、上一首、下一首、自动下一首、列表循环、上下翻页、左右切页。
- [ ] 验证：切换天气 / 待办 / 对话时音乐继续；新回复 TTS 打断后播报结束从原位置续播；手动暂停不被自动恢复。
- [ ] 验证：删除正在播放文件、目录为空、坏文件或无法解码时的页面状态。

### 阶段 3：Hub 音乐管理后端

- [ ] 新增设备音乐列表、流式上传、删除接口及请求校验。
- [ ] 实现同名冲突、覆盖确认、文件大小上限和分块转发。
- [ ] 补充服务端单元 / 集成测试并确保 `cargo test` 通过。

### 阶段 4：Hub 音乐管理前端

- [ ] 在设备管理新增“音乐”子 tab，支持多文件上传、进度显示、刷新、删除与空状态。
- [ ] 确认管理台现有 tab / 子 tab、键盘导航、设备 iframe 加载和请求头校验无回归。
- [ ] 手动验证上传多个 MP3、重名覆盖确认、删除文件、刷新列表和历史功能正常。

### 阶段 5：文档、部署与真机验证

- [ ] 更新相关 README 与 `AGENT.md`。
- [ ] 构建 Hub（`service` 下 `cargo build --release`）并重启当前服务。
- [ ] 运行 `python deploy/http_deploy.py http://172.16.1.54` 部署个人助手。
- [ ] 通过 Hub 管理台上传至少 2 个测试 MP3 到设备 `/sdcard/music/`。
- [ ] 真机逐项验证音乐列表显示、播放、切歌、TTS 打断续播、Storage 可用空间正常、重启后页面仍可用。
- [ ] 检查设备端日志无持续报错、无音频实例泄漏或功放常开杂音。

## 非目标

- 不实现在线音乐流媒体、歌单同步或第三方音乐服务。
- 不实现 ID3 / 专辑封面 / 歌词解析。
- 不实现随机播放、单曲循环、倍速、均衡器。
- 不改变设备全局音量设置，不新增专属音量按键。
- 不修改固件音频模块、分区结构或现有数据格式。
