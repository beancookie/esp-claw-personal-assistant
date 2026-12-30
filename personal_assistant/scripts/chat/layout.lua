-- Screen layout calculation for the personal assistant.
--
-- Geometry adapts to rectangular, rounded and circular panels through the
-- caller-provided span_at(y, h) callback from display_shape.

local rt = require("chat.text")

local M = {}

local TITLE_RATIO = 1.28
local META_RATIO = 0.7
local FOOTER_RATIO = 0.5
local EMPTY_FONT_RATIO = 0.7
local LINE_RATIO = 1.26
local TITLE_FONT_MIN, TITLE_FONT_MAX = 20, 42
local META_FONT_MIN, META_FONT_COMPACT_MIN, META_FONT_MAX = 12, 10, 24
local FOOTER_FONT_MIN, FOOTER_FONT_MAX = 11, 18
local EMPTY_FONT_MIN, EMPTY_FONT_MAX = 12, 36
local LIST_TEXT_RATIO = 0.9
local LIST_TEXT_MIN, LIST_TEXT_MAX = 14, 28
local LIST_META_RATIO = 0.5
local LIST_META_MIN, LIST_META_MAX = 9, 16
local TEXT_PAD_RATIO = 0.33
local TEXT_PAD_MIN, TEXT_PAD_MAX = 6, 16

local function round(value)
    return math.floor(value + 0.5)
end

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

function M.make(opts)
    local width = opts.width
    local height = opts.height
    local family = opts.family
    local ctx = opts.ctx
    local span_at = opts.span_at
    local frame = opts.frame
    local is_circle = opts.is_circle
    local body_size = opts.body_size
    local empty_text = opts.empty_text

    local compact = math.min(width, height) < 200
    local line_h = math.max(body_size + 4, round(body_size * LINE_RATIO))
    local title_size = clamp(round(body_size * TITLE_RATIO), TITLE_FONT_MIN, TITLE_FONT_MAX)
    local footer_size = clamp(round(body_size * FOOTER_RATIO), FOOTER_FONT_MIN, FOOTER_FONT_MAX)
    local text_pad = clamp(round(body_size * TEXT_PAD_RATIO), TEXT_PAD_MIN, TEXT_PAD_MAX)
    local body_font = string.format("%dpx %s", body_size, family)
    local title_font = string.format("%dpx %s", title_size, family)
    local footer_font = string.format("%dpx %s", footer_size, family)

    local title_y = is_circle
        and clamp(round(height * 0.13), 26, 48)
        or clamp(round(height * 0.092), 22, 36)
    local meta_min = compact and META_FONT_COMPACT_MIN or META_FONT_MIN
    local meta_size = clamp(round(body_size * META_RATIO), meta_min, META_FONT_MAX)
    local meta_font = string.format("%dpx %s", meta_size, family)
    local header_top = title_y - math.ceil(title_size / 2)
    local _, header_span_width = span_at(header_top, title_size)
    local header_max_width = math.max(1, header_span_width - text_pad * 2)
    local meta1_y = title_y + math.ceil(title_size / 2) + math.ceil(meta_size / 2)
    local meta2_y = meta1_y + meta_size + clamp(round(meta_size * 0.2), 2, 3)
    local _, meta1_span_width = span_at(meta1_y - math.ceil(meta_size / 2), meta_size)
    local meta1_max_width = math.max(1, meta1_span_width - text_pad * 2)
    local _, meta2_span_width = span_at(meta2_y - math.ceil(meta_size / 2), meta_size)
    local meta2_max_width = math.max(1, meta2_span_width - text_pad * 2)
    local meta2_bottom = meta2_y + math.ceil(meta_size / 2)

    local footer_h = clamp(round(footer_size * 1.7), 16, 30)
    local footer_need = clamp(round(width * 0.36), 108, 180)
    local footer_y = (frame and frame:bottom_for(footer_need, footer_h)) or (height - footer_h)
    local footer_center = footer_y + math.floor(footer_h / 2)
    local foot_left, foot_width = span_at(footer_center - math.ceil(footer_size / 2), footer_size)

    -- Capsule width is capped by the circular chord at every row the capsule
    -- occupies, so the rounded ends never cross the physical screen edge.
    local cap_radius = math.floor(footer_h / 2)
    local cap_safe = math.huge
    local footer_rows = math.floor(footer_h)
    for row = 0, footer_rows - 1 do
        local y = math.floor(footer_y) + row
        local _, chord = span_at(y, 1)
        local top_row = math.min(row, footer_rows - 1 - row)
        local inset = 0
        if top_row < cap_radius then
            local dy = cap_radius - top_row - 0.5
            inset = math.floor(cap_radius
                - math.sqrt(math.max(0, cap_radius * cap_radius - dy * dy)) + 0.5)
        end
        local allowed = chord + 2 * inset
        if allowed < cap_safe then
            cap_safe = allowed
        end
    end
    local cap_desired = clamp(round(width * 0.64), 108, 230)
    local cap_margin = clamp(round(width * 0.015), 2, 6)
    local footer_cap_width = math.max(1, math.min(cap_desired,
        math.floor(cap_safe - cap_margin * 2), width - cap_margin * 2))
    local footer_cap_left = round((width - footer_cap_width) / 2)
    local footer_cap_pad = clamp(round(footer_h * 0.28), 2, 8)
    local footer_inner_width = math.max(1, footer_cap_width - footer_cap_pad * 2)

    local divider_y = meta2_bottom + clamp(round(meta_size * 0.25), 3, 4)
    local text_top = divider_y + (compact and 4 or 7)
    local text_bottom = footer_y - (compact and 6 or 9)
    local text_height = text_bottom - text_top
    local lines_per_page = math.floor(text_height / line_h)
    if lines_per_page < 1 then
        error("screen is too small for text", 0)
    end

    local row_widths, row_x, row_align = {}, {}, {}
    for row = 0, lines_per_page - 1 do
        local y = text_top + row * line_h
        local span_left, span_width = span_at(y, line_h)
        local available = span_width - text_pad * 2
        if available < body_size then
            error(string.format("screen is too narrow for text at row %d", row + 1), 0)
        end
        row_widths[row + 1] = available
        if is_circle then
            row_x[row + 1] = span_left + span_width / 2
            row_align[row + 1] = "center"
        else
            row_x[row + 1] = span_left + text_pad
            row_align[row + 1] = "left"
        end
    end

    local divider_left, divider_width = span_at(divider_y, 1)

    local list_text_size = clamp(round(body_size * LIST_TEXT_RATIO),
        LIST_TEXT_MIN, LIST_TEXT_MAX)
    local list_meta_size = clamp(round(body_size * LIST_META_RATIO),
        LIST_META_MIN, LIST_META_MAX)
    local empty_size = clamp(round(body_size * EMPTY_FONT_RATIO), EMPTY_FONT_MIN, EMPTY_FONT_MAX)
    local empty_line_h = math.max(empty_size + 4, round(empty_size * 1.35))
    local empty_capacity = math.max(1, math.floor(text_height / empty_line_h))
    local empty_row_widths, empty_row_x = {}, {}
    for row = 0, empty_capacity - 1 do
        local y = text_top + row * empty_line_h
        local span_left, span_width = span_at(y, empty_line_h)
        local available = span_width - text_pad * 2
        if available < body_size then
            error(string.format("screen is too narrow for text at row %d", row + 1), 0)
        end
        empty_row_widths[row + 1] = available
        empty_row_x[row + 1] = span_left + span_width / 2
    end
    local empty_font = string.format("%dpx %s", empty_size, family)
    local empty_lines = rt.wrap_lines(empty_text, ctx, empty_font, empty_row_widths, empty_capacity)
    if #empty_lines > empty_capacity then
        local trimmed = {}
        for index = 1, empty_capacity do
            trimmed[index] = empty_lines[index]
        end
        empty_lines = trimmed
    end

    return {
        body_size = body_size,
        line_h = line_h,
        title_size = title_size,
        footer_size = footer_size,
        text_pad = text_pad,
        list_text_size = list_text_size,
        list_meta_size = list_meta_size,
        body_font = body_font,
        title_font = title_font,
        footer_font = footer_font,
        meta_size = meta_size,
        meta_font = meta_font,
        meta1_y = meta1_y,
        meta2_y = meta2_y,
        meta1_max_width = meta1_max_width,
        meta2_max_width = meta2_max_width,
        title_y = title_y,
        header_max_width = header_max_width,
        header_hit_bottom = divider_y + 4,
        footer_y = footer_y,
        footer_h = footer_h,
        footer_center = footer_center,
        foot_left = foot_left,
        foot_width = foot_width,
        footer_cap_left = footer_cap_left,
        footer_cap_width = footer_cap_width,
        footer_cap_pad = footer_cap_pad,
        footer_inner_width = footer_inner_width,
        compact = compact,
        text_top = text_top,
        text_bottom = text_bottom,
        lines_per_page = lines_per_page,
        row_widths = row_widths,
        row_x = row_x,
        row_align = row_align,
        divider_y = divider_y,
        divider_left = divider_left + text_pad,
        divider_right = divider_left + divider_width - text_pad,
        empty_font = empty_font,
        empty_line_h = empty_line_h,
        empty_capacity = empty_capacity,
        empty_row_x = empty_row_x,
        empty_lines = empty_lines,
    }
end

return M
