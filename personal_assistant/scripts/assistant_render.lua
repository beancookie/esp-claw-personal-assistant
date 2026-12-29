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

local function draw_text(ctx, text, x, cy, font, color, align)
    if type(text) ~= "string" or text == "" then
        return 0
    end
    local width = measure_width(ctx, text, font)
    local dx = x
    if align == "center" then
        dx = x - width / 2
    elseif align == "right" then
        dx = x - width
    end
    ctx.font = font
    ctx.fillStyle = color
    ctx.textAlign = "left"
    ctx.textBaseline = "middle"
    ctx:fillText(text, round(dx), round(cy))
    return width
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
        L.title_size, INK, "center", L.text_pad)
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
    local size = clamp(round(L.body_size * 0.86), 15, 26)
    local sub_size = clamp(round(L.body_size * 0.6), 12, 18)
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

function AssistantRenderer:weather_metric_cells(weather)
    local zh = self.has_cjk
    local cells = {}
    if weather.apparent_temperature ~= nil then
        cells[#cells + 1] = {
            label = zh and "体感" or "Feels",
            value = fmt_num(weather.apparent_temperature) .. "°",
        }
    end
    if weather.humidity ~= nil then
        cells[#cells + 1] = {
            label = zh and "湿度" or "Humidity",
            value = fmt_num(weather.humidity) .. "%",
        }
    end
    if weather.wind_kmh ~= nil then
        cells[#cells + 1] = {
            label = zh and "风" or "Wind",
            value = fmt_num(weather.wind_kmh) .. " km/h",
        }
    end
    return cells
end

local function weather_high_low(renderer, high, low)
    local zh = renderer.has_cjk
    if high ~= nil and low ~= nil then
        return (zh and "高 " or "H ") .. fmt_num(high) .. "° / "
            .. (zh and "低 " or "L ") .. fmt_num(low) .. "°"
    elseif high ~= nil then
        return (zh and "高 " or "H ") .. fmt_num(high) .. "°"
    elseif low ~= nil then
        return (zh and "低 " or "L ") .. fmt_num(low) .. "°"
    end
    return ""
end

local function weather_range(high, low)
    if high ~= nil and low ~= nil then
        return fmt_num(high) .. "°/" .. fmt_num(low) .. "°"
    elseif high ~= nil then
        return fmt_num(high) .. "°"
    elseif low ~= nil then
        return fmt_num(low) .. "°"
    end
    return ""
end

function AssistantRenderer:weather_compact_lines(weather)
    local cells = self:weather_metric_cells(weather)
    local lines = {}
    local parts = {}
    for index = 1, math.min(2, #cells) do
        parts[#parts + 1] = cells[index].label .. " " .. cells[index].value
    end
    if #parts > 0 then
        lines[#lines + 1] = { text = table.concat(parts, " · "), color = P.soft_ink }
    end
    parts = {}
    for index = 3, #cells do
        parts[#parts + 1] = cells[index].label .. " " .. cells[index].value
    end
    local range = weather_range(weather.high, weather.low)
    if range ~= "" then
        parts[#parts + 1] = range
    end
    if #parts > 0 then
        lines[#lines + 1] = { text = table.concat(parts, " · "), color = P.soft_ink }
    end
    return lines
end

function AssistantRenderer:draw_weather_content(state, weather)
    local L = state.layout
    local ctx = self.ctx
    local body_top, body_bottom = L.text_top, L.text_bottom
    local unit = weather.unit == "fahrenheit" and "°F" or "°C"
    local condition = clean_line(weather.condition or "")
    local temp_num = fmt_num(weather.temperature)
    local high_low = weather_high_low(self, weather.high, weather.low)
    local panel_inset = self.compact and 2 or clamp(round(L.body_size * 0.12), 2, 5)
    local pad_x = self.compact
        and clamp(round(L.body_size * 0.3), 4, 10)
        or clamp(round(L.body_size * 0.4), 6, 13)
    local radius = clamp(round(L.body_size * 0.3), 6, 12)

    if self.compact then
        local big_size = clamp(round(L.body_size * 1.75), 26, 32)
        local unit_size = clamp(round(big_size * 0.5), 12, 16)
        local cond_size = clamp(round(L.body_size * 0.82), 12, 15)
        local detail_size = clamp(round(L.body_size * 0.82), 12, 14)
        local big_font = self:font(big_size)
        local unit_font = self:font(unit_size)
        local cond_font = self:font(cond_size)
        local hero_h = math.max(big_size + 3, round(big_size * 1.12))
        theme.draw_panel(self, body_top, body_top + hero_h, panel_inset, P.card,
            clamp(round(L.body_size * 0.28), 6, 10))
        local left, span = self.span_at(body_top, hero_h)
        local inner_x = left + panel_inset + pad_x
        local inner_w = math.max(1, span - panel_inset * 2 - pad_x * 2)
        local unit_gap = clamp(round(unit_size * 0.12), 1, 2)
        local cond_gap_inline = clamp(round(L.body_size * 0.32), 4, 8)
        local num_w = measure_width(ctx, temp_num, big_font)
        local unit_w = measure_width(ctx, unit, unit_font)
        local cond_fit = ""
        if condition ~= "" then
            local avail_cond = inner_w - (num_w + unit_gap + unit_w) - cond_gap_inline
            if avail_cond >= 8 then
                cond_fit = rt.fit_text(ctx, condition, avail_cond, cond_font)
            end
        end
        local cond_w = cond_fit ~= "" and theme.measure(ctx, cond_fit, cond_font) or 0
        local total_w = num_w + unit_gap + unit_w
            + (cond_fit ~= "" and (cond_gap_inline + cond_w) or 0)
        if total_w > inner_w then
            local allow_cond = cond_fit ~= ""
                and math.min(cond_w, math.floor(inner_w * 0.35)) or 0
            local num_avail = math.max(1, inner_w - unit_gap - unit_w
                - (allow_cond > 0 and (cond_gap_inline + allow_cond) or 0))
            if num_w > num_avail then
                temp_num = rt.fit_text(ctx, temp_num, num_avail, big_font)
                num_w = theme.measure(ctx, temp_num, big_font)
            end
            if cond_fit ~= "" then
                local avail_cond = inner_w - (num_w + unit_gap + unit_w) - cond_gap_inline
                if avail_cond >= 8 then
                    cond_fit = rt.fit_text(ctx, condition, avail_cond, cond_font)
                    cond_w = theme.measure(ctx, cond_fit, cond_font)
                else
                    cond_fit = ""
                    cond_w = 0
                end
            end
            total_w = num_w + unit_gap + unit_w
                + (cond_fit ~= "" and (cond_gap_inline + cond_w) or 0)
        end
        local start_x = inner_x + math.max(0, (inner_w - total_w) / 2)
        local cy = body_top + hero_h / 2
        draw_text(ctx, temp_num, start_x, cy, big_font, INK, "left")
        draw_text(ctx, unit, start_x + num_w + unit_gap,
            cy + (big_size - unit_size) / 2, unit_font, INK, "left")
        if cond_fit ~= "" then
            draw_text(ctx, cond_fit,
                start_x + num_w + unit_gap + unit_w + cond_gap_inline,
                cy, cond_font, P.cool, "left")
        end
        local y = body_top + hero_h + 2
        local line_h = math.max(detail_size + 2, round(detail_size * 1.2))
        for _, item in ipairs(self:weather_compact_lines(weather)) do
            if y + line_h > body_bottom then
                break
            end
            self:draw_row(item.text, y, line_h, detail_size, item.color, "center", L.text_pad)
            y = y + line_h
        end
        return
    end

    -- Hero card: oversized temperature on the left, condition and high/low on
    -- the right. Falls back to a centered stacked layout when the width is
    -- tight or the condition is too long for a two-column hero.
    local big_size = clamp(round(L.body_size * 1.9), 34, 60)
    local unit_size = clamp(round(big_size * 0.46), 15, 28)
    local cond_size = clamp(round(L.body_size * 0.8), 15, 24)
    local range_size = clamp(round(L.body_size * 0.65), 12, 18)
    local big_font = self:font(big_size)
    local unit_font = self:font(unit_size)
    local cond_font = self:font(cond_size)
    local range_font = self:font(range_size)
    local hero_pad_v = clamp(math.floor(L.body_size * 0.28), 4, 10)
    local cond_gap = clamp(round(L.body_size * 0.12), 2, 4)
    local unit_gap = clamp(round(unit_size * 0.12), 1, 3)
    local col_gap = clamp(round(L.body_size * 0.38), 8, 14)
    local gap = clamp(round(L.body_size * 0.2), 4, 7)

    local num_w = measure_width(ctx, temp_num, big_font)
    local unit_w = measure_width(ctx, unit, unit_font)
    local temp_w = num_w + unit_gap + unit_w
    local cond_w = condition ~= "" and measure_width(ctx, condition, cond_font) or 0
    local range_w = high_low ~= "" and measure_width(ctx, high_low, range_font) or 0
    local right_w = math.max(cond_w, range_w)
    local right_h = 0
    if condition ~= "" then
        right_h = right_h + cond_size
    end
    if condition ~= "" and high_low ~= "" then
        right_h = right_h + cond_gap
    end
    if high_low ~= "" then
        right_h = right_h + range_size
    end

    local function hero_inner(height)
        local left, span = self.span_at(body_top, height)
        local card_x = left + panel_inset
        local card_w = math.max(1, span - panel_inset * 2)
        local inner_x = card_x + pad_x
        local inner_w = math.max(1, card_w - pad_x * 2)
        return inner_x, inner_w
    end

    local two_h = math.max(big_size, right_h) + hero_pad_v * 2
    local _, two_inner_w = hero_inner(two_h)
    local use_two = right_w > 0
        and (temp_w + col_gap + right_w) <= two_inner_w
        and temp_w <= two_inner_w * 0.68

    local line2_size = math.max(condition ~= "" and cond_size or 0,
        high_low ~= "" and range_size or 0)
    local stack_content_h = big_size
    if line2_size > 0 then
        stack_content_h = stack_content_h + cond_gap + line2_size
    end
    local stack_h = stack_content_h + hero_pad_v * 2
    local hero_h = use_two and two_h or stack_h
    local inner_x, inner_w = hero_inner(hero_h)

    theme.draw_panel(self, body_top, body_top + hero_h, panel_inset, P.card, radius)
    local center_y = body_top + hero_h / 2

    if use_two then
        local left_max = inner_w - col_gap - right_w
        temp_num = rt.fit_text(ctx, temp_num,
            math.max(1, left_max - unit_gap - unit_w), big_font)
        num_w = theme.measure(ctx, temp_num, big_font)
        draw_text(ctx, temp_num, inner_x, center_y, big_font, INK, "left")
        draw_text(ctx, unit, inner_x + num_w + unit_gap,
            center_y + (big_size - unit_size) / 2, unit_font, INK, "left")

        local right_x = inner_x + inner_w
        local right_top = center_y - right_h / 2
        local cursor_y = right_top
        if condition ~= "" then
            local cond_fit = rt.fit_text(ctx, condition, math.max(1, right_w), cond_font)
            draw_text(ctx, cond_fit, right_x, cursor_y + cond_size / 2,
                cond_font, P.cool, "right")
            cursor_y = cursor_y + cond_size
            if high_low ~= "" then
                cursor_y = cursor_y + cond_gap
            end
        end
        if high_low ~= "" then
            local range_fit = rt.fit_text(ctx, high_low, math.max(1, right_w), range_font)
            draw_text(ctx, range_fit, right_x, cursor_y + range_size / 2,
                range_font, P.soft_ink, "right")
        end
    else
        local content_top = body_top + math.floor((hero_h - stack_content_h) / 2)
        local num_avail = math.max(1, inner_w - unit_gap - unit_w)
        temp_num = rt.fit_text(ctx, temp_num, num_avail, big_font)
        num_w = theme.measure(ctx, temp_num, big_font)
        if num_w + unit_gap + unit_w > inner_w then
            unit = rt.fit_text(ctx, unit,
                math.max(1, inner_w - num_w - unit_gap), unit_font)
            unit_w = theme.measure(ctx, unit, unit_font)
        end
        local group_w = num_w + unit_gap + unit_w
        local start_x = inner_x + math.max(0, (inner_w - group_w) / 2)
        local num_cy = content_top + big_size / 2
        draw_text(ctx, temp_num, start_x, num_cy, big_font, INK, "left")
        draw_text(ctx, unit, start_x + num_w + unit_gap,
            num_cy + (big_size - unit_size) / 2, unit_font, INK, "left")

        if line2_size > 0 then
            local line_cy = content_top + big_size + cond_gap + line2_size / 2
            local pieces = {}
            if condition ~= "" then
                pieces[#pieces + 1] = { text = condition, font = cond_font,
                    color = P.cool, width = cond_w }
            end
            if high_low ~= "" then
                pieces[#pieces + 1] = { text = high_low, font = range_font,
                    color = P.soft_ink, width = range_w }
            end
            local piece_gap = cond_gap * 2
            local total_w = piece_gap * (#pieces - 1)
            for _, piece in ipairs(pieces) do
                total_w = total_w + piece.width
            end
            if total_w > inner_w and #pieces > 0 then
                local avail = math.max(1, inner_w - piece_gap * (#pieces - 1))
                local sum = 0
                for _, piece in ipairs(pieces) do
                    sum = sum + piece.width
                end
                if sum <= 0 then
                    sum = 1
                end
                for _, piece in ipairs(pieces) do
                    piece.width = math.max(1, math.floor(avail * piece.width / sum))
                    piece.text = rt.fit_text(ctx, piece.text, piece.width, piece.font)
                    piece.width = theme.measure(ctx, piece.text, piece.font)
                end
                total_w = piece_gap * (#pieces - 1)
                for _, piece in ipairs(pieces) do
                    total_w = total_w + piece.width
                end
            end
            local px = inner_x + math.max(0, (inner_w - total_w) / 2)
            for _, piece in ipairs(pieces) do
                if piece.text ~= "" then
                    draw_text(ctx, piece.text, px, line_cy, piece.font, piece.color, "left")
                end
                px = px + piece.width + piece_gap
            end
        end
    end

    local y = body_top + hero_h + gap

    -- Three-column metric strip: label above value, no divider clutter.
    local cells = self:weather_metric_cells(weather)
    if #cells > 0 then
        local label_size = clamp(round(L.body_size * 0.5), 11, 13)
        local value_size = clamp(round(L.body_size * 0.68), 14, 21)
        local label_font = self:font(label_size)
        local value_font = self:font(value_size)
        local label_gap = clamp(round(L.body_size * 0.08), 1, 3)
        local pad_stats_v = clamp(round(L.body_size * 0.18), 3, 6)
        local stats_h = label_size + label_gap + value_size + pad_stats_v * 2
        local remaining = body_bottom - y
        if stats_h > remaining then
            local min_h = label_size + label_gap + value_size + 2
            if remaining < min_h then
                stats_h = 0
            else
                pad_stats_v = math.max(1,
                    math.floor((remaining - label_size - label_gap - value_size) / 2))
                stats_h = label_size + label_gap + value_size + pad_stats_v * 2
            end
        end
        if stats_h > 0 then
            local card_left, card_span = self.span_at(y, stats_h)
            local cards_left = card_left + panel_inset
            local cards_w = math.max(1, card_span - panel_inset * 2)
            local count = #cells
            local cell_gap = clamp(round(L.body_size * 0.18), 3, 6)
            local cell_w = math.max(1,
                math.floor((cards_w - cell_gap * (count - 1)) / count))
            local total_w = cell_w * count + cell_gap * (count - 1)
            local start_x = cards_left + math.floor((cards_w - total_w) / 2)
            local cell_radius = clamp(round(L.body_size * 0.28), 6, 11)
            for index, cell in ipairs(cells) do
                local cx = start_x + (index - 1) * (cell_w + cell_gap)
                theme.fill_rounded(ctx, cx, y, cell_w, stats_h, cell_radius, P.card)
                local label_cy = y + pad_stats_v + label_size / 2
                local value_cy = y + pad_stats_v + label_size + label_gap + value_size / 2
                local text_w = math.max(1, cell_w - 6)
                local label_fit = rt.fit_text(ctx, cell.label, text_w, label_font)
                draw_text(ctx, label_fit, cx + cell_w / 2, label_cy,
                    label_font, MUTED, "center")
                local value_fit = rt.fit_text(ctx, cell.value, text_w, value_font)
                draw_text(ctx, value_fit, cx + cell_w / 2, value_cy,
                    value_font, INK, "center")
            end
            y = y + stats_h + gap
        end
    end

    -- Forecast card: rows sized to the remaining space, up to three days.
    local daily = type(weather.daily) == "table" and weather.daily or {}
    if #daily == 0 then
        return
    end
    local forecast_size = clamp(round(L.body_size * 0.75), 13, 18)
    local forecast_font = self:font(forecast_size)
    local row_h = math.max(forecast_size + 7, round(forecast_size * 1.45))
    local pad_f = clamp(round(L.body_size * 0.1), 2, 4)
    local avail_h = body_bottom - y
    local max_rows = math.min(#daily, 3, math.floor((avail_h - pad_f * 2) / row_h))
    if max_rows < 1 then
        return
    end
    local card_h = max_rows * row_h + pad_f * 2
    local card_left, card_span = self.span_at(y, card_h)
    theme.draw_panel(self, y, y + card_h, panel_inset, P.card, radius)
    local inner_left = card_left + panel_inset + pad_x
    local inner_right = card_left + card_span - panel_inset - pad_x
    local inner_w = math.max(1, inner_right - inner_left)
    local label_gap = clamp(round(forecast_size * 0.5), 4, 8)

    for index = 1, max_rows do
        local day = type(daily[index]) == "table" and daily[index] or {}
        local row_top = y + pad_f + (index - 1) * row_h
        local row_cy = round(row_top + row_h / 2)
        if index < max_rows then
            local sep_y = row_top + row_h
            ctx.strokeStyle = P.border
            ctx.lineWidth = 1
            ctx.lineCap = "butt"
            ctx:line(round(inner_left), round(sep_y), round(inner_right), round(sep_y))
        end
        local date_text = short_date(day.date or "")
        if date_text == "" then
            date_text = "--"
        end
        local day_cond = clean_line(day.condition or "")
        local range_text = weather_range(day.high, day.low)
        local range_fit = range_text
        local range_w = range_text ~= "" and measure_width(ctx, range_text, forecast_font) or 0
        local range_cap = math.floor(inner_w * 0.46)
        if range_w > range_cap then
            range_fit = rt.fit_text(ctx, range_text, math.max(1, range_cap), forecast_font)
            range_w = theme.measure(ctx, range_fit, forecast_font)
        end
        local rest_w = math.max(1, inner_w - range_w - (range_w > 0 and label_gap or 0))
        local date_natural = measure_width(ctx, date_text, forecast_font)
        local date_cap = math.min(date_natural, math.max(12, math.floor(rest_w * 0.55)))
        local date_fit = rt.fit_text(ctx, date_text, date_cap, forecast_font)
        local date_w = theme.measure(ctx, date_fit, forecast_font)
        draw_text(ctx, date_fit, inner_left, row_cy, forecast_font, MUTED, "left")
        local cond_left = inner_left + date_w + label_gap
        local cond_max = inner_right - (range_w > 0 and (range_w + label_gap) or 0)
            - cond_left
        if day_cond ~= "" and cond_max >= 10 then
            local cond_fit = rt.fit_text(ctx, day_cond, cond_max, forecast_font)
            draw_text(ctx, cond_fit, cond_left, row_cy,
                forecast_font, P.soft_ink, "left")
        end
        if range_fit ~= "" then
            draw_text(ctx, range_fit, inner_right, row_cy, forecast_font, INK, "right")
        end
    end
end

function AssistantRenderer:draw_weather(state)
    local L = state.layout
    local snapshot = state.snapshot
    local weather = snapshot and type(snapshot.weather) == "table" and snapshot.weather or nil
    local meta1 = weather and weather.available and clean_line(weather.location or "")
        or (self.has_cjk and "天气" or "Weather")
    local meta2 = self:provider_meta(state, "weather")
    self:begin_page(state, self:label("weather"), meta1, meta2, { panel = false })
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
        theme.fill_rounded(ctx, left, top, size, size, radius, ACCENT)
        ctx.strokeStyle = P.on_accent
        ctx.lineWidth = math.max(2, line_width)
        ctx.lineCap = "round"
        ctx:line(left + size * 0.25, cy + size * 0.02,
            left + size * 0.44, cy + size * 0.21)
        ctx:line(left + size * 0.44, cy + size * 0.21,
            left + size * 0.78, cy - size * 0.22)
    else
        theme.stroke_rounded(ctx, left, top, size, size, radius, P.dim, line_width)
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
        local max_due_width = math.max(1, (base_left + base_span - pad) - text_x)
        local due = rt.fit_text(ctx, entry.due, max_due_width, due_font)
        ctx.font = due_font
        ctx.fillStyle = P.muted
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
        chips and { panel = false, meta2_chips = chips } or { panel = false })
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
    local top = math.max(L.divider_y + 1, L.text_top - (self.compact and 4 or 6))
    local bottom = L.text_bottom
    local count = #M.PAGES
    local region_h = math.floor((bottom - top) / count)
    if region_h < 10 then
        region_h = math.max(1, math.floor((bottom - top) / count))
    end
    local gap = clamp(round(region_h * 0.08), 2, 8)
    if region_h - gap < 8 then
        gap = math.max(0, region_h - 8)
    end
    local card_h = math.max(1, region_h - gap)
    local size = clamp(round(L.body_size * 0.78), 12, 24)
    local font = self:font(size)
    local ctx = self.ctx
    local inset_x = clamp(round(L.text_pad * 0.4), 2, 8)
    local cards = {}
    local safe_left, safe_right = -math.huge, math.huge
    for index, page in ipairs(M.PAGES) do
        local region_top = top + (index - 1) * region_h
        local card_top = region_top + math.floor(gap / 2)
        if card_top + card_h > bottom then
            card_top = math.max(top, bottom - card_h)
        end
        local left, span = self.span_at(card_top, card_h)
        safe_left = math.max(safe_left, left)
        safe_right = math.min(safe_right, left + span)
        cards[index] = { page = page, top = card_top }
    end
    local x1 = math.ceil(safe_left + inset_x)
    local x2 = math.floor(safe_right - inset_x)
    local w = math.max(1, x2 - x1)
    if not self.is_circle then
        w = math.max(1, round((safe_right - safe_left) - inset_x * 2))
        x1 = round((safe_left + safe_right) / 2 - w / 2)
    end
    for _, card in ipairs(cards) do
        local page = card.page
        local card_top = card.top
        local current = page == state.current_page
        theme.fill_rounded(ctx, x1, card_top, w, card_h,
            clamp(round(card_h * 0.18), 4, 12), current and P.card_active or P.card)
        if current then
            local bar_w = clamp(round(card_h * 0.055), 2, 4)
            local bar_x = x1 + clamp(round(card_h * 0.12), 4, 10)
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
        ctx:fillText(fitted, round(x1 + w / 2), round(card_top + card_h / 2))
        self.menu_boxes[#self.menu_boxes + 1] = {
            page = page,
            x1 = x1, y1 = card_top, x2 = x1 + w, y2 = card_top + card_h,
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
