-- Child job: fetch the LAN personal-assistant snapshot, validate it and write
-- it atomically to the local cache file. Runs through `thread.start` so the
-- page loop and touch handling never block on the network.

local http = require("http")
local storage = require("storage")

local TIMEOUT_MS = 6000
local MAX_RESPONSE_BYTES = 64 * 1024
local MAX_URL_BYTES = 512
local MAX_PATH_BYTES = 512

local function fail(code, message)
    return { ok = false, code = code, message = message }
end

local function atomic_write(path, content)
    local partial = path .. ".part"
    local file, open_err = io.open(partial, "wb")
    if not file then
        return false, "cannot open cache file: " .. tostring(open_err)
    end
    local wrote, write_err = file:write(content)
    local closed, close_err = file:close()
    if not wrote or not closed then
        os.remove(partial)
        return false, "cannot write cache file: " .. tostring(write_err or close_err)
    end
    if not os.rename(partial, path) then
        os.remove(path)
        if not os.rename(partial, path) then
            os.remove(partial)
            return false, "cannot publish cache file"
        end
    end
    return true
end

local function valid_snapshot(decoded)
    if type(decoded) ~= "table" then
        return false
    end
    if decoded.ok ~= true or tonumber(decoded.version) ~= 1 then
        return false
    end
    return type(decoded.weather) == "table"
        and type(decoded.schedule) == "table"
        and type(decoded.todo) == "table"
end

local function run(options)
    options = type(options) == "table" and options or {}
    local url = type(options.url) == "string" and options.url or ""
    if #url == 0 or #url > MAX_URL_BYTES or not url:match("^https?://") then
        return fail("invalid_args", "assistant snapshot URL must be an http(s) URL")
    end
    local path = type(options.path) == "string" and options.path or ""
    if #path == 0 or #path > MAX_PATH_BYTES then
        return fail("invalid_args", "assistant snapshot cache path is invalid")
    end
    local json_ok, json = pcall(require, "json")
    if not json_ok or type(json) ~= "table" or type(json.decode) ~= "function" then
        return fail("no_json", "json module is unavailable")
    end

    local response, err = http.request({
        url = url,
        method = "GET",
        headers = {
            ["Accept"] = "application/json",
        },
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
    if status < 200 or status >= 300 then
        return fail("http_error", string.format("assistant snapshot returned HTTP %d", status))
    end
    local body = response.body
    if type(body) ~= "string" or #body == 0 then
        return fail("invalid_response", "empty assistant snapshot response")
    end
    if #body > MAX_RESPONSE_BYTES then
        return fail("too_large", "assistant snapshot response is too large")
    end
    local decoded_ok, decoded = pcall(json.decode, body)
    if not decoded_ok or not valid_snapshot(decoded) then
        return fail("invalid_response", "assistant snapshot JSON is invalid")
    end
    local saved, save_err = atomic_write(path, body)
    if not saved then
        return fail("storage_error", save_err)
    end
    return {
        ok = true,
        status = status,
        bytes = #body,
        generated_at = tonumber(decoded.generated_at),
    }
end

local ok, value = xpcall(run, debug.traceback, args)
if not ok then
    error(value, 0)
end
return value
