-- Child job: upload one bounded batch of personal assistant log lines to the LAN
-- TTS service. Runs through `thread.start` (or `thread.run` for the final
-- shutdown flush) so the page loop never blocks on the network.

local http = require("http")

local TIMEOUT_MS = 8000
local MAX_RESPONSE_BYTES = 4096
local MAX_URL_BYTES = 512
local MAX_ENTRIES = 200
local MAX_MESSAGE_BYTES = 2048

local function fail(code, message)
    return { ok = false, code = code, message = message }
end

local function run(options)
    options = type(options) == "table" and options or {}
    local url = type(options.url) == "string" and options.url or ""
    if #url > MAX_URL_BYTES or not url:match("^https?://") then
        return fail("invalid_args", "url must be an http(s) URL")
    end
    local raw_entries = type(options.entries) == "table" and options.entries or {}
    if #raw_entries == 0 then
        return { ok = true, accepted = 0 }
    end
    if #raw_entries > MAX_ENTRIES then
        return fail("invalid_args", "too many log entries")
    end
    local entries = {}
    for _, raw in ipairs(raw_entries) do
        if type(raw) == "table" and type(raw.message) == "string" then
            local level = type(raw.level) == "string" and raw.level or "INFO"
            local message = raw.message
            if #message > MAX_MESSAGE_BYTES then
                message = message:sub(1, MAX_MESSAGE_BYTES)
            end
            entries[#entries + 1] = { level = level, message = message }
        end
    end
    if #entries == 0 then
        return { ok = true, accepted = 0 }
    end

    local json_ok, json = pcall(require, "json")
    if not json_ok or type(json) ~= "table" or type(json.encode) ~= "function"
            or type(json.decode) ~= "function" then
        return fail("no_json", "json module is unavailable")
    end
    local payload = { entries = entries }
    if type(options.device) == "string" and options.device ~= "" then
        payload.device = options.device
    end
    local encoded_ok, body = pcall(json.encode, payload)
    if not encoded_ok or type(body) ~= "string" then
        return fail("encode_failed", "cannot encode device log batch")
    end
    local response, err = http.request({
        url = url,
        method = "POST",
        headers = {
            ["Content-Type"] = "application/json",
            ["Accept"] = "application/json",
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
    if status < 200 or status >= 300 then
        return fail("unexpected_response",
            string.format("device log upload returned HTTP %d", status))
    end
    -- Verify the TTS service JSON answer too: older services may fall through
    -- unknown paths to the static admin page and return HTTP 200.
    local decoded_ok, decoded = pcall(json.decode, response.body or "")
    if not decoded_ok or type(decoded) ~= "table" or decoded.ok ~= true then
        return fail("unexpected_response", "device log endpoint returned an invalid response")
    end
    return {
        ok = true,
        accepted = tonumber(decoded.accepted) or #entries,
        status = status,
    }
end

local ok, value = xpcall(run, debug.traceback, args)
if not ok then
    error(value, 0)
end
return value
