-- Child job: fetch the Hub coding monitor snapshot (GET /v1/coding/status).
-- Runs through `thread.start` so the UI loop and touch input never block on
-- the network. The bounded JSON response is validated and returned as a
-- string in the job value; the parent normalizes it into an in-memory
-- snapshot. No files are written and no credentials are used: the endpoint is
-- read-only and public on the LAN Hub.

local http = require("http")

local TIMEOUT_MS = 4000
local MAX_RESPONSE_BYTES = 32 * 1024
local MAX_URL_BYTES = 512

local function fail(code, message)
    return { ok = false, code = code, message = message }
end

local function run(options)
    options = type(options) == "table" and options or {}
    local url = type(options.url) == "string" and options.url or ""
    local project = options.project
    if project ~= nil then
        if type(project) ~= "number" or project < 0 or project ~= math.floor(project) then
            return fail("invalid_args", "coding project id must be a non-negative integer")
        end
        url = url .. (url:find("?") and "&" or "?") .. "project=" .. tostring(project)
    end
    if #url == 0 or #url > MAX_URL_BYTES or url:find("%s") or url:find("%c")
            or not url:match("^https?://[^/]+") then
        return fail("invalid_args", "coding status endpoint must be an http(s) URL")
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
    local body = type(response.body) == "string" and response.body or ""
    if #body > MAX_RESPONSE_BYTES then
        return fail("too_large", "coding status response is too large")
    end
    local decoded_ok, decoded = false, nil
    if #body > 0 then
        decoded_ok, decoded = pcall(json.decode, body)
    end
    if status < 200 or status >= 300 then
        if status == 404 and project ~= nil then
            return fail("project_not_found", "selected coding project is no longer monitored")
        end
        if decoded_ok and type(decoded) == "table"
                and type(decoded.message) == "string" and decoded.message ~= "" then
            return fail("http_error", decoded.message)
        end
        return fail("http_error", string.format("Hub returned HTTP %d", status))
    end
    if #body == 0 or not decoded_ok or type(decoded) ~= "table" then
        return fail("invalid_response", "Hub coding status response is not valid JSON")
    end
    if decoded.status ~= "ok" or type(decoded.monitor) ~= "table" then
        return fail("invalid_response", "Hub coding status response is invalid")
    end
    -- Only small scalar metadata plus the raw body string cross the job
    -- boundary; the parent decodes the bounded body into its own snapshot.
    return {
        ok = true,
        status = status,
        body = body,
    }
end

local ok, value = xpcall(run, debug.traceback, args)
if not ok then
    error(value, 0)
end
return value
