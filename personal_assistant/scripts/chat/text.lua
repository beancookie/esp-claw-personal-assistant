-- Shared UTF-8 text normalization, wrapping, measurement and fitting helpers
-- for the personal assistant. Kept in a separate script to stay within the device's
-- per-script compile budget.

local M = {}

function M.normalize(text)
    if type(text) ~= "string" then
        return ""
    end
    text = text:gsub("\r\n", "\n"):gsub("\r", "\n"):gsub("\t", "    ")
    text = text:gsub("%c", function(char)
        if char == "\n" then
            return char
        end
        return ""
    end)
    text = text:gsub("[ ]+\n", "\n"):gsub("\n\n\n+", "\n\n")
    return (text:gsub("^%s+", ""):gsub("%s+$", ""))
end

local function utf8_length(byte)
    if byte >= 0xF0 then
        return 4
    end
    if byte >= 0xE0 then
        return 3
    end
    if byte >= 0xC0 then
        return 2
    end
    return 1
end

local function codepoint(char)
    local b1, b2, b3, b4 = char:byte(1, 4)
    if b1 < 0x80 then
        return b1
    end
    if b1 < 0xE0 then
        return (b1 - 0xC0) * 64 + (b2 - 0x80)
    end
    if b1 < 0xF0 then
        return (b1 - 0xE0) * 4096 + (b2 - 0x80) * 64 + (b3 - 0x80)
    end
    return (b1 - 0xF0) * 262144 + (b2 - 0x80) * 4096 + (b3 - 0x80) * 64 + (b4 - 0x80)
end

local function breakable(cp)
    return (cp >= 0x2E80 and cp <= 0x9FFF) or
        (cp >= 0xF900 and cp <= 0xFAFF) or
        (cp >= 0xFE30 and cp <= 0xFE4F) or
        (cp >= 0xFF00 and cp <= 0xFFEF) or
        (cp >= 0x1F000 and cp <= 0x1FAFF) or
        (cp >= 0x20000 and cp <= 0x2FFFF)
end

function M.each_utf8_char(text, callback)
    local index, length = 1, #text
    while index <= length do
        local size = utf8_length(text:byte(index))
        if index + size - 1 > length then
            size = 1
        end
        callback(text:sub(index, index + size - 1))
        index = index + size
    end
end

function M.utf8_char_count(text)
    local count = 0
    M.each_utf8_char(text, function()
        count = count + 1
    end)
    return count
end

function M.wrap_lines(text, ctx, font, row_widths, lines_per_page)
    ctx.font = font
    local glyph_widths = {}

    local function glyph_width(char)
        local width = glyph_widths[char]
        if width == nil then
            local metrics = ctx:measureText(char)
            width = metrics and metrics.width or 0
            glyph_widths[char] = width
        end
        return width
    end

    local function text_width(value)
        local width = 0
        M.each_utf8_char(value, function(char)
            width = width + glyph_width(char)
        end)
        return width
    end

    local lines = {}

    local function layout_paragraph(paragraph)
        if paragraph == "" then
            lines[#lines + 1] = ""
            return
        end

        local current, current_width = "", 0
        local pending, pending_width = "", 0
        local emitted = #lines

        local function current_max()
            return row_widths[(#lines % lines_per_page) + 1]
        end

        local function flush()
            lines[#lines + 1] = current
            current, current_width = "", 0
            pending, pending_width = "", 0
        end

        local function append(value, width)
            current = current .. value
            current_width = current_width + width
        end

        local function add_piece(piece, width)
            if current ~= "" and current_width + pending_width + width > current_max() then
                flush()
            end
            if current == "" then
                pending, pending_width = "", 0
            end
            if width <= current_max() then
                append(pending .. piece, pending_width + width)
                pending, pending_width = "", 0
                return
            end
            pending, pending_width = "", 0
            M.each_utf8_char(piece, function(char)
                local char_width = glyph_width(char)
                if current ~= "" and current_width + char_width > current_max() then
                    flush()
                end
                append(char, char_width)
            end)
        end

        local function add_space(char)
            if current ~= "" or pending ~= "" then
                local width = glyph_width(char)
                pending = pending .. char
                pending_width = pending_width + width
            end
        end

        local word = {}
        local function flush_word()
            if #word == 0 then
                return
            end
            local piece = table.concat(word)
            word = {}
            add_piece(piece, text_width(piece))
        end

        M.each_utf8_char(paragraph, function(char)
            local cp = codepoint(char)
            if cp == 0x20 or cp == 0x3000 then
                flush_word()
                add_space(char)
            elseif breakable(cp) then
                flush_word()
                add_piece(char, glyph_width(char))
            else
                word[#word + 1] = char
            end
        end)
        flush_word()

        if current ~= "" then
            flush()
        elseif #lines == emitted then
            lines[#lines + 1] = ""
        end
    end

    for paragraph in (text .. "\n"):gmatch("(.-)\n") do
        layout_paragraph(paragraph)
    end
    return lines
end

function M.single_line(value)
    return (value:gsub("%s+", " "))
end

function M.fit_text(ctx, value, max_width, font)
    ctx.font = font
    local metrics = ctx:measureText(value)
    local width = metrics and metrics.width or 0
    if width <= max_width then
        return value
    end
    local ellipsis = "…"
    local ellipsis_metrics = ctx:measureText(ellipsis)
    local ellipsis_width = ellipsis_metrics and ellipsis_metrics.width or 0
    if ellipsis_width > max_width then
        ellipsis = "."
        ellipsis_metrics = ctx:measureText(ellipsis)
        ellipsis_width = ellipsis_metrics and ellipsis_metrics.width or 0
    end
    if ellipsis_width > max_width then
        return ""
    end
    local widths = {}
    local result, used = {}, 0
    local stopped = false
    M.each_utf8_char(value, function(char)
        if stopped then
            return
        end
        local char_width = widths[char]
        if char_width == nil then
            local char_metrics = ctx:measureText(char)
            char_width = char_metrics and char_metrics.width or 0
            widths[char] = char_width
        end
        if used + char_width + ellipsis_width > max_width then
            stopped = true
            return
        end
        result[#result + 1] = char
        used = used + char_width
    end)
    return table.concat(result) .. ellipsis
end

return M
