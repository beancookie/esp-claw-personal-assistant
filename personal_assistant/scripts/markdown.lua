-- Lightweight Markdown-to-plain-text preprocessing for the personal assistant.
--
-- The rendered display keeps headings, lists, links, code blocks and tables
-- compact while the raw reply text is still sent verbatim to TTS. This module
-- intentionally produces plain text only: the page draws it with the existing
-- chord-aware wrapper and pagination.

local M = {}

local function trim(value)
    return (value:gsub("^%s+", ""):gsub("%s+$", ""))
end

local function inline(value)
    value = value:gsub("!%[([^%]]*)%]%([^%)]*%)", function(alt)
        if alt == "" then
            return "[图片]"
        end
        return alt
    end)
    value = value:gsub("%[([^%]]+)%]%([^%)]*%)", "%1")
    value = value:gsub("`+([^`]*)`+", "%1")
    value = value:gsub("<[^>]+>", "")
    value = value:gsub("%*%*%*(.-)%*%*%*", "%1")
    value = value:gsub("%*%*(.-)%*%*", "%1")
    value = value:gsub("__(.-)__", "%1")
    value = value:gsub("~~(.-)~~", "%1")
    value = value:gsub("%*(.-)%*", "%1")
    return value
end

local function is_table_separator(line)
    local compact = line:gsub("%s+", "")
    if not compact:find("%-", 1, true) then
        return false
    end
    return compact:match("^[|:%-]+$") ~= nil
end

local function table_row(line)
    local text = trim(line)
    if not text:find("|", 1, true) then
        return nil
    end
    if text:sub(1, 1) == "|" then
        text = text:sub(2)
    end
    if text:sub(-1) == "|" then
        text = text:sub(1, -2)
    end
    local cells = {}
    for raw_cell in (text .. "|"):gmatch("(.-)|") do
        local cell = inline(trim(raw_cell))
        if cell ~= "" then
            cells[#cells + 1] = cell
        end
    end
    if #cells < 2 then
        return nil
    end
    return table.concat(cells, " · ")
end

function M.render(text)
    if type(text) ~= "string" then
        return ""
    end
    local lines = {}
    for line in (text:gsub("\r\n", "\n"):gsub("\r", "\n") .. "\n"):gmatch("(.-)\n") do
        lines[#lines + 1] = line
    end

    local output = {}
    local in_code = false
    for index = 1, #lines do
        local line = lines[index]
        local fence = line:match("^%s*```")
        if fence then
            in_code = not in_code
        elseif in_code then
            output[#output + 1] = line ~= "" and ("  " .. line:gsub("%s+$", "")) or ""
        elseif is_table_separator(line) then
            -- Skip Markdown table alignment rows.
        else
            local trimmed = trim(line)
            local converted = nil
            if trimmed == "" then
                converted = ""
            else
                local heading = line:match("^%s*#+%s+(.-)%s*#*%s*$")
                local quote = line:match("^%s*>%s?(.*)$")
                local bullet = line:match("^%s*[%-%+%*]%s+(.*)$")
                local ordered_prefix, ordered_body = line:match("^%s*(%d+[%.%)])%s+(.*)$")
                if heading then
                    converted = "▎" .. inline(trim(heading))
                elseif line:match("^%s*[%-%*_][%-%*_%s]*$")
                        and #line:gsub("%s+", "") >= 3
                        and line:gsub("[%-%*_%s]", "") == "" then
                    converted = "────────"
                elseif quote then
                    converted = "› " .. inline(trim(quote))
                elseif bullet then
                    converted = "• " .. inline(trim(bullet))
                elseif ordered_prefix and ordered_body then
                    converted = ordered_prefix .. " " .. inline(trim(ordered_body))
                else
                    local row = table_row(line)
                    converted = row or inline(line:gsub("%s+$", ""))
                end
            end
            output[#output + 1] = converted
        end
    end
    return table.concat(output, "\n")
end

M.to_display = M.render

return M
