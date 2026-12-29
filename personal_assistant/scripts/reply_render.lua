-- Presentation rules and canvas drawing for the personal assistant.
--
-- This module owns labels, metadata lines, thinking/TTS display priority,
-- screensaver lines and all drawing. Input handling, storage, polling and TTS
-- playback stay in main.lua.

local time = require("time")
local rt = require("reply_text")
local theme = require("reply_theme")

local M = {}

M.EMPTY_ZH = "还没有回复\n\n在 IM 中与 Agent 对话后，\n最新一条回复会显示在这里"
M.EMPTY_EN = "No replies yet\n\nChat with the Agent in IM;\nthe latest reply appears here"
M.TITLE_ZH = "最新回复"
M.TITLE_EN = "LATEST REPLY"

local P = theme.P
local BG = P.bg
local INK = P.ink
local MUTED = P.muted
local ACCENT = P.accent
local LOW_BATTERY = P.danger
local DIVIDER = P.divider

local FOOTER_TEXT_OPTICAL_SHIFT_RATIO = 0.14
local BATTERY_LOW_PERCENT = 20
local REPLY_TIME_VALID_AFTER = 1704067200 -- 2024-01-01 UTC

local function round(value)
    return math.floor(value + 0.5)
end

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

function M.tts_busy(status)
    if type(status) ~= "table" then
        return false
    end
    local state = status.state
    return state == "playing" or state == "synthesizing"
        or state == "waiting" or state == "retry_wait"
        or (state == "idle" and status.queued)
end

function M.thinking_view(thinking_active, tts_status)
    return thinking_active and not M.tts_busy(tts_status)
end

local Renderer = {}
Renderer.__index = Renderer

function M.new(env)
    local self = setmetatable({}, Renderer)
    self.screen = env.screen
    self.ctx = env.ctx
    self.width = env.width
    self.height = env.height
    self.short_side = env.short_side
    self.family = env.family
    self.has_cjk = env.has_cjk
    self.title = env.title
    self.span_at = env.span_at
    self.compact = env.short_side < 200
    self.is_circle = env.is_circle == true
    return self
end

function Renderer:tts_state_label(status, thinking_active)
    local thinking = thinking_active and (self.has_cjk and "思考中" or "Thinking") or nil
    if type(status) ~= "table" then
        return thinking
    end
    local state = status.state
    if state == "playing" then
        return self.has_cjk and "播放中" or "Playing"
    elseif state == "synthesizing" then
        if status.resolving then
            return self.has_cjk and "策略中" or "Resolving"
        end
        return self.has_cjk and "合成中" or "Synth"
    elseif state == "waiting" then
        return self.has_cjk and "等待中" or "Waiting"
    elseif state == "retry_wait" then
        local seconds = math.ceil((tonumber(status.retry_in_ms) or 0) / 1000)
        if seconds < 0 then
            seconds = 0
        end
        return self.has_cjk and string.format("重试%ds", seconds)
            or string.format("Retry %ds", seconds)
    elseif state == "error" then
        if thinking then
            return thinking
        end
        return self.has_cjk and "语音错误" or "TTS error"
    elseif state == "idle" then
        if status.queued then
            return self.has_cjk and "排队中" or "Queued"
        end
        if thinking then
            return thinking
        end
        return self.has_cjk and "空闲" or "Idle"
    end
    if thinking then
        return thinking
    end
    return tostring(state)
end

function Renderer:server_label(server)
    if server == "online" then
        return self.has_cjk and "服务在线" or "Server on"
    elseif server == "offline" then
        return self.has_cjk and "服务离线" or "Server off"
    elseif server == "error" then
        return self.has_cjk and "服务异常" or "Server error"
    end
    return self.has_cjk and "服务未知" or "Server ?"
end

function Renderer:wifi_label(wifi_state)
    if wifi_state == "connected" then
        return self.has_cjk and "Wi-Fi 已连接" or "Wi-Fi on"
    elseif wifi_state == "disconnected" then
        return self.has_cjk and "Wi-Fi 未连接" or "Wi-Fi off"
    elseif wifi_state == "off" then
        return self.has_cjk and "Wi-Fi 已关闭" or "Wi-Fi off"
    elseif wifi_state == "unavailable" then
        return self.has_cjk and "Wi-Fi 不可用" or "Wi-Fi n/a"
    end
    return self.has_cjk and "Wi-Fi 未知" or "Wi-Fi ?"
end

local function format_reply_time(epoch)
    if type(epoch) ~= "number" or epoch ~= epoch or epoch < REPLY_TIME_VALID_AFTER then
        return nil
    end
    local seconds = math.floor(epoch)
    local ok, text = pcall(os.date, "%H:%M", seconds)
    if not ok or type(text) ~= "string" then
        return nil
    end
    local ok_reply, reply_date = pcall(os.date, "*t", seconds)
    local ok_now, now_date = pcall(os.date, "*t")
    if ok_reply and ok_now and type(reply_date) == "table" and type(now_date) == "table"
            and (reply_date.year ~= now_date.year or reply_date.yday ~= now_date.yday) then
        local ok_full, full = pcall(os.date, "%m-%d %H:%M", seconds)
        if ok_full and type(full) == "string" then
            return full
        end
    end
    return text
end

function Renderer:build_meta_lines(state, width1, width2, font)
    local prefix_parts = {}
    if not M.thinking_view(state.thinking_active, state.tts_status) then
        local time_text = format_reply_time(state.reply_time_epoch)
        if time_text then
            prefix_parts[#prefix_parts + 1] = time_text
        end
        local history_index, history_count = state.history_index, state.history_count
        if history_count > 1 and history_index > 0 then
            prefix_parts[#prefix_parts + 1] = string.format("%d/%d", history_index, history_count)
        end
        if state.label ~= "" then
            prefix_parts[#prefix_parts + 1] = rt.single_line(state.label)
        end
    end
    local suffix_parts = {}
    if type(state.tts_status) == "table" then
        local state_text = self:tts_state_label(state.tts_status, state.thinking_active)
        if state_text and state_text ~= "" then
            suffix_parts[#suffix_parts + 1] = state_text
        end
        suffix_parts[#suffix_parts + 1] = self:server_label(state.tts_status.server)
    else
        local state_text = self:tts_state_label(state.tts_status, state.thinking_active)
        if state_text then
            suffix_parts[#suffix_parts + 1] = state_text
        end
        suffix_parts[#suffix_parts + 1] = self.has_cjk and "语音不可用" or "TTS n/a"
    end
    suffix_parts[#suffix_parts + 1] = self:wifi_label(state.wifi_state)
    local separator = self.compact and "·" or " · "
    local prefix = table.concat(prefix_parts, separator)
    local suffix = table.concat(suffix_parts, separator)
    return rt.fit_text(self.ctx, prefix, width1, font), rt.fit_text(self.ctx, suffix, width2, font)
end

function Renderer:screensaver_lines(state)
    local lines = {}
    if state.wifi_state == "connected" then
        local line = self.has_cjk and "Wi-Fi 已连接" or "Wi-Fi connected"
        if state.wifi_ssid and state.wifi_ssid ~= "" then
            line = line .. " · " .. state.wifi_ssid
        end
        if state.wifi_ip and state.wifi_ip ~= "" then
            line = line .. " · " .. state.wifi_ip
        end
        lines[#lines + 1] = line
    elseif state.wifi_state == "disconnected" then
        lines[#lines + 1] = self.has_cjk and "Wi-Fi 未连接" or "Wi-Fi disconnected"
    elseif state.wifi_state == "off" then
        lines[#lines + 1] = self.has_cjk and "Wi-Fi 已关闭" or "Wi-Fi off"
    elseif state.wifi_state == "unavailable" then
        lines[#lines + 1] = self.has_cjk and "Wi-Fi 不可用" or "Wi-Fi unavailable"
    else
        lines[#lines + 1] = self.has_cjk and "Wi-Fi 未知" or "Wi-Fi unknown"
    end
    local server_line = self:server_label(type(state.tts_status) == "table" and state.tts_status.server or nil)
    local state_line = self:tts_state_label(state.tts_status, state.thinking_active)
    if state_line and state_line ~= "" then
        server_line = server_line .. " · " .. state_line
    end
    lines[#lines + 1] = server_line
    if state.battery_soc then
        local battery_line = self.has_cjk and string.format("电量 %d%%", state.battery_soc)
            or string.format("Battery %d%%", state.battery_soc)
        if state.battery_charging then
            battery_line = battery_line .. (self.has_cjk and " · 充电中" or " · charging")
        end
        lines[#lines + 1] = battery_line
    end
    return lines
end

local function clock_is_valid()
    local ok, clock = pcall(function()
        return time.clock()
    end)
    return ok and type(clock) == "table" and clock.valid == true
end

function Renderer:draw_screensaver(state)
    local L = state.layout
    local time_text = "--:--"
    local date_text = self.has_cjk and "时间未同步" or "Clock not synced"
    if clock_is_valid() then
        local ok_t, value_t = pcall(os.date, "%H:%M")
        local ok_d, value_d = pcall(os.date, "%Y-%m-%d")
        if ok_t and type(value_t) == "string" then
            time_text = value_t
        end
        if ok_d and type(value_d) == "string" then
            date_text = value_d
        end
    end

    local ctx = self.ctx
    local screen = self.screen
    local width = self.width
    local height = self.height
    local short_side = self.short_side
    local family = self.family
    local compact = self.compact or L.compact

    local time_size = clamp(round(short_side * 0.21), 28, 64)
    local time_font = string.format("%dpx %s", time_size, family)
    local date_size = clamp(round(L.body_size * 0.55), 12, 22)
    local date_font = string.format("%dpx %s", date_size, family)
    local status_size = clamp(round(L.body_size * 0.48), 11, 17)
    local status_font = string.format("%dpx %s", status_size, family)
    local hint_size = clamp(round(L.body_size * 0.4), 10, 14)
    local hint_font = string.format("%dpx %s", hint_size, family)

    screen:beginFrame({ clear = BG })
    local center_x = math.floor(width / 2)
    local time_y = round(height * 0.34)
    local _, time_span = self.span_at(time_y - math.ceil(time_size / 2), time_size)
    ctx.font = time_font
    ctx.fillStyle = INK
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    ctx:fillText(rt.fit_text(ctx, time_text, math.max(1, time_span - L.text_pad * 2), time_font),
        center_x, time_y)

    -- Date sits inside a warm accent capsule for a clear visual anchor.
    local date_y = time_y + math.ceil(time_size * 0.68)
    local chip_pad_x = clamp(round(date_size * 0.55), 5, 12)
    local chip_h = date_size + clamp(round(date_size * 0.45), 4, 10)
    local chip_top = round(date_y - chip_h / 2)
    local _, date_span = self.span_at(chip_top, chip_h)
    local date_avail = math.max(1, date_span - L.text_pad * 2)
    local date_fit = rt.fit_text(ctx, date_text, math.max(1, date_avail - chip_pad_x * 2), date_font)
    local date_w = theme.measure(ctx, date_fit, date_font)
    local pill_w = clamp(math.floor(date_w + chip_pad_x * 2 + 0.5), 1, math.floor(date_avail))
    theme.fill_rounded(ctx, center_x - pill_w / 2, chip_top, pill_w, chip_h,
        math.floor(chip_h / 2), ACCENT)
    ctx.font = date_font
    ctx.fillStyle = P.on_accent
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    ctx:fillText(date_fit, center_x, date_y)

    -- Status information sits on a soft card above the wake hint.
    local lines = self:screensaver_lines(state)
    local line_y = round(height * (compact and 0.59 or 0.60))
    local line_step = compact and clamp(round(height * 0.072), 14, 22)
        or clamp(round(height * 0.072), 15, 30)
    local hint_y = round(height * 0.88)
    local hint_chip_h = hint_size + 6
    if #lines > 0 then
        local card_top = line_y - math.floor(line_step * 0.38)
        local card_bottom = line_y + (#lines - 1) * line_step + math.ceil(line_step * 0.62)
        local hint_limit = hint_y - math.floor(hint_chip_h / 2) - 4
        if card_bottom > hint_limit then
            card_bottom = hint_limit
        end
        if card_bottom > card_top + 6 then
            theme.draw_panel(self, card_top, card_bottom, compact and 3 or 6, P.card, 8)
        end
        local block_top = card_top
        local _, block_span = self.span_at(block_top, math.max(1, card_bottom - block_top))
        local inner_limit = math.max(1, block_span - L.text_pad * 2 - (compact and 2 or 6))
        ctx.font = status_font
        ctx.textAlign = "center"
        ctx.textBaseline = "middle"
        for index, line in ipairs(lines) do
            local y = line_y + (index - 1) * line_step
            if y + math.ceil(status_size / 2) <= card_bottom then
                local _, line_span = self.span_at(y - math.ceil(status_size / 2), status_size)
                local max_width = math.max(1, math.min(line_span - L.text_pad * 2, inner_limit))
                ctx.fillStyle = index == 1 and P.soft_ink or MUTED
                ctx:fillText(rt.fit_text(ctx, line, max_width, status_font), center_x, y)
            end
        end
    end

    local hint_text = self.has_cjk and "轻触唤醒" or "Tap to wake"
    local hint_pad_x = clamp(round(hint_size * 0.55), 4, 8)
    local hint_top = hint_y - math.floor(hint_chip_h / 2)
    local _, hint_span = self.span_at(hint_top, hint_chip_h)
    local hint_avail = math.max(1, hint_span - L.text_pad * 2)
    local hint_fit = rt.fit_text(ctx, hint_text, math.max(1, hint_avail - hint_pad_x * 2), hint_font)
    local hint_w = theme.measure(ctx, hint_fit, hint_font)
    local hint_pill = clamp(math.floor(hint_w + hint_pad_x * 2 + 0.5), 1, math.floor(hint_avail))
    theme.fill_rounded(ctx, center_x - hint_pill / 2, hint_top, hint_pill, hint_chip_h,
        math.floor(hint_chip_h / 2), P.card)
    ctx.font = hint_font
    ctx.fillStyle = MUTED
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    ctx:fillText(hint_fit, center_x, hint_y)
    screen:endFrame()
end

local function draw_thinking_block(self, state, prompt)
    local L = state.layout
    local ctx = self.ctx
    local body_top, body_bottom = L.text_top, L.text_bottom
    local prompt_size = clamp(round(L.body_size * 0.82), 13, 28)
    local prompt_font = string.format("%dpx %s", prompt_size, self.family)
    local extra = clamp(round(L.body_size * 0.9), 18, 30)
    local card_h = math.min(math.max(1, body_bottom - body_top), prompt_size + extra)
    local center_y = round((body_top + body_bottom) / 2)
    local card_top = clamp(round(center_y - card_h / 2), body_top,
        math.max(body_top, body_bottom - card_h))
    local left, span = self.span_at(card_top, card_h)
    local inset = clamp(round(L.text_pad * 0.5), 3, 8)
    local card_x = round(left + inset)
    local card_w = math.max(1, round(span - inset * 2))
    theme.fill_rounded(ctx, card_x, card_top, card_w, card_h,
        clamp(round(card_h * 0.18), 6, 14), P.card)

    local dot = clamp(round(prompt_size * 0.18), 3, 5)
    local dot_gap = clamp(round(prompt_size * 0.16), 2, 4)
    local dots_w = dot * 3 + dot_gap * 2
    local dot_x = round(card_x + card_w / 2 - dots_w / 2)
    local dot_y = card_top + clamp(round(card_h * 0.18), 6, 12)
    local colors = { P.accent_muted, ACCENT, P.accent_muted }
    for index = 1, 3 do
        theme.fill_rounded(ctx, dot_x + (index - 1) * (dot + dot_gap), dot_y,
            dot, dot, math.floor(dot / 2), colors[index])
    end

    local text_y = card_top + card_h - clamp(round(card_h * 0.34), 10, 22)
    local max_width = math.max(1, card_w - 2 * math.max(L.text_pad, 6))
    ctx.font = prompt_font
    ctx.fillStyle = INK
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    ctx:fillText(rt.fit_text(ctx, prompt, max_width, prompt_font),
        math.floor(card_x + card_w / 2), text_y)
end

function Renderer:draw_page(state)
    local L = state.layout
    local thinking = M.thinking_view(state.thinking_active, state.tts_status)
    local ctx = self.ctx
    local screen = self.screen
    local width = self.width
    local has_cjk = self.has_cjk
    screen:beginFrame({ clear = BG })

    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    ctx.font = L.title_font
    if thinking then
        ctx.fillStyle = MUTED
    elseif state.question ~= "" or state.label ~= "" then
        ctx.fillStyle = ACCENT
    else
        ctx.fillStyle = INK
    end
    local header_text = rt.fit_text(ctx, thinking and self.title or state.header_text,
        L.header_max_width, L.title_font)
    ctx:fillText(header_text, math.floor(width / 2), L.title_y)

    ctx.font = L.meta_font
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    local meta_prefix, meta_status = self:build_meta_lines(
        state, L.meta1_max_width, L.meta2_max_width, L.meta_font)
    if meta_prefix ~= "" then
        ctx.fillStyle = P.soft_ink
        ctx:fillText(meta_prefix, math.floor(width / 2), L.meta1_y)
    end
    ctx.fillStyle = MUTED
    ctx:fillText(meta_status, math.floor(width / 2), L.meta2_y)

    theme.draw_header_rule(self, L)

    local body_top, body_bottom = L.text_top, L.text_bottom
    local body_inset = self.compact and 1 or 2
    theme.draw_panel(self, body_top - body_inset, body_bottom + body_inset,
        self.compact and 2 or 4, P.card, 8)

    local open_question = state.question_open and state.question ~= ""
    if open_question and not self.is_circle then
        local panel_left = self.span_at(body_top, math.max(1, body_bottom - body_top))
        local bar_x = panel_left + math.max(2, math.floor(L.text_pad * 0.5))
        local bar_pad = math.max(4, math.floor(L.text_pad * 0.8))
        local bar_h = math.max(8, (body_bottom - body_top) - bar_pad * 2)
        theme.fill_rounded(ctx, bar_x, body_top + bar_pad, 2, bar_h, 1, ACCENT)
    end

    if thinking then
        local prompt = has_cjk and "Agent 正在思考…" or "Agent is thinking…"
        draw_thinking_block(self, state, prompt)
    elseif open_question then
        ctx.font = L.body_font
        ctx.fillStyle = INK
        ctx.textBaseline = "middle"
        local first = (state.question_page - 1) * L.lines_per_page
        for row = 0, L.lines_per_page - 1 do
            local line = state.question_lines[first + row + 1]
            if not line then
                break
            end
            if line ~= "" then
                ctx.textAlign = L.row_align[row + 1]
                local y = L.text_top + row * L.line_h + L.line_h / 2
                ctx:fillText(line, L.row_x[row + 1], y)
            end
        end
    elseif state.text == "" then
        ctx.font = L.empty_font
        ctx.textBaseline = "middle"
        local first_nonempty
        for index, line in ipairs(L.empty_lines) do
            if line ~= "" then
                first_nonempty = first_nonempty or index
            end
        end
        for index, line in ipairs(L.empty_lines) do
            if line ~= "" then
                local row = ((index - 1) % L.empty_capacity) + 1
                local y = L.text_top + (index - 1) * L.empty_line_h + L.empty_line_h / 2
                ctx.fillStyle = index == first_nonempty and INK or MUTED
                ctx.textAlign = "center"
                ctx:fillText(line, L.empty_row_x[row], y)
            end
        end
    else
        ctx.font = L.body_font
        ctx.fillStyle = INK
        ctx.textBaseline = "middle"
        local first = (state.page - 1) * L.lines_per_page
        for row = 0, L.lines_per_page - 1 do
            local line = state.lines[first + row + 1]
            if not line then
                break
            end
            if line ~= "" then
                ctx.textAlign = L.row_align[row + 1]
                local y = L.text_top + row * L.line_h + L.line_h / 2
                ctx:fillText(line, L.row_x[row + 1], y)
            end
        end
    end

    theme.draw_footer_shell(self, L)

    local active_page = open_question and state.question_page or state.page
    local active_pages = open_question and state.question_pages or state.pages
    local chevron = clamp(round(L.footer_size * 0.34), 3, 6)
    local max_width = math.max(1, L.footer_inner_width - 2 * chevron - 12)
    ctx.font = L.footer_font
    ctx.textBaseline = "middle"
    local page_text = (not thinking) and string.format("%d / %d", active_page, active_pages) or ""
    local page_metrics = ctx:measureText(page_text)
    local page_width = page_metrics and page_metrics.width or 0
    local battery_text = state.battery_soc and string.format("%d%%", state.battery_soc) or nil
    local battery_color = state.battery_soc and state.battery_soc <= BATTERY_LOW_PERCENT
        and LOW_BATTERY or MUTED
    local battery_text_width = 0
    if battery_text then
        local metrics = ctx:measureText(battery_text)
        battery_text_width = metrics and metrics.width or 0
    end
    local gap = clamp(round(L.footer_size * 0.55), 4, 10)
    local icon_gap = clamp(round(L.footer_size * 0.24), 2, 5)
    local icon_w = battery_text and clamp(round(L.footer_size * 1.15), 12, 22) or 0
    local icon_h = clamp(round(L.footer_size * 0.62), 7, 13)
    local function footer_width(icon_width, icon_space, text_width)
        if not battery_text then
            return page_width
        end
        return page_width + gap + icon_width + icon_space + text_width
    end
    local total_width = footer_width(icon_w, icon_w > 0 and icon_gap or 0, battery_text_width)
    if battery_text and total_width > max_width then
        icon_w = 0
        total_width = footer_width(0, 0, battery_text_width)
        if total_width > max_width then
            battery_text = nil
            total_width = page_width
        end
    end
    local cap_center = L.footer_cap_left + L.footer_cap_width / 2
    local start_x = round(cap_center - total_width / 2)
    local footer_text_y = L.footer_center - round(L.footer_size * FOOTER_TEXT_OPTICAL_SHIFT_RATIO)
    ctx.textAlign = "left"
    ctx.fillStyle = INK
    if page_text ~= "" then
        ctx:fillText(page_text, start_x, footer_text_y)
    end
    if battery_text then
        local x = start_x + page_width + gap
        if icon_w > 0 then
            theme.draw_battery_icon(ctx, x, L.footer_center, icon_w, icon_h,
                state.battery_soc, state.battery_charging, battery_color)
            x = x + icon_w + icon_gap
        end
        ctx.font = L.footer_font
        ctx.fillStyle = battery_color
        ctx.textBaseline = "middle"
        ctx:fillText(battery_text, x, footer_text_y)
    end

    if not thinking and (open_question or state.text ~= "") then
        local left_tip = round(L.footer_cap_left + L.footer_cap_pad + 2)
        local right_tip = round(L.footer_cap_left + L.footer_cap_width - L.footer_cap_pad - 2)
        if active_page > 1 then
            theme.draw_chevron(ctx, left_tip, L.footer_center, chevron, -1, MUTED, 2)
        end
        if active_page < active_pages then
            theme.draw_chevron(ctx, right_tip, L.footer_center, chevron, 1, MUTED, 2)
        end
    end

    screen:endFrame()
end

function Renderer:draw(state)
    if state.screensaver_active then
        self:draw_screensaver(state)
        return
    end
    self:draw_page(state)
end

return M
