-- Generic device-side Skill helper for deploy/skill_deploy_common.py,
-- deploy/ithot_skill_deploy.py and the Rust admin API.
-- Actions: publish, status.
-- Optional args override skill_id, entry_script, doc_path, config_path and
-- required_modules for any Skill configuration. Defaults match the MCP
-- Skill. Never reads or returns the contents of config_path.

local runtime = require("runtime")
local skill = require("skill")
local storage = require("storage")

local options = type(args) == "table" and args or {}

local function string_option(name, default)
    local value = options[name]
    if type(value) == "string" and value ~= "" then
        return value
    end
    return default
end

local SKILL_ID = string_option("skill_id", "custom_mcp")
local ENTRY_SCRIPT = string_option("entry_script", "scripts/main.lua")
local DOC_PATH = string_option("doc_path", "SKILL.md")

local CONFIG_PATH = options.config_path
if CONFIG_PATH == nil then
    CONFIG_PATH = "/custom_mcp/credentials.json"
elseif type(CONFIG_PATH) ~= "string" or CONFIG_PATH == "" then
    CONFIG_PATH = nil
end

local required_modules = options.required_modules
if type(required_modules) ~= "table" then
    required_modules = { "http", "json", "storage" }
end

local DATA_ROOT = storage.get_root_dir()

local function join_relative(root, rel)
    local path = root
    for part in string.gmatch(rel, "[^/]+") do
        path = storage.join_path(path, part)
    end
    return path
end

local SKILL_DIR = join_relative(DATA_ROOT, "skills/" .. SKILL_ID)
local SKILL_DOC = join_relative(SKILL_DIR, DOC_PATH)
local SCRIPT_PATH = join_relative(SKILL_DIR, ENTRY_SCRIPT)
local CREDENTIALS_PATH = CONFIG_PATH and join_relative(DATA_ROOT, CONFIG_PATH) or nil

local function has_module(name)
    local ok, modules = pcall(runtime.modules)
    if not ok or type(modules) ~= "table" then return false end
    for _, item in ipairs(modules) do
        if type(item) == "table" and item.name == name then return true end
    end
    return false
end

local function module_info()
    local present = {
        http = has_module("http"),
        json = has_module("json"),
        storage = has_module("storage"),
    }
    local ok = true
    local missing = {}
    for _, name in ipairs(required_modules) do
        if not has_module(tostring(name)) then
            ok = false
            missing[#missing + 1] = tostring(name)
        end
    end
    return present, ok, missing
end

local function config_info()
    if not CREDENTIALS_PATH then return nil end
    local info = storage.stat(CREDENTIALS_PATH)
    if type(info) ~= "table" or info.type ~= "file" then return nil end
    return info
end

local function action_status()
    local config = config_info()
    local script_valid, script_error = nil, nil
    if storage.exists(SCRIPT_PATH) then
        script_valid, script_error = runtime.check({ path = SCRIPT_PATH })
    end
    local present, required_ok, missing = module_info()
    return {
        status = "ok",
        skill_id = SKILL_ID,
        skill_doc_present = storage.exists(SKILL_DOC),
        script_present = storage.exists(SCRIPT_PATH),
        script_valid = script_valid ~= nil,
        script_error = script_error and script_error.message or nil,
        config_path = CONFIG_PATH,
        config_present = config ~= nil,
        config_bytes = config and config.size or nil,
        credentials_present = config ~= nil,
        credentials_bytes = config and config.size or nil,
        http_module = present.http,
        json_module = present.json,
        storage_module = present.storage,
        required_modules_ok = required_ok,
        missing_modules = missing,
    }
end

local function action_publish()
    local present, required_ok, missing = module_info()
    if not required_ok then
        return nil, {
            code = "unsupported_firmware",
            message = "this firmware is missing required Lua modules: " .. table.concat(missing, ", "),
        }
    end
    for _, path in ipairs({ SKILL_DOC, SCRIPT_PATH }) do
        if not storage.exists(path) then
            return nil, { code = "not_found", message = "missing skill file: " .. path }
        end
    end
    local valid, check_error = runtime.check({ path = SCRIPT_PATH })
    if not valid then return nil, check_error end

    local published, publish_error = skill.publish(SKILL_ID)
    if not published then return nil, publish_error end
    local config = config_info()
    return {
        status = "published",
        skill_id = published.skill_id or SKILL_ID,
        config_path = CONFIG_PATH,
        config_present = config ~= nil,
        config_bytes = config and config.size or nil,
        credentials_present = config ~= nil,
        credentials_bytes = config and config.size or nil,
        http_module = present.http,
        json_module = present.json,
        storage_module = present.storage,
        required_modules_ok = true,
        missing_modules = {},
    }
end

local actions = {
    publish = action_publish,
    status = action_status,
}

local action = type(args) == "table" and args.action or nil
local handler = actions[action]
if not handler then
    return nil, { code = "invalid_argument", message = "unknown action: " .. tostring(action) }
end
return handler()
