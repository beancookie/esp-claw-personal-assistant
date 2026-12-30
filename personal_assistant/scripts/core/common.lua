-- Shared helpers for personal-assistant data and page modules.
--
-- Only standard Lua, storage and the device json module are used here so this
-- module stays safe to require from the App process and from DATA Skills.

local storage = require("storage")
local json_ok, json = pcall(require, "json")

local M = {}

function M.json_module()
    if json_ok and type(json) == "table" and type(json.encode) == "function"
            and type(json.decode) == "function" then
        return json
    end
    return nil
end

function M.trim(value)
    if type(value) ~= "string" then
        return ""
    end
    return (value:gsub("^%s+", ""):gsub("%s+$", ""))
end

function M.single_line(value)
    if type(value) ~= "string" then
        return ""
    end
    value = value:gsub("[%c]+", " ")
    return M.trim(value)
end

function M.utf8_prefix_chars(text, max_chars)
    if type(text) ~= "string" then
        return ""
    end
    local count, index = 0, 1
    while index <= #text and count < max_chars do
        local lead = text:byte(index) or 0
        local size = 1
        if lead >= 0xF0 then
            size = 4
        elseif lead >= 0xE0 then
            size = 3
        elseif lead >= 0xC0 then
            size = 2
        end
        index = index + size
        count = count + 1
    end
    if index > #text + 1 then
        return text
    end
    return text:sub(1, index - 1)
end

function M.utf8_char_count(text)
    if type(text) ~= "string" then
        return 0
    end
    local count = 0
    for _ in text:gmatch("[%z\1-\127\194-\244][\128-\191]*") do
        count = count + 1
    end
    return count
end

function M.finite_number(value)
    if type(value) == "string" then
        value = tonumber(value)
    end
    if type(value) ~= "number" or value ~= value
            or value == math.huge or value == -math.huge then
        return nil
    end
    return value
end

function M.integer_value(value)
    local number = M.finite_number(value)
    if not number then
        return nil
    end
    return math.floor(number + 0.5)
end

function M.clamp_int(value, low, high, default)
    local number = M.integer_value(value)
    if not number then
        return default
    end
    return math.max(low, math.min(high, number))
end

function M.round1(value)
    return math.floor(value * 10 + 0.5) / 10
end

function M.valid_latitude(value)
    local number = M.finite_number(value)
    return number ~= nil and number >= -90 and number <= 90
end

function M.valid_longitude(value)
    local number = M.finite_number(value)
    return number ~= nil and number >= -180 and number <= 180
end

function M.safe_token(value, default, limit)
    if type(value) ~= "string" then
        return default
    end
    value = M.trim(value)
    if value == "" then
        return default
    end
    return M.utf8_prefix_chars(value, limit or 64)
end

function M.safe_text(value, limit)
    if type(value) ~= "string" then
        return nil
    end
    value = M.single_line(value)
    if value == "" then
        return nil
    end
    return M.utf8_prefix_chars(value, limit or 200)
end

function M.read_file(path, max_bytes)
    if type(path) ~= "string" or path == "" then
        return nil
    end
    local file = io.open(path, "rb")
    if not file then
        return nil
    end
    local data = file:read("a")
    file:close()
    if type(data) ~= "string" then
        return nil
    end
    if max_bytes and #data > max_bytes then
        return nil
    end
    return data
end

function M.atomic_write(path, content)
    local partial = path .. ".part"
    local file, open_err = io.open(partial, "wb")
    if not file then
        return nil, { code = "storage_error", message = "cannot write " .. partial .. ": " .. tostring(open_err) }
    end
    local wrote, write_err = file:write(content)
    local closed, close_err = file:close()
    if not wrote or not closed then
        os.remove(partial)
        return nil, { code = "storage_error", message = "cannot write " .. partial .. ": " .. tostring(write_err or close_err) }
    end
    if not os.rename(partial, path) then
        os.remove(path)
        if not os.rename(partial, path) then
            os.remove(partial)
            return nil, { code = "storage_error", message = "cannot publish " .. path }
        end
    end
    return true
end

-- Canonical decimal text for a non-negative millisecond epoch value. The
-- device runtime has 32-bit integers and single-precision floats, so exact
-- millisecond timestamps cannot survive Lua arithmetic as numbers. Keeping
-- the decimal text alongside the approximate numeric field preserves exact
-- times while JSON still stores the value as a plain number.
function M.timestamp_text(value)
    if type(value) == "number" then
        if value ~= value or value == math.huge or value == -math.huge or value < 0 then
            return nil
        end
        if value ~= math.floor(value) then
            return nil
        end
        return string.format("%.0f", value)
    end
    if type(value) ~= "string" then
        return nil
    end
    value = M.trim(value)
    if value == "" or #value > 16 or not value:match("^%d+$") then
        return nil
    end
    value = value:gsub("^0+(%d)", "%1")
    if value == "" then
        value = "0"
    end
    return value
end

function M.now_ms_text()
    local seconds = os.time and os.time() or 0
    seconds = M.finite_number(seconds) or 0
    if seconds < 0 then
        seconds = 0
    end
    seconds = math.floor(seconds)
    local seconds_text
    if seconds <= 2147483647 then
        seconds_text = string.format("%d", seconds)
    else
        seconds_text = string.format("%.0f", seconds)
    end
    -- Scale the decimal seconds text instead of multiplying a 32-bit Lua
    -- integer by 1000, which would overflow and wrap negative.
    return seconds_text .. "000"
end

function M.now_ms()
    return tonumber(M.now_ms_text()) or 0
end

function M.timestamp_seconds(value)
    local text = M.timestamp_text(value)
    if not text then
        return nil
    end
    if #text <= 3 then
        return 0
    end
    local seconds = tonumber(text:sub(1, #text - 3))
    if not seconds then
        return nil
    end
    return math.floor(seconds)
end

function M.mkdir_dir(path)
    local made, err = storage.mkdir(path)
    if not made and not storage.exists(path) then
        return nil, err
    end
    return true
end

return M
