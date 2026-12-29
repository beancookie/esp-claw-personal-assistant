-- Drawing and hit regions for the personal-assistant pages and page menu.
--
-- Layout geometry comes from reply_layout so the existing circular/rounded
-- chord calculations apply to every page. All text is clipped with fit_text;
-- no unbounded server string is ever drawn directly.

local rt = require("reply_text")

local M = {}

M.PAGES = { "home", "chat", "weather", "schedule", "todo" }
M.CYCLE_PAGES = { "home", "weather", "schedule", "todo" }

local BG = 0xFF12161C
local CARD = 0xFF1A212B
local INK = 0xFFE9EDF3
local MUTED = 0xFF8E9AA9
local ACCENT = 0xFFF0A24A
local DIVIDER = 0xFF2B3441
local ACTIVE_BG = 0xFF263140
local LOW_BATTERY = 0xFFE0645A

local LABELS = {
    home = { zh = "首页", en = "Home" },
    chat = { zh = "对话", en = "Chat" },
    weather = { zh = "天气", en = "Weather" },
    schedule = { zh = "日程", en = "Schedule" },
    todo = { zh = "待办", en = "Todo" },
}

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

local AssistantRenderer = {}
AssistantRenderer.__index = AssistantRenderer

function M.new(env)
    local self = setmetatable({}, AssistantRenderer)
    self.screen = env.screen
    self.ctx = env.ctx
    self.width = env.width
    self.height = env.height
    self.short_side = env.short_side
    self.family = env.family
    self.has_cjk = env.has_cjk
    self.span_at = env.span_at
    self.home_boxes = {}
    self.menu_boxes = {}
    return self
end

function AssistantRenderer:label(page)
    local item = LABELS[page] or LABELS.home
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
    elseif code == "network_error" then
        return zh and "网络错误" or "Network error"
    elseif code == "http_error" then
        return zh and "服务错误" or "HTTP error"
    elseif code == "parse_error" or code == "invalid_response" or code == "invalid_cache" then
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
        if state.snapshot then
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

function AssistantRenderer:updated_text(state)
    local snapshot = state.snapshot
    local generated = snapshot and tonumber(snapshot.generated_at) or nil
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
        local upd = self:updated_text(state)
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

function AssistantRenderer:begin_page(state, title, meta1, meta2)
    local L = state.layout
    self.screen:beginFrame({ clear = BG })
    self:draw_row(title, L.title_y - math.ceil(L.title_size / 2), L.title_size,
        L.title_size, ACCENT, "center", L.text_pad)
    if meta1 and meta1 ~= "" then
        self:draw_row(meta1, L.meta1_y - math.ceil(L.meta_size / 2), L.meta_size,
            L.meta_size, MUTED, "center", L.text_pad)
    end
    if meta2 and meta2 ~= "" then
        self:draw_row(meta2, L.meta2_y - math.ceil(L.meta_size / 2), L.meta_size,
            L.meta_size, MUTED, "center", L.text_pad)
    end
    local ctx = self.ctx
    ctx.strokeStyle = DIVIDER
    ctx.lineWidth = 1
    ctx:line(L.divider_left, L.divider_y, L.divider_right, L.divider_y)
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

function AssistantRenderer:draw_footer(state, text)
    local L = state.layout
    local ctx = self.ctx
    local y = L.footer_center - round(L.footer_size * 0.14)
    local label = text
    if state.battery_soc then
        label = label .. "  " .. string.format("%d%%", state.battery_soc)
    end
    self:draw_row(label, y - math.ceil(L.footer_size / 2), L.footer_size,
        L.footer_size, MUTED, "center", L.text_pad)
    local chevron = clamp(round(L.footer_size * 0.34), 3, 6)
    ctx.strokeStyle = MUTED
    ctx.lineWidth = 2
    ctx.lineCap = "round"
    local left_x = L.foot_left + 14
    local right_x = L.foot_left + L.foot_width - 14
    ctx:line(left_x + chevron, L.footer_center - chevron, left_x, L.footer_center)
    ctx:line(left_x, L.footer_center, left_x + chevron, L.footer_center + chevron)
    ctx:line(right_x - chevron, L.footer_center - chevron, right_x, L.footer_center)
    ctx:line(right_x, L.footer_center, right_x - chevron, L.footer_center + chevron)
end

function AssistantRenderer:draw_message(state, message, sub)
    local L = state.layout
    local top, bottom = L.text_top, L.text_bottom
    local size = clamp(round(L.body_size * 0.74), 13, 24)
    local sub_size = clamp(round(L.body_size * 0.54), 10, 17)
    local total = size + (sub and #sub > 0 and (sub_size + 6) or 0)
    local y = top + math.floor(math.max(0, (bottom - top - total) / 2))
    self:draw_row(message, y, size, size, INK, "center", L.text_pad)
    if sub and sub ~= "" then
        self:draw_row(sub, y + size + 6, sub_size, sub_size, MUTED, "center", L.text_pad)
    end
end

function AssistantRenderer:draw_home_card(state, page, top, height, title, line1, line2)
    local L = state.layout
    local ctx = self.ctx
    local left, span = self.span_at(top, height)
    local pad = L.text_pad
    local x = round(left + pad)
    local w = math.max(1, round(span - pad * 2))
    ctx.fillStyle = CARD
    ctx:fillRect(x, top + 1, w, math.max(1, height - 2))
    ctx.strokeStyle = DIVIDER
    ctx.lineWidth = 1
    ctx:strokeRect(x + 0.5, top + 1.5, math.max(1, w - 1), math.max(1, height - 3))
    local title_size = clamp(round(L.body_size * 0.52), 10, 18)
    local detail_size = clamp(round(L.body_size * 0.44), 9, 15)
    local inner_pad = 6
    local title_h = title_size + 2
    local detail_h = detail_size + 2
    if title_h + detail_h > height - 4 then
        -- Compact card (small circular screens): title and summary share one row.
        local size = clamp(round(L.body_size * 0.5), 10, 14)
        local font = self:font(size)
        local max_w = math.max(1, round(span - inner_pad * 2))
        ctx.font = font
        local shown_title = rt.fit_text(ctx, title, math.max(1, math.floor(max_w * 0.42)), font)
        local title_metrics = ctx:measureText(shown_title)
        local title_w = title_metrics and title_metrics.width or 0
        local value = line1 and line1 ~= "" and line1 or (line2 or "")
        local shown_value = ""
        local value_x = x + inner_pad
        if value ~= "" then
            local value_w = math.max(1, math.floor(max_w - title_w - 4))
            shown_value = rt.fit_text(ctx, value, value_w, font)
        end
        local row_y = top + math.floor(height / 2)
        ctx.textBaseline = "middle"
        ctx.textAlign = "left"
        ctx.font = font
        ctx.fillStyle = ACCENT
        ctx:fillText(shown_title, x + inner_pad, row_y)
        if shown_value ~= "" then
            ctx.fillStyle = INK
            ctx:fillText(shown_value, value_x + title_w + 4, row_y)
        end
    else
        local y = top + 3
        self:draw_row(title, y, title_h, title_size, ACCENT, "left", inner_pad)
        y = y + title_h
        if line1 and line1 ~= "" and y + detail_h <= top + height - 1 then
            self:draw_row(line1, y, detail_h, detail_size, INK, "left", inner_pad)
            y = y + detail_h
        end
        if line2 and line2 ~= "" and y + detail_h <= top + height - 1 then
            self:draw_row(line2, y, detail_h, detail_size, MUTED, "left", inner_pad)
        end
    end
    self.home_boxes[#self.home_boxes + 1] = {
        page = page,
        x1 = x, y1 = top, x2 = x + w, y2 = top + height,
    }
end

function AssistantRenderer:home_summaries(state)
    local snapshot = state.snapshot
    local zh = self.has_cjk
    local weather = snapshot and type(snapshot.weather) == "table" and snapshot.weather or nil
    local schedule = snapshot and type(snapshot.schedule) == "table" and snapshot.schedule or nil
    local todo = snapshot and type(snapshot.todo) == "table" and snapshot.todo or nil

    local w1, w2
    if not weather then
        w1, w2 = zh and "尚无数据" or "No data", ""
    elseif weather.enabled == false then
        w1, w2 = zh and "未启用" or "Disabled", ""
    elseif weather.available then
        local unit = weather.unit == "fahrenheit" and "°F" or "°C"
        w1 = string.format("%s %s%s %s", clean_line(weather.location or ""),
            fmt_num(weather.temperature), unit, clean_line(weather.condition or ""))
        local high = weather.high and (fmt_num(weather.high) .. "°") or "--"
        local low = weather.low and (fmt_num(weather.low) .. "°") or "--"
        local humidity = weather.humidity and (fmt_num(weather.humidity) .. "%") or "--"
        w2 = (zh and "高 " or "H ") .. high .. (zh and " 低 " or " L ") .. low
            .. (zh and " 湿度 " or " RH ") .. humidity
    else
        w1 = zh and "暂无天气数据" or "No weather"
        w2 = self:error_text(weather.error_code)
    end

    local s1, s2
    if not schedule then
        s1, s2 = zh and "尚无数据" or "No data", ""
    elseif schedule.enabled == false then
        s1, s2 = zh and "未启用" or "Disabled", ""
    elseif schedule.available then
        local events = type(schedule.events) == "table" and schedule.events or {}
        local count = #events
        if count == 0 then
            s1, s2 = zh and "近期无日程" or "No upcoming events", ""
        else
            local event = type(events[1]) == "table" and events[1] or {}
            s1 = clean_line(event.title or (zh and "(无标题)" or "(untitled)"))
            local date = short_date(event.start_date)
            local clock = event.all_day and (zh and "全天" or "All day")
                or clean_line(event.start_time or "")
            s2 = date .. (clock ~= "" and (" " .. clock) or "")
            if count > 1 then
                s2 = s2 .. string.format(zh and " · 共 %d 项" or " · %d events", count)
            end
        end
    else
        s1 = zh and "暂无日程数据" or "No schedule"
        s2 = self:error_text(schedule.error_code)
    end

    local t1, t2
    if not todo then
        t1, t2 = zh and "尚无数据" or "No data", ""
    elseif todo.enabled == false then
        t1, t2 = zh and "未启用" or "Disabled", ""
    elseif todo.available then
        local open = tonumber(todo.open_count) or 0
        local done = tonumber(todo.done_count) or 0
        t1 = string.format(zh and "未完成 %d · 已完成 %d" or "%d open · %d done", open, done)
        local items = type(todo.items) == "table" and todo.items or {}
        local next_title = nil
        for _, item in ipairs(items) do
            if type(item) == "table" and not item.done and type(item.title) == "string" then
                next_title = clean_line(item.title)
                break
            end
        end
        t2 = next_title or (open == 0 and (zh and "全部完成" or "All done") or "")
    else
        t1 = zh and "暂无待办数据" or "No todo"
        t2 = self:error_text(todo.error_code)
    end
    return { w1, w2, s1, s2, t1, t2 }
end

function AssistantRenderer:draw_home(state)
    local L = state.layout
    self.home_boxes = {}
    self:begin_page(state, self:label("home"), self:updated_text(state),
        self:service_status_text(state))
    local summaries = self:home_summaries(state)
    local top, bottom = L.text_top, L.text_bottom
    local gap = clamp(round(L.body_size * 0.24), 4, 8)
    local card_h = math.floor((bottom - top - gap * 2) / 3)
    if card_h < 16 then
        gap = 2
        card_h = math.max(8, math.floor((bottom - top - gap * 2) / 3))
    end
    local pages = { "weather", "schedule", "todo" }
    for index, page in ipairs(pages) do
        local y = top + (index - 1) * (card_h + gap)
        local line1 = summaries[(index - 1) * 2 + 1]
        local line2 = summaries[(index - 1) * 2 + 2]
        self:draw_home_card(state, page, y, card_h, self:label(page), line1, line2)
    end
    local page_index = 1
    for index, name in ipairs(M.CYCLE_PAGES) do
        if name == state.page then
            page_index = index
            break
        end
    end
    self:draw_footer(state, string.format("%d/%d · %s", page_index, #M.CYCLE_PAGES,
        self:menu_hint(state)))
    self.screen:endFrame()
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
            self.has_cjk and "请在管理台启用" or "Enable in admin")
    elseif not weather.available then
        self:draw_message(state, self.has_cjk and "暂无天气数据" or "No weather data",
            self:error_text(weather.error_code))
    else
        local unit = weather.unit == "fahrenheit" and "°F" or "°C"
        local big_size = clamp(round(L.body_size * 1.55), 22, 46)
        local condition = clean_line(weather.condition or "")
        local headline = fmt_num(weather.temperature) .. unit
        if condition ~= "" then
            headline = headline .. "  " .. condition
        end
        local body_top, body_bottom = L.text_top, L.text_bottom
        self:draw_row(headline, body_top, big_size, big_size, INK, "center", L.text_pad)
        local detail_size = clamp(round(L.body_size * 0.6), 11, 19)
        local line_h = math.max(detail_size + 3, round(detail_size * 1.34))
        local y = body_top + big_size + clamp(round(L.body_size * 0.12), 2, 5)
        local lines = {}
        local parts = {}
        if weather.apparent_temperature ~= nil then
            parts[#parts + 1] = (self.has_cjk and "体感 " or "Feels ") .. fmt_num(weather.apparent_temperature) .. "°"
        end
        if weather.humidity ~= nil then
            parts[#parts + 1] = (self.has_cjk and "湿度 " or "RH ") .. fmt_num(weather.humidity) .. "%"
        end
        if #parts > 0 then
            lines[#lines + 1] = { text = table.concat(parts, " · "), color = INK }
        end
        parts = {}
        if weather.wind_kmh ~= nil then
            parts[#parts + 1] = (self.has_cjk and "风 " or "Wind ") .. fmt_num(weather.wind_kmh) .. " km/h"
        end
        if weather.high ~= nil or weather.low ~= nil then
            parts[#parts + 1] = (self.has_cjk and "高 " or "H ") .. fmt_num(weather.high)
                .. "° / " .. (self.has_cjk and "低 " or "L ") .. fmt_num(weather.low) .. "°"
        end
        if #parts > 0 then
            lines[#lines + 1] = { text = table.concat(parts, " · "), color = INK }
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
        for _, item in ipairs(lines) do
            if y + line_h > body_bottom then
                break
            end
            self:draw_row(item.text, y, line_h, detail_size, item.color, "center", L.text_pad)
            y = y + line_h
        end
    end
    self:draw_footer(state, string.format("%d/%d · %s", 2, #M.CYCLE_PAGES,
        self:menu_hint(state)))
    self.screen:endFrame()
end

function AssistantRenderer:list_lines(state, lines, empty_message)
    local L = state.layout
    if #lines == 0 then
        self:draw_message(state, empty_message, "")
        return
    end
    local size = clamp(round(L.body_size * 0.62), 11, 20)
    local line_h = math.max(size + 4, round(size * 1.42))
    local body_top, body_bottom = L.text_top, L.text_bottom
    local capacity = math.max(1, math.floor((body_bottom - body_top) / line_h))
    local reserve = #lines > capacity and 1 or 0
    local visible = math.max(1, capacity - reserve)
    for index = 1, math.min(#lines, visible) do
        local item = lines[index]
        local y = body_top + (index - 1) * line_h
        self:draw_row(item.text, y, line_h, size, item.color or INK, "left", L.text_pad)
    end
    if reserve > 0 then
        local remaining = #lines - visible
        local text = string.format(self.has_cjk and "… 还有 %d 项" or "… %d more", remaining)
        local y = body_top + visible * line_h
        self:draw_row(text, y, line_h, size, MUTED, "left", L.text_pad)
    end
end

function AssistantRenderer:draw_schedule(state)
    local L = state.layout
    local snapshot = state.snapshot
    local schedule = snapshot and type(snapshot.schedule) == "table" and snapshot.schedule or nil
    local events = schedule and type(schedule.events) == "table" and schedule.events or {}
    local meta1 = self:provider_meta(state, "schedule")
    local meta2 = ""
    if schedule and schedule.enabled ~= false then
        if schedule.available then
            meta2 = string.format(self.has_cjk and "共 %d 项" or "%d events", #events)
        elseif schedule.error_code then
            meta2 = self:error_text(schedule.error_code)
        end
    end
    self:begin_page(state, self:label("schedule"), meta1, meta2)
    if not schedule then
        self:draw_message(state, self.has_cjk and "尚无日程数据" or "No schedule data",
            self:service_status_text(state))
    elseif schedule.enabled == false then
        self:draw_message(state, self.has_cjk and "日程未启用" or "Schedule disabled",
            self.has_cjk and "请在管理台启用" or "Enable in admin")
    elseif not schedule.available then
        self:draw_message(state, self.has_cjk and "暂无日程数据" or "No schedule data",
            self:error_text(schedule.error_code))
    else
        local lines = {}
        local entries = {}
        for _, event in ipairs(events) do
            if type(event) == "table" then
                entries[#entries + 1] = event
            end
        end
        for _, event in ipairs(entries) do
            local date = short_date(event.start_date)
            local clock = event.all_day and (self.has_cjk and "全天" or "All day")
                or clean_line(event.start_time or "")
            local title = clean_line(event.title or (self.has_cjk and "(无标题)" or "(untitled)"))
            local line = date
            if clock ~= "" then
                line = line .. " " .. clock
            end
            line = line .. "  " .. title
            local location = clean_line(event.location or "")
            if location ~= "" then
                line = line .. " · " .. location
            end
            lines[#lines + 1] = { text = line, color = INK }
        end
        self:list_lines(state, lines, self.has_cjk and "近期无日程" or "No upcoming events")
    end
    self:draw_footer(state, string.format("%d/%d · %s", 3, #M.CYCLE_PAGES,
        self:menu_hint(state)))
    self.screen:endFrame()
end

function AssistantRenderer:draw_todo(state)
    local L = state.layout
    local snapshot = state.snapshot
    local todo = snapshot and type(snapshot.todo) == "table" and snapshot.todo or nil
    local items = todo and type(todo.items) == "table" and todo.items or {}
    local meta1 = self:updated_text(state)
    local meta2 = ""
    if todo and todo.enabled ~= false then
        if todo.available then
            meta2 = string.format(self.has_cjk and "未完成 %d · 已完成 %d" or "%d open · %d done",
                tonumber(todo.open_count) or 0, tonumber(todo.done_count) or 0)
        elseif todo.error_code then
            meta2 = self:error_text(todo.error_code)
        end
    end
    self:begin_page(state, self:label("todo"), meta1, meta2)
    if not todo then
        self:draw_message(state, self.has_cjk and "尚无待办数据" or "No todo data",
            self:service_status_text(state))
    elseif todo.enabled == false then
        self:draw_message(state, self.has_cjk and "待办未启用" or "Todo disabled",
            self.has_cjk and "请在管理台启用" or "Enable in admin")
    elseif not todo.available then
        self:draw_message(state, self.has_cjk and "暂无待办数据" or "No todo data",
            self:error_text(todo.error_code))
    else
        local lines = {}
        for _, item in ipairs(items) do
            if type(item) == "table" then
                local mark = item.done and "[x] " or "[ ] "
                local line = mark .. clean_line(item.title or "")
                if type(item.due) == "string" and item.due ~= "" then
                    line = line .. " · " .. item.due
                end
                lines[#lines + 1] = {
                    text = line,
                    color = item.done and MUTED or INK,
                }
            end
        end
        self:list_lines(state, lines, self.has_cjk and "暂无待办" or "No todos")
    end
    self:draw_footer(state, string.format("%d/%d · %s", 4, #M.CYCLE_PAGES,
        self:menu_hint(state)))
    self.screen:endFrame()
end

function AssistantRenderer:draw(state)
    local page = state.page
    if page == "home" then
        self:draw_home(state)
    elseif page == "weather" then
        self:draw_weather(state)
    elseif page == "schedule" then
        self:draw_schedule(state)
    elseif page == "todo" then
        self:draw_todo(state)
    else
        self:draw_home(state)
    end
end

function AssistantRenderer:draw_menu(state)
    local L = state.layout
    self.menu_boxes = {}
    self:begin_page(state, self.has_cjk and "页面" or "Pages",
        self.has_cjk and ("当前：" .. self:label(state.current_page))
            or ("Current: " .. self:label(state.current_page)), "")
    local top, bottom = L.text_top, L.text_bottom
    local count = #M.PAGES
    local item_h = math.floor((bottom - top) / count)
    if item_h < 12 then
        item_h = math.max(8, math.floor((bottom - top) / count))
    end
    local size = clamp(round(L.body_size * 0.78), 12, 24)
    local ctx = self.ctx
    for index, page in ipairs(M.PAGES) do
        local y = top + (index - 1) * item_h
        local left, span = self.span_at(y, item_h)
        local pad = L.text_pad
        local x = round(left + pad)
        local w = math.max(1, round(span - pad * 2))
        if page == state.current_page then
            ctx.fillStyle = ACTIVE_BG
            ctx:fillRect(x, y + 2, w, math.max(1, item_h - 4))
        end
        local text = self:label(page)
        if page == state.current_page then
            text = "> " .. text
        end
        self:draw_row(text, y, item_h, size,
            page == state.current_page and ACCENT or INK, "center", L.text_pad)
        self.menu_boxes[#self.menu_boxes + 1] = {
            page = page,
            x1 = x, y1 = y, x2 = x + w, y2 = y + item_h,
        }
    end
    self:draw_footer(state, self.has_cjk and "轻触选择" or "Tap to choose")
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

function AssistantRenderer:home_hit(x, y)
    for _, box in ipairs(self.home_boxes) do
        if x >= box.x1 and x <= box.x2 and y >= box.y1 and y <= box.y2 then
            return box.page
        end
    end
    return nil
end

return M
