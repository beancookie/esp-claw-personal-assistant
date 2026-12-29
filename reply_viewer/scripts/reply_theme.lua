-- Shared visual tokens and lightweight Canvas primitives for device pages.
--
-- Only fillRect/strokeRect/line/fillText/measureText are used so the module
-- stays compatible with the firmware Canvas implementation. Decorative panels
-- always derive their bounds from the caller's span_at() safe-area callback.

local M = {}

M.P = {
    bg = 0xFFF2EFE7,
    card = 0xFFFFFFFF,
    card_soft = 0xFFFBF8F1,
    card_active = 0xFFFFEBDD,
    border = 0xFFE5DFD2,
    divider = 0xFFE4DDD0,
    ink = 0xFF151B23,
    soft_ink = 0xFF374151,
    muted = 0xFF6B7280,
    dim = 0xFF9CA3AF,
    accent = 0xFFEA580C,
    accent_soft = 0xFFFFEBDD,
    accent_muted = 0xFFF6B48C,
    cool = 0xFF2563EB,
    cool_soft = 0xFFE8F0FE,
    good = 0xFF15803D,
    good_soft = 0xFFE4F4EA,
    danger = 0xFFDC2626,
    on_accent = 0xFFFFFFFF,
}

local function round(value)
    return math.floor(value + 0.5)
end

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

M.round = round
M.clamp = clamp

function M.measure(ctx, text, font)
    if font then
        ctx.font = font
    end
    local metrics = ctx:measureText(tostring(text or ""))
    return metrics and metrics.width or 0
end

function M.fill_rounded(ctx, x, y, w, h, radius, color)
    x = round(x)
    y = round(y)
    w = round(w)
    h = round(h)
    if w <= 0 or h <= 0 then
        return
    end
    ctx.fillStyle = color
    local r = math.floor(tonumber(radius) or 0)
    r = math.max(0, math.min(r, math.floor(w / 2), math.floor(h / 2)))
    if r <= 1 then
        ctx:fillRect(x, y, w, h)
        return
    end
    if h - r * 2 > 0 then
        ctx:fillRect(x, y + r, w, h - r * 2)
    end
    for i = 0, r - 1 do
        local dy = r - i - 0.5
        local inset = r - math.sqrt(math.max(0, r * r - dy * dy))
        local pad = math.floor(inset + 0.5)
        local row_w = w - pad * 2
        if row_w > 0 then
            ctx:fillRect(x + pad, y + i, row_w, 1)
            ctx:fillRect(x + pad, y + h - 1 - i, row_w, 1)
        end
    end
end

function M.stroke_rounded(ctx, x, y, w, h, radius, color, line_width)
    x = round(x)
    y = round(y)
    w = round(w)
    h = round(h)
    if w <= 0 or h <= 0 then
        return
    end
    local r = math.max(0, math.min(math.floor(tonumber(radius) or 0),
        math.floor(w / 2), math.floor(h / 2)))
    local x2, y2 = x + w, y + h
    ctx.strokeStyle = color
    ctx.lineWidth = line_width or 1
    ctx.lineCap = "round"
    if r < 1 then
        ctx:line(x, y, x2, y)
        ctx:line(x2, y, x2, y2)
        ctx:line(x2, y2, x, y2)
        ctx:line(x, y2, x, y)
        return
    end
    local m = r * 0.293
    ctx:line(x + r, y, x2 - r, y)
    ctx:line(x2 - r, y, x2 - m, y + m)
    ctx:line(x2 - m, y + m, x2, y + r)
    ctx:line(x2, y + r, x2, y2 - r)
    ctx:line(x2, y2 - r, x2 - m, y2 - m)
    ctx:line(x2 - m, y2 - m, x2 - r, y2)
    ctx:line(x2 - r, y2, x + r, y2)
    ctx:line(x + r, y2, x + m, y2 - m)
    ctx:line(x + m, y2 - m, x, y2 - r)
    ctx:line(x, y2 - r, x, y + r)
    ctx:line(x, y + r, x + m, y + m)
    ctx:line(x + m, y + m, x + r, y)
end

-- Fill a panel between two vertical positions while respecting the screen's
-- safe horizontal span. Circular screens vary per slice; rectangular screens
-- use one rounded card inside the overall safe rectangle.
function M.draw_panel(renderer, top, bottom, inset, color, radius)
    top = round(top)
    bottom = round(bottom)
    local height = bottom - top
    if height <= 0 then
        return
    end
    local ctx = renderer.ctx
    if renderer.is_circle then
        local step = renderer.compact and 2 or 3
        ctx.fillStyle = color
        local y = top
        while y < bottom do
            local slice = math.min(step, bottom - y)
            local left, span = renderer.span_at(y, slice)
            local x1 = math.ceil(left + inset)
            local x2 = math.floor(left + span - inset)
            if x2 > x1 then
                ctx:fillRect(x1, y, x2 - x1, slice)
            end
            y = y + slice
        end
        return
    end
    local left, span = renderer.span_at(top, height)
    local x1 = math.ceil(left + inset)
    local x2 = math.floor(left + span - inset)
    if x2 > x1 then
        M.fill_rounded(ctx, x1, top, x2 - x1, height, radius or 6, color)
    end
end

function M.draw_header_rule(renderer, L)
    local ctx = renderer.ctx
    local x1, x2 = L.divider_left, L.divider_right
    if x2 <= x1 then
        return
    end
    ctx.strokeStyle = M.P.divider
    ctx.lineWidth = 1
    ctx.lineCap = "round"
    ctx:line(x1, L.divider_y, x2, L.divider_y)
    local width = clamp(round((x2 - x1) * 0.10), 12, 30)
    if width >= 4 then
        local cx = (x1 + x2) / 2
        M.fill_rounded(ctx, cx - width / 2, L.divider_y - 1,
            width, 2, 1, M.P.accent)
    end
end

function M.draw_footer_shell(renderer, L)
    M.fill_rounded(renderer.ctx, L.footer_cap_left, L.footer_y,
        L.footer_cap_width, L.footer_h, math.floor(L.footer_h / 2), M.P.card)
end

function M.draw_chevron(ctx, tip_x, cy, size, direction, color, width)
    ctx.strokeStyle = color
    ctx.lineWidth = width or 2
    ctx.lineCap = "round"
    if direction < 0 then
        ctx:line(tip_x + size, cy - size, tip_x, cy)
        ctx:line(tip_x, cy, tip_x + size, cy + size)
    else
        ctx:line(tip_x - size, cy - size, tip_x, cy)
        ctx:line(tip_x, cy, tip_x - size, cy + size)
    end
end

function M.draw_battery_icon(ctx, x, cy, icon_w, icon_h, soc, charging, color)
    local left = round(x)
    local top = round(cy - icon_h / 2)
    local nub_w = math.max(1, round(icon_w * 0.12))
    local body_w = math.max(2, icon_w - nub_w)
    ctx.strokeStyle = color
    ctx.fillStyle = color
    ctx.lineWidth = 1
    ctx:strokeRect(left + 0.5, top + 0.5, body_w - 1, icon_h - 1)
    local nub_h = math.max(2, round(icon_h * 0.5))
    ctx:fillRect(left + body_w, round(cy - nub_h / 2), nub_w, nub_h)
    if charging then
        local cx = left + body_w / 2
        local top_y = top + 1
        local middle = top + icon_h / 2
        local bottom = top + icon_h - 1
        local dx = math.max(1.5, body_w * 0.16)
        ctx.strokeStyle = M.P.accent
        ctx.lineWidth = icon_h >= 11 and 2 or 1
        ctx.lineCap = "round"
        ctx:line(cx + dx, top_y, cx - dx, middle - 0.5)
        ctx:line(cx - dx, middle - 0.5, cx + dx * 0.6, middle + 0.5)
        ctx:line(cx + dx * 0.6, middle + 0.5, cx - dx * 0.7, bottom)
        return
    end
    local fill_max = math.max(1, body_w - 3)
    local pct = clamp(tonumber(soc) or 0, 0, 100)
    local fill_w = round(fill_max * pct / 100)
    if fill_w > 0 then
        ctx.fillStyle = color
        ctx:fillRect(left + 2, top + 2, fill_w, math.max(1, icon_h - 4))
    end
end

return M
