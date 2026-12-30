-- Child job: ask the LAN service to query weather with the device's local
-- weather settings, validate the bounded JSON response and atomically write it
-- to the temporary weather-result file. Runs through `thread.start` so the
-- page loop and touch handling never block on the network.

local http = require("http")
local storage = require("storage")

local TIMEOUT_MS = 10000
local MAX_RESPONSE_BYTES = 64 * 1024
local MAX_URL_BYTES = 512
local MAX_BODY_BYTES = 8 * 1024
local MAX_PATH_BYTES = 512
local MAX_LOCATION_CHARS = 80

local function fail(code, message)
    return { ok = false, code = code, message = message }
end

local function atomic_write(path, content)
    local partial = path .. ".part"
    local file, open_err = io.open(partial, "wb")
    if not file then
        return false, "cannot open weather result file: " .. tostring(open_err)
    end
    local wrote, write_err = file:write(content)
    local closed, close_err = file:close()
    if not wrote or not closed then
        os.remove(partial)
        return false, "cannot write weather result file: " .. tostring(write_err or close_err)
    end
    if not os.rename(partial, path) then
        os.remove(path)
        if not os.rename(partial, path) then
            os.remove(partial)
            return false, "cannot publish weather result file"
        end
    end
    return true
end

local function finite_number(value)
    return type(value) == "number" and value == value
        and value ~= math.huge and value ~= -math.huge
end

local function text_length(value, max_chars)
    if type(value) ~= "string" then
        return 0
    end
    local count = 0
    for _ in value:gmatch("[%z\1-\127\194-\244][\128-\191]*") do
        count = count + 1
        if count > max_chars then
            return count
        end
    end
    return count
end

local function valid_weather(weather)
    if type(weather) ~= "table" then
        return false
    end
    if not finite_number(weather.temperature) then
        return false
    end
    if weather.location ~= nil and type(weather.location) ~= "string" then
        return false
    end
    if type(weather.location) == "string" and text_length(weather.location, 120) > 120 then
        return false
    end
    if weather.unit ~= "celsius" and weather.unit ~= "fahrenheit" then
        return false
    end
    if weather.condition ~= nil and type(weather.condition) ~= "string" then
        return false
    end
    if weather.daily ~= nil then
        if type(weather.daily) ~= "table" or #weather.daily > 4 then
            return false
        end
        for _, day in ipairs(weather.daily) do
            if type(day) ~= "table" or type(day.date) ~= "string" then
                return false
            end
        end
    end
    return true
end

local function valid_result(decoded)
    if type(decoded) ~= "table" then
        return false, "invalid_response", "weather result is not a JSON object"
    end
    if decoded.ok ~= true then
        local code = type(decoded.code) == "string" and decoded.code ~= ""
            and decoded.code or "request_failed"
        local message = type(decoded.message) == "string" and decoded.message ~= ""
            and decoded.message or "weather query failed"
        return false, code, message
    end
    if tonumber(decoded.version) ~= 1 then
        return false, "invalid_response", "weather result version is invalid"
    end
    if not valid_weather(decoded.weather) then
        return false, "invalid_response", "weather result payload is invalid"
    end
    return true
end

local function run(options)
    options = type(options) == "table" and options or {}
    local url = type(options.url) == "string" and options.url or ""
    if #url == 0 or #url > MAX_URL_BYTES or not url:match("^https?://[^%s]+$") then
        return fail("invalid_args", "weather endpoint must be an http(s) URL")
    end
    local path = type(options.path) == "string" and options.path or ""
    if #path == 0 or #path > MAX_PATH_BYTES then
        return fail("invalid_args", "weather result path is invalid")
    end
    local body = type(options.body) == "string" and options.body or ""
    if #body == 0 or #body > MAX_BODY_BYTES then
        return fail("invalid_args", "weather request body is invalid")
    end
    local json_ok, json = pcall(require, "json")
    if not json_ok or type(json) ~= "table" or type(json.decode) ~= "function" then
        return fail("no_json", "json module is unavailable")
    end
    local body_ok, body_decoded = pcall(json.decode, body)
    if not body_ok or type(body_decoded) ~= "table" then
        return fail("invalid_args", "weather request body is not valid JSON")
    end
    local location = body_decoded.location
    if type(location) ~= "string" or text_length(location, MAX_LOCATION_CHARS) > MAX_LOCATION_CHARS then
        return fail("invalid_args", "weather request location is invalid")
    end

    local response, err = http.request({
        url = url,
        method = "POST",
        headers = {
            ["Accept"] = "application/json",
            ["Content-Type"] = "application/json",
        },
        body = body,
        timeout_ms = TIMEOUT_MS,
        io_timeout_ms = TIMEOUT_MS,
        max_bytes = MAX_RESPONSE_BYTES,
    })
    if not response then
        local code = type(err) == "table" and err.code or "request_failed"
        local message = type(err) == "table" and err.message or tostring(err)
        return fail(tostring(code), tostring(message))
    end
    local status = tonumber(response.status) or 0
    local response_body = response.body
    if type(response_body) ~= "string" then
        response_body = ""
    end
    if #response_body > MAX_RESPONSE_BYTES then
        return fail("too_large", "weather response is too large")
    end
    local decoded_ok, decoded = false, nil
    if #response_body > 0 then
        decoded_ok, decoded = pcall(json.decode, response_body)
    end
    if status < 200 or status >= 300 then
        if decoded_ok and type(decoded) == "table" then
            local valid, code, message = valid_result(decoded)
            if not valid then
                return fail(code, message)
            end
        end
        return fail("http_error", string.format("weather endpoint returned HTTP %d", status))
    end
    if #response_body == 0 then
        return fail("invalid_response", "empty weather response")
    end
    if not decoded_ok then
        return fail("invalid_response", "weather response JSON is invalid")
    end
    local valid, code, message = valid_result(decoded)
    if not valid then
        return fail(code, message)
    end
    local saved, save_err = atomic_write(path, response_body)
    if not saved then
        return fail("storage_error", save_err)
    end
    return {
        ok = true,
        status = status,
        bytes = #response_body,
        generated_at = tonumber(decoded.generated_at),
    }
end

local ok, value = xpcall(run, debug.traceback, args)
if not ok then
    error(value, 0)
end
return value
