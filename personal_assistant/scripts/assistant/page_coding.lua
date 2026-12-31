-- Dev / coding monitor page for personal-assistant.
--
-- Shows the read-only OpenCode development overview collected by the Hub:
-- session status and title, latest progress snippet, project branch and
-- changed-file stats, current/recent tool and file, pending permission, plus
-- connection and staleness state. Data lives in page/module memory only and
-- refreshes about every 2.5 seconds while the page is visible.

local rt = require("chat.text")
local theme = require("chat.theme")
local refresh = require("assistant.coding_refresh")

local M = {}

M.id = "coding"
M.label = { zh = "开发", en = "Dev" }
M.cycle = true

local P = theme.P
local INK = P.ink
local MUTED = P.muted

local function round(value)
    return math.floor(value + 0.5)
end

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

local STATUS_ZH = {
    running = "运行中",
    idle = "空闲",
    waiting_permission = "等待权限",
    error = "出错",
    no_activity = "无活动",
}

local STATUS_EN = {
    running = "Running",
    idle = "Idle",
    waiting_permission = "Needs permission",
    error = "Error",
    no_activity = "No activity",
}

local TOOL_ZH = {
    streaming = "流式",
    running = "运行中",
    completed = "完成",
    error = "出错",
}

local TOOL_EN = {
    streaming = "streaming",
    running = "running",
    completed = "done",
    error = "error",
}

local MONITOR_ZH = {
    connected = "在线",
    disabled = "未启用",
    disconnected = "离线",
    stale = "数据过期",
    starting = "连接中",
    error = "离线",
}

local MONITOR_EN = {
    connected = "Online",
    disabled = "Disabled",
    disconnected = "Offline",
    stale = "Stale",
    starting = "Connecting",
    error = "Offline",
}

local function status_text(renderer, session)
    local status = session and session.status or "no_activity"
    if renderer.has_cjk then
        if type(session) == "table" and session.status_label ~= "" then
            return session.status_label
        end
        return STATUS_ZH[status] or STATUS_ZH.no_activity
    end
    return STATUS_EN[status] or STATUS_EN.no_activity
end

local function status_color(status)
    if status == "running" then
        return P.cool
    elseif status == "waiting_permission" then
        return P.accent
    elseif status == "error" then
        return P.danger
    elseif status == "idle" then
        return P.good
    end
    return MUTED
end

local function age_text(renderer, age_ms)
    if not age_ms then
        return ""
    end
    local seconds = math.max(0, math.floor(age_ms / 1000))
    local zh = renderer.has_cjk
    if seconds < 5 then
        return zh and "刚刚" or "just now"
    elseif seconds < 60 then
        return string.format(zh and "%d 秒前" or "%ds ago", seconds)
    elseif seconds < 3600 then
        return string.format(zh and "%d 分钟前" or "%dm ago", math.floor(seconds / 60))
    elseif seconds < 86400 then
        return string.format(zh and "%d 小时前" or "%dh ago", math.floor(seconds / 3600))
    end
    return string.format(zh and "%d 天前" or "%dd ago", math.floor(seconds / 86400))
end

local function meta_line(renderer, snap, age_ms)
    local monitor = snap.monitor
    local zh = renderer.has_cjk
    local label = (zh and MONITOR_ZH or MONITOR_EN)[monitor.state]
        or (zh and "离线" or "Offline")
    if snap.enabled == false then
        label = zh and "未启用" or "Disabled"
    end
    local parts = { label }
    if monitor.updated_at_ms and monitor.updated_at_ms > 0 then
        local age = age_text(renderer, age_ms)
        if age ~= "" then
            parts[#parts + 1] = age
        end
    end
    if monitor.stale and monitor.state == "connected" then
        parts[#parts + 1] = zh and "已过期" or "stale"
    end
    return table.concat(parts, " · ")
end

local function project_line(renderer, project)
    local zh = renderer.has_cjk
    local parts = {}
    if project.branch ~= "" then
        parts[#parts + 1] = (zh and "分支 " or "Branch ") .. project.branch
    end
    if project.changed_files > 0 then
        parts[#parts + 1] = string.format(zh and "改动 %d 个文件 +%d -%d" or "%d files +%d -%d",
            project.changed_files, project.additions, project.deletions)
    else
        parts[#parts + 1] = zh and "无改动" or "No changes"
    end
    return table.concat(parts, " · ")
end

local function tool_line(renderer, session)
    local zh = renderer.has_cjk
    if session.current_tool == "" then
        return zh and "暂无工具活动" or "No tool activity", MUTED
    end
    local parts = { (zh and "工具 " or "Tool ") .. session.current_tool }
    local tool_status = session.current_tool_status
    if tool_status ~= "" then
        local label = (zh and TOOL_ZH or TOOL_EN)[tool_status] or tool_status
        parts[#parts + 1] = label
    end
    if session.current_file ~= "" then
        parts[#parts + 1] = session.current_file
    end
    return table.concat(parts, " · "), P.soft_ink
end

local function permission_line(renderer, permission)
    local zh = renderer.has_cjk
    local parts = { (zh and "待确认权限 " or "Permission ") .. tostring(permission.count) }
    if permission.action ~= "" then
        parts[#parts + 1] = permission.action
    end
    if #permission.resources > 0 then
        parts[#parts + 1] = table.concat(permission.resources, " ")
    elseif permission.message ~= "" then
        parts[#parts + 1] = permission.message
    end
    return table.concat(parts, " · ")
end

local function draw_coding_content(renderer, state, snap)
    local L = state.layout
    local ctx = renderer.ctx
    local zh = renderer.has_cjk
    local body_top, body_bottom = L.text_top, L.text_bottom
    if body_bottom - body_top < 12 then
        return
    end
    local panel_inset = renderer.compact and 2 or clamp(round(L.body_size * 0.12), 2, 5)
    local pad_x = renderer.compact
        and clamp(round(L.body_size * 0.28), 4, 9)
        or clamp(round(L.body_size * 0.38), 6, 12)
    local pad_v = clamp(round((body_bottom - body_top) * 0.06), 2, 8)
    local inner_top = body_top + pad_v
    local inner_bottom = body_bottom - pad_v
    if inner_bottom - inner_top < 8 then
        return
    end
    theme.draw_panel(renderer, body_top, body_bottom, panel_inset, P.card_soft, 8)

    local big_size = clamp(round(L.body_size * 1.02), 15, 24)
    local normal_size = clamp(round(L.body_size * 0.8), 12, 17)
    local small_size = clamp(round(L.body_size * 0.7), 11, 14)
    local gap = clamp(round(L.body_size * 0.18), 2, 6)
    local pad = panel_inset + pad_x
    local _, mid_span = renderer.span_at(math.floor((inner_top + inner_bottom) / 2), 1)
    local text_w = math.max(1, mid_span - pad * 2)

    local y = inner_top
    local function draw_line(text, size, color)
        if type(text) ~= "string" or text == "" then
            return true
        end
        local row_h = size + gap
        if y + size > inner_bottom then
            return false
        end
        if y + row_h > inner_bottom then
            row_h = inner_bottom - y
        end
        renderer:draw_row(text, y, row_h, size, color, "left", pad)
        y = y + row_h
        return true
    end

    local session = snap.session or {}
    local status_head = status_text(renderer, session)
    if session.title ~= "" then
        status_head = status_head .. " · " .. session.title
    end
    draw_line(status_head, big_size, status_color(session.status))

    if snap.project then
        draw_line(project_line(renderer, snap.project), normal_size, INK)
    end
    local tool_text, tool_color = tool_line(renderer, session)
    draw_line(tool_text, normal_size, tool_color)

    if snap.permission and snap.permission.pending then
        draw_line(permission_line(renderer, snap.permission), normal_size, P.accent)
    end

    local progress = session.progress or ""
    if progress == "" then
        draw_line(zh and "暂无进展摘要" or "No progress summary", small_size, MUTED)
        return
    end
    local small_font = renderer:font(small_size)
    local wrapped = rt.wrap_lines(progress, ctx, small_font, { text_w }, 1)
    local line_h = small_size + gap
    local max_lines = math.max(0, math.floor((inner_bottom - y) / math.max(1, line_h)))
    if max_lines < 1 then
        return
    end
    max_lines = math.min(max_lines, renderer.compact and 1 or 3)
    local shown = math.min(#wrapped, max_lines)
    for index = 1, shown do
        local line = wrapped[index]
        if index == 1 then
            line = (zh and "进展 " or "Progress ") .. line
        end
        if index == shown and #wrapped > shown then
            line = line .. "…"
        end
        if not draw_line(line, small_size, P.soft_ink) then
            break
        end
    end
end

function M.new(env)
    local self = setmetatable({}, { __index = M })
    self.closed = false
    self.active = env ~= nil and env.initial_page == "coding"
    refresh.set_active(self.active)
    return self
end

function M:configure(speech_url, resolve_url)
    return refresh.configure(speech_url, resolve_url)
end

function M:on_enter()
    if self.closed then
        return
    end
    self.active = true
    refresh.set_active(true)
end

function M:on_leave()
    self.active = false
    refresh.set_active(false)
end

function M:poll()
    if self.closed then
        return false
    end
    return refresh.poll()
end

function M:status()
    return refresh.status()
end

function M:close()
    self.closed = true
    refresh.close()
end

function M:draw(renderer, state)
    local snap = refresh.snapshot()
    local status = refresh.status()
    local zh = renderer.has_cjk
    local title = renderer:label("coding")
    local meta1 = zh and "OpenCode 开发监控" or "OpenCode monitor"
    local meta2 = zh and "等待同步" or "Waiting"
    if snap then
        local name = snap.project and snap.project.name or ""
        local branch = snap.project and snap.project.branch or ""
        meta1 = name
        if meta1 == "" then
            meta1 = zh and "OpenCode 开发监控" or "OpenCode monitor"
        elseif branch ~= "" then
            meta1 = meta1 .. " · " .. branch
        end
        meta2 = meta_line(renderer, snap, refresh.age_ms())
        if status.error_code then
            local detail = renderer:error_text(status.error_code)
            if detail == "" or detail == status.error_code then
                detail = status.error or (zh and "无法连接 Hub" or "Hub unreachable")
            end
            local age = age_text(renderer, refresh.age_ms())
            if age ~= "" then
                detail = detail .. " · " .. age
            end
            meta2 = detail
        end
    elseif status.state == "error" then
        meta2 = renderer:error_text(status.error_code)
        if meta2 == "" or meta2 == status.error_code then
            meta2 = zh and "连接失败" or "Connection failed"
        end
    elseif status.state == "unconfigured" then
        meta2 = zh and "未配置服务地址" or "Service not set"
    end
    renderer:begin_page(state, title, meta1, meta2, { panel = false })

    if not snap then
        if status.state == "unconfigured" then
            renderer:draw_message(state,
                zh and "未配置服务地址" or "Service not set",
                zh and "请检查 tts_url 配置" or "Check tts_url")
        elseif status.state == "error" then
            local detail = renderer:error_text(status.error_code)
            if detail == "" or detail == status.error_code then
                detail = status.error or (zh and "无法连接 Hub" or "Hub unreachable")
            end
            renderer:draw_message(state,
                zh and "暂无开发状态" or "No coding status", detail)
        else
            renderer:draw_message(state,
                zh and "正在获取开发状态" or "Fetching dev status",
                zh and "请稍候…" or "Please wait…")
        end
    elseif snap.enabled == false then
        renderer:draw_message(state,
            zh and "开发监控未启用" or "Monitor disabled",
            zh and "请在 Hub 管理台开启" or "Enable it in the Hub console")
    else
        draw_coding_content(renderer, state, snap)
    end

    renderer:draw_footer(state, string.format("%d/%d · %s",
        renderer:cycle_index("coding"), renderer:cycle_count(),
        renderer:menu_hint(state)))
    renderer.screen:endFrame()
end

return M
