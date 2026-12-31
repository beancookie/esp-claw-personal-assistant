# ESP-Claw 个人助手

[English](README.md) | [简体中文](README.zh-CN.md)

独立 ESP-Claw 配套项目，由设备端 Lua App 与局域网后台服务组成，支持语音、天气、设备管理以及本机 OpenCode 只读开发监控。

## 组件

- **个人助手 App**（`personal_assistant/`）：运行在 ESP-Claw DATA 分区的 Lua App，提供对话（默认首页）、天气、待办、闪念胶囊、音乐、开发与动图七个页面。支持圆屏回复显示、语音播报、回复历史、长按重播、空闲屏保、空闲自动进入动图页和顶部 3×2 页面菜单。天气、待办与闪念数据仅保存在设备本地，通过对话中的 Assistant Skill 管理；音乐页播放 `/sdcard/music` 下的 `.mp3`；开发页在 App 运行期间持续实时显示本机 OpenCode 项目与会话的只读概览，并在新进展到达时自动切到开发页；动图页播放 Hub 转换并上传到设备 `/gif` 的单个帧包，有有效动图时还会在空闲后自动叠加显示，首次触摸退出并恢复原页面。
- **ESP-Claw Hub**（`service/`）：原生 Rust/Windows 局域网后台服务，提供 Mili/Edge 语音合成（WAV/MP3）、无状态天气代理、Web 管理台、请求历史与诊断、Skill/MCP 配置管理、只读设备备份、设备音乐管理、设备动图转换与上传，以及本机 OpenCode 只读开发监控（`GET /v1/coding/status`，支持最多 16 个正在监控项目；历史记录仅保存配置）。
- **设备端 Skill**（`mcp/`）：`ithot_mcp` 提供匿名只读 ITHOT 资讯查询；`assistant_mcp` 通过对话管理设备本地的天气设置、待办与闪念胶囊；`coding_mcp` 只读查询 Hub 开发监控快照。

## 快速开始

### 1. 启动 ESP-Claw Hub

在安装 Rust 1.88+ 的 Windows 局域网主机上执行：

```powershell
cd service
cargo build --release
.\target\release\esp-claw-hub.exe --no-open
curl http://127.0.0.1:5000/health
```

浏览器打开 `http://127.0.0.1:5000` 进入管理台。服务默认监听 `0.0.0.0:5000`，数据保存在 `%LOCALAPPDATA%\esp-claw-hub\`。其他局域网设备访问时需放行 TCP `5000` 入站连接。

### 2. 安装个人助手

设备可通过 Wi-Fi 访问时，在仓库根目录执行：

```bash
python deploy/http_deploy.py http://<device-ip>
python deploy/http_deploy.py http://<device-ip> --status
```

在设备 `/data/personal_assistant/config.json` 中配置 `tts_url`（也可在 ESP-Claw Hub 管理台“设备管理”页扫描并选择设备自动写入）。

### 3. 安装设备端 Skill

```bash
python deploy/ithot_skill_deploy.py http://<device-ip>
python deploy/assistant_skill_deploy.py http://<device-ip>
python deploy/coding_skill_deploy.py http://<device-ip>
```

也可在管理台“设备管理 → MCP 配置”中选择内置预设部署与验证。

### 4. 备份设备数据

```bash
python deploy/device_backup.py http://<device-ip>
```

备份仅使用只读接口，默认排除设备凭据文件与已配置的 MCP 配置文件路径。

## 文档

- [技术参考（英文）](AGENT.md) — 架构、配置、接口、部署、备份与测试
- [个人助手 App（中文）](personal_assistant/README.zh-CN.md) /
  [English](personal_assistant/README.md)
- [ESP-Claw Hub（中文）](service/README.zh-CN.md) /
  [English](service/README.md)
- [ITHOT MCP Skill（中文）](mcp/ithot_mcp/README.zh-CN.md) /
  [English](mcp/ithot_mcp/README.md)
- [Assistant MCP Skill（中文）](mcp/assistant_mcp/README.zh-CN.md) /
  [English](mcp/assistant_mcp/README.md)
- [开发监控 MCP Skill（中文）](mcp/coding_mcp/README.zh-CN.md) /
  [English](mcp/coding_mcp/README.md)

## 要求

- ESP-Claw 固件提供路由器以及 `display`、`storage`、`time` Lua 模块；语音播报还需要 `audio`、`http`、`thread` 和 `gpio`。
- `ithot_mcp` 需要 `http`、`json`、`skill` Lua 模块，并可经 HTTPS 访问 `ithot.news`。
- `assistant_mcp` 需要已安装 `personal_assistant`，并具备 `http`、`json` 和 `storage` Lua 模块。
- `coding_mcp` 需要已安装 `personal_assistant`，并具备 `http`、`json` 和 `storage` Lua 模块；Hub 需启用开发监控，并运行仅监听本机回环地址（`127.0.0.1`/`::1`）的 OpenCode 服务。
- 设备需存在 `/system/fonts/NotoSansSC-Regular-sub.ttf` 字体以显示中文。
- 构建 ESP-Claw Hub 需要 Windows 10/11 与 Rust 1.88+；运行服务需要可访问 Hugging Face 的 HTTPS（下载 Mili 模型），显式使用 Edge TTS 时还需访问微软在线语音服务。

## 许可证

Apache License 2.0，详见 [LICENSE](LICENSE)。
