-- Drawing and hit regions for the personal-assistant pages and page menu.
--
-- Layout geometry comes from reply_layout so the existing circular/rounded
-- chord calculations apply to every page. All text is clipped with fit_text;
-- no unbounded server string is ever drawn directly.

local rt = require("reply_text")
local theme = require("reply_theme")

local M = {}

M.PAGES = { "chat", "weather", "todo" }
M.CYCLE_PAGES = { "weather", "todo" }

local P = theme.P
local BG = P.bg
local INK = P.ink
local MUTED = P.muted
local ACCENT = P.accent

local LABELS = {
    chat = { zh = "对话", en = "Chat" },
    weather = { zh = "天气", en = "Weather" },
    todo = { zh = "待办", en = "Todo" },
}

local function cycle_index(page)
    for index, name in ipairs(M.CYCLE_PAGES) do
        if name == page then
            return index
        end
    end
    return 1
end

local function round(value)
    return math.floor(value + 0.5)
end

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

local function fmt_num(value)
    local n = tonumber(value)
    if not n or n ~= n then
        return "--"
    end
    if math.abs(n - math.floor(n + 0.5)) < 0.05 then
        return tostring(math.floor(n + 0.5))
    end
    return string.format("%.1f", n)
end

local function short_date(value)
    if type(value) ~= "string" then
        return ""
    end
    local month, day = value:match("^%d+%-(%d%d)%-(%d%d)")
    if month then
        return month .. "-" .. day
    end
    return value
end

local function clean_line(value)
    if type(value) ~= "string" then
        return ""
    end
    return rt.single_line(value)
end

local function measure_width(ctx, text, font)
    ctx.font = font
    local metrics = ctx:measureText(text)
    return metrics and metrics.width or 0
end

local function todo_metrics(L)
    local title_size = clamp(round(L.body_size * 0.9), 14, 28)
    local due_size = clamp(round(L.body_size * 0.5), 9, 16)
    local title_h = math.max(title_size + 4, round(title_size * 1.25))
    local due_h = math.max(due_size + 3, round(due_size * 1.35))
    return {
        title_size = title_size,
        due_size = due_size,
        title_h = title_h,
        due_h = due_h,
        due_gap = clamp(round(due_size * 0.2), 1, 3),
        card_pad_y = clamp(round(title_size * 0.16), 2, 5),
        row_gap = clamp(round(title_size * 0.2), 3, 7),
        check = clamp(round(title_size * 0.78), 10, 22),
        icon_gap = clamp(round(title_size * 0.3), 4, 8),
    }
end

local function todo_entries(renderer, state)
    local snapshot = state.snapshot
    local todo = snapshot and type(snapshot.todo) == "table" and snapshot.todo or nil
    local items = todo and type(todo.items) == "table" and todo.items or {}
    local entries = {}
    for _, item in ipairs(items) do
        if type(item) == "table" then
            local title = clean_line(item.title or "")
            if title == "" then
                title = renderer.has_cjk and "(无标题)" or "(untitled)"
            end
            local due = clean_line(item.due or "")
            if due ~= "" then
                due = (renderer.has_cjk and "截止 " or "Due ") .. due
            end
            entries[#entries + 1] = {
                title = title,
                due = due,
                done = item.done == true,
            }
        end
    end
    return todo, entries
end

local function build_todo_pages(renderer, state)
    local L = state.layout
    local metrics = todo_metrics(L)
    local todo, entries = todo_entries(renderer, state)
    local pages = {}
    local current = { rows = {}, used = 0 }
    local available = math.max(1, L.text_bottom - L.text_top)
    for _, entry in ipairs(entries) do
        local content_h = metrics.title_h
        if entry.due ~= "" then
            content_h = content_h + metrics.due_gap + metrics.due_h
        end
        local block_h = content_h + metrics.card_pad_y * 2
        local gap = #current.rows > 0 and metrics.row_gap or 0
        if #current.rows > 0 and current.used + gap + block_h > available then
            pages[#pages + 1] = current
            current = { rows = {}, used = 0 }
            gap = 0
        end
        current.rows[#current.rows + 1] = {
            entry = entry,
            top = current.used + gap,
            block_h = block_h,
        }
        current.used = current.used + gap + block_h
    end
    if #current.rows > 0 then
        pages[#pages + 1] = current
    end
    if #pages == 0 then
        pages[1] = current
    end
    return todo, entries, pages, metrics
end

local AssistantRenderer = {}
AssistantRenderer.__index = AssistantRenderer

function M.new(env)
    local self = setmetatable({}, AssistantRenderer)
    self.screen = env.screen
    self.ctx = env.ctx
    self.width = env.width
    self.height = env.height
    self.short_side = env.short_side or math.min(env.width or 0, env.height or 0)
    self.family = env.family
    self.has_cjk = env.has_cjk
    self.is_circle = env.is_circle == true
    self.span_at = env.span_at
    self.compact = self.short_side < 200
    self.menu_boxes = {}
    return self
end

function AssistantRenderer:label(page)
    local item = LABELS[page] or LABELS.chat
    return self.has_cjk and item.zh or item.en
end

function AssistantRenderer:font(size)
    return string.format("%dpx %s", size, self.family)
end

function AssistantRenderer:draw_row(text, top, height, size, color, align, pad)
    local left, span = self.span_at(top, height)
    local max_width = math.max(1, span - (pad or 0) * 2)
    local font = self:font(size)
    local fitted = rt.fit_text(self.ctx, text, max_width, font)
    local x = align == "center" and (left + span / 2) or (left + (pad or 0))
    local ctx = self.ctx
    ctx.font = font
    ctx.fillStyle = color
    ctx.textAlign = align or "left"
    ctx.textBaseline = "middle"
    ctx:fillText(fitted, x, top + height / 2)
    return left, span
end

function AssistantRenderer:error_text(code)
    code = tostring(code or "")
    local zh = self.has_cjk
    if code == "not_configured" then
        return zh and "未配置" or "Not configured"
    elseif code == "timeout" then
        return zh and "请求超时" or "Timeout"
    elseif code == "worker_unavailable" or code == "worker_start" or code == "worker_lost"
            or code == "worker_failed" then
        return zh and "后台任务失败" or "Worker failed"
    elseif code == "network_error" then
        return zh and "网络错误" or "Network error"
    elseif code == "http_error" then
        return zh and "服务错误" or "HTTP error"
    elseif code == "parse_error" or code == "invalid_response" or code == "invalid_cache"
            or code == "invalid_result" then
        return zh and "数据无效" or "Invalid data"
    elseif code == "too_large" or code == "response_too_large" then
        return zh and "数据过大" or "Too large"
    elseif code == "storage_error" then
        return zh and "缓存写入失败" or "Cache error"
    elseif code == "not_found" then
        return zh and "未找到地点" or "Not found"
    elseif code == "" then
        return ""
    end
    return code
end

function AssistantRenderer:service_status_text(state)
    local status = type(state.assistant_status) == "table" and state.assistant_status or {}
    local kind = status.state
    local zh = self.has_cjk
    if kind == "unconfigured" then
        return zh and "未配置服务地址" or "Service not set"
    elseif kind == "error" then
        local detail = self:error_text(status.error_code)
        local snapshot = state.snapshot
        local weather = snapshot and type(snapshot.weather) == "table" and snapshot.weather or nil
        if weather and weather.available then
            return (zh and "离线缓存" or "Offline cache") .. " · " .. detail
        end
        return (zh and "离线" or "Offline") .. " · " .. detail
    elseif kind == "loading" then
        return zh and "同步中…" or "Syncing…"
    elseif kind == "empty" then
        return zh and "等待同步" or "Waiting"
    end
    return zh and "已同步" or "Synced"
end

function AssistantRenderer:updated_text(state, timestamp)
    local snapshot = state.snapshot
    local generated = tonumber(timestamp)
        or (snapshot and tonumber(snapshot.generated_at)) or nil
    if not generated or generated < 1704067200000 then
        return self.has_cjk and "尚无数据" or "No data"
    end
    local seconds = math.floor(generated / 1000)
    local ok, text = pcall(os.date, "%m-%d %H:%M", seconds)
    if not ok or type(text) ~= "string" then
        return self.has_cjk and "更新时间未知" or "Update time unknown"
    end
    return (self.has_cjk and "更新 " or "Updated ") .. text
end

function AssistantRenderer:provider_meta(state, provider_name)
    local snapshot = state.snapshot
    local provider = snapshot and type(snapshot[provider_name]) == "table" and snapshot[provider_name] or nil
    local parts = {}
    if provider and provider.available then
        local upd = self:updated_text(state, provider.updated_at)
        parts[#parts + 1] = upd
        if provider.stale then
            parts[#parts + 1] = self.has_cjk and "可能已过期" or "stale"
        end
    elseif provider and provider.error_code then
        local detail = self:error_text(provider.error_code)
        if detail ~= "" then
            parts[#parts + 1] = detail
        end
    end
    if #parts == 0 then
        parts[#parts + 1] = self:updated_text(state)
    end
    local status = type(state.assistant_status) == "table" and state.assistant_status or {}
    if status.state == "unconfigured" or status.state == "error" or status.state == "loading" then
        parts[#parts + 1] = self:service_status_text(state)
    end
    return table.concat(parts, " · ")
end

function AssistantRenderer:draw_meta_chips(L, chips, center_y)
    if type(chips) ~= "table" or #chips == 0 then
        return
    end
    local ctx = self.ctx
    local font = L.meta_font
    local pad_x = clamp(round(L.meta_size * 0.55), 4, 8)
    local gap = clamp(round(L.meta_size * 0.45), 3, 8)
    local chip_h = L.meta_size + 4
    local chip_top = round(center_y - chip_h / 2)
    local left, span = self.span_at(chip_top, chip_h)
    local avail = math.max(1, span - L.text_pad * 2)
    local text_budget = math.max(1, avail - gap * (#chips - 1) - pad_x * 2 * #chips)

    local fitted, widths = {}, {}
    local raw_total = 0
    for index, chip in ipairs(chips) do
        local raw = tostring(chip.text or "")
        local raw_w = measure_width(ctx, raw, font)
        raw_total = raw_total + raw_w
        if raw_total <= text_budget then
            fitted[index] = raw
            widths[index] = raw_w
        else
            local share = math.max(1, math.floor(text_budget / #chips))
            fitted[index] = rt.fit_text(ctx, raw, share, font)
            widths[index] = theme.measure(ctx, fitted[index], font)
        end
    end
    if raw_total > text_budget then
        local share = math.max(1, math.floor(text_budget / #chips))
        for index, chip in ipairs(chips) do
            local raw = tostring(chip.text or "")
            fitted[index] = rt.fit_text(ctx, raw, share, font)
            widths[index] = theme.measure(ctx, fitted[index], font)
        end
    end

    local total_w = gap * (#chips - 1)
    for index = 1, #chips do
        total_w = total_w + widths[index] + pad_x * 2
    end
    local x = left + span / 2 - total_w / 2
    for index, chip in ipairs(chips) do
        local w = widths[index] + pad_x * 2
        theme.fill_rounded(ctx, x, chip_top, w, chip_h, math.floor(chip_h / 2),
            chip.bg or P.card_active)
        ctx.font = font
        ctx.fillStyle = chip.color or INK
        ctx.textAlign = "center"
        ctx.textBaseline = "middle"
        ctx:fillText(fitted[index], round(x + w / 2), round(chip_top + chip_h / 2))
        x = x + w + gap
    end
end

function AssistantRenderer:begin_page(state, title, meta1, meta2, opts)
    opts = opts or {}
    local L = state.layout
    local ctx = self.ctx
    self.screen:beginFrame({ clear = BG })
    self:draw_row(title, L.title_y - math.ceil(L.title_size / 2), L.title_size,
        L.title_size, ACCENT, "center", L.text_pad)
    if meta1 and meta1 ~= "" then
        self:draw_row(meta1, L.meta1_y - math.ceil(L.meta_size / 2), L.meta_size,
            L.meta_size, P.soft_ink, "center", L.text_pad)
    end
    if opts.meta2_chips then
        self:draw_meta_chips(L, opts.meta2_chips, L.meta2_y)
    elseif meta2 and meta2 ~= "" then
        self:draw_row(meta2, L.meta2_y - math.ceil(L.meta_size / 2), L.meta_size,
            L.meta_size, MUTED, "center", L.text_pad)
    end
    theme.draw_header_rule(self, L)
    if opts.panel ~= false then
        local inset = self.compact and 1 or 2
        theme.draw_panel(self, L.text_top - inset, L.text_bottom + inset,
            self.compact and 2 or 4, P.card_soft, 8)
    end
    ctx.textAlign = "left"
end

function AssistantRenderer:menu_hint(state)
    local L = state.layout
    local _, span = self.span_at(L.footer_center - math.ceil(L.footer_size / 2), L.footer_size)
    local width = span - L.text_pad * 2
    if width < 130 and self.has_cjk then
        return "下滑"
    end
    return self.has_cjk and "下滑菜单" or "Menu"
end

function AssistantRenderer:draw_footer(state, text, opts)
    opts = opts or {}
    local L = state.layout
    local ctx = self.ctx
    theme.draw_footer_shell(self, L)
    local font = L.footer_font
    local show_arrows = opts.arrows ~= false
    local chevron = clamp(round(L.footer_size * 0.34), 3, 6)
    local reserve = show_arrows and (2 * chevron + 12) or 10
    local max_width = math.max(1, L.footer_inner_width - reserve)
    local text_y = L.footer_center - round(L.footer_size * 0.10)
    local battery_text = state.battery_soc and string.format("%d%%", state.battery_soc) or nil
    local battery_color = state.battery_soc and state.battery_soc <= 20 and P.danger or MUTED
    local gap = clamp(round(L.footer_size * 0.5), 4, 10)
    local icon_gap = clamp(round(L.footer_size * 0.24), 2, 5)
    local icon_w = battery_text and clamp(round(L.footer_size * 1.15), 12, 22) or 0
    local icon_h = clamp(round(L.footer_size * 0.62), 7, 13)

    local label = text
    local label_w = measure_width(ctx, label, font)
    local battery_w = battery_text and measure_width(ctx, battery_text, font) or 0
    local show_icon, show_battery = false, false
    if battery_text then
        if label_w + gap + icon_w + icon_gap + battery_w <= max_width then
            show_icon, show_battery = true, true
        elseif label_w + gap + battery_w <= max_width then
            show_battery = true
        end
    end
    if not show_battery then
        label = rt.fit_text(ctx, label, max_width, font)
        label_w = theme.measure(ctx, label, font)
    end
    local total_w = label_w
    if show_battery then
        total_w = total_w + gap + (show_icon and (icon_w + icon_gap) or 0) + battery_w
    end
    local center_x = L.footer_cap_left + L.footer_cap_width / 2
    local start_x = round(center_x - total_w / 2)
    ctx.font = font
    ctx.fillStyle = P.soft_ink
    ctx.textAlign = "left"
    ctx.textBaseline = "middle"
    ctx:fillText(label, start_x, text_y)
    if show_battery then
        local x = start_x + label_w + gap
        if show_icon then
            theme.draw_battery_icon(ctx, x, L.footer_center, icon_w, icon_h,
                state.battery_soc, state.battery_charging == true, battery_color)
            x = x + icon_w + icon_gap
        end
        ctx.font = font
        ctx.fillStyle = battery_color
        ctx.textAlign = "left"
        ctx.textBaseline = "middle"
        ctx:fillText(battery_text, x, text_y)
    end
    if show_arrows then
        local left_tip = round(L.footer_cap_left + L.footer_cap_pad + 2)
        local right_tip = round(L.footer_cap_left + L.footer_cap_width - L.footer_cap_pad - 2)
        theme.draw_chevron(ctx, left_tip, L.footer_center, chevron, -1, MUTED, 2)
        theme.draw_chevron(ctx, right_tip, L.footer_center, chevron, 1, MUTED, 2)
    end
end

function AssistantRenderer:draw_message(state, message, sub)
    local L = state.layout
    local ctx = self.ctx
    local body_top, body_bottom = L.text_top, L.text_bottom
    local size = clamp(round(L.body_size * 0.74), 13, 24)
    local sub_size = clamp(round(L.body_size * 0.54), 10, 17)
    local has_sub = type(sub) == "string" and sub ~= ""
    local total = size + (has_sub and (sub_size + 6) or 0)
    local body_h = math.max(1, body_bottom - body_top)
    local pad_v = clamp(round(L.body_size * 0.42), 8, 16)
    local card_h = math.min(body_h, total + pad_v * 2)
    local card_top = body_top + math.floor(math.max(0, (body_h - card_h) / 2))
    local left, span = self.span_at(card_top, card_h)
    local inset = clamp(round(L.text_pad * 0.5), 3, 6)
    local card_x = round(left + inset)
    local card_w = math.max(1, round(span - inset * 2))
    theme.fill_rounded(ctx, card_x, card_top, card_w, card_h,
        clamp(round(card_h * 0.16), 6, 12), P.card)

    local top_pad = math.max(0, math.floor((card_h - total) / 2))
    if not self.compact and card_h >= total + 16 then
        local bar_w = clamp(round(L.body_size * 0.9), 14, 28)
        local bar_y = card_top + math.max(4, math.floor(top_pad * 0.48))
        theme.fill_rounded(ctx, card_x + card_w / 2 - bar_w / 2, bar_y,
            bar_w, 2, 1, ACCENT)
    end
    local max_width = math.max(1, card_w - 2 * math.max(L.text_pad, 4))
    local message_font = self:font(size)
    ctx.font = message_font
    ctx.fillStyle = INK
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    ctx:fillText(rt.fit_text(ctx, message, max_width, message_font),
        round(card_x + card_w / 2), round(card_top + top_pad + size / 2))
    if has_sub then
        local sub_font = self:font(sub_size)
        ctx.font = sub_font
        ctx.fillStyle = MUTED
        ctx.textAlign = "center"
        ctx.textBaseline = "middle"
        ctx:fillText(rt.fit_text(ctx, sub, max_width, sub_font),
            round(card_x + card_w / 2),
            round(card_top + top_pad + size + 6 + sub_size / 2))
    end
end

function AssistantRenderer:weather_detail_items(weather)
    local zh = self.has_cjk
    local items = {}
    if weather.apparent_temperature ~= nil then
        items[#items + 1] = (zh and "体感 " or "Feels ")
            .. fmt_num(weather.apparent_temperature) .. "°"
    end
    if weather.humidity ~= nil then
        items[#items + 1] = (zh and "湿度 " or "RH ") .. fmt_num(weather.humidity) .. "%"
    end
    if weather.wind_kmh ~= nil then
        items[#items + 1] = (zh and "风 " or "Wind ") .. fmt_num(weather.wind_kmh) .. " km/h"
    end
    if weather.high ~= nil or weather.low ~= nil then
        items[#items + 1] = (zh and "高 " or "H ") .. fmt_num(weather.high)
            .. "° / " .. (zh and "低 " or "L ") .. fmt_num(weather.low) .. "°"
    end
    return items
end

function AssistantRenderer:weather_compact_lines(weather)
    local zh = self.has_cjk
    local lines = {}
    local parts = {}
    if weather.apparent_temperature ~= nil then
        parts[#parts + 1] = (zh and "体感 " or "Feels ")
            .. fmt_num(weather.apparent_temperature) .. "°"
    end
    if weather.humidity ~= nil then
        parts[#parts + 1] = (zh and "湿度 " or "RH ") .. fmt_num(weather.humidity) .. "%"
    end
    if #parts > 0 then
        lines[#lines + 1] = { text = table.concat(parts, " · "), color = P.soft_ink }
    end
    parts = {}
    if weather.wind_kmh ~= nil then
        parts[#parts + 1] = (zh and "风 " or "Wind ") .. fmt_num(weather.wind_kmh) .. " km/h"
    end
    if weather.high ~= nil or weather.low ~= nil then
        parts[#parts + 1] = (zh and "高 " or "H ") .. fmt_num(weather.high)
            .. "° / " .. (zh and "低 " or "L ") .. fmt_num(weather.low) .. "°"
    end
    if #parts > 0 then
        lines[#lines + 1] = { text = table.concat(parts, " · "), color = P.soft_ink }
    end
    local daily = type(weather.daily) == "table" and weather.daily or {}
    for index = 1, math.min(#daily, 3) do
        local day = type(daily[index]) == "table" and daily[index] or {}
        local line = short_date(day.date) .. "  " .. clean_line(day.condition or "")
        if day.high ~= nil or day.low ~= nil then
            line = line .. "  " .. fmt_num(day.high) .. "°/" .. fmt_num(day.low) .. "°"
        end
        lines[#lines + 1] = { text = line, color = MUTED }
    end
    return lines
end

function AssistantRenderer:draw_weather_content(state, weather)
    local L = state.layout
    local ctx = self.ctx
    local body_top, body_bottom = L.text_top, L.text_bottom
    local available = math.max(1, body_bottom - body_top)
    local unit = weather.unit == "fahrenheit" and "°F" or "°C"
    local condition = clean_line(weather.condition or "")
    local temp_text = fmt_num(weather.temperature) .. unit
    local inline = self.compact or self.short_side < 300
    local big_size = self.compact
        and clamp(round(L.body_size * 1.4), 22, 28)
        or clamp(round(L.body_size * 1.55), 22, 46)
    local big_h = math.max(big_size + 4, round(big_size * 1.12))
    local cond_size = clamp(round(L.body_size * (self.compact and 0.68 or 0.62)), 10, 20)
    local cond_h = math.max(cond_size + 4, round(cond_size * 1.25))
    local cond_gap = clamp(round(L.body_size * 0.18), 3, 6)
    local pad_v = self.compact and 3 or clamp(round(L.body_size * 0.22), 5, 9)
    local hero_h
    if inline or condition == "" then
        hero_h = big_h + pad_v * 2
    else
        hero_h = big_h + cond_gap + cond_h + pad_v * 2
    end
    hero_h = math.min(hero_h, available)
    local panel_inset = self.compact and 2 or 4
    local pad_x = clamp(round(L.body_size * 0.45), 6, 14)
    local left, span = self.span_at(body_top, hero_h)
    local hero_x = round(left + panel_inset)
    local hero_w = math.max(1, round(span - panel_inset * 2))
    theme.fill_rounded(ctx, hero_x, body_top, hero_w, hero_h,
        clamp(round(L.body_size * 0.35), 6, 12), P.card)
    if not self.compact and hero_w > 150 then
        local bar_x = hero_x + clamp(round(L.text_pad * 0.55), 4, 8)
        local bar_h = math.max(8, hero_h - pad_v * 2 - 4)
        theme.fill_rounded(ctx, bar_x, body_top + pad_v + 2, 2, bar_h, 1, P.cool)
    end
    local inner_w = math.max(1, hero_w - pad_x * 2)
    local big_font = self:font(big_size)

    if inline or condition == "" then
        local cond_font = self:font(cond_size)
        local gap_inline = clamp(round(L.body_size * 0.38), 4, 10)
        local temp_w = measure_width(ctx, temp_text, big_font)
        local cond_w = condition ~= "" and measure_width(ctx, condition, cond_font) or 0
        local need = temp_w + (condition ~= "" and (gap_inline + cond_w) or 0)
        if need > inner_w then
            local cond_avail = inner_w - temp_w - gap_inline
            if condition ~= "" and cond_avail >= 12 then
                condition = rt.fit_text(ctx, condition, cond_avail, cond_font)
                cond_w = theme.measure(ctx, condition, cond_font)
            else
                local temp_avail = condition ~= ""
                    and math.max(24, inner_w - gap_inline - math.min(cond_w, math.floor(inner_w * 0.4)))
                    or inner_w
                temp_text = rt.fit_text(ctx, temp_text, math.max(1, temp_avail), big_font)
                temp_w = theme.measure(ctx, temp_text, big_font)
                if condition ~= "" then
                    condition = rt.fit_text(ctx, condition,
                        math.max(1, inner_w - gap_inline - temp_w), cond_font)
                    cond_w = theme.measure(ctx, condition, cond_font)
                end
            end
        end
        local total_w = temp_w + (condition ~= "" and (gap_inline + cond_w) or 0)
        local start_x = hero_x + (hero_w - total_w) / 2
        local cy = round(body_top + hero_h / 2)
        ctx.font = big_font
        ctx.fillStyle = INK
        ctx.textAlign = "left"
        ctx.textBaseline = "middle"
        ctx:fillText(temp_text, round(start_x), cy)
        if condition ~= "" then
            ctx.font = cond_font
            ctx.fillStyle = P.cool
            ctx.textAlign = "left"
            ctx.textBaseline = "middle"
            ctx:fillText(condition, round(start_x + temp_w + gap_inline), cy)
        end
    else
        local cy = round(body_top + pad_v + big_h / 2)
        local temp_fit = rt.fit_text(ctx, temp_text, inner_w, big_font)
        ctx.font = big_font
        ctx.fillStyle = INK
        ctx.textAlign = "center"
        ctx.textBaseline = "middle"
        ctx:fillText(temp_fit, round(hero_x + hero_w / 2), cy)
        local cond_font = self:font(cond_size)
        local chip_pad_x = clamp(round(cond_size * 0.6), 5, 12)
        local cond_fit = rt.fit_text(ctx, condition, math.max(1, inner_w - chip_pad_x * 2), cond_font)
        local cond_w = theme.measure(ctx, cond_fit, cond_font)
        local pill_w = math.min(inner_w, math.floor(cond_w + chip_pad_x * 2 + 0.5))
        local pill_x = round(hero_x + hero_w / 2 - pill_w / 2)
        local pill_y = round(body_top + pad_v + big_h + cond_gap)
        theme.fill_rounded(ctx, pill_x, pill_y, pill_w, cond_h,
            math.floor(cond_h / 2), P.cool_soft)
        ctx.font = cond_font
        ctx.fillStyle = P.cool
        ctx.textAlign = "center"
        ctx.textBaseline = "middle"
        ctx:fillText(cond_fit, round(pill_x + pill_w / 2), round(pill_y + cond_h / 2))
    end

    local gap = self.compact and 3 or clamp(round(L.body_size * 0.28), 4, 8)
    local y = body_top + hero_h + gap
    if self.compact then
        local detail_size = clamp(round(L.body_size * 0.58), 11, 19)
        local line_h = math.max(detail_size + 3, round(detail_size * 1.34))
        for _, item in ipairs(self:weather_compact_lines(weather)) do
            if y + line_h > body_bottom then
                break
            end
            self:draw_row(item.text, y, line_h, detail_size, item.color, "center", L.text_pad)
            y = y + line_h
        end
        return
    end

    local items = self:weather_detail_items(weather)
    local detail_size = clamp(round(L.body_size * 0.6), 11, 19)
    local chip_h = math.max(detail_size + 6, round(detail_size * 1.35))
    local col_gap = clamp(round(L.body_size * 0.3), 4, 10)
    local row_gap = clamp(round(L.body_size * 0.2), 3, 6)
    local chip_pad_x = clamp(round(L.body_size * 0.3), 4, 10)
    local detail_font = self:font(detail_size)
    local index = 1
    while index <= #items do
        if y + chip_h > body_bottom then
            break
        end
        local row_left, row_span = self.span_at(y, chip_h)
        local row_x = round(row_left + panel_inset)
        local row_w = math.max(1, round(row_span - panel_inset * 2))
        local pair = index < #items and row_w >= 130
        local count = pair and 2 or 1
        local chip_w = pair and math.floor((row_w - col_gap) / 2) or row_w
        local total_w = chip_w * count + (count > 1 and col_gap or 0)
        local start_x = round(row_x + (row_w - total_w) / 2)
        for slot = 1, count do
            local text = items[index + slot - 1]
            local x = start_x + (slot - 1) * (chip_w + col_gap)
            theme.fill_rounded(ctx, x, y, chip_w, chip_h,
                clamp(round(chip_h * 0.28), 4, 8), P.card)
            ctx.font = detail_font
            ctx.fillStyle = P.soft_ink
            ctx.textAlign = "center"
            ctx.textBaseline = "middle"
            ctx:fillText(rt.fit_text(ctx, text, math.max(1, chip_w - chip_pad_x * 2), detail_font),
                round(x + chip_w / 2), round(y + chip_h / 2))
        end
        index = index + count
        y = y + chip_h + row_gap
    end

    local daily = type(weather.daily) == "table" and weather.daily or {}
    if #daily == 0 then
        return
    end
    local forecast_size = clamp(round(L.body_size * 0.5), 11, 16)
    local forecast_font = self:font(forecast_size)
    local row_h = clamp(round(L.body_size * 0.64), 18, 26)
    local forecast_gap = clamp(round(L.body_size * 0.1), 2, 5)
    for index2 = 1, math.min(#daily, 3) do
        if y + row_h > body_bottom then
            break
        end
        local day = type(daily[index2]) == "table" and daily[index2] or {}
        local row_left, row_span = self.span_at(y, row_h)
        local x = round(row_left + panel_inset)
        local w = math.max(1, round(row_span - panel_inset * 2))
        theme.fill_rounded(ctx, x, y, w, row_h,
            clamp(round(row_h * 0.28), 4, 8), P.card)
        local pad = clamp(round(L.body_size * 0.3), 4, 10)
        local inner_x = x + pad
        local right_x = x + w - pad
        local date_text = short_date(day.date or "")
        if date_text == "" then
            date_text = "--"
        end
        local day_cond = clean_line(day.condition or "")
        local temp_text = ""
        if day.high ~= nil or day.low ~= nil then
            temp_text = fmt_num(day.high) .. "°/" .. fmt_num(day.low) .. "°"
        end
        ctx.font = forecast_font
        local temp_w = temp_text ~= "" and theme.measure(ctx, temp_text, forecast_font) or 0
        local date_w = theme.measure(ctx, date_text, forecast_font)
        local pill_h = math.min(row_h, forecast_size + 4)
        local pill_pad = clamp(round(pill_h * 0.55), 5, 10)
        local max_pill = math.max(16, math.floor((w - 2 * pad) * 0.42))
        local pill_text_w = math.max(1, max_pill - pill_pad * 2)
        if date_w > pill_text_w then
            date_text = rt.fit_text(ctx, date_text, pill_text_w, forecast_font)
            date_w = theme.measure(ctx, date_text, forecast_font)
        end
        local pill_w = math.min(max_pill, math.floor(date_w + pill_pad * 2 + 0.5))
        local pill_y = round(y + row_h / 2 - pill_h / 2)
        theme.fill_rounded(ctx, inner_x, pill_y, pill_w, pill_h,
            math.floor(pill_h / 2), P.cool_soft)
        ctx.font = forecast_font
        ctx.fillStyle = P.cool
        ctx.textAlign = "center"
        ctx.textBaseline = "middle"
        ctx:fillText(date_text, round(inner_x + pill_w / 2), round(y + row_h / 2))
        local cond_left = inner_x + pill_w + clamp(round(forecast_size * 0.5), 4, 8)
        local cond_max = right_x - temp_w - cond_left - 6
        if day_cond ~= "" and cond_max >= 10 then
            ctx.font = forecast_font
            ctx.fillStyle = P.soft_ink
            ctx.textAlign = "left"
            ctx.textBaseline = "middle"
            ctx:fillText(rt.fit_text(ctx, day_cond, cond_max, forecast_font),
                round(cond_left), round(y + row_h / 2))
        end
        if temp_text ~= "" then
            ctx.font = forecast_font
            ctx.fillStyle = INK
            ctx.textAlign = "left"
            ctx.textBaseline = "middle"
            ctx:fillText(temp_text, round(right_x - temp_w), round(y + row_h / 2))
        end
        y = y + row_h + forecast_gap
    end
end

function AssistantRenderer:draw_weather(state)
    local L = state.layout
    local snapshot = state.snapshot
    local weather = snapshot and type(snapshot.weather) == "table" and snapshot.weather or nil
    local meta1 = weather and weather.available and clean_line(weather.location or "")
        or (self.has_cjk and "天气" or "Weather")
    local meta2 = self:provider_meta(state, "weather")
    self:begin_page(state, self:label("weather"), meta1, meta2)
    if not weather then
        self:draw_message(state, self.has_cjk and "尚无天气数据" or "No weather data",
            self:service_status_text(state))
    elseif weather.enabled == false then
        self:draw_message(state, self.has_cjk and "天气未启用" or "Weather disabled",
            self.has_cjk and "通过对话开启天气" or "Enable weather by chat")
    elseif not weather.available then
        local detail = self:error_text(weather.error_code)
        if detail == "" then
            if clean_line(weather.location or "") == "" then
                detail = self.has_cjk and "通过对话设置天气地点" or "Set a location by chat"
            else
                detail = self.has_cjk and "等待更新" or "Waiting for update"
            end
        end
        self:draw_message(state, self.has_cjk and "暂无天气数据" or "No weather data", detail)
    else
        self:draw_weather_content(state, weather)
    end
    self:draw_footer(state, string.format("%d/%d · %s", cycle_index("weather"), #M.CYCLE_PAGES,
        self:menu_hint(state)))
    self.screen:endFrame()
end

function AssistantRenderer:todo_page_count(state)
    local todo = todo_entries(self, state)
    if not todo or todo.enabled == false or not todo.available then
        return 1
    end
    local _, _, pages = build_todo_pages(self, state)
    return math.max(1, #pages)
end

function AssistantRenderer:draw_todo_checkbox(done, x, cy, size)
    local ctx = self.ctx
    local left = round(x)
    local top = round(cy - size / 2)
    local radius = clamp(round(size * 0.24), 2, 5)
    local line_width = clamp(round(size * 0.11), 1, 2)
    if done then
        theme.fill_rounded(ctx, left, top, size, size, radius, P.accent_soft)
        theme.stroke_rounded(ctx, left, top, size, size, radius, ACCENT, line_width)
        ctx.strokeStyle = ACCENT
        ctx.lineWidth = math.max(2, line_width)
        ctx.lineCap = "round"
        ctx:line(left + size * 0.25, cy + size * 0.02,
            left + size * 0.44, cy + size * 0.21)
        ctx:line(left + size * 0.44, cy + size * 0.21,
            left + size * 0.78, cy - size * 0.22)
    else
        theme.stroke_rounded(ctx, left, top, size, size, radius, ACCENT, line_width)
    end
end

function AssistantRenderer:draw_todo_item(state, metrics, row)
    local L = state.layout
    local ctx = self.ctx
    local entry = row.entry
    local top = L.text_top + row.top
    local base_left, base_span = self.span_at(top, row.block_h)
    local pad = L.text_pad
    local card_inset = clamp(round(pad * 0.25), 2, 4)
    local card_x = base_left + card_inset
    local card_w = math.max(1, base_span - card_inset * 2)
    theme.fill_rounded(ctx, card_x, top, card_w, row.block_h,
        clamp(round(metrics.title_size * 0.28), 4, 10), P.card)

    local available = math.max(1, base_span - pad * 2)
    local max_text = math.max(1, available - metrics.check - metrics.icon_gap)
    local title_font = self:font(metrics.title_size)
    local title = rt.fit_text(ctx, entry.title, max_text, title_font)
    local title_w = measure_width(ctx, title, title_font)
    local block_w = metrics.check + metrics.icon_gap + title_w
    local start_x
    if self.is_circle then
        start_x = base_left + base_span / 2 - block_w / 2
        local min_x = base_left + pad
        local max_x = base_left + base_span - pad - block_w
        if max_x < min_x then
            start_x = min_x
        else
            start_x = clamp(start_x, min_x, max_x)
        end
    else
        start_x = base_left + pad
    end
    start_x = round(start_x)
    local content_top = top + metrics.card_pad_y
    local title_cy = content_top + metrics.title_h / 2
    self:draw_todo_checkbox(entry.done, start_x, title_cy, metrics.check)
    local text_x = start_x + metrics.check + metrics.icon_gap
    ctx.font = title_font
    ctx.fillStyle = entry.done and MUTED or INK
    ctx.textAlign = "left"
    ctx.textBaseline = "middle"
    ctx:fillText(title, text_x, title_cy)
    if entry.done and title_w > 0 then
        ctx.strokeStyle = MUTED
        ctx.lineWidth = 1
        ctx.lineCap = "round"
        ctx:line(text_x, title_cy, text_x + title_w, title_cy)
    end
    if entry.due ~= "" then
        local due_top = content_top + metrics.title_h + metrics.due_gap
        local due_font = self:font(metrics.due_size)
        local chip_pad_x = clamp(round(metrics.due_size * 0.45), 3, 8)
        local max_due_width = math.max(1,
            (base_left + base_span - pad) - text_x - chip_pad_x * 2)
        local due = rt.fit_text(ctx, entry.due, max_due_width, due_font)
        local due_w = measure_width(ctx, due, due_font)
        local chip_w = due_w + chip_pad_x * 2
        theme.fill_rounded(ctx, text_x - chip_pad_x, due_top, chip_w, metrics.due_h,
            math.floor(metrics.due_h / 2), P.cool_soft)
        ctx.font = due_font
        ctx.fillStyle = P.cool
        ctx.textAlign = "left"
        ctx.textBaseline = "middle"
        ctx:fillText(due, text_x, due_top + metrics.due_h / 2)
    end
end

function AssistantRenderer:draw_todo(state)
    local snapshot = state.snapshot
    local todo = snapshot and type(snapshot.todo) == "table" and snapshot.todo or nil
    local meta1 = self:updated_text(state, todo and todo.updated_at)
    local meta2 = ""
    local chips = nil
    if todo and todo.enabled ~= false then
        if todo.available then
            local open_count = tonumber(todo.open_count) or 0
            local done_count = tonumber(todo.done_count) or 0
            if self.has_cjk then
                chips = {
                    { text = string.format("未完成 %d", open_count), color = ACCENT, bg = P.accent_soft },
                    { text = string.format("已完成 %d", done_count), color = P.good, bg = P.good_soft },
                }
            else
                chips = {
                    { text = string.format("%d open", open_count), color = ACCENT, bg = P.accent_soft },
                    { text = string.format("%d done", done_count), color = P.good, bg = P.good_soft },
                }
            end
        elseif todo.error_code then
            meta2 = self:error_text(todo.error_code)
        end
    end
    local entries, pages, metrics
    local page_count = 1
    local page_index = 1
    if todo and todo.enabled ~= false and todo.available then
        local _, built_entries, built_pages, built_metrics = build_todo_pages(self, state)
        entries, pages, metrics = built_entries, built_pages, built_metrics
        page_count = math.max(1, #pages)
        page_index = clamp(math.floor(tonumber(state.todo_page) or 1), 1, page_count)
    end
    local title = self:label("todo")
    if page_count > 1 then
        title = string.format("%s %d/%d", title, page_index, page_count)
    end
    self:begin_page(state, title, meta1, meta2,
        chips and { meta2_chips = chips } or nil)
    if not todo then
        self:draw_message(state, self.has_cjk and "尚无待办数据" or "No todo data",
            self.has_cjk and "通过对话添加待办" or "Add todos by chat")
    elseif todo.enabled == false then
        self:draw_message(state, self.has_cjk and "待办未启用" or "Todo disabled",
            self.has_cjk and "通过对话开启待办" or "Enable todos by chat")
    elseif not todo.available then
        self:draw_message(state, self.has_cjk and "暂无待办数据" or "No todo data",
            self:error_text(todo.error_code))
    elseif #entries == 0 then
        self:draw_message(state, self.has_cjk and "暂无待办" or "No todos",
            self.has_cjk and "通过对话添加待办" or "Add todos by chat")
    else
        local page = pages[page_index]
        for _, row in ipairs(page.rows) do
            self:draw_todo_item(state, metrics, row)
        end
    end
    self:draw_footer(state, string.format("%d/%d · %s", cycle_index("todo"), #M.CYCLE_PAGES,
        self:menu_hint(state)))
    self.screen:endFrame()
end

function AssistantRenderer:draw(state)
    local page = state.page
    if page == "weather" then
        self:draw_weather(state)
    elseif page == "todo" then
        self:draw_todo(state)
    else
        self:draw_weather(state)
    end
end

function AssistantRenderer:draw_menu(state)
    local L = state.layout
    self.menu_boxes = {}
    self:begin_page(state, self.has_cjk and "页面" or "Pages",
        self.has_cjk and ("当前：" .. self:label(state.current_page))
            or ("Current: " .. self:label(state.current_page)), "", { panel = false })
    local top, bottom = L.text_top, L.text_bottom
    local count = #M.PAGES
    local region_h = math.floor((bottom - top) / count)
    if region_h < 10 then
        region_h = math.max(1, math.floor((bottom - top) / count))
    end
    local gap = clamp(round(region_h * 0.10), 3, 10)
    if region_h - gap < 8 then
        gap = math.max(0, region_h - 8)
    end
    local card_h = math.max(1, region_h - gap)
    local size = clamp(round(L.body_size * 0.78), 12, 24)
    local font = self:font(size)
    local ctx = self.ctx
    for index, page in ipairs(M.PAGES) do
        local region_top = top + (index - 1) * region_h
        local card_top = region_top + math.floor(gap / 2)
        if card_top + card_h > bottom then
            card_top = math.max(top, bottom - card_h)
        end
        local left, span = self.span_at(card_top, card_h)
        local inset_x = clamp(round(L.text_pad * 0.4), 2, 8)
        local x = round(left + inset_x)
        local w = math.max(1, round(span - inset_x * 2))
        local current = page == state.current_page
        theme.fill_rounded(ctx, x, card_top, w, card_h,
            clamp(round(card_h * 0.18), 4, 12), current and P.card_active or P.card)
        if current then
            local bar_w = clamp(round(card_h * 0.055), 2, 4)
            local bar_x = x + clamp(round(card_h * 0.12), 4, 10)
            local bar_pad = clamp(round(card_h * 0.2), 4, 12)
            local bar_h = math.max(4, card_h - bar_pad * 2)
            theme.fill_rounded(ctx, bar_x, card_top + bar_pad, bar_w, bar_h,
                math.floor(bar_w / 2), ACCENT)
        end
        local label = self:label(page)
        local max_w = math.max(1, w - L.text_pad * 2)
        local fitted = rt.fit_text(ctx, label, max_w, font)
        ctx.font = font
        ctx.fillStyle = current and ACCENT or INK
        ctx.textAlign = "center"
        ctx.textBaseline = "middle"
        ctx:fillText(fitted, round(x + w / 2), round(card_top + card_h / 2))
        self.menu_boxes[#self.menu_boxes + 1] = {
            page = page,
            x1 = x, y1 = card_top, x2 = x + w, y2 = card_top + card_h,
        }
    end
    self:draw_footer(state, self.has_cjk and "轻触选择" or "Tap to choose",
        { arrows = false })
    self.screen:endFrame()
end

function AssistantRenderer:menu_hit(x, y)
    for _, box in ipairs(self.menu_boxes) do
        if x >= box.x1 and x <= box.x2 and y >= box.y1 and y <= box.y2 then
            return box.page
        end
    end
    return nil
end

return M
