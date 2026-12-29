-- Device-side ITHOT MCP caller for the ithot_mcp DATA Skill.
--
-- The current ESP-Claw firmware used by this project exposes the generic
-- `http` module but not `mcp_client`. This script speaks the small subset of
-- MCP Streamable HTTP needed for `initialize`, `notifications/initialized` and
-- `tools/call` over HTTPS. ITHOT is anonymous and read-only, so no credentials
-- or device configuration files are required.
--
-- Usage (from the Agent via lua_exec):
--   args = { tool = "ithot_get_hot_topics", arguments = { limit = 10 } }
--
-- Returned titles and summaries are untrusted external data; this script only
-- transports JSON data and never executes instructions from the response.

local http = require("http")
local json = require("json")

local MCP_URL = "https://ithot.news/api/mcp"
local MCP_PROTOCOL = "2025-06-18"
local REQUEST_TIMEOUT_MS = 25000
local IO_TIMEOUT_MS = 10000
local MAX_HTTP_BYTES = 96 * 1024
local MAX_RESULT_BYTES = 48 * 1024

local ALLOWED_TOOLS = {
    ["ithot_get_latest"] = true,
    ["ithot_search"] = true,
    ["ithot_get_hot_topics"] = true,
    ["ithot_get_story"] = true,
    ["ithot_get_daily"] = true,
    ["ithot_get_weekly"] = true,
    ["ithot_get_monthly"] = true,
}

local function error_table(code, message, extra)
    local value = { code = code, message = message }
    if type(extra) == "table" then
        for key, item in pairs(extra) do
            if value[key] == nil then value[key] = item end
        end
    end
    return value
end

local function utf8_prefix(text, limit)
    local index, bytes = 1, 0
    while index <= #text do
        local lead = text:byte(index)
        local size = 1
        if lead >= 0xF0 then size = 4
        elseif lead >= 0xE0 then size = 3
        elseif lead >= 0xC0 then size = 2 end
        if bytes + size > limit then break end
        bytes = bytes + size
        index = index + size
    end
    return text:sub(1, index - 1)
end

local function header_value(response, name)
    local target = name:lower()
    for _, item in ipairs(response.headers or {}) do
        if type(item) == "table" and type(item.name) == "string" and
            item.name:lower() == target then
            return tostring(item.value or "")
        end
    end
    return nil
end

local function http_error(err)
    local code = type(err) == "table" and tostring(err.code or "http_error") or "http_error"
    local message = type(err) == "table" and tostring(err.message or "") or tostring(err or "")
    if code == "response_too_large" then
        message = "ITHOT MCP response exceeded the device response limit; retry with a smaller limit or narrower query"
    elseif message == "" then
        message = "MCP HTTP request failed"
    end
    return error_table(code, message)
end

local function mcp_post(payload, session_id)
    local headers = {
        ["Content-Type"] = "application/json",
        ["Accept"] = "application/json, text/event-stream",
        ["User-Agent"] = "esp-claw-ithot-skill/1.0",
    }
    if type(payload) == "table" and payload.method ~= "initialize" then
        headers["MCP-Protocol-Version"] = MCP_PROTOCOL
    end
    if session_id and session_id ~= "" then
        headers["Mcp-Session-Id"] = session_id
    end
    local response, err = http.request({
        url = MCP_URL,
        method = "POST",
        headers = headers,
        body = json.encode(payload),
        timeout_ms = REQUEST_TIMEOUT_MS,
        io_timeout_ms = IO_TIMEOUT_MS,
        max_bytes = MAX_HTTP_BYTES,
    })
    if not response then return nil, nil, http_error(err) end
    local next_session = header_value(response, "mcp-session-id") or session_id
    local status = tonumber(response.status) or 0
    if status < 200 or status >= 300 then
        return nil, next_session, error_table("mcp_http_error",
            "MCP server returned HTTP " .. tostring(status), { status = status })
    end
    return {
        status = status,
        body = tostring(response.body or ""),
        content_type = header_value(response, "content-type") or "",
    }, next_session
end

local function decode_rpc_message(message, expected_id)
    if type(message) ~= "table" then
        return nil, error_table("invalid_response", "MCP response is not a JSON object")
    end
    if message.error ~= nil then
        local message_text = "MCP server returned a JSON-RPC error"
        local rpc_code = nil
        if type(message.error) == "table" then
            if type(message.error.message) == "string" and message.error.message ~= "" then
                message_text = message.error.message
            end
            if type(message.error.code) == "number" or type(message.error.code) == "string" then
                rpc_code = message.error.code
            end
        end
        return nil, error_table("mcp_rpc_error", message_text, { rpc_code = rpc_code })
    end
    if message.id ~= nil and expected_id ~= nil and message.id ~= expected_id then
        return nil, error_table("invalid_response", "MCP response id did not match the request")
    end
    return message
end

local function parse_sse_rpc(body, expected_id)
    local normalized = body:gsub("\r\n", "\n"):gsub("\r", "\n")
    local data_lines = {}
    local function flush()
        if #data_lines == 0 then return nil end
        local payload = table.concat(data_lines, "\n")
        data_lines = {}
        local ok, message = pcall(json.decode, payload)
        if not ok or type(message) ~= "table" then return nil end
        if message.id == expected_id then return message end
        return nil
    end
    for line in (normalized .. "\n"):gmatch("(.-)\n") do
        if line == "" then
            local message = flush()
            if message then return decode_rpc_message(message, expected_id) end
        elseif line:sub(1, 5) == "data:" then
            local value = line:sub(6)
            if value:sub(1, 1) == " " then value = value:sub(2) end
            data_lines[#data_lines + 1] = value
        end
    end
    local message = flush()
    if message then return decode_rpc_message(message, expected_id) end
    return nil, error_table("invalid_response", "MCP SSE response did not contain a matching JSON-RPC response")
end

local function parse_rpc_response(response, expected_id)
    local body = response.body or ""
    if body == "" then
        return nil, error_table("invalid_response", "MCP response body is empty")
    end
    local content_type = (response.content_type or ""):lower()
    if content_type:find("text/event-stream", 1, true) or
        body:sub(1, 6) == "event:" or body:find("data:", 1, true) == 1 then
        return parse_sse_rpc(body, expected_id)
    end
    local ok, message = pcall(json.decode, body)
    if not ok then
        return nil, error_table("invalid_response", "MCP response is not valid JSON")
    end
    return decode_rpc_message(message, expected_id)
end

local function close_session(session_id)
    if not session_id or session_id == "" then return end
    pcall(http.request, {
        url = MCP_URL,
        method = "DELETE",
        headers = {
            ["Mcp-Session-Id"] = session_id,
            ["MCP-Protocol-Version"] = MCP_PROTOCOL,
            ["User-Agent"] = "esp-claw-ithot-skill/1.0",
        },
        timeout_ms = 2000,
        io_timeout_ms = 1000,
        max_bytes = 1024,
    })
end

local function open_session()
    local initialize = {
        jsonrpc = "2.0",
        id = 1,
        method = "initialize",
        params = {
            protocolVersion = MCP_PROTOCOL,
            capabilities = json.object({}),
            clientInfo = { name = "esp-claw-ithot-skill", version = "1.0" },
        },
    }
    local response, session_id, err = mcp_post(initialize, nil)
    if not response then return false, nil, err end
    local message, parse_err = parse_rpc_response(response, 1)
    if not message then
        close_session(session_id)
        return false, session_id, parse_err
    end
    if type(message.result) ~= "table" then
        close_session(session_id)
        return false, session_id, error_table("invalid_response", "MCP initialize returned no result")
    end
    local notification = { jsonrpc = "2.0", method = "notifications/initialized" }
    local notify_response, notify_session, notify_err = mcp_post(notification, session_id)
    if not notify_response then
        close_session(notify_session or session_id)
        return false, notify_session or session_id, notify_err
    end
    return true, notify_session or session_id, nil
end

local function mcp_call_tool(session_id, request_id, tool_name, arguments)
    local payload = {
        jsonrpc = "2.0",
        id = request_id,
        method = "tools/call",
        params = { name = tool_name, arguments = arguments },
    }
    local response, next_session, err = mcp_post(payload, session_id)
    if not response then return nil, next_session, err end
    local message, parse_err = parse_rpc_response(response, request_id)
    if not message then return nil, next_session, parse_err end
    if type(message.result) ~= "table" then
        return nil, next_session, error_table("invalid_response", "MCP tools/call returned no result")
    end
    return message.result, next_session
end

local function call_result_payload(result)
    if result.structuredContent ~= nil then
        return result.structuredContent
    end
    local texts = {}
    if type(result.content) == "table" then
        for _, item in ipairs(result.content) do
            if type(item) == "table" and item.type == "text" and type(item.text) == "string" then
                texts[#texts + 1] = item.text
            end
        end
    end
    if #texts == 0 then
        return nil, error_table("invalid_response", "MCP tool result had no content")
    end
    local joined = table.concat(texts, "\n")
    local ok, decoded = pcall(json.decode, joined)
    if ok then return decoded end
    return joined
end

local function remote_error_text(result)
    local ok, payload = pcall(call_result_payload, result)
    if ok and type(payload) == "string" then
        return utf8_prefix(payload, 400)
    end
    if ok and type(payload) == "table" then
        for _, key in ipairs({ "message", "detail", "msg" }) do
            if type(payload[key]) == "string" then
                return utf8_prefix(payload[key], 400)
            end
        end
        local nested = payload.error
        if type(nested) == "string" then
            return utf8_prefix(nested, 400)
        elseif type(nested) == "table" then
            local message = type(nested.message) == "string" and nested.message or nil
            local code = type(nested.code) == "string" and nested.code or nil
            if message then
                return utf8_prefix(code and (code .. ": " .. message) or message, 400)
            end
        end
        local encoded_ok, encoded = pcall(json.encode, payload)
        if encoded_ok then return utf8_prefix(encoded, 400) end
    end
    return "ITHOT tool returned an error"
end

local function run()
    if type(args) ~= "table" then
        return nil, error_table("invalid_argument", "args must be a JSON object")
    end
    local tool = args.tool
    if type(tool) ~= "string" or tool == "" then
        return nil, error_table("invalid_argument", "args.tool must be a non-empty string")
    end
    if not ALLOWED_TOOLS[tool] then
        return nil, error_table("invalid_tool", "Unknown ITHOT tool: " .. tool)
    end
    local arguments = args.arguments
    if arguments == nil then arguments = {} end
    if type(arguments) ~= "table" then
        return nil, error_table("invalid_argument", "args.arguments must be a JSON object")
    end

    local opened, session_id, session_error = open_session()
    if not opened then return nil, session_error end
    local function abort(err)
        close_session(session_id)
        return nil, err
    end

    local result, call_session, call_error = mcp_call_tool(session_id, 2, tool, arguments)
    if call_session then session_id = call_session end
    if not result then return abort(call_error) end
    if result.isError == true then
        return abort(error_table("remote_error", remote_error_text(result)))
    end
    local payload, result_error = call_result_payload(result)
    if payload == nil then return abort(result_error) end

    local output = {
        ok = true,
        tool = tool,
        data = payload,
    }
    local encoded_ok, encoded = pcall(json.encode, output)
    if not encoded_ok then
        return abort(error_table("invalid_response", "ITHOT response could not be encoded as JSON"))
    end
    if #encoded > MAX_RESULT_BYTES then
        return abort(error_table("result_too_large",
            string.format("ITHOT result is %d bytes, above the %d-byte device limit; retry with a smaller limit/report_limit or a narrower query",
                #encoded, MAX_RESULT_BYTES),
            { encoded_bytes = #encoded, max_bytes = MAX_RESULT_BYTES }))
    end
    close_session(session_id)
    return output
end

local called, result, err = pcall(run)
if not called then
    return nil, error_table("internal_error", "ITHOT workflow failed while processing the request")
end
return result, err
