-- Shared drawing primitives and page chrome for personal-assistant.
--
-- Feature page modules draw inside the body area using these helpers. All
-- text is clipped with fit_text; no unbounded server string is drawn directly.
-- Only fillRect/strokeRect/line/fillText/measureText are used through the
-- existing reply_theme primitives.

local rt = require("chat.text")
local theme = require("chat.theme")
local common = require("core.common")
local pages = require("assistant.pages")

local M = {}

M.PAGES = pages.PAGES
M.CYCLE_PAGES = pages.CYCLE_PAGES

local P = theme.P
local BG = P.bg
local INK = P.ink
local MUTED = P.muted

local function round(value)
    return math.floor(value + 0.5)
end

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

local function measure_width(ctx, text, font)
    ctx.font = font
    local metrics = ctx:measureText(text)
    return metrics and metrics.width or 0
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
    local descriptor = pages.get(page)
    local item = descriptor and descriptor.label or nil
    if not item then
        descriptor = pages.get("chat")
        item = descriptor and descriptor.label or { zh = "对话", en = "Chat" }
    end
    return self.has_cjk and item.zh or item.en
end

function AssistantRenderer:cycle_index(page)
    return pages.cycle_index(page)
end

function AssistantRenderer:cycle_count()
    return pages.cycle_count()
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

function AssistantRenderer:updated_text(state, timestamp, exact)
    local snapshot = state.snapshot
    local seconds = common.timestamp_seconds(exact)
    if seconds == nil then
        seconds = common.timestamp_seconds(timestamp)
    end
    if seconds == nil then
        seconds = common.timestamp_seconds(snapshot and snapshot.generated_at_exact)
    end
    if seconds == nil then
        local generated = common.finite_number(snapshot and snapshot.generated_at)
        if generated then
            seconds = math.floor(generated / 1000)
        end
    end
    if not seconds or seconds < 1704067200 then
        return self.has_cjk and "尚无数据" or "No data"
    end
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
        local upd = self:updated_text(state, provider.updated_at, provider.updated_at_exact)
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

function AssistantRenderer:draw_menu(state)
    local L = state.layout
    self.menu_boxes = {}
    local ctx = self.ctx
    local zh = self.has_cjk
    local count = #pages.PAGES
    local per_page = math.max(1, pages.MENU_PER_PAGE or 6)
    local page_count = math.max(1, math.ceil(count / per_page))
    local menu_page = clamp(math.floor(tonumber(state.menu_page) or 1), 1, page_count)
    local compact = self.compact
    self.screen:beginFrame({ clear = BG })

    local handle_w = compact and 28 or clamp(round(self.width * 0.11), 32, 44)
    local handle_h = compact and 3 or 4
    local handle_y = clamp(round(L.title_y * 0.40), 8, 24)
    local handle_x = round((self.width - handle_w) / 2)
    theme.fill_rounded(ctx, handle_x, handle_y, handle_w, handle_h,
        math.floor(handle_h / 2), P.accent_muted)

    local capsule_size = clamp(round(L.meta_size * 0.86), 11, 20)
    local capsule_h = capsule_size + (compact and 6 or 8)
    local capsule_top = handle_y + handle_h
        + clamp(round(L.meta_size * 0.35), 4, 8)
    local cap_left, cap_span = self.span_at(capsule_top, capsule_h)
    local cap_margin = clamp(round(L.text_pad * 0.8), 4, 10)
    local capsule_max_w = math.max(1, cap_span - cap_margin * 2)
    local cap_pad = clamp(round(capsule_size * 0.7), 7, 13)
    local cap_font = self:font(capsule_size)
    local cap_label = rt.fit_text(ctx, self:label(state.current_page),
        math.max(1, capsule_max_w - cap_pad * 2), cap_font)
    local cap_label_w = measure_width(ctx, cap_label, cap_font)
    local capsule_w = math.max(1, math.min(capsule_max_w,
        cap_label_w + cap_pad * 2))
    local capsule_x = round(cap_left + cap_span / 2 - capsule_w / 2)
    theme.fill_rounded(ctx, capsule_x, capsule_top, capsule_w, capsule_h,
        math.floor(capsule_h / 2), P.accent_soft)
    theme.stroke_rounded(ctx, capsule_x, capsule_top, capsule_w, capsule_h,
        math.floor(capsule_h / 2), P.accent_muted, 1)
    ctx.font = cap_font
    ctx.fillStyle = P.accent
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    ctx:fillText(cap_label, round(capsule_x + capsule_w / 2),
        round(capsule_top + capsule_h / 2))

    local header_bottom = capsule_top + capsule_h
    if page_count > 1 then
        local dot_h = compact and 4 or 5
        local dot_gap = compact and 4 or 5
        local active_w = compact and 10 or 14
        local total_w = active_w + (page_count - 1) * (dot_h + dot_gap)
        local dots_top = header_bottom + clamp(round(L.meta_size * 0.3), 4, 7)
        local dot_left, dot_span = self.span_at(dots_top, dot_h)
        if total_w <= math.max(1, dot_span - 8) and page_count <= 6 then
            local x = round(dot_left + dot_span / 2 - total_w / 2)
            for index = 1, page_count do
                local active = index == menu_page
                local w = active and active_w or dot_h
                theme.fill_rounded(ctx, x, dots_top, w, dot_h,
                    math.floor(dot_h / 2), active and P.accent or P.border)
                x = x + w + dot_gap
            end
        else
            local dots_font = self:font(clamp(round(L.meta_size * 0.72), 10, 16))
            local text = string.format("%d/%d", menu_page, page_count)
            ctx.font = dots_font
            ctx.fillStyle = MUTED
            ctx.textAlign = "center"
            ctx.textBaseline = "middle"
            ctx:fillText(rt.fit_text(ctx, text, math.max(1, dot_span - 8), dots_font),
                round(dot_left + dot_span / 2), round(dots_top + dot_h / 2))
        end
        header_bottom = dots_top + dot_h
    end

    local header_gap = compact and 6 or clamp(round(L.body_size * 0.34), 8, 14)
    local top = math.min(L.text_bottom - 1, header_bottom + header_gap)
    local bottom = L.text_bottom
    local body_h = math.max(1, bottom - top)
    local first = (menu_page - 1) * per_page + 1
    local last = math.min(count, first + per_page - 1)
    local items = {}
    for index = first, last do
        items[#items + 1] = pages.PAGES[index]
    end

    local cols_max = math.max(1, pages.MENU_COLS or 3)
    local rows_max = math.max(1, pages.MENU_ROWS or 2)
    local item_count = #items
    if item_count > 0 then
        local cols = math.min(cols_max, item_count)
        local rows = math.min(rows_max, math.ceil(item_count / cols_max))
        local inset_x = clamp(round(L.text_pad * 0.35), 2, 6)
        local _, bottom_span = self.span_at(math.max(0, bottom - 1), 1)
        local safe_width = math.max(1, bottom_span - inset_x * 2)
        local gap = clamp(round(math.min(body_h, safe_width) * 0.06), 3, 10)
        if rows > 1 then
            gap = math.min(gap, math.max(0, math.floor((body_h - rows) / (rows - 1))))
        end
        if cols > 1 then
            gap = math.min(gap, math.max(0, math.floor((safe_width - cols) / (cols - 1))))
        end
        local height_max = math.floor((body_h - (rows - 1) * gap) / rows)
        local width_max = math.floor((safe_width - (cols - 1) * gap) / cols)
        local max_tile = math.min(body_h * 0.58, safe_width * 0.42)
        local tile = math.max(1, math.floor(math.min(height_max, width_max, max_tile)))
        local grid_h = rows * tile + (rows - 1) * gap
        local grid_top = round(top + (body_h - grid_h) / 2)
        local radius = clamp(round(tile * 0.17), 5, 16)
        local pad = clamp(round(tile * 0.10), 3, 8)
        local max_w = math.max(1, tile - pad * 2)
        local size = clamp(round(tile * 0.30), 10, 24)
        local widest = 0
        local probe_font = self:font(size)
        for _, item in ipairs(items) do
            local label_w = measure_width(ctx, self:label(item.id), probe_font)
            if label_w > widest then
                widest = label_w
            end
        end
        if widest > max_w then
            size = math.max(9, math.floor(size * max_w / widest))
        end
        local font = self:font(size)
        local ring = math.min(compact and 2 or clamp(round(tile * 0.045), 2, 4),
            inset_x)

        local panel_pad = clamp(round(tile * 0.12), 4, 10)
        local panel_top = math.max(0, grid_top - panel_pad)
        local panel_bottom = math.min(L.footer_y - 1, grid_top + grid_h + panel_pad)
        theme.draw_panel(self, panel_top, panel_bottom,
            clamp(round(L.text_pad * 0.25), 2, 5), P.card_soft,
            clamp(round(tile * 0.22), 8, 18))

        for row = 0, rows - 1 do
            local row_first = row * cols_max + 1
            local row_last = math.min(item_count, row_first + cols_max - 1)
            local row_count = row_last - row_first + 1
            if row_count > 0 then
                local card_top = grid_top + row * (tile + gap)
                local left, span = self.span_at(card_top, tile)
                local row_w = row_count * tile + (row_count - 1) * gap
                local min_x = math.ceil(left + inset_x)
                local max_x = math.floor(left + span - inset_x - row_w)
                local x = round(left + span / 2 - row_w / 2)
                if max_x >= min_x then
                    x = clamp(x, min_x, max_x)
                else
                    x = min_x
                end
                for col = 1, row_count do
                    local page = items[row_first + col - 1]
                    local card_x = x + (col - 1) * (tile + gap)
                    local current = page.id == state.current_page
                    if current then
                        theme.fill_rounded(ctx, card_x - ring, card_top - ring,
                            tile + ring * 2, tile + ring * 2, radius + ring,
                            P.accent_soft)
                        theme.fill_rounded(ctx, card_x, card_top, tile, tile,
                            radius, P.accent)
                    else
                        theme.fill_rounded(ctx, card_x, card_top, tile, tile,
                            radius, P.card)
                        theme.stroke_rounded(ctx, card_x, card_top, tile, tile,
                            radius, P.border, 1)
                    end
                    local label = self:label(page.id)
                    local fitted = rt.fit_text(ctx, label, max_w, font)
                    ctx.font = font
                    ctx.fillStyle = current and P.on_accent or INK
                    ctx.textAlign = "center"
                    ctx.textBaseline = "middle"
                    ctx:fillText(fitted, round(card_x + tile / 2),
                        round(card_top + tile / 2))
                    self.menu_boxes[#self.menu_boxes + 1] = {
                        page = page.id,
                        x1 = card_x, y1 = card_top,
                        x2 = card_x + tile, y2 = card_top + tile,
                    }
                end
            end
        end
    end

    local footer_text = zh and "轻触选择"
        or (page_count > 1 and "Tap · Swipe" or "Tap to choose")
    self:draw_footer(state, footer_text, { arrows = page_count > 1 })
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
