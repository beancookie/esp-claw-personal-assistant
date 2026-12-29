-- Drawing and hit regions for the personal-assistant pages and page menu.
--
-- Layout geometry comes from reply_layout so the existing circular/rounded
-- chord calculations apply to every page. All text is clipped with fit_text;
-- no unbounded server string is ever drawn directly.

local rt = require("reply_text")

local M = {}

M.PAGES = { "chat", "weather", "schedule", "todo" }
M.CYCLE_PAGES = { "weather", "schedule", "todo" }

local BG = 0xFF12161C
local INK = 0xFFE9EDF3
local MUTED = 0xFF8E9AA9
local ACCENT = 0xFFF0A24A
local DIVIDER = 0xFF2B3441
local ACTIVE_BG = 0xFF263140
local LOW_BATTERY = 0xFFE0645A

local LABELS = {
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

local function measure_width(ctx, text, font)
    ctx.font = font
    local metrics = ctx:measureText(text)
    return metrics and metrics.width or 0
end

local function todo_metrics(L)
    local title_size = clamp(round(L.body_size * 0.9), 14, 28)
    local due_size = clamp(round(L.body_size * 0.5), 9, 16)
    local title_h = math.max(title_size + 4, round(title_size * 1.25))
    local due_h = math.max(due_size + 2, round(due_size * 1.25))
    return {
        title_size = title_size,
        due_size = due_size,
        title_h = title_h,
        due_h = due_h,
        due_gap = clamp(round(due_size * 0.2), 1, 3),
        row_gap = clamp(round(title_size * 0.42), 5, 12),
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
        local block_h = metrics.title_h
        if entry.due ~= "" then
            block_h = block_h + metrics.due_gap + metrics.due_h
        end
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
    self.short_side = env.short_side
    self.family = env.family
    self.has_cjk = env.has_cjk
    self.is_circle = env.is_circle == true
    self.span_at = env.span_at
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
    self:draw_footer(state, string.format("%d/%d · %s", 1, #M.CYCLE_PAGES,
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
    self:draw_footer(state, string.format("%d/%d · %s", 2, #M.CYCLE_PAGES,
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
    ctx.lineWidth = clamp(round(size * 0.13), 1, 3)
    if done then
        ctx.fillStyle = ACTIVE_BG
        ctx:fillRect(left, top, size, size)
        ctx.strokeStyle = MUTED
        ctx:strokeRect(left + 0.5, top + 0.5, size - 1, size - 1)
        ctx.strokeStyle = ACCENT
        ctx.lineWidth = math.max(2, ctx.lineWidth)
        ctx.lineCap = "round"
        ctx:line(left + size * 0.24, cy, left + size * 0.44, cy + size * 0.2)
        ctx:line(left + size * 0.44, cy + size * 0.2, left + size * 0.78, cy - size * 0.22)
    else
        ctx.strokeStyle = ACCENT
        ctx:strokeRect(left + 0.5, top + 0.5, size - 1, size - 1)
    end
end

function AssistantRenderer:draw_todo_item(state, metrics, row)
    local L = state.layout
    local ctx = self.ctx
    local entry = row.entry
    local top = L.text_top + row.top
    local left, span = self.span_at(top, metrics.title_h)
    local pad = L.text_pad
    local available = math.max(1, span - pad * 2)
    local max_text = math.max(1, available - metrics.check - metrics.icon_gap)
    local title_font = self:font(metrics.title_size)
    local title = rt.fit_text(ctx, entry.title, max_text, title_font)
    local title_w = measure_width(ctx, title, title_font)
    local block_w = metrics.check + metrics.icon_gap + title_w
    local start_x
    if self.is_circle then
        start_x = left + span / 2 - block_w / 2
        local min_x = left + pad
        local max_x = left + span - pad - block_w
        if max_x < min_x then
            start_x = min_x
        else
            start_x = clamp(start_x, min_x, max_x)
        end
    else
        start_x = left + pad
    end
    start_x = round(start_x)
    local title_cy = top + metrics.title_h / 2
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
        ctx:line(text_x, title_cy, text_x + title_w, title_cy)
    end
    if entry.due ~= "" then
        local due_top = top + metrics.title_h + metrics.due_gap
        local due_left, due_span = self.span_at(due_top, metrics.due_h)
        local due_x = math.max(text_x, due_left + pad)
        local due_max = math.max(1, due_left + due_span - pad - due_x)
        local due_font = self:font(metrics.due_size)
        local due = rt.fit_text(ctx, entry.due, due_max, due_font)
        ctx.font = due_font
        ctx.fillStyle = MUTED
        ctx.textAlign = "left"
        ctx.textBaseline = "middle"
        ctx:fillText(due, due_x, due_top + metrics.due_h / 2)
    end
end

function AssistantRenderer:draw_todo(state)
    local snapshot = state.snapshot
    local todo = snapshot and type(snapshot.todo) == "table" and snapshot.todo or nil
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
    self:begin_page(state, title, meta1, meta2)
    if not todo then
        self:draw_message(state, self.has_cjk and "尚无待办数据" or "No todo data",
            self:service_status_text(state))
    elseif todo.enabled == false then
        self:draw_message(state, self.has_cjk and "待办未启用" or "Todo disabled",
            self.has_cjk and "请在管理台启用" or "Enable in admin")
    elseif not todo.available then
        self:draw_message(state, self.has_cjk and "暂无待办数据" or "No todo data",
            self:error_text(todo.error_code))
    elseif #entries == 0 then
        self:draw_message(state, self.has_cjk and "暂无待办" or "No todos", "")
    else
        local page = pages[page_index]
        for _, row in ipairs(page.rows) do
            self:draw_todo_item(state, metrics, row)
        end
    end
    self:draw_footer(state, string.format("%d/%d · %s", 3, #M.CYCLE_PAGES,
        self:menu_hint(state)))
    self.screen:endFrame()
end

function AssistantRenderer:draw(state)
    local page = state.page
    if page == "weather" then
        self:draw_weather(state)
    elseif page == "schedule" then
        self:draw_schedule(state)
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

return M
