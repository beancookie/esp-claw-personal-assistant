# 个人助手

[English](README.md) | [简体中文](README.zh-CN.md)

独立的 ESP-Claw DATA 区 App，包含三个页面：**对话**（默认首页）、**天气** 和 **待办**。新回复到达时自动打开。天气与待办的配置和数据只保存在设备本地 `<DATA>/data/personal_assistant/assistant.json`，通过设备 Agent（`assistant_mcp` Skill）对话管理；天气刷新由与 `tts_url` 同主机的无状态代理 `POST /v1/assistant/weather` 完成。对话页顶部栏显示产生该回复的用户提问单行预览；点击可查看完整提问。安装无需修改或重新编译固件；它位于设备可写 App 根目录，只新增三条路由规则。

## 行为

- 页面与启动：`start_page` 支持 `chat`、`weather`、`todo`，默认 `chat`；旧配置中的 `home` 和 `schedule` 都会映射为 `chat`，非法值会被忽略并回退到 `chat`。对话页即默认首页。新回复写入的待处理 `chat_focus` 标记会使页面启动时直接进入对话页，即使 `start_page` 指向其他页面；开机时已有的历史回复不会强制页面离开配置的起始页。
- 页面菜单：从屏幕顶部边缘区域（`max(24px, 屏幕高度 16%)`）向下滑动打开页面菜单。点击菜单项切换页面，点击菜单项之外区域关闭菜单；菜单开启期间忽略滑动。菜单包含对话、天气和待办。在对话页，顶部边缘下滑优先打开菜单，其余原有手势保持不变。
- 天气与待办页：
  - 天气页显示地点、当前温度与天气状况、体感温度、湿度、风速、高低温以及最多 3 天预报，数据来自 `assistant.json` 中的本地配置与缓存。布局采用大字号温度主卡（右侧显示天气状况与高低温，窄屏或长文本时自动上下堆叠）、三列指标卡以及按剩余高度自适应的放大预报行；160 px 小屏只显示放大的温度/天气状况行与关键指标，不显示预报。
  - 待办页采用独立的大字号列表样式：每条事项前置勾选框（未完成时为强调色空心框，已完成时带勾并弱化），标题单行显示并省略超出部分，有截止日期时在标题下方以较小弱化字号显示。页眉保留未完成/已完成计数，多页时标题显示 `待办 1/N`。条目按正文可用高度动态分页，不截断条目，也不再显示剩余数量提示，本地全部待办（最多 100 条）都可翻阅；本地待办 revision/`updated_at` 变化、离开后重新进入待办页或新回复自动切回对话页时会回到第 1 页，否则页码会被钳制到有效页数内。
  - 天气/待办页通过点击左右半屏或左右滑动在天气和待办之间循环切换，页脚显示 `1/2`、`2/2`；返回对话页可通过顶部菜单或等待新回复自动切回。未启用、暂无数据、数据过期、离线缓存和错误状态都会以简短文案显示（如 `未配置`、`请求超时`、`数据过大`、`缓存写入失败`）。
- 本地助手状态与天气刷新：`<DATA>/data/personal_assistant/assistant.json` 是天气设置/缓存与待办的唯一数据源，写入时原子替换且不带 BOM，遵守字段/长度/数量限制（64 KiB、最多 100 条待办、标题最多 120 字符、截止标签最多 32 字符）。`core/common.lua` 提供通用文件/JSON/文本辅助，`assistant/store.lua` 管理共享文件外层结构、原子写入、旧快照迁移、原始字节变化检测并保留兼容旧 Skill 的 API，`assistant/weather_data.lua` 与 `assistant/todo_data.lua` 各自负责本模块的校验、归一化与数据操作。按模块写入前会重新读取最新文件且只更新 `weather` 或 `todo` 分段，因此后台天气合并不会覆盖待办修改。时间戳字段（`updated_at`、`created_at_ms`、`generated_at`）在 JSON 中仍为普通毫秒数值；设备运行时只有 32 位整数与单精度浮点，因此时间戳由十进制文本换算生成而不用会溢出的整数乘法，并保留精确十进制值用于显示和刷新年龄计算。Agent Skill 修改该文件后，页面通过比较原始文件字节检测变化并自动刷新。首次运行时，旧 `<DATA>/data/personal_assistant/assistant_snapshot.json` 仅在 `assistant.json` 缺失或为空时迁移一次；损坏的 `assistant.json` 不会被旧快照覆盖。`assistant/weather_refresh.lua` 从 `tts_url`（必要时回退到 `tts_resolve_url`）推导 `POST /v1/assistant/weather`：若语音/解析地址以 `/v1/audio/speech` 或 `/v1/audio/resolve` 结尾，则将该路径替换为 `/v1/assistant/weather`；其他 http(s) TTS 地址则取其 `scheme://host[:port]` 源地址并追加 `/v1/assistant/weather`。因此设备只访问与已配置 TTS 地址相同的主机，不保存第三方 API Key。短生命周期子任务 `assistant/weather_worker.lua` 携带本地天气配置执行 HTTP POST，单次请求超时 10 秒、响应上限 64 KiB、校验 JSON/结构后原子写入结果，天气页面对该任务做非阻塞轮询（约 100 ms 节流）并将结果合并进 `assistant.json`。刷新间隔在显式配置 `assistant_refresh_ms` 时以其为准，否则使用本地 `assistant.json` 中的 `weather.refresh_minutes`（5..360 分钟，默认 15）。失败后从 15 秒开始指数退避，最长 300 秒（15/30/60/120/240/300 秒），保留上次本地天气缓存并将错误记录到 `assistant.json`；启动时始终可离线使用上次有效本地状态。地址变化会取消在途任务并重置重试状态。未配置 `tts_url` 时状态为未配置服务地址；缺少 `thread`/`http` 能力时本地数据仍可显示，只报告 worker 错误，不会阻塞页面渲染或语音播放。
- 新回复自动切回对话页：`relay.lua` 与 `notify.push` 保存回复后写入根目录标记 `<DATA>/data/personal_assistant/chat_focus`。运行中的页面在 400 ms 轮询中检测到标记或新回复后自动切到对话页、关闭菜单、退出屏保、回到最新回复第 1 页、关闭提问视图并照常触发语音播报。App 未运行且没有其他前台 App 占用屏幕时，`notify.push` 会启动本 App；页面在启动阶段消费标记并进入对话页。若其他前台 App 占用屏幕，只保留标记、不抢占也不打断该 App；下次打开本页面时进入对话页并显示新回复。
- 回复历史：默认只保留最新 1 条回复，可在配置中用 `history_limit` 调整（1..50）。每个完成的 Agent 文本回复都会成为最新一条，页面自动回到最新回复并重置到第 1 页；旧回复及对应的提问、标签、时间附属文件按保留数量清理。
- 路由规则 `personal_assistant_question` 在 `im_any_message_agent` 之前匹配入站 IM 文本消息，按通道和会话保存去除首尾空白后的提问。IM 会话包装（`<message ...>...</message>`）会被去掉并解码 XML 实体，因此保存的是实际用户文本；同一会话只保留最新提问，后续提问会覆盖旧值。该规则不消费事件，Agent 仍会收到消息；同时它会按会话写入思考标记，120 秒内未收到回复则自动过期。
- 路由规则 `personal_assistant_relay` 匹配 Agent 的 `out_message` 事件且 `content_type = text`，因此权限提示和错误通知不会替换显示中的回复。它会将回复与同一通道和会话的待配对提问绑定，清除该会话的思考标记，并在默认 IM 投递规则之前运行且不消费事件，因此 IM 消息仍正常发送。
- 自动打开：保存回复后，通知模块会检查 `app.list()`。仅当没有其他前台 App 运行时才启动本 App；若其他前台 App 占用屏幕，回复与 `chat_focus` 标记会等待，并在下次打开本页面时显示，绝不打断其他 App。
- 开机自动启动：路由规则 `personal_assistant_startup` 匹配固件的启动完成事件（`source = app`、`event_type = startup`、`event_key = boot_completed`），执行 `scripts/autostart.lua`，以 `replace = true` 启动本 App，使设备每次开机后自动进入助手页而不是停留在启动器主屏。
- 页面每 400 ms 检查是否有更新的已保存回复，因此运行中的页面会原地刷新。
- 显示预处理：正文显示经 `chat/markdown.lua` 轻量处理强调标记、标题、列表、链接、代码块与表格，保持圆屏逐行宽度排版；语音合成与重播始终使用原始回复文本。
- 界面样式：`chat/theme.lua` 统一提供暖浅色背景、白色卡片与暖橙强调色，覆盖对话、天气、待办、页面菜单、思考态与屏保（圆角卡片、页头细分隔线、胶囊页脚、电池图标与翻页箭头）。页面标题与状态信息统一放大并提高文字对比度，下拉页面菜单使用等宽卡片，天气页采用大号温度/天气状况主区与简洁指标、预报卡片。装饰面板与页脚胶囊均按圆形屏幕逐行安全宽度收拢；短边小于 200 px 的屏幕启用紧凑模式，只隐藏装饰元素、不压缩核心文字。全部绘制仅使用 `fillRect`、`strokeRect`、`line`、`fillText` 与 `measureText`。
- 元信息：标题下方显示两行小字，第一行显示历史位置（`2/5`）与来源标签，第二行显示语音状态、服务在线状态与 Wi-Fi 状态。发布时写入的 `time_<stamp>.txt` 附属文件仍保留用于已保存回复，但对话页不再显示回复时间。
- Agent 思考状态：收到 IM 提问时按通道和会话写入思考标记，同一会话的 Agent 文本回复到达后清除该标记，不同会话互不影响。标记使用设备共享运行毫秒时钟，120 秒后自动过期；页面轮询时会移除过期或损坏的标记。只要存在有效标记且语音不处于播放、排队、等待、合成或重试状态，页面会临时进入思考态且不删除或修改任何已保存回复：隐藏旧回复正文、旧提问预览、历史位置、来源标签、页码和翻页箭头，保留标题、状态行（`思考中` 及服务与 Wi-Fi 状态）和电量，正文居中显示 `Agent 正在思考…`（英文界面为 `Agent is thinking…`）；没有回复时也会用该提示替代空状态说明。语音处于播放、合成、等待、排队或重试状态时先保留旧播放界面，结束后再进入思考态；旧的语音错误不会阻止进入思考态，思考标记有效期间会显示为 `思考中`（语音不可用时同时显示 `语音不可用`/`TTS n/a`）。思考态下点击翻页、左右滑动、上下切换历史、点击旧提问和长按重播均无效，但仍会刷新空闲屏保的活动计时。新回复到达并清除标记后直接显示并照常播报；120 秒超时恢复之前显示的回复、页码和历史；思考标记有效期间打开页面也不会自动播报旧回复。空闲屏保保持原有布局，只在状态行显示 `思考中`。页面每 400 ms 检查一次标记；收到提问本身不会主动拉起页面，已在前台的页面会在下次轮询更新。
- 上下滑动可浏览已保留的历史回复（向下滑查看更旧，向上滑返回更新）；滑动起点位于底部系统退出手势区域（高度 `max(24px, 屏幕高度 12%)`）时会被忽略。浏览历史只切换显示，不会自动触发语音播放，需要重播时可长按；水平翻页、点击顶部提问栏和长按重播均作用于当前查看的那条回复。新回复到达时自动回到最新回复、关闭提问视图并开始播报。思考态显示期间以上手势均被忽略，但仍会刷新空闲屏保的活动计时。
- 可选空闲屏保（默认关闭，`idle_screensaver = true`）：超过 `idle_delay_ms` 无触摸后切换为屏保页面，显示时间、日期、Wi-Fi、服务/语音状态与电量（仅电量可读取时显示）；时钟未同步时显示 `--:--` 与“时间未同步”。屏保每秒刷新时钟，只替换显示页面，不关闭背光、也不停止正在进行的语音播报。屏保出现后的第一次触摸只负责唤醒：整次手势（按下、移动、抬起、点击、滑动）都会被消费，不会触发翻页、提问或长按，下一次新的按下才恢复正常交互。新回复到达会自动退出屏保；配置修改在页面重新打开或下一条回复到达时生效。
- 页面不会自动轮播，旧的 `page_interval_ms` 配置会被忽略。当前回复正在语音播报时，助手页按已播报字符进度跟随翻页，并最多跟随到 `tts_max_chars` 限制的已播文字范围。展开提问时停在提问自己的页面，不跟随翻页；返回回复时再按当前播报进度定位。手动翻动回复内容后，当前回复暂停跟随，直到下一条回复到达。
- 定时任务或本地脚本自行发送 IM 消息后，可以在发送成功后加载共享通知模块，将同一内容同步到页面：

  ```lua
  package.path = "/fatfs/apps/personal_assistant/scripts/?.lua;" .. package.path
  require("notify").push(message, nil, "定时任务：热点速递")
  ```

  第二个参数为用户提问（或 `nil`）；可选的第三个参数是顶部栏显示的来源标签。`notify.push` 同时写入对话焦点标记，使运行中的页面切回对话页、未运行的页面启动后进入对话页。页面更新失败不应中断脚本自身的 IM 发送。
- 顶部栏直接显示提问文本本身，按标题区域实测像素宽度截断并追加省略号。点击顶部栏在正文区域显示完整提问；长提问按圆屏逐行宽度换行并使用相同翻页控件分页。再次点击顶部栏返回回复。没有提问时显示来源标签（例如定时任务名称）；两者都没有时显示静态标题。
- 回复上限为 24 KiB UTF-8，提问上限为 8 KiB，超出部分在 UTF-8 码点边界截断；完整已保存文本仍可通过分页阅读。超过路由 64 KiB action 负载上限的回复不会显示。
- 圆形屏幕按每行文字所在高度的可见区域弦宽排版：靠近圆形顶部和底部的行较短，中间行可用宽度更大，且圆屏文字水平居中。矩形和圆角屏保留左对齐文字，并限制在可见范围内。
- 语音播报：当本页面处于前台时，通过局域网 TTS 服务（当前 Rust 服务仅支持 Edge TTS）播报最新 Agent 回复和定时任务推送；不播报用户提问。页面把原始回复文本和可选来源标签发送给服务，由服务端清理 Markdown、代码块、链接和控制字符、匹配标签策略并切分为按标点切分的短分段。设备端在第一个分段到达后立即开始播放，当前分段播放时最多保留一个预取下一段并按顺序交给同一个复用的播放器，仍完整播报整条回复。在 PSRAM 设备上，当前分段和预取分段的 MP3 音频缓存于固件的 `/ramfs` 内存文件系统（512 KiB，重启清空）；不可用时回退到 `<DATA>/data/personal_assistant/tts/`。新回复到达时会先调用 `POST /v1/audio/resolve` 解析标签策略与优先级：高优先级回复可打断正在播放或待重试的普通回复；普通回复不打断播放中的高优先级回复，而是在其结束后播放排队的最新普通回复；策略要求 `queue`/`drop` 时也按对应规则处理。解析接口不可用或旧服务返回非 2xx 时按普通优先级处理。分段请求遇到网络错误或 HTTP 5xx 时按 1/2/4 秒退避最多重试 3 次，硬错误或 HTTP 4xx 中止该段。整条回复最终失败时，只有可恢复错误（网络/超时/5xx/空音频/worker 丢失）会在 `tts_retry_cooldown_ms` 冷却后自动重试同一条未播回复；新回复、手动长按重播或关闭页面会取消待重试任务。服务不可达、解码失败或缺少音频模块时仅记录日志并静默降级，页面保持可用；退出页面会停止播放、取消请求子任务并清理音频缓存，不会修改设备音量；下次打开页面时，尚未播报过的最新回复会补播一次。详见[语音播报](#语音播报)。

## 字号

正文在 `360x360` 屏幕默认 `30px`，并随屏幕短边缩放：屏幕越大字号越大，屏幕越小字号越小。字号在 360 屏上限制在 `16..48px`，在更小屏幕上限制在该屏可缩放的最大值。

无需重新构建 App 即可覆盖字号：

- 优先使用 `<DATA>/data/personal_assistant/config.json`：

  ```json
  {"font_size": 34}
  ```

  在设备存储根目录下即 `/fatfs/data/personal_assistant/config.json`。
- `launcher.json` 的 `args` 也可设置 `font_size`（例如 `"args": {"font_size": 34}`）；`config.json` 优先于 `args`，两者都未设置有效数字时使用自动字号。

页面打开以及每次新回复到达时都会读取配置，因此修改 `config.json` 后会在下一条回复生效，无需重启设备。顶部预览、页脚、行高和分页会按所选字号重新计算。

## 控制

| 操作 | 行为 |
| --- | --- |
| 从顶部边缘区域（`max(24px, 屏幕高度 16%)`）向下滑动 | 在任意页面打开页面菜单；点击菜单项切换页面，点击其他位置关闭 |
| 在天气/待办页点击左/右半屏或向右/向左滑动 | 在天气和待办之间切换上一页/下一页 |
| 待办页：向上滑动 | 翻到下一页待办 |
| 待办页：向下滑动 | 翻到上一页待办（从顶部边缘区域开始时优先打开页面菜单；从底部系统手势区域开始时忽略） |
| 对话页：点击顶部提问栏 | 显示完整提问；再次点击返回回复 |
| 对话页：点击左半屏或右滑 | 上一页 |
| 对话页：点击右半屏或左滑 | 下一页 |
| 对话页：向下滑动 | 查看更旧的历史回复（从底部系统退出区域开始时不触发；从顶部边缘区域开始时改为打开菜单） |
| 对话页：向上滑动 | 返回更新的历史回复 |
| 对话页：长按屏幕约 0.6 秒 | 从头重播当前查看回复的语音；不影响翻页或提问视图 |

触摸交互细节：

- 菜单关闭时，顶部边缘下滑手势会先于页面手势判定，对话页同样适用。菜单开启后，点击菜单项切换页面，点击其他位置关闭菜单，滑动不会翻页或切换历史。非对话页不响应长按重播；屏保唤醒时的首次触摸消费规则在所有页面上优先生效。
- 点击顶部提问栏仅在当前回复带提问且点击位置位于标题区域时切换完整提问；没有提问时按所在半屏翻页。提问展开后，左右点击或滑动翻阅提问自己的分页，再次点击顶部提问栏返回回复；从提问视图上下滑动切换历史时会自动关闭提问视图并显示目标回复第 1 页。
- 待办页的上下滑动用于待办条目翻页：上滑下一页、下滑上一页，到首尾页停止；从顶部边缘区域开始的下滑会先打开页面菜单，从底部系统手势区域开始的上下滑动会被忽略；左右点击和左右滑动仍用于在天气和待办之间循环切换。
- 点击左/右半屏或向右/向左滑动翻页；回复正文手动翻页后会暂停本条回复的 TTS 自动跟随，直到下一条回复到达。长按重播不改变当前页码或提问视图。
- 长按判定为按住约 600 ms（0.6 秒）且移动距离不超过 `max(12px, min(屏幕宽, 屏幕高) 的 8%)`；移动超过该容差会取消长按。长按触发后，本次手势松手产生的点击以及本次滑动都会被忽略，避免误翻页。长按约 0.6 秒会从头重播当前查看回复的语音；若正在播放会先中断再从头开始，展开提问时同样有效，空回复或关闭播报时无动作。
- 上下滑动从屏幕底部 `max(24px, 屏幕高度 12%)` 区域内开始时不会切换历史，避免与系统底部退出手势冲突；左右翻页或左右滑动不受该区域限制。历史切换会回到目标回复第 1 页并关闭提问视图，不自动播放语音。
- 屏保显示时，第一次触摸的 `按下` 仅用于唤醒，该次手势后续的移动、抬起、点击和滑动全部被消费，不会触发点击、翻页、切换历史或长按；下一次新的按下才恢复正常交互。屏保期间跳过 TTS 自动翻页，唤醒后恢复；新回复到达会自动退出屏保并开始播报。

页脚显示当前回复或提问视图的 `页码 / 总页数`。当主板在 I2C 端口 0、地址 `0x55` 提供 BQ27220 电量计时，页脚还会显示电池图标和电量百分比，每 5 秒刷新一次；电量不高于 20% 时转为红色，读取失败时自动隐藏。当电量计报告的充电电流高于 +5 mA 时，电池框内显示闪电标志代替电量填充；电流降至 +2 mA 或以下（包括充满）后恢复普通填充图标。系统退出手势（从底部边缘上滑）也会关闭 App。空状态会说明回复如何显示。

## 电量显示

电量显示默认开启。可在 `<DATA>/data/personal_assistant/config.json` 中配置：

```json
{"battery_show": true, "battery_interval_ms": 5000}
```

`launcher.json` 的 `args` 也支持相同键名。`battery_show` 必须为布尔值；`battery_interval_ms` 限制在 `1000..600000` 毫秒。`config.json` 优先于 `args`，配置在页面打开以及每次新回复到达时重新读取。

## 语音播报

语音播报使用 [`service`](../service/README.zh-CN.md) 中的原生 Rust 局域网 TTS 服务；当前服务仅支持 Edge TTS。对于默认的分段播放，页面通过子任务向 `POST /v1/audio/speech` 请求按标点切分的短分段，第一段到达后立即播放，当前分段播放时最多预取下一段，并按顺序交给同一个可复用 `audio.player`；请求和下载不会阻塞页面绘制、翻页或电量刷新。

- 播报范围：完成的 Agent 文本回复以及通过 `notify.push` 推送的消息；仅页面在前台显示时播报。若其他前台 App 占用屏幕，回复只保存不抢占，下次打开本页面时对尚未播报的最新回复播报一次。
- 标签策略与优先级：设备根据 `tts_url` 自动推导 `POST /v1/audio/resolve`（`<base>/v1/audio/resolve`），也可用 `tts_resolve_url` 显式指定。高优先级回复可打断普通播放或重试；普通回复在播放高优先级回复时排队，只保留最新一条等待中的普通回复；服务端返回 `queue`/`drop` 时按策略排队或丢弃。解析失败或旧服务不支持该接口时回退为普通优先级打断。`voice`、`speed`、`max_chars` 若在设备端显式配置则作为请求覆盖值发送；未配置时不发送，使服务端默认值或标签策略生效。
- 文本处理：服务端负责 Markdown/代码块/链接清理、标签前缀、摘要策略、截断与分段；设备端只发送原始回复文本、标签和分段序号。可在服务端按标签配置 `voice`、`speed`、`max_chars`、`summary_strategy`、`priority` 与 `interrupt_policy`。
- 分段队列与播放器复用：控制器在整条回复期间只保留一个 `audio.player`，从有序 FIFO 队列依次送入分段。只有第一段就绪时才创建播放器，后续分段始终复用同一播放器，仅在整条回复播完、失败或被新回复/高优先级打断时关闭。当前分段播放期间最多预取一个分段；索引或数量异常会中止回复而不是播放错误音频。
- 分段重试与整条重试：分段遇到网络错误和 HTTP 5xx 按 1/2/4 秒退避最多重试 3 次，HTTP 4xx 等硬错误直接中止该段。整条回复最终失败后，若错误可恢复（网络/超时/5xx/空音频/worker 丢失），控制器会保留同一条未播回复并在 `tts_retry_cooldown_ms`（默认 15000 ms）冷却后自动重试；新回复、手动长按重播、高优先级抢占或关闭页面会取消待重试任务。HTTP 4xx 不自动重试。
- 播报标记与功放：只有最后一个分段完整播放结束后才写入 `tts_spoken`；合成或播放失败的回复可在下次打开页面或冷却重试时重新播报。ESP-VoCat v1.0 硬件的功放使能脚是 GPIO4，开始播放前控制器通过 `gpio` 模块拉高并占用该引脚，整条回复播放结束（以及页面关闭）后拉低。页面从不读取或修改 `audio.output_volume()`；播放结束后会静音 codec 输出，下次播放前解除静音，页面关闭时恢复之前的静音状态。
- 页面元信息中的语音状态会随 `Controller:status()` 更新，显示空闲、等待、合成、播放、重试倒计时与错误等状态，以及服务在线/离线、当前优先级；状态行还会显示 Wi-Fi 连接状态。存在有效思考标记且语音空闲（或仅残留旧错误）时显示 `思考中` 并进入上述临时思考态，语音处于播放、合成、等待、排队或重试状态时保持原语音状态优先。
- 文字翻页同步：当前回复播放时，页面根据 `X-Spoken-Chars` 和 `X-TTS-Total-Chars` 得到的已播报字符比例（旧服务缺少响应头时退化为按音频播放位置和分段序号估算），在当前回复显示文本中定位并翻到对应页；展开提问时不自动翻页，返回回复时按当前播报进度重新定位。用户手动翻动回复内容后，本条回复暂停自动跟随，直到下一条回复到达。

可在 `<DATA>/data/personal_assistant/config.json` 中配置；`launcher.json` 的 `args` 支持相同键名，`config.json` 优先于 `args`：

```json
{
  "tts_enabled": true,
  "tts_url": "http://<service-lan-ip>:5000/v1/audio/speech",
  "tts_resolve_url": "",
  "tts_format": "wav",
  "tts_timeout_ms": 90000,
  "tts_segment": true,
  "tts_retry_cooldown_ms": 15000,
  "tts_api_key": ""
}
```

| 键名 | 默认值 | 说明 |
| --- | --- | --- |
| `tts_enabled` | `true` | 布尔值；设为 `false` 关闭播报 |
| `tts_url` | 空 | 必填的显式 OpenAI 兼容语音接口；留空时语音不可用。通常由管理台扫描并选中设备后自动写入。主机需通过 `search_http_allowlist` |
| `tts_engine` | 空 | 当前 Rust 服务仅支持 `edge`；空、`auto` 或 `server` 跟随服务端默认（`edge`）。保留旧配置解析兼容，旧的 `kokoro` 值不再受当前服务支持 |
| `tts_voice` | 空 | Edge 音色名，例如 `zh-CN-XiaoxiaoNeural`、`zh-CN-YunxiNeural`；留空使用服务端默认或标签策略。旧的 `zh_CN-huayan-medium` 会映射到服务端默认音色 |
| `tts_model` | `tts-1` | 请求中的 `model` 字段 |
| `tts_format` | `wav` | 请求的音频格式，`wav` 或 `mp3`，用于单次完整音频请求以及没有 `/ramfs` 时的分段播放。固件提供 PSRAM `/ramfs` 时，分段播放始终把 MP3 分段下载到其中 |
| `tts_speed` | 未设置 | 可选语速覆盖（`0.5..2.0`）；未设置时不发送，允许服务端默认值或标签策略生效 |
| `tts_max_chars` | 未设置 | 可选播报正文上限覆盖（`20..2000`）；未设置时不发送，允许服务端默认值或标签策略生效 |
| `tts_timeout_ms` | `90000` | 单个合成请求超时及子任务 HTTP 空闲超时，`1000..120000` 毫秒 |
| `tts_segment` | `true` | 布尔值；请求并预取分段以渐进播放。设为 `false` 可回退为单次完整音频请求 |
| `tts_retry_cooldown_ms` | `15000` | 整条回复最终失败后的自动重试冷却时间，`1000..600000` 毫秒 |
| `tts_api_key` | 空 | 可选 Bearer 令牌 |

例如可设置 `"tts_voice": "zh-CN-YunxiNeural"` 覆盖默认音色；若要使用服务端标签策略配置音色、语速或正文上限，请保持 `tts_voice`、`tts_speed`、`tts_max_chars` 未设置或留空。若服务不支持可选的 `segment` 字段，可设置 `"tts_segment": false`。旧的 `tts_volume` 键会被忽略：播报使用设备当前系统音量，由固件和设备端音量设置控制。

页面在打开以及每次新回复到达时重新读取这些配置，并每 3 秒轮询重新解析 TTS 路由；若检测到 `tts_url` 或 `tts_resolve_url` 变化，会记录设备日志并重播当前回复，因此管理台自动配置后无需重启设备或等待新回复即可生效。必须显式配置 `tts_url`：个人助手不再执行设备端自动发现，脚本中也不包含任何部署地址；未配置时语音保持不可用但不会阻塞页面，旧配置中的 `tts_discovery_*` 键和缓存文件 `<DATA>/data/personal_assistant/tts_endpoint.json` 会被忽略。子脚本 `scripts/voice/tts_worker.lua` 负责调用 resolve/分段语音接口并下载音频；服务端完成文本清理、摘要、分段和合成。分段音频只是临时缓存：在 PSRAM 设备上最多两个 MP3 分段文件（当前播放文件和一个预取文件）位于 `/ramfs` 并在重启后清空；没有 `/ramfs` 时位于 `<DATA>/data/personal_assistant/tts/`。页面打开及播放结束后会清理两个位置的残留文件。

### 设备端日志

`scripts/diagnostics/device_log.lua` 包装 Lua 全局 `print`，并继续转发到原始控制台输出，因此页面和 TTS 的日志也会缓存在有界队列中（最多 200 行 / 24 KiB，超出时丢弃最旧日志）。页面主循环通过短生命周期子任务 `scripts/diagnostics/device_log_worker.lua` 非阻塞地上传队列中的日志：每批最多 40 行 / 8 KiB，以 JSON `POST` 到 `<tts_url 基地址>/v1/device/logs`（由已配置的 `tts_url` 推导，例如 `http://<host>:5000/v1/audio/speech` 对应 `http://<host>:5000/v1/device/logs`）。上传最多每 5 秒一次、单次超时 9 秒，失败后按 5–60 秒指数退避重试，因此服务器离线或缓慢不会阻塞页面渲染或语音播放。无需额外配置，也不会发送 API key 或其他凭据；上传目标与 TTS 使用同一允许列表主机。仅采集页面/TTS Lua 脚本通过 `print` 输出的日志（不包含固件系统日志）；缺少 `thread`/`http` 模块时日志只保留在本地控制台输出。

### 显示、历史与屏保配置

同一 `config.json` 还支持以下页面键名（`launcher.json` 的 `args` 同样支持，`config.json` 优先），例如：

```json
{"start_page": "chat", "assistant_refresh_ms": 60000}
```

| 键名 | 默认值 | 说明 |
| --- | --- | --- |
| `history_limit` | `1` | 保留的最新回复组数（`1..50`），同时保留各自的 question/label/time 附属文件；新回复到达时自动回到最新 |
| `idle_screensaver` | `false` | 布尔值；设为 `true` 启用空闲屏保，显示时钟、日期、Wi-Fi、服务/语音状态与电量 |
| `idle_delay_ms` | `60000` | 无触摸进入屏保的等待时间，`1000..3600000` 毫秒 |
| `start_page` | `chat` | 初始页面：`chat`、`weather` 或 `todo`（不区分大小写、去除首尾空白）；旧值 `home` 与 `schedule` 映射为 `chat`；非法值记录警告并回退 `chat`。启动时存在待处理的 `chat_focus` 标记会覆盖此项直接进入对话页 |
| `assistant_refresh_ms` | 未设置 | 可选的天气刷新间隔覆盖，`10000..3600000` 毫秒；过小/过大值会被钳制到范围内，非法值忽略。未设置时使用本地 `assistant.json` 的 `weather.refresh_minutes`（`5..360` 分钟，默认 15） |

`history_limit` 每 400 ms 重新读取；`idle_screensaver` 与 `idle_delay_ms` 在页面打开及每条新回复到达时读取，修改后在下一条回复到达或重新打开页面时生效，等待时间变化时会重新开始空闲计时。`start_page` 与 `assistant_refresh_ms` 在页面打开时读取，修改后需重新打开 App 生效。屏保只替换显示页面，不改变背光、音量或后台 TTS 播放状态；时钟每秒刷新，首次触摸整次手势仅用于唤醒。

## 要求

- 支持触摸输入的显示屏，分辨率至少 160x160。布局通过 `display_shape` 库适配矩形、圆角及圆形屏幕。
- `display` Lua 模块和路由器。IM 集成必须发布入站文本 `message` 事件和 Agent `out_message` 事件（与投递规则所消费的事件相同）。
- 语音播报需要包含 `player` 的 `audio` 模块（直接支持 WAV 播放；使用 MP3 时还需要 `mp3` 解码器）、`thread` 与 `http` Lua 模块、ESP-VoCat v1.0 上用于功放使能的 `gpio` 模块，并且 `search_http_allowlist` 允许访问已配置（或由管理台自动写入）的局域网 TTS/resolve 主机，无需 `net` 模块发现能力。若固件提供 PSRAM `/ramfs`，分段缓存会自动使用它，否则回退到 DATA 目录。缺少这些能力时页面仍可正常显示。
- 助手页面需要 `http`、`thread`、`json` 与 `storage` Lua 模块，以及指向局域网服务主机的显式 `tts_url`（天气代理地址按上文规则自动推导）；服务端主机需能访问服务端查询所用的 Open-Meteo 主机。缺少网络/子任务能力时助手页仍可显示本地数据和错误状态，不会阻塞对话页或语音播报。
- 中文显示需要 `/system/fonts/NotoSansSC-Regular-sub.ttf`。缺少时页面回退到内置 ASCII 字体，并将标签切换为英文。
- 设备端 Lua 脚本需符合固件脚本源码编译预算（默认 64 KiB）。代码按职责放在 `scripts/core/`（通用辅助与路径）、`scripts/chat/`（对话状态、布局、渲染、通知、主题、Markdown 与电池）、`scripts/assistant/`（天气/待办数据与页面）、`scripts/voice/`（TTS 控制器与 worker）和 `scripts/diagnostics/`（设备日志）下。模块使用带命名空间的 `require`，例如 `require("chat.store")`；入口脚本（`main.lua`、`relay.lua`、`question.lua`、`autostart.lua`）和公共兼容入口（`notify.lua`、`assistant_store.lua`、`assistant_weather_data.lua`、`assistant_todo_data.lua`）保留在 `scripts/` 根目录。修改脚本时所有文件都需控制在大小限制以内。功能页面位于 `scripts/assistant/`，实现元信息/生命周期/绘制接口（`id`、`label`、`cycle`、`new(env)`、`start/configure/poll/close`、`on_enter/on_leave/on_snapshot`、`draw(renderer, state)`）并在 `scripts/assistant/pages.lua` 注册；`main.lua` 每轮轮询所有已注册页面。

## 安装与维护

在仓库根目录且设备可通过 Wi-Fi 访问时：

```bash
python deploy/http_deploy.py http://<device-ip>
python deploy/http_deploy.py http://<device-ip> --status
python deploy/http_deploy.py http://<device-ip> --stop
python deploy/http_deploy.py http://<device-ip> --start
```

- 默认运行会先停止正在运行的页面，把包文件上传到 `/apps/personal_assistant`，然后将 `personal_assistant_relay` 放在 `agent_out_message` 之前、`personal_assistant_question` 放在 `im_any_message_agent` 之前，并安装匹配启动完成事件的 `personal_assistant_startup`（位置偏移时会修复），最后校验并启动页面。
- `--no-rule` 跳过安装路由规则；`--no-start` 只安装文件，不启动页面。
- `--status` 报告 App、全部三条路由规则、已存回复及其提问/标签/时间附属文件和 stop 标记。
- 部署包会递归上传并校验 `scripts/` 下的全部必需脚本（根目录入口/兼容文件，以及 `core/`、`chat/`、`assistant/`、`voice/` 和 `diagnostics/` 中的模块）后再启动页面，并清理已废弃的旧扁平模块路径；页面启动后如缺少 Markdown 模块会自动回退为纯文本显示。辅助启动动作会在启动前检查全部必需脚本存在并可编译。
- `--stop` 在 `--stop-timeout` 时限内（默认 25 秒）关闭运行中的页面；`--start` 校验并启动已安装页面。
- 重新安装会更新已安装副本，不删除已存回复和配置。运行中的 App 会阻止安装，因此辅助脚本会先通过 `stop` 标记关闭页面；若页面未退出，请在设备上关闭。部署期间创建的临时自动化规则、调度任务、脚本和结果文件会在结束后清理。

## 文件

`scripts/` 按功能域组织代码：

```text
scripts/
├── main.lua、relay.lua、question.lua、autostart.lua   # 入口
├── notify.lua、assistant_store.lua 等                 # 兼容入口
├── core/                                              # 通用辅助与路径
├── chat/                                              # 对话功能模块
├── assistant/                                         # 天气/待办模块与页面
├── voice/                                             # TTS 控制器与 worker
└── diagnostics/                                       # 设备日志模块
```

模块名用点号表示目录层级（`chat.store` 对应 `scripts/chat/store.lua`）。兼容入口保留旧扁平模块名，供旧版 `assistant_mcp` Skill 和外部定时脚本继续使用。

| 路径 | 用途 |
| --- | --- |
| `scripts/main.lua` | 页面入口与通用协调：生命周期、显示初始化、页面注册/实例调度、页面切换/菜单、对话页回复加载/历史、对话焦点处理、TTS 播报集成、共享状态/页面轮询、输入手势与屏保状态 |
| `scripts/chat/config.lua` | 读取 `config.json`，校验字号/电池/屏保/起始页/助手刷新配置并处理启动参数回退 |
| `scripts/core/common.lua` | 通用标准 Lua/存储辅助：JSON 访问、文本/UTF-8 归一化、有限数值、文件读取与原子替换 |
| `scripts/core/paths.lua` | 解析 App 脚本根目录与 worker 路径，不依赖启动任务的入口脚本位置 |
| `scripts/assistant/store.lua` | 共享设备本地状态（`assistant.json`）：外层结构、原始字节监听、按模块原子更新、旧快照迁移、快照组装与兼容旧 Skill 的 API |
| `scripts/assistant/weather_data.lua` | 天气模块数据层：字段校验、归一化、旧快照迁移、请求参数/结果整理、代理地址推导与快照字段 |
| `scripts/assistant/todo_data.lua` | 待办模块数据层：字段校验、归一化、旧快照迁移、增删改查/清空/启停操作、排序与快照字段 |
| `scripts/assistant/weather_refresh.lua` | 天气刷新调度：代理地址配置、刷新/退避状态、非阻塞 worker 启动与轮询、按分段合并结果 |
| `scripts/assistant/weather_worker.lua` | 子任务：有界 HTTP POST、JSON/结构校验并原子写入天气结果 |
| `scripts/assistant/render.lua` | 通用绘制辅助、页面框架/页眉/页脚/空状态与菜单背景及点击命中区域；不含天气/待办布局逻辑 |
| `scripts/assistant/pages.lua` | 页面注册表与导航元信息（ID、中英文标签、是否参与循环切页）；新增功能页在此注册 |
| `scripts/assistant/page_weather.lua` | 天气页模块：生命周期回调、页面绘制、天气指标/预报布局与空状态/错误提示 |
| `scripts/assistant/page_todo.lua` | 待办页模块：生命周期回调、列表布局与分页、上下滑动翻页及页码重置/夹紧 |
| `scripts/chat/theme.lua` | 共享深色色板、间距辅助与 Canvas 绘制原语：圆角面板、页头强调线、胶囊页脚、电池图标与翻页箭头 |
| `scripts/chat/layout.lua` | 计算矩形、圆角与圆形屏幕的标题/元信息/正文/页脚胶囊自适应布局及空状态换行 |
| `scripts/chat/monitor.lua` | 按页面实例采集可选电池、Wi-Fi 与 TTS 状态并检测状态变化 |
| `scripts/chat/render.lua` | 显示规则与全部绘制：TTS/思考态优先级、状态文案、元信息/屏保行、回复/提问/空状态/思考态视图、页脚电量与翻页箭头 |
| `scripts/chat/text.lua` | 页面共用的 UTF-8 文本规范化、换行、字宽测量、单行规范化与文本适配辅助 |
| `scripts/chat/markdown.lua` | 仅用于显示的 Markdown 紧凑预处理，保留原始回复文本用于 TTS/重播 |
| `scripts/chat/store.lua` | 回复、提问、标签、时间附属文件、待配对提问、思考标记、`chat_focus` 标记、历史清理及 stop 标记存储 |
| `scripts/question.lua` | 路由规则动作：保存最新入站用户提问并标记该会话正在思考 |
| `scripts/relay.lua` | 路由规则动作：将回复与提问绑定，清除思考标记并推送页面 |
| `scripts/autostart.lua` | 路由规则动作：设备启动完成后打开本页面 |
| `scripts/chat/notify.lua` | Agent 回复与脚本推送共用的保存和自动打开通知模块 |
| `scripts/notify.lua` | 公共兼容入口，转发到 `scripts/chat/notify.lua`，供定时脚本和规则调用 |
| `scripts/assistant_store.lua` | 旧版 `assistant_mcp` Skill 的兼容入口，转发到 `scripts/assistant/store.lua` |
| `scripts/assistant_weather_data.lua` | 兼容入口，转发到 `scripts/assistant/weather_data.lua` |
| `scripts/assistant_todo_data.lua` | 兼容入口，转发到 `scripts/assistant/todo_data.lua` |
| `scripts/chat/battery.lua` | 页脚电量与充电状态检测使用的 BQ27220 电量计读取模块 |
| `scripts/voice/tts.lua` | 播报配置、策略解析与优先级/排队、整条自动重试、有序分段队列与单播放器复用、功放使能、codec 静音与已播标记 |
| `scripts/voice/tts_worker.lua` | resolve 策略查询，以及发送原始文本/标签/分段序号并下载单个合成分段的 HTTP 子任务 |
| `scripts/diagnostics/device_log.lua` | 包装 `print`、缓存有界设备端日志并调度非阻塞上传 |
| `scripts/diagnostics/device_log_worker.lua` | 向局域网 TTS 服务上传单批设备端日志的子任务 |
| `launcher.json` | 启动器清单（`foreground`、可见、可选默认参数） |
| `assets/icon.jpg` | 启动器图标 |

部署辅助代码统一放在 [`deploy/`](../deploy)，不混入 App 包。

回复保存在 `<DATA>/data/personal_assistant/replies/` 下，文件名为 `reply_<设备运行毫秒数的十六进制>.txt`，可选的对应 `question_<相同时间戳>.txt`、`label_<相同时间戳>.txt` 和 `time_<相同时间戳>.txt`（Unix 时间戳秒数）附属文件会先写入。每个文件先写为 `.part`，完整后才重命名，因此页面绝不会读到半写入文件。新回复提交后按 `history_limit` 清理超出数量的旧回复和旧附属文件。待配对提问位于 `<DATA>/data/personal_assistant/pending/`，按通道和会话区分；同一会话的新提问会覆盖旧内容。按会话区分的思考标记位于 `<DATA>/data/personal_assistant/thinking/`，内容为设备运行毫秒时间戳，120 秒后过期。对话焦点是单文件标记 `<DATA>/data/personal_assistant/chat_focus`，每次新回复写入、由运行中或新启动的页面消费。设备端唯一的助手状态文件位于 `<DATA>/data/personal_assistant/assistant.json`（校验通过、原子替换、不带 BOM）；天气 worker 会先将校验通过的临时响应写入 `<DATA>/data/personal_assistant/assistant_weather.json`，再由页面合并进 `assistant.json`。旧 `<DATA>/data/personal_assistant/assistant_snapshot.json` 仅在 `assistant.json` 缺失或为空时用于一次性迁移。可选字号/历史/屏保/起始页/助手刷新/TTS 覆盖配置位于同级的 `<DATA>/data/personal_assistant/config.json`，不属于 App 包。语音播报在固件提供 PSRAM `/ramfs` 时于其中最多保留两个 MP3 活动分段文件（播放中的音频和一个预取分段），没有 `/ramfs` 时回退到 `<DATA>/data/personal_assistant/tts/`，在 `<DATA>/data/personal_assistant/tts_spoken` 记录最近一次完整播放的回复文件名。

## 说明

- 所有输入都来自 IM：App 不包含输入页面、不录音，也不直接访问 IM；语音播报只播报已保存的 Agent 回复和定时任务推送，绝不播报用户提问。所有对话仍在 IM 中。
- 助手数据保存在设备端：天气设置/缓存与待办只保存在 `<DATA>/data/personal_assistant/assistant.json`，通过设备 Agent 对话（`assistant_mcp` Skill）管理；Web 管理台没有助手配置页签。天气刷新使用由 `tts_url` 同主机推导的无状态 `POST /v1/assistant/weather` 代理，设备不保存第三方 URL、API Key 或凭据。没有配置本地数据时助手页显示空状态或错误提示。
- 发布过程中断电可能残留 `reply_*.txt.part` 或 `question_*.txt.part` 文件，它们永远不会被显示，也不影响后续回复。
- 规则保存在路由配置中，重启后仍然有效，启动规则会在每次开机后打开页面。数据重置也会删除 App，之后需重新运行 `deploy/http_deploy.py`。
