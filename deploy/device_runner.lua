local HELPER_PATH = "__HELPER__"
local RESULT_PATH = "__RESULT__"

local function escape(s)
    s = s:gsub("\\", "\\\\"):gsub('"', '\\"')
    s = s:gsub("\b", "\\b"):gsub("\f", "\\f")
    s = s:gsub("\n", "\\n"):gsub("\r", "\\r"):gsub("\t", "\\t")
    s = s:gsub("[%z\1-\31]", function(c)
        return string.format("\\u%04x", string.byte(c))
    end)
    return s
end

local function encode(value, depth)
    depth = depth or 0
    local kind = type(value)
    if value == nil then
        return "null"
    elseif kind == "boolean" then
        return value and "true" or "false"
    elseif kind == "number" then
        if value ~= value or value == math.huge or value == -math.huge then
            return "null"
        end
        return tostring(value)
    elseif kind == "string" then
        return '"' .. escape(value) .. '"'
    elseif kind == "table" then
        if depth >= 8 then
            return '"[depth]"'
        end
        local count, array = 0, #value > 0
        for key in pairs(value) do
            count = count + 1
            if type(key) ~= "number" or key < 1 or key > #value or math.floor(key) ~= key then
                array = false
                break
            end
        end
        local parts = {}
        if array and count == #value then
            for index = 1, #value do
                parts[#parts + 1] = encode(value[index], depth + 1)
            end
            return "[" .. table.concat(parts, ",") .. "]"
        end
        for key, item in pairs(value) do
            if type(key) == "string" or type(key) == "number" then
                parts[#parts + 1] = '"' .. escape(tostring(key)) .. '":' .. encode(item, depth + 1)
            end
        end
        return "{" .. table.concat(parts, ",") .. "}"
    end
    return '"' .. escape(tostring(value)) .. '"'
end

local called, value, err = pcall(dofile, HELPER_PATH)
local payload = '{"called":' .. tostring(called and "true" or "false") ..
    ',"value":' .. encode(value) .. ',"error":' .. encode(err) .. "}"
local file = io.open(RESULT_PATH, "w")
if file then
    file:write(payload)
    file:close()
end
