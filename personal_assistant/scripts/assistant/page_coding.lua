-- Dev / coding monitor page for personal-assistant.
--
-- Shows the read-only OpenCode development overview collected by the Hub:
-- session status and title, latest progress snippet, project branch and
-- changed-file stats, current/recent tool and file, pending permission, plus
-- connection and staleness state. Data lives in page/module memory only and
-- refreshes about every 2.5 seconds for the lifetime of the assistant app so
-- progress updates can auto-focus this page from any other page or the
-- screensaver.
--
-- Every line is horizontally centered inside the current circular/rectangular
-- safe span. Font sizes are kept large and secondary details are dropped on
-- small screens so the core status remains readable on 360x360 displays.
-- A long press on this page asks the existing TTS controller to read the full
-- bounded in-memory snapshot aloud without persisting or logging its text.
-- A new non-empty progress snippet plays a bundled pre-rendered voice prompt
-- unless TTS or music is currently active or audio is unavailable. The summary
-- line shows progress text in green and user input in blue, without a text
-- prefix label.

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
    local summary_color = P.good
    if summary == "" then
        summary = user_input
        summary_color = P.cool
    end
    if summary == "" then
        draw_line({
            { text = zh and "暂无进展摘要" or "No progress summary",
                size = small_size, color = MUTED, flexible = true },
        }, line_h)
        return
    end
    local row_widths = {}
    for index = 1, max_lines do
        local row_y = y + (index - 1) * line_h
        local _, span = renderer.span_at(row_y, line_h)
        row_widths[index] = math.max(1, span - pad * 2)
    end
    local small_font = renderer:font(small_size)
    local wrapped = rt.wrap_lines(summary, ctx, small_font, row_widths, max_lines)
    local shown = math.min(#wrapped, max_lines)
    for index = 1, shown do
        local line = wrapped[index]
        if index == shown and #wrapped > shown then
            line = line .. "…"
        end
        draw_line({
            { text = line, size = small_size, color = summary_color, flexible = true },
        }, line_h)
    end
end

local function project_list_layout(count, L)
    local body_size = type(L) == "table" and (L.body_size or 30) or 30
    local title_size = clamp(round(body_size * 0.62), 12, 22)
    local meta_size = clamp(round(body_size * 0.48), 10, 15)
    local line_gap = clamp(round(meta_size * 0.2), 1, 3)
    local pad_v = clamp(round(meta_size * 0.42), 3, 6)
    local row_h = clamp(title_size + meta_size + line_gap + pad_v * 2, 32, 68)
    local row_gap = clamp(round(meta_size * 0.42), 2, 6)
    local available = 1
    if type(L) == "table" and type(L.text_top) == "number"
            and type(L.text_bottom) == "number" then
        available = math.max(1, L.text_bottom - L.text_top)
    end
    local per_page = math.floor((available + row_gap) / (row_h + row_gap))
    if per_page < 1 then
        per_page = 1
    end
    local pages = math.max(1, math.ceil(count / per_page))
    return pages, per_page, row_h, row_gap, title_size, meta_size, line_gap, pad_v
end

local function project_name(item)
    local name = type(item.name) == "string" and item.name or ""
    if name == "" and type(item.project) == "table" then
        name = item.project.name or ""
    end
    return name
end

local function draw_project_list(renderer, state, page, hitboxes)
    local L = state.layout
    local ctx = renderer.ctx
    local zh = renderer.has_cjk
    local projects = refresh.projects() or {}
    local pages, per_page, row_h, row_gap, title_size, meta_size, line_gap, pad_v =
        project_list_layout(#projects, L)
    local page_index = clamp(math.floor(tonumber(page.list_page) or 1), 1, pages)
    page.list_page = page_index
    local selected_id = refresh.selected_id()

    local meta1 = string.format(zh and "正在监控 %d 个项目" or "%d monitored",
        #projects)
    local meta2 = pages > 1 and string.format("%d/%d", page_index, pages)
        or (zh and "点击标题返回" or "Tap title to return")
    renderer:begin_page(state, renderer:label("coding"), meta1, meta2, { panel = false })
    hitboxes[#hitboxes + 1] = {
        kind = "header",
        x = 0, y = 0,
        w = renderer.width, h = L.header_hit_bottom,
    }

    if #projects == 0 then
        renderer:draw_message(state,
            zh and "暂无监控项目" or "No monitored projects",
            zh and "请在 Hub 管理台添加" or "Add one in the Hub console")
        return
    end

    local first = (page_index - 1) * per_page + 1
    local last = math.min(#projects, first + per_page - 1)
    local title_font = renderer:font(title_size)
    local meta_font = renderer:font(meta_size)
    for index = first, last do
        local item = projects[index]
        local row = index - first
        local top = L.text_top + row * (row_h + row_gap)
        local left, span = renderer.span_at(top, row_h)
        local inset = clamp(round(L.text_pad * 0.22), 2, 5)
        local card_x = left + inset
        local card_w = math.max(1, span - inset * 2)
        local selected = item.id == selected_id
        theme.fill_rounded(ctx, round(card_x), round(top), round(card_w), round(row_h),
            clamp(round(row_h * 0.22), 5, 10), selected and P.card_active or P.card)

        local pad_x = clamp(round(L.text_pad * 0.75), 6, 12)
        local max_w = math.max(1, math.floor(card_w - pad_x * 2))
        local monitor_state = item.monitor and item.monitor.state or "disconnected"
        local title_color = INK
        if monitor_state == "starting" then
            title_color = P.cool
        elseif monitor_state == "disabled" then
            title_color = MUTED
        elseif monitor_state ~= "connected" then
            title_color = P.danger
        end
        local name = project_name(item)
        local title_text = rt.fit_text(ctx, name, max_w, title_font)
        local session = item.session or {}
        local summary = session.progress or ""
        local summary_color = P.good
        if summary == "" then
            summary = session.user_input or ""
            summary_color = P.cool
        end
        if summary == "" then
            summary = zh and "暂无进展摘要" or "No progress summary"
            summary_color = MUTED
        end
        local summary_text = rt.fit_text(ctx, summary, max_w, meta_font)

        local block_h = title_size + line_gap + meta_size
        local text_top = top + math.max(0, (row_h - block_h) / 2)
        ctx.textAlign = "left"
        ctx.textBaseline = "middle"
        ctx.font = title_font
        ctx.fillStyle = title_color
        ctx:fillText(title_text, round(card_x + pad_x),
            round(text_top + title_size / 2))
        ctx.font = meta_font
        ctx.fillStyle = summary_color
        ctx:fillText(summary_text, round(card_x + pad_x),
            round(text_top + title_size + line_gap + meta_size / 2))
        hitboxes[#hitboxes + 1] = {
            kind = "project",
            id = item.id,
            x = card_x,
            y = top,
            w = card_w,
            h = row_h,
        }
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
    self.view = "detail"
    self.list_page = 1
    self.layout = nil
    self.hitboxes = {}
    self.focus_request = false
    refresh.set_active(true)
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
    self.view = "detail"
    self.list_page = 1
    self.hitboxes = {}
    self.focus_request = false
    refresh.set_active(true)
end

function M:on_leave()
    self.active = false
    self.hitboxes = {}
end

function M:poll()
    if self.closed then
        return false
    end
    local changed = refresh.poll()
    local alert = refresh.take_progress_alert()
    if alert then
        self.view = "detail"
        self.list_page = 1
        self.hitboxes = {}
        self.focus_request = true
        if self.active then
            changed = true
        end
    end
    if not self.active then
        return false
    end
    return changed
end

function M:take_focus_request()
    if self.closed or not self.focus_request then
        return nil
    end
    self.focus_request = false
    return self.id or "coding"
end

function M:play_progress_alert()
    if self.closed or not sfx or type(sfx.play) ~= "function" then
        return
    end
    local allowed = true
    if type(self.sound_allowed) == "function" then
        local ok, value = pcall(self.sound_allowed)
        allowed = ok and value == true
    end
    if allowed then
        pcall(sfx.play)
    end
end

function M:status()
    return refresh.status()
end

function M:on_tap(x, y)
    if self.closed then
        return false
    end
    local chosen = nil
    for _, box in ipairs(self.hitboxes or {}) do
        if x >= box.x and x <= box.x + box.w
                and y >= box.y and y <= box.y + box.h then
            chosen = box
            break
        end
    end
    if not chosen then
        return false
    end
    if chosen.kind == "header" then
        if self.view == "detail" then
            if #(refresh.projects() or {}) == 0 then
                return false
            end
            self.view = "list"
            self.list_page = 1
            self.hitboxes = {}
            return true
        end
        self.view = "detail"
        self.hitboxes = {}
        return true
    elseif chosen.kind == "project" then
        local changed = refresh.select_project(chosen.id)
        self.view = "detail"
        self.hitboxes = {}
        return true
    end
    return false
end

function M:page_count(renderer, state)
    if self.view ~= "list" or type(state) ~= "table"
            or type(state.layout) ~= "table" then
        return 1
    end
    local pages = project_list_layout(#(refresh.projects() or {}), state.layout)
    return pages
end

function M:turn_page(delta, renderer, state)
    if self.view ~= "list" or type(state) ~= "table"
            or type(state.layout) ~= "table" then
        return false
    end
    local pages = project_list_layout(#(refresh.projects() or {}), state.layout)
    local target = (self.list_page or 1) + delta
    if target < 1 or target > pages or target == self.list_page then
        return false
    end
    self.list_page = target
    self.hitboxes = {}
    return true
end

local function build_list_speech_text(renderer, page)
    local zh = renderer.has_cjk
    local projects = refresh.projects() or {}
    local parts = {}
    if #projects == 0 then
        return zh and "暂无监控项目。" or "No monitored projects."
    end
    local pages, per_page = 1, math.max(1, #projects)
    if type(page.layout) == "table" then
        pages, per_page = project_list_layout(#projects, page.layout)
    end
    local page_index = clamp(math.floor(tonumber(page.list_page) or 1), 1, pages)
    local first = (page_index - 1) * per_page + 1
    local last = math.min(#projects, first + per_page - 1)
    local header = zh
        and string.format("正在监控 %d 个项目", #projects)
        or string.format("%d monitored projects", #projects)
    if pages > 1 then
        header = header .. (zh
            and string.format("，第 %d 页，共 %d 页", page_index, pages)
            or string.format(", page %d of %d", page_index, pages))
    end
    parts[#parts + 1] = header .. (zh and "。" or ". ")
    for index = first, last do
        local item = projects[index]
        local name = project_name(item)
        if name == "" then
            name = zh and "未命名项目" or "Unnamed project"
        end
        local _, monitor_label_text = monitor_label(renderer, { monitor = item.monitor })
        local session = item.session or {}
        local line = name
        if zh then
            line = line .. "，" .. monitor_label_text
            if (session.title or "") ~= "" then
                line = line .. "，标题 " .. session.title
            end
            line = line .. "，会话状态 " .. status_text(renderer, session)
            if (session.progress or "") ~= "" then
                line = line .. "，进展 " .. session.progress
            elseif (session.user_input or "") ~= "" then
                line = line .. "，输入 " .. session.user_input
            else
                line = line .. "，暂无进展摘要"
            end
        else
            line = line .. ", " .. monitor_label_text
            if (session.title or "") ~= "" then
                line = line .. ", title: " .. session.title
            end
            line = line .. ", session status: " .. status_text(renderer, session)
            if (session.progress or "") ~= "" then
                line = line .. ", progress: " .. session.progress
            elseif (session.user_input or "") ~= "" then
                line = line .. ", input: " .. session.user_input
            else
                line = line .. ", no progress summary"
            end
        end
        add_sentence(parts, line, zh)
    end
    return common.trim(table.concat(parts))
end

function M:speech_text(renderer)
    if self.closed then
        return nil
    end
    local text
    if self.view == "list" then
        text = build_list_speech_text(renderer, self)
    else
        text = build_speech_text(renderer, refresh.snapshot(), refresh.status())
    end
    if text == "" then
        return nil
    end
    return text
end

function M:close()
    self.closed = true
    self.hitboxes = {}
    refresh.close()
end

function M:draw(renderer, state)
    self.layout = state.layout
    self.hitboxes = {}
    local hitboxes = self.hitboxes
    local snap = refresh.snapshot()
    local status = refresh.status()
    local zh = renderer.has_cjk
    local title = renderer:label("coding")
    if self.view == "list" then
        draw_project_list(renderer, state, self, hitboxes)
        renderer:draw_footer(state, string.format("%d/%d · %s",
            renderer:cycle_index("coding"), renderer:cycle_count(),
            renderer:menu_hint(state)))
        renderer.screen:endFrame()
        return
    end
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
    if #(refresh.projects() or {}) > 0 then
        hitboxes[#hitboxes + 1] = {
            kind = "header",
            x = 0, y = 0,
            w = renderer.width, h = state.layout.header_hit_bottom,
        }
    end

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
