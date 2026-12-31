-- Dev / coding monitor page for personal-assistant.
--
-- Shows the read-only OpenCode development overview collected by the Hub:
-- session status and title, latest progress snippet, project branch and
-- changed-file stats, current/recent tool and file, pending permission, plus
-- connection and staleness state. Data lives in page/module memory only and
-- refreshes about every 2.5 seconds while the page is visible.
--
-- Every line is horizontally centered inside the current circular/rectangular
-- safe span. Font sizes are kept large and secondary details are dropped on
-- small screens so the core status remains readable on 360x360 displays.
-- A long press on this page asks the existing TTS controller to read the full
-- bounded in-memory snapshot aloud without persisting or logging its text.
-- A new non-empty progress snippet plays a bundled pre-rendered voice prompt
-- unless TTS or music is currently active or audio is unavailable.

local rt = require("chat.text")
local theme = require("chat.theme")
local common = require("core.common")
local refresh = require("assistant.coding_refresh")

local sfx_ok, sfx = pcall(require, "voice.sfx")
if not sfx_ok or type(sfx) ~= "table" then
    sfx = nil
end

local M = {}

M.id = "coding"
M.label = { zh = "开发", en = "Dev" }
M.cycle = true
M.SPEECH_NAME = "coding_status"
M.SPEECH_MAX_CHARS = 1600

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

local function monitor_label(renderer, snap)
    local zh = renderer.has_cjk
    local state = snap.enabled == false and "disabled"
        or (snap.monitor and snap.monitor.state or "disconnected")
    local label = (zh and MONITOR_ZH or MONITOR_EN)[state]
        or (zh and "离线" or "Offline")
    return state, label
end

local function monitor_chip_style(state, monitor)
    if state == "connected" then
        if monitor and monitor.stale then
            return P.accent, P.accent_soft
        end
        return P.good, P.good_soft
    elseif state == "starting" then
        return P.cool, P.cool_soft
    elseif state == "disabled" then
        return MUTED, P.card_active
    end
    return P.danger, P.card_active
end

local function meta_line(renderer, snap, age_ms)
    local monitor = snap.monitor or {}
    local zh = renderer.has_cjk
    local _, label = monitor_label(renderer, snap)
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

local function header_chips(renderer, snap, status)
    local zh = renderer.has_cjk
    local chips = {}
    if status.error_code then
        local detail = renderer:error_text(status.error_code)
        if detail == "" or detail == status.error_code then
            detail = status.error or (zh and "无法连接 Hub" or "Hub unreachable")
        end
        chips[#chips + 1] = { text = detail, color = P.danger, bg = P.card_active }
        return chips
    end
    local monitor = snap.monitor or {}
    local state, label = monitor_label(renderer, snap)
    local color, bg = monitor_chip_style(state, monitor)
    chips[#chips + 1] = { text = label, color = color, bg = bg }
    local age = age_text(renderer, refresh.age_ms())
    if age ~= "" and monitor.updated_at_ms and monitor.updated_at_ms > 0 then
        chips[#chips + 1] = { text = age, color = MUTED, bg = P.card_active }
    end
    if monitor.stale and monitor.state == "connected" then
        chips[#chips + 1] = { text = zh and "已过期" or "stale", color = P.accent, bg = P.accent_soft }
    end
    return #chips > 0 and chips or nil
end

local function short_target(value)
    local text = rt.single_line(type(value) == "string" and value or "")
    if text == "" then
        return ""
    end
    local name = text:match("([^/\\]+)[/\\]*$")
    return name or text
end

-- Draw one centered line made of differently sized/colored pieces. Flexible
-- pieces are truncated proportionally when the line exceeds the safe span.
local function draw_centered_pieces(renderer, y, height, pieces, pad)
    local ctx = renderer.ctx
    local left, span = renderer.span_at(y, height)
    local max_w = math.max(1, span - (pad or 0) * 2)
    local texts, fonts, widths = {}, {}, {}
    local total = 0
    for index, piece in ipairs(pieces) do
        local text = type(piece.text) == "string" and piece.text or ""
        local font = renderer:font(piece.size or 16)
        texts[index] = text
        fonts[index] = font
        widths[index] = theme.measure(ctx, text, font)
        total = total + widths[index]
    end
    if total > max_w then
        local fixed_w, flex_w = 0, 0
        for index, piece in ipairs(pieces) do
            if piece.flexible then
                flex_w = flex_w + widths[index]
            else
                fixed_w = fixed_w + widths[index]
            end
        end
        if flex_w > 0 then
            local avail_flex = math.max(0, max_w - fixed_w)
            for index, piece in ipairs(pieces) do
                if piece.flexible then
                    local target = math.max(1, math.floor(widths[index] * avail_flex / flex_w))
                    texts[index] = rt.fit_text(ctx, texts[index], target, fonts[index])
                    widths[index] = theme.measure(ctx, texts[index], fonts[index])
                end
            end
        end
        total = 0
        for index = 1, #pieces do
            total = total + widths[index]
        end
        if total > max_w then
            local used = 0
            local scale = max_w / total
            for index = 1, #pieces do
                local target = index == #pieces
                    and math.max(1, max_w - used)
                    or math.max(1, math.floor(widths[index] * scale))
                texts[index] = rt.fit_text(ctx, texts[index], target, fonts[index])
                widths[index] = theme.measure(ctx, texts[index], fonts[index])
                used = used + widths[index]
            end
            total = 0
            for index = 1, #pieces do
                total = total + widths[index]
            end
        end
    end
    local x = left + (span - total) / 2
    local cy = y + height / 2
    ctx.textAlign = "left"
    ctx.textBaseline = "middle"
    for index = 1, #pieces do
        if texts[index] ~= "" then
            ctx.font = fonts[index]
            ctx.fillStyle = pieces[index].color or INK
            ctx:fillText(texts[index], round(x), round(cy))
            x = x + widths[index]
        end
    end
end

local function draw_coding_content(renderer, state, snap)
    local L = state.layout
    local ctx = renderer.ctx
    local zh = renderer.has_cjk
    local body_top, body_bottom = L.text_top, L.text_bottom
    local body_h = body_bottom - body_top
    if body_h < 12 then
        return
    end
    local compact = renderer.compact
    local panel_inset = compact and 2 or clamp(round(L.body_size * 0.12), 2, 5)
    local pad_x = compact
        and clamp(round(L.body_size * 0.28), 4, 9)
        or clamp(round(L.body_size * 0.3), 6, 10)
    local pad_v = compact and 2 or clamp(round(body_h * 0.03), 3, 6)
    local inner_top = body_top + pad_v
    local inner_bottom = body_bottom - pad_v
    if inner_bottom - inner_top < 8 then
        return
    end
    theme.draw_panel(renderer, body_top, body_bottom, panel_inset, P.card_soft, 8)

    local big_size = compact
        and clamp(round(L.body_size * 1.0), 12, 18)
        or clamp(round(L.body_size * 1.1), 26, 38)
    local normal_size = compact
        and clamp(round(L.body_size * 0.78), 10, 14)
        or clamp(round(L.body_size * 0.82), 22, 28)
    local small_size = compact
        and clamp(round(L.body_size * 0.68), 9, 13)
        or clamp(round(L.body_size * 0.72), 20, 24)
    local gap = compact and 1 or clamp(round(L.body_size * 0.1), 2, 4)
    local pad = panel_inset + pad_x

    local y = inner_top
    local function draw_line(pieces, height)
        if y + height > inner_bottom then
            return false
        end
        draw_centered_pieces(renderer, y, height, pieces, pad)
        y = y + height
        return true
    end

    local session = snap.session or {}
    local status = session.status or "no_activity"
    local hero = {
        { text = status_text(renderer, session), size = big_size,
            color = status_color(status), flexible = false },
    }
    local mode = session.agent or ""
    if mode ~= "" then
        hero[#hero + 1] = { text = " · ", size = normal_size, color = MUTED }
        hero[#hero + 1] = {
            text = (zh and "模式 " or "Mode ") .. mode,
            size = normal_size, color = P.cool, flexible = false,
        }
    end
    if (session.title or "") ~= "" then
        hero[#hero + 1] = { text = " · ", size = normal_size, color = MUTED }
        hero[#hero + 1] = { text = session.title, size = normal_size,
            color = INK, flexible = true }
    end
    draw_line(hero, big_size + gap)

    if snap.project then
        local project = snap.project
        local pieces = {}
        local branch = project.branch or ""
        if branch ~= "" then
            pieces[#pieces + 1] = {
                text = (zh and "分支 " or "Branch ") .. branch,
                size = normal_size, color = INK, flexible = true,
            }
        end
        local changed = project.changed_files or 0
        if changed > 0 then
            local separator = #pieces > 0 and " · " or ""
            pieces[#pieces + 1] = {
                text = separator .. string.format(zh and "%d 文件" or "%d files", changed),
                size = normal_size, color = P.soft_ink, flexible = true,
            }
            pieces[#pieces + 1] = {
                text = string.format(" +%d", project.additions or 0),
                size = normal_size, color = P.good, flexible = false,
            }
            pieces[#pieces + 1] = {
                text = string.format(" -%d", project.deletions or 0),
                size = normal_size, color = P.danger, flexible = false,
            }
        else
            local separator = #pieces > 0 and " · " or ""
            pieces[#pieces + 1] = {
                text = separator .. (zh and "无改动" or "No changes"),
                size = normal_size, color = MUTED, flexible = true,
            }
        end
        if #pieces > 0 then
            draw_line(pieces, normal_size + gap)
        end
    end

    local tool_name = session.current_tool or ""
    if tool_name == "" then
        draw_line({
            { text = zh and "暂无工具活动" or "No tool activity",
                size = normal_size, color = MUTED, flexible = true },
        }, normal_size + gap)
    else
        local pieces = {}
        local label = (zh and "工具 " or "Tool ") .. tool_name
        local tool_status = session.current_tool_status or ""
        if tool_status ~= "" then
            label = label .. " · " .. ((zh and TOOL_ZH or TOOL_EN)[tool_status] or tool_status)
        end
        pieces[#pieces + 1] = {
            text = label, size = normal_size, color = P.soft_ink, flexible = true,
        }
        local target = short_target(session.current_file or "")
        if target ~= "" then
            pieces[#pieces + 1] = {
                text = " · " .. target, size = normal_size, color = INK, flexible = true,
            }
        end
        draw_line(pieces, normal_size + gap)
    end

    if snap.permission and snap.permission.pending then
        local pieces = {}
        local label = (zh and "待确认权限 " or "Permission ")
            .. tostring(snap.permission.count or 0)
        pieces[#pieces + 1] = {
            text = label, size = normal_size, color = P.accent, flexible = false,
        }
        if snap.permission.action ~= "" then
            pieces[#pieces + 1] = {
                text = " · " .. snap.permission.action,
                size = normal_size, color = P.accent, flexible = true,
            }
        end
        local resource = ""
        if #(snap.permission.resources or {}) > 0 then
            resource = table.concat(snap.permission.resources, " ")
        elseif (snap.permission.message or "") ~= "" then
            resource = snap.permission.message
        end
        if resource ~= "" then
            pieces[#pieces + 1] = {
                text = " · " .. resource,
                size = normal_size, color = P.accent, flexible = true,
            }
        end
        draw_line(pieces, normal_size + gap)
    end

    local progress = session.progress or ""
    local user_input = session.user_input or ""
    local remaining = inner_bottom - y
    local line_h = small_size + gap
    local max_lines = math.floor(remaining / math.max(1, line_h))
    if max_lines < 1 then
        return
    end
    max_lines = math.min(max_lines, compact and 1 or 3)
    local summary = progress
    local label = zh and "进展 " or "Progress "
    if summary == "" then
        summary = user_input
        label = zh and "输入 " or "Input "
    end
    if summary == "" then
        draw_line({
            { text = zh and "暂无进展摘要" or "No progress summary",
                size = small_size, color = MUTED, flexible = true },
        }, line_h)
        return
    end
    local label_font = renderer:font(small_size)
    local label_w = theme.measure(ctx, label, label_font)
    local full_widths = {}
    local row_widths = {}
    for index = 1, max_lines do
        local row_y = y + (index - 1) * line_h
        local _, span = renderer.span_at(row_y, line_h)
        local width = math.max(1, span - pad * 2)
        full_widths[index] = width
        row_widths[index] = width
    end
    row_widths[1] = math.max(1, full_widths[1] - label_w)
    local small_font = renderer:font(small_size)
    local wrapped = rt.wrap_lines(summary, ctx, small_font, row_widths, max_lines)
    local shown = math.min(#wrapped, max_lines)
    for index = 1, shown do
        local line = wrapped[index]
        if index == shown and #wrapped > shown then
            line = line .. "…"
        end
        local row_y = y + (index - 1) * line_h
        if index == 1 then
            draw_line({
                { text = label, size = small_size, color = MUTED, flexible = false },
                { text = line, size = small_size, color = P.soft_ink, flexible = true },
            }, line_h)
        else
            draw_line({
                { text = line, size = small_size, color = P.soft_ink, flexible = true },
            }, line_h)
        end
    end
end

local FILE_STATUS_ZH = {
    modified = "已修改",
    added = "已新增",
    deleted = "已删除",
    renamed = "已重命名",
    untracked = "未跟踪",
}

local function speech_clean(value)
    return common.trim(rt.single_line(type(value) == "string" and value or ""))
end

local function speech_target(value, max_chars)
    local text = short_target(value)
    if text == "" then
        return ""
    end
    if common.utf8_char_count(text) > max_chars then
        text = common.utf8_prefix_chars(text, max_chars - 1) .. "…"
    end
    return text
end

local SENTENCE_ENDINGS = {
    ["."] = true, ["!"] = true, ["?"] = true, [";"] = true,
    ["。"] = true, ["！"] = true, ["？"] = true, ["；"] = true,
}

local function strip_sentence_end(text)
    while text ~= "" do
        local index = #text
        while index > 1 do
            local byte = text:byte(index) or 0
            if byte < 0x80 or byte >= 0xC0 then
                break
            end
            index = index - 1
        end
        if not SENTENCE_ENDINGS[text:sub(index)] then
            break
        end
        text = common.trim(text:sub(1, index - 1))
    end
    return text
end

local function add_sentence(parts, value, zh)
    local text = strip_sentence_end(speech_clean(value))
    if text == "" then
        return
    end
    parts[#parts + 1] = text .. (zh and "。" or ". ")
end

local function build_speech_text(renderer, snap, status)
    local zh = renderer.has_cjk
    local parts = {}
    local function add(value)
        add_sentence(parts, value, zh)
    end

    if not snap then
        if status.state == "unconfigured" then
            add(zh and "开发监控未配置服务地址，请检查语音服务配置"
                or "Dev monitor has no service address; check the TTS configuration")
        elseif status.state == "error" then
            local detail = renderer:error_text(status.error_code)
            if detail == "" or detail == status.error_code then
                detail = status.error or (zh and "无法连接 Hub" or "Hub unreachable")
            end
            add(zh and "无法获取开发状态" or "Cannot fetch dev status")
            add(detail)
        else
            add(zh and "正在获取开发状态" or "Fetching dev status")
        end
        return common.trim(table.concat(parts))
    end

    if snap.enabled == false then
        add(zh and "开发监控未启用，请在 Hub 管理台开启"
            or "Dev monitor is disabled; enable it in the Hub console")
        return common.trim(table.concat(parts))
    end

    local monitor = snap.monitor or {}
    if status.error_code then
        local detail = renderer:error_text(status.error_code)
        if detail == "" or detail == status.error_code then
            detail = status.error or (zh and "无法连接 Hub" or "Hub unreachable")
        end
        add(zh and "开发监控连接失败，当前显示上次数据"
            or "Dev monitor connection failed; showing the last snapshot")
        add(detail)
    else
        local state, label = monitor_label(renderer, snap)
        if state == "connected" then
            if monitor.stale then
                add(zh and "开发监控数据已过期" or "Dev monitor data is stale")
            end
        else
            local line = (zh and "开发监控" or "Dev monitor: ") .. label
            if (monitor.last_error or "") ~= "" then
                line = line .. (zh and "，" or ": ") .. monitor.last_error
            end
            add(line)
        end
    end

    local project = snap.project or {}
    local project_parts = {}
    if (project.name or "") ~= "" then
        project_parts[#project_parts + 1] = (zh and "项目 " or "Project ") .. project.name
    end
    if (project.branch or "") ~= "" then
        project_parts[#project_parts + 1] = (zh and "分支 " or "branch ") .. project.branch
    end
    if #project_parts > 0 then
        add(table.concat(project_parts, zh and "，" or ", "))
    end

    local session = snap.session or {}
    local session_line = (zh and "会话状态 " or "Session status: ")
        .. status_text(renderer, session)
    if (session.title or "") ~= "" then
        session_line = session_line .. (zh and "，标题 " or ", title: ") .. session.title
    end
    if (session.agent or "") ~= "" then
        session_line = session_line .. (zh and "，工作模式 " or ", mode: ") .. session.agent
    end
    if (session.model or "") ~= "" then
        session_line = session_line .. (zh and "，模型 " or ", model: ") .. session.model
    end
    add(session_line)

    local permission = snap.permission or {}
    if permission.pending then
        local line = zh
            and ("待确认权限 " .. tostring(permission.count or 0) .. " 项")
            or ("Pending permissions: " .. tostring(permission.count or 0))
        if (permission.action or "") ~= "" then
            line = line .. (zh and "，操作 " or ", action ") .. permission.action
        end
        local resources = permission.resources or {}
        local resource_parts = {}
        for _, item in ipairs(resources) do
            local value = speech_target(item, 40)
            if value ~= "" then
                resource_parts[#resource_parts + 1] = value
            end
        end
        if #resource_parts > 0 then
            line = line .. (zh and "，资源 " or ", resources: ")
                .. table.concat(resource_parts, zh and "、" or "; ")
        end
        if (permission.message or "") ~= "" then
            line = line .. (zh and "，提示 " or ", message: ") .. permission.message
        end
        add(line)
    end

    if (session.progress or "") ~= "" then
        add((zh and "进展 " or "Progress: ") .. session.progress)
    elseif (session.user_input or "") ~= "" then
        add((zh and "输入 " or "Input: ") .. session.user_input)
    end

    if (session.current_tool or "") ~= "" then
        local line = (zh and "当前工具 " or "Current tool: ") .. session.current_tool
        local tool_status = session.current_tool_status or ""
        if tool_status ~= "" then
            line = line .. (zh and "，" or ", ")
                .. ((zh and TOOL_ZH or TOOL_EN)[tool_status] or tool_status)
        end
        local target = speech_target(session.current_file, 40)
        if target ~= "" then
            line = line .. (zh and "，目标 " or ", target ") .. target
        end
        add(line)
    end

    local changed = project.changed_files or 0
    if changed > 0 then
        local additions = project.additions or 0
        local deletions = project.deletions or 0
        if zh then
            add(string.format("项目改动 %d 个文件，新增 %d 行，删除 %d 行",
                changed, additions, deletions))
        else
            add(string.format("Project changes: %d files, %d additions, %d deletions",
                changed, additions, deletions))
        end
        local file_parts = {}
        for _, item in ipairs(project.files or {}) do
            local name = speech_target(item.file, 40)
            if name ~= "" then
                local entry = name
                local file_status = item.status or ""
                if zh then
                    file_status = FILE_STATUS_ZH[file_status] or file_status
                end
                if file_status ~= "" then
                    entry = entry .. (zh and "，" or ", ") .. file_status
                end
                if zh then
                    entry = entry .. string.format("，新增 %d，删除 %d",
                        item.additions or 0, item.deletions or 0)
                else
                    entry = entry .. string.format(", +%d -%d",
                        item.additions or 0, item.deletions or 0)
                end
                file_parts[#file_parts + 1] = entry
            end
        end
        if #file_parts > 0 then
            add((zh and "改动文件 " or "Changed files: ")
                .. table.concat(file_parts, zh and "；" or "; "))
        end
    else
        add(zh and "项目无改动" or "No project changes")
    end

    local tool_parts = {}
    for _, item in ipairs(session.tools or {}) do
        local name = speech_clean(item.name)
        if name ~= "" then
            local entry = name
            local tool_status = item.status or ""
            if tool_status ~= "" then
                entry = entry .. (zh and "，" or ", ")
                    .. ((zh and TOOL_ZH or TOOL_EN)[tool_status] or tool_status)
            end
            local target = speech_target(item.target, 40)
            if target ~= "" then
                entry = entry .. (zh and "，目标 " or ", target ") .. target
            end
            tool_parts[#tool_parts + 1] = entry
        end
    end
    if #tool_parts > 0 then
        add((zh and "最近工具 " or "Recent tools: ")
            .. table.concat(tool_parts, zh and "；" or "; "))
    end

    local extra = {}
    if monitor.state == "connected" and not monitor.stale and not status.error_code then
        extra[#extra + 1] = zh and "开发监控在线" or "Dev monitor online"
    end
    if (monitor.opencode_version or "") ~= "" then
        extra[#extra + 1] = (zh and "OpenCode 版本 " or "OpenCode version ")
            .. monitor.opencode_version
    end
    if monitor.updated_at_ms and monitor.updated_at_ms > 0 then
        local age = age_text(renderer, refresh.age_ms())
        if age ~= "" then
            extra[#extra + 1] = (zh and "更新于 " or "Updated ") .. age
        end
    end
    if (monitor.last_error or "") ~= "" and not status.error_code
            and monitor.state == "connected" then
        extra[#extra + 1] = (zh and "最近错误 " or "Last error: ") .. monitor.last_error
    end
    if #extra > 0 then
        add(table.concat(extra, zh and "，" or ", "))
    end
    return common.trim(table.concat(parts))
end

function M.new(env)
    local self = setmetatable({}, { __index = M })
    self.closed = false
    self.active = env ~= nil and env.initial_page == "coding"
    self.sound_allowed = type(env) == "table" and env.sound_allowed or nil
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
    local changed = refresh.poll()
    local alert = refresh.take_progress_alert()
    if alert and self.active and sfx and type(sfx.play) == "function" then
        local allowed = true
        if type(self.sound_allowed) == "function" then
            local ok, value = pcall(self.sound_allowed)
            allowed = ok and value == true
        end
        if allowed then
            pcall(sfx.play)
        end
    end
    return changed
end

function M:status()
    return refresh.status()
end

function M:speech_text(renderer)
    if self.closed then
        return nil
    end
    local text = build_speech_text(renderer, refresh.snapshot(), refresh.status())
    if text == "" then
        return nil
    end
    return text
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
    local chips = nil
    if snap then
        local name = snap.project and snap.project.name or ""
        meta1 = name
        if meta1 == "" then
            meta1 = zh and "OpenCode 开发监控" or "OpenCode monitor"
        end
        chips = header_chips(renderer, snap, status)
        if not chips then
            meta2 = meta_line(renderer, snap, refresh.age_ms())
        end
    elseif status.state == "error" then
        meta2 = renderer:error_text(status.error_code)
        if meta2 == "" or meta2 == status.error_code then
            meta2 = zh and "连接失败" or "Connection failed"
        end
    elseif status.state == "unconfigured" then
        meta2 = zh and "未配置服务地址" or "Service not set"
    end
    renderer:begin_page(state, title, meta1, meta2,
        chips and { panel = false, meta2_chips = chips } or { panel = false })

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
