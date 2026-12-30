-- Weather page for personal-assistant.
--
-- Owns the weather refresh service and all weather-page drawing. Shared page
-- chrome and text fitting come from the renderer passed into draw(); all
-- weather labels, empty states and layout stay in this module.

local rt = require("chat.text")
local theme = require("chat.theme")
local refresh = require("assistant.weather_refresh")

local M = {}

M.id = "weather"
M.label = { zh = "天气", en = "Weather" }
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

local function metric_cells(renderer, weather)
    local zh = renderer.has_cjk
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

local function high_low(renderer, high, low)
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

local function compact_lines(renderer, weather)
    local cells = metric_cells(renderer, weather)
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

local function draw_weather_content(renderer, state, weather)
    local L = state.layout
    local ctx = renderer.ctx
    local body_top, body_bottom = L.text_top, L.text_bottom
    local unit = weather.unit == "fahrenheit" and "°F" or "°C"
    local condition = clean_line(weather.condition or "")
    local temp_num = fmt_num(weather.temperature)
    local high_low_text = high_low(renderer, weather.high, weather.low)
    local panel_inset = renderer.compact and 2 or clamp(round(L.body_size * 0.12), 2, 5)
    local pad_x = renderer.compact
        and clamp(round(L.body_size * 0.3), 4, 10)
        or clamp(round(L.body_size * 0.4), 6, 13)
    local radius = clamp(round(L.body_size * 0.3), 6, 12)

    if renderer.compact then
        local big_size = clamp(round(L.body_size * 1.75), 26, 32)
        local unit_size = clamp(round(big_size * 0.5), 12, 16)
        local cond_size = clamp(round(L.body_size * 0.82), 12, 15)
        local detail_size = clamp(round(L.body_size * 0.82), 12, 14)
        local big_font = renderer:font(big_size)
        local unit_font = renderer:font(unit_size)
        local cond_font = renderer:font(cond_size)
        local hero_h = math.max(big_size + 3, round(big_size * 1.12))
        theme.draw_panel(renderer, body_top, body_top + hero_h, panel_inset, P.card,
            clamp(round(L.body_size * 0.28), 6, 10))
        local left, span = renderer:span_at(body_top, hero_h)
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
        for _, item in ipairs(compact_lines(renderer, weather)) do
            if y + line_h > body_bottom then
                break
            end
            renderer:draw_row(item.text, y, line_h, detail_size, item.color, "center", L.text_pad)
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
    local big_font = renderer:font(big_size)
    local unit_font = renderer:font(unit_size)
    local cond_font = renderer:font(cond_size)
    local range_font = renderer:font(range_size)
    local hero_pad_v = clamp(math.floor(L.body_size * 0.28), 4, 10)
    local cond_gap = clamp(round(L.body_size * 0.12), 2, 4)
    local unit_gap = clamp(round(unit_size * 0.12), 1, 3)
    local col_gap = clamp(round(L.body_size * 0.38), 8, 14)
    local gap = clamp(round(L.body_size * 0.2), 4, 7)

    local num_w = measure_width(ctx, temp_num, big_font)
    local unit_w = measure_width(ctx, unit, unit_font)
    local temp_w = num_w + unit_gap + unit_w
    local cond_w = condition ~= "" and measure_width(ctx, condition, cond_font) or 0
    local range_w = high_low_text ~= "" and measure_width(ctx, high_low_text, range_font) or 0
    local right_w = math.max(cond_w, range_w)
    local right_h = 0
    if condition ~= "" then
        right_h = right_h + cond_size
    end
    if condition ~= "" and high_low_text ~= "" then
        right_h = right_h + cond_gap
    end
    if high_low_text ~= "" then
        right_h = right_h + range_size
    end

    local function hero_inner(height)
        local left, span = renderer:span_at(body_top, height)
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
        high_low_text ~= "" and range_size or 0)
    local stack_content_h = big_size
    if line2_size > 0 then
        stack_content_h = stack_content_h + cond_gap + line2_size
    end
    local stack_h = stack_content_h + hero_pad_v * 2
    local hero_h = use_two and two_h or stack_h
    local inner_x, inner_w = hero_inner(hero_h)

    theme.draw_panel(renderer, body_top, body_top + hero_h, panel_inset, P.card, radius)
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
            if high_low_text ~= "" then
                cursor_y = cursor_y + cond_gap
            end
        end
        if high_low_text ~= "" then
            local range_fit = rt.fit_text(ctx, high_low_text, math.max(1, right_w), range_font)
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
            if high_low_text ~= "" then
                pieces[#pieces + 1] = { text = high_low_text, font = range_font,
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
    local cells = metric_cells(renderer, weather)
    if #cells > 0 then
        local label_size = clamp(round(L.body_size * 0.5), 11, 13)
        local value_size = clamp(round(L.body_size * 0.68), 14, 21)
        local label_font = renderer:font(label_size)
        local value_font = renderer:font(value_size)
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
            local card_left, card_span = renderer:span_at(y, stats_h)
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
    local forecast_font = renderer:font(forecast_size)
    local row_h = math.max(forecast_size + 7, round(forecast_size * 1.45))
    local pad_f = clamp(round(L.body_size * 0.1), 2, 4)
    local avail_h = body_bottom - y
    local max_rows = math.min(#daily, 3, math.floor((avail_h - pad_f * 2) / row_h))
    if max_rows < 1 then
        return
    end
    local card_h = max_rows * row_h + pad_f * 2
    local card_left, card_span = renderer:span_at(y, card_h)
    theme.draw_panel(renderer, y, y + card_h, panel_inset, P.card, radius)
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

function M.new(env)
    local self = setmetatable({}, { __index = M })
    refresh.start()
    refresh.set_refresh_ms(env and env.refresh_ms)
    return self
end

function M:configure(speech_url, resolve_url)
    return refresh.configure(speech_url, resolve_url)
end

function M:poll()
    return refresh.poll()
end

function M:status()
    return refresh.status()
end

function M:close()
    refresh.close()
end

function M:draw(renderer, state)
    state.assistant_status = refresh.status()
    local snapshot = state.snapshot
    local weather = snapshot and type(snapshot.weather) == "table" and snapshot.weather or nil
    local meta1 = weather and weather.available and clean_line(weather.location or "")
        or (renderer.has_cjk and "天气" or "Weather")
    local meta2 = renderer:provider_meta(state, "weather")
    renderer:begin_page(state, renderer:label("weather"), meta1, meta2, { panel = false })
    if not weather then
        renderer:draw_message(state, renderer.has_cjk and "尚无天气数据" or "No weather data",
            renderer:service_status_text(state))
    elseif weather.enabled == false then
        renderer:draw_message(state, renderer.has_cjk and "天气未启用" or "Weather disabled",
            renderer.has_cjk and "通过对话开启天气" or "Enable weather by chat")
    elseif not weather.available then
        local detail = renderer:error_text(weather.error_code)
        if detail == "" then
            if clean_line(weather.location or "") == "" then
                detail = renderer.has_cjk and "通过对话设置天气地点" or "Set a location by chat"
            else
                detail = renderer.has_cjk and "等待更新" or "Waiting for update"
            end
        end
        renderer:draw_message(state, renderer.has_cjk and "暂无天气数据" or "No weather data", detail)
    else
        draw_weather_content(renderer, state, weather)
    end
    renderer:draw_footer(state, string.format("%d/%d · %s", renderer:cycle_index("weather"),
        renderer:cycle_count(), renderer:menu_hint(state)))
    renderer.screen:endFrame()
end

return M
