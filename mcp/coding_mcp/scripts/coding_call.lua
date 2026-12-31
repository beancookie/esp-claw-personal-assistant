-- Device-side read-only tool for the coding_mcp DATA Skill.
--
-- Fetches the Hub coding monitor snapshot (`GET /v1/coding/status`) from the
-- same LAN origin as the device's configured TTS route and returns a bounded
-- summary: project branch and change stats, current/recent session status,
-- latest progress snippet, recent tool/file activity and pending permission.
-- The Hub snapshot never contains source code, diffs, full conversations,
-- command lines or secrets, and this script only whitelists those summary
-- fields. Nothing is written to the device or the Hub.
--
-- Usage (from the Agent via lua_exec):
--   args = { action = "status" }

local storage = require("storage")
local json_ok, json = pcall(require, "json")
local http_ok, http = pcall(require, "http")

local CODING_ENDPOINT_PATH = "/v1/coding/status"
local HTTP_TIMEOUT_MS = 10000
local MAX_RESPONSE_BYTES = 32 * 1024
local MAX_FILES = 8
local MAX_TOOLS = 5
local MAX_RESOURCES = 4

local function error_table(code, message)
    return { code = code, message = message }
end

local function load_modules()
    local script_dir = storage.join_path(
        storage.get_root_dir(), "apps", "personal_assistant", "scripts")
    package.path = script_dir .. "/?.lua;" .. package.path
    local store_ok, store = pcall(require, "assistant.store")
    if not store_ok or type(store) ~= "table"
            or type(store.load_config) ~= "function" then
        return nil, error_table("store_unavailable",
            "personal_assistant assistant/store.lua is unavailable: " .. tostring(store))
    end
    local weather_ok, weather_data = pcall(require, "assistant.weather_data")
    if not weather_ok or type(weather_data) ~= "table"
            or type(weather_data.derive_endpoint_url) ~= "function" then
        return nil, error_table("store_unavailable",
            "personal_assistant assistant/weather_data.lua is unavailable: "
                .. tostring(weather_data))
    end
    local common_ok, common = pcall(require, "core.common")
    if not common_ok or type(common) ~= "table"
            or type(common.single_line) ~= "function" then
        return nil, error_table("store_unavailable",
            "personal_assistant core/common.lua is unavailable: " .. tostring(common))
    end
    return {
        store = store,
        weather_data = weather_data,
        common = common,
    }
end

local function require_json()
    if json_ok and type(json) == "table" and type(json.decode) == "function" then
        return json
    end
    return nil, error_table("no_json", "json module is unavailable")
end

local function text(common, value, limit)
    if type(value) ~= "string" then
        return ""
    end
    return common.utf8_prefix_chars(common.single_line(value), limit or 80)
end

local function int(common, value)
    local number = common.integer_value(value)
    if number and number >= 0 then
        return number
    end
    return 0
end

local function endpoint(modules)
    local config = modules.store.load_config()
    if type(config) ~= "table" then
        return nil
    end
    local weather_data = modules.weather_data
    return weather_data.derive_endpoint_url(config.tts_url, CODING_ENDPOINT_PATH)
        or weather_data.derive_endpoint_url(config.tts_resolve_url, CODING_ENDPOINT_PATH)
end

local function summarize(common, decoded)
    local monitor = decoded.monitor
    local project = type(decoded.project) == "table" and decoded.project or {}
    local session = type(decoded.session) == "table" and decoded.session or {}
    local permission = type(decoded.permission) == "table" and decoded.permission or {}

    local files = {}
    if type(project.files) == "table" then
        for _, item in ipairs(project.files) do
            if #files >= MAX_FILES then
                break
            end
            if type(item) == "table" then
                local file = text(common, item.file, 120)
                if file ~= "" then
                    files[#files + 1] = {
                        file = file,
                        additions = int(common, item.additions),
                        deletions = int(common, item.deletions),
                        status = text(common, item.status, 20),
                    }
                end
            end
        end
    end

    local tools = {}
    if type(session.tools) == "table" then
        for _, item in ipairs(session.tools) do
            if #tools >= MAX_TOOLS then
                break
            end
            if type(item) == "table" then
                tools[#tools + 1] = {
                    name = text(common, item.name, 40),
                    status = text(common, item.status, 20),
                    target = text(common, item.target, 100),
                }
            end
        end
    end

    local resources = {}
    if type(permission.resources) == "table" then
        for _, item in ipairs(permission.resources) do
            if #resources >= MAX_RESOURCES then
                break
            end
            local value = text(common, item, 100)
            if value ~= "" then
                resources[#resources + 1] = value
            end
        end
    end

    return {
        ok = true,
        action = "status",
        enabled = decoded.enabled == true,
        monitor = {
            state = text(common, monitor.state, 24),
            connected = monitor.connected == true,
            stale = monitor.stale == true,
            updated_at_ms = int(common, monitor.updated_at_ms),
            age_ms = int(common, monitor.age_ms),
            last_error = text(common, monitor.last_error, 160),
            opencode_version = text(common, monitor.opencode_version, 40),
        },
        project = {
            name = text(common, project.name, 80),
            branch = text(common, project.branch, 80),
            changed_files = int(common, project.changed_files),
            additions = int(common, project.additions),
            deletions = int(common, project.deletions),
            files = files,
        },
        session = {
            status = text(common, session.status, 24),
            status_label = text(common, session.status_label, 24),
            title = text(common, session.title, 120),
            agent = text(common, session.agent, 40),
            model = text(common, session.model, 80),
            progress = text(common, session.progress, 160),
            user_input = text(common, session.user_input, 160),
            current_tool = text(common, session.current_tool, 40),
            current_tool_status = text(common, session.current_tool_status, 20),
            current_file = text(common, session.current_file, 120),
            updated_at_ms = int(common, session.updated_at_ms),
            tools = tools,
        },
        permission = {
            pending = permission.pending == true,
            count = int(common, permission.count),
            action = text(common, permission.action, 60),
            resources = resources,
            message = text(common, permission.message, 120),
        },
    }
end

local function action_status(modules)
    if not http_ok or type(http) ~= "table" or type(http.request) ~= "function" then
        return nil, error_table("http_unavailable", "http module is unavailable")
    end
    local codec, codec_err = require_json()
    if not codec then
        return nil, codec_err
    end
    local url = endpoint(modules)
    if not url then
        return nil, error_table("not_configured",
            "局域网服务地址未配置（/data/personal_assistant/config.json 缺少 tts_url）")
    end
    local response, request_err = http.request({
        url = url,
        method = "GET",
        headers = {
            ["Accept"] = "application/json",
        },
        timeout_ms = HTTP_TIMEOUT_MS,
        io_timeout_ms = HTTP_TIMEOUT_MS,
        max_bytes = MAX_RESPONSE_BYTES,
    })
    if not response then
        local code = type(request_err) == "table" and tostring(request_err.code or "request_failed")
            or "request_failed"
        local message = type(request_err) == "table" and tostring(request_err.message or "")
            or tostring(request_err)
        if message == "" then
            message = "开发监控服务请求失败"
        end
        return nil, error_table(code, message)
    end
    local status = tonumber(response.status) or 0
    local body = type(response.body) == "string" and response.body or ""
    if #body > MAX_RESPONSE_BYTES then
        return nil, error_table("too_large", "开发监控响应超过设备上限")
    end
    local decoded_ok, decoded = false, nil
    if #body > 0 then
        decoded_ok, decoded = pcall(codec.decode, body)
    end
    if status < 200 or status >= 300 then
        if decoded_ok and type(decoded) == "table"
                and type(decoded.message) == "string" and decoded.message ~= "" then
            return nil, error_table("http_error", decoded.message)
        end
        return nil, error_table("http_error",
            "开发监控服务返回 HTTP " .. tostring(status))
    end
    if #body == 0 or not decoded_ok or type(decoded) ~= "table" then
        return nil, error_table("invalid_response", "开发监控响应不是有效 JSON")
    end
    if decoded.status ~= "ok" or type(decoded.monitor) ~= "table" then
        return nil, error_table("invalid_response", "开发监控响应字段无效")
    end
    return summarize(modules.common, decoded)
end

local actions = {
    status = action_status,
}

local function run()
    if type(args) ~= "table" then
        return nil, error_table("invalid_argument", "args 必须是 JSON 对象")
    end
    local action = args.action
    if type(action) ~= "string" or action == "" then
        return nil, error_table("invalid_argument", "args.action 不能为空")
    end
    local handler = actions[action]
    if not handler then
        return nil, error_table("invalid_tool", "未知的开发监控操作：" .. tostring(action))
    end
    local modules, modules_err = load_modules()
    if not modules then
        return nil, modules_err
    end
    return handler(modules)
end

local called, result, err = xpcall(run, debug.traceback)
if not called then
    local detail = tostring(result)
    if #detail > 300 then
        detail = detail:sub(1, 300)
    end
    return nil, error_table("internal_error", "开发监控脚本执行失败：" .. detail)
end
return result, err
