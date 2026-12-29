-- Generic device-side Skill helper for deploy/skill_deploy_common.py,
-- deploy/ithot_skill_deploy.py and the Rust admin API.
-- Actions: publish, status, migrate_config, cleanup_legacy_config.
-- Optional args override skill_id, entry_script, doc_path, config_path,
-- legacy_config_path and required_modules for any Skill configuration. Defaults
-- match the MCP Skill. Never reads or returns the contents of config_path.

local runtime = require("runtime")
local skill = require("skill")
local storage = require("storage")

local MAX_CONFIG_BYTES = 64 * 1024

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
    CONFIG_PATH = "/data/mcp/custom_mcp/credentials.json"
elseif type(CONFIG_PATH) ~= "string" or CONFIG_PATH == "" then
    CONFIG_PATH = nil
end

local LEGACY_CONFIG_PATH = options.legacy_config_path
if LEGACY_CONFIG_PATH == nil then
    if SKILL_ID == "custom_mcp" then
        LEGACY_CONFIG_PATH = "/custom_mcp/credentials.json"
    end
elseif type(LEGACY_CONFIG_PATH) ~= "string" or LEGACY_CONFIG_PATH == "" then
    LEGACY_CONFIG_PATH = nil
end
if CONFIG_PATH ~= nil and LEGACY_CONFIG_PATH == CONFIG_PATH then
    LEGACY_CONFIG_PATH = nil
end

local required_modules = options.required_modules
if type(required_modules) ~= "table" then
    required_modules = { "http", "json", "storage" }
end

local DATA_ROOT = storage.get_root_dir()

local function path_parts(rel)
    local parts = {}
    for part in string.gmatch(rel, "[^/]+") do
        parts[#parts + 1] = part
    end
    return parts
end

local function join_relative(root, rel)
    local path = root
    for _, part in ipairs(path_parts(rel)) do
        path = storage.join_path(path, part)
    end
    return path
end

local SKILL_DIR = join_relative(DATA_ROOT, "skills/" .. SKILL_ID)
local SKILL_DOC = join_relative(SKILL_DIR, DOC_PATH)
local SCRIPT_PATH = join_relative(SKILL_DIR, ENTRY_SCRIPT)
local CREDENTIALS_PATH = CONFIG_PATH and join_relative(DATA_ROOT, CONFIG_PATH) or nil
local LEGACY_CREDENTIALS_PATH = LEGACY_CONFIG_PATH
    and join_relative(DATA_ROOT, LEGACY_CONFIG_PATH) or nil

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

local function file_info(path)
    if not path then return nil end
    local info = storage.stat(path)
    if type(info) ~= "table" or info.type ~= "file" then return nil end
    return info
end

local function config_state()
    local current = file_info(CREDENTIALS_PATH)
    local legacy = file_info(LEGACY_CREDENTIALS_PATH)
    if current then
        return current, "current", legacy ~= nil
    end
    if legacy then
        return legacy, "legacy", true
    end
    return nil, nil, false
end

local function config_fields()
    local info, source, legacy_present = config_state()
    return {
        config_path = CONFIG_PATH,
        config_present = info ~= nil,
        config_bytes = info and info.size or nil,
        config_source = source,
        legacy_config_path = LEGACY_CONFIG_PATH,
        legacy_config_present = legacy_present,
        credentials_present = info ~= nil,
        credentials_bytes = info and info.size or nil,
    }
end

local function merge_config_fields(result)
    for key, value in pairs(config_fields()) do
        result[key] = value
    end
    return result
end

local function ensure_parent_dirs(rel_path)
    local parts = path_parts(rel_path)
    if #parts <= 1 then return true end
    table.remove(parts)
    local current = DATA_ROOT
    for _, part in ipairs(parts) do
        current = storage.join_path(current, part)
        local made, mkdir_err = storage.mkdir(current)
        if not made and not storage.exists(current) then
            return nil, {
                code = "storage_error",
                message = "cannot create " .. current,
                detail = mkdir_err and mkdir_err.message or nil,
            }
        end
    end
    return true
end

local function read_file(path, max_bytes)
    local info = file_info(path)
    if not info then
        return nil, { code = "not_found", message = "missing file: " .. path }
    end
    if info.size and info.size > max_bytes then
        return nil, { code = "too_large", message = "file exceeds size limit: " .. path }
    end
    local file, open_error = io.open(path, "rb")
    if not file then
        return nil, {
            code = "storage_error",
            message = "cannot read " .. path,
            detail = tostring(open_error or ""),
        }
    end
    local content = file:read(max_bytes + 1)
    file:close()
    if type(content) ~= "string" or #content > max_bytes then
        return nil, { code = "storage_error", message = "cannot read " .. path }
    end
    return content
end

local function write_file(path, content)
    local partial = path .. ".part"
    local file, open_error = io.open(partial, "wb")
    if not file then
        return nil, {
            code = "storage_error",
            message = "cannot write " .. partial,
            detail = tostring(open_error or ""),
        }
    end
    local wrote = file:write(content)
    local closed = file:close()
    if not wrote or not closed then
        os.remove(partial)
        return nil, { code = "storage_error", message = "cannot write " .. partial }
    end
    if not os.rename(partial, path) then
        os.remove(partial)
        return nil, { code = "storage_error", message = "cannot publish " .. path }
    end
    return true
end

local function action_status()
    local script_valid, script_error = nil, nil
    if storage.exists(SCRIPT_PATH) then
        script_valid, script_error = runtime.check({ path = SCRIPT_PATH })
    end
    local present, required_ok, missing = module_info()
    local result = {
        status = "ok",
        skill_id = SKILL_ID,
        skill_doc_present = storage.exists(SKILL_DOC),
        script_present = storage.exists(SCRIPT_PATH),
        script_valid = script_valid ~= nil,
        script_error = script_error and script_error.message or nil,
        http_module = present.http,
        json_module = present.json,
        storage_module = present.storage,
        required_modules_ok = required_ok,
        missing_modules = missing,
    }
    return merge_config_fields(result)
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
    local result = {
        status = "published",
        skill_id = published.skill_id or SKILL_ID,
        http_module = present.http,
        json_module = present.json,
        storage_module = present.storage,
        required_modules_ok = true,
        missing_modules = {},
    }
    return merge_config_fields(result)
end

local function action_migrate_config()
    if not CREDENTIALS_PATH or not CONFIG_PATH then
        return nil, { code = "invalid_argument", message = "config_path is not configured" }
    end
    local current = file_info(CREDENTIALS_PATH)
    local legacy = file_info(LEGACY_CREDENTIALS_PATH)
    if current then
        local result = merge_config_fields({
            status = "already_present",
            migrated = false,
        })
        return result
    end
    if not LEGACY_CREDENTIALS_PATH or not legacy then
        return merge_config_fields({
            status = "no_legacy",
            migrated = false,
        })
    end
    local content, read_err = read_file(LEGACY_CREDENTIALS_PATH, MAX_CONFIG_BYTES)
    if not content then return nil, read_err end
    local ready, dir_err = ensure_parent_dirs(CONFIG_PATH)
    if not ready then return nil, dir_err end
    local wrote, write_err = write_file(CREDENTIALS_PATH, content)
    if not wrote then return nil, write_err end
    local written, verify_err = read_file(CREDENTIALS_PATH, MAX_CONFIG_BYTES)
    if not written then
        os.remove(CREDENTIALS_PATH)
        return nil, verify_err
    end
    if written ~= content then
        os.remove(CREDENTIALS_PATH)
        return nil, {
            code = "verify_failed",
            message = "copied device configuration does not match the legacy configuration",
        }
    end
    local result = merge_config_fields({
        status = "migrated",
        migrated = true,
        content_matches = true,
    })
    return result
end

local function action_cleanup_legacy_config()
    if not CREDENTIALS_PATH or not CONFIG_PATH then
        return nil, { code = "invalid_argument", message = "config_path is not configured" }
    end
    if not file_info(CREDENTIALS_PATH) then
        return nil, {
            code = "not_found",
            message = "the new device configuration is missing; refusing to remove the legacy configuration",
        }
    end
    if not LEGACY_CREDENTIALS_PATH or not file_info(LEGACY_CREDENTIALS_PATH) then
        return merge_config_fields({
            status = "no_legacy",
            removed = false,
            legacy_dir_removed = false,
        })
    end
    local current, current_err = read_file(CREDENTIALS_PATH, MAX_CONFIG_BYTES)
    if not current then return nil, current_err end
    local legacy, legacy_err = read_file(LEGACY_CREDENTIALS_PATH, MAX_CONFIG_BYTES)
    if not legacy then return nil, legacy_err end
    if current ~= legacy then
        return nil, {
            code = "content_mismatch",
            message = "new and legacy device configurations differ; refusing to remove the legacy configuration",
        }
    end
    local removed, remove_err = os.remove(LEGACY_CREDENTIALS_PATH)
    if not removed and storage.exists(LEGACY_CREDENTIALS_PATH) then
        return nil, {
            code = "storage_error",
            message = "cannot remove the legacy configuration",
            detail = tostring(remove_err or ""),
        }
    end
    local legacy_dir_removed = false
    local legacy_dir = LEGACY_CREDENTIALS_PATH:match("^(.*)/[^/]+$")
    if legacy_dir and storage.exists(legacy_dir) then
        local entries = storage.listdir(legacy_dir)
        if type(entries) == "table" and #entries == 0 then
            legacy_dir_removed = storage.remove_tree(legacy_dir) and true or false
        end
    end
    return merge_config_fields({
        status = "removed",
        removed = true,
        legacy_dir_removed = legacy_dir_removed,
    })
end

local actions = {
    publish = action_publish,
    status = action_status,
    migrate_config = action_migrate_config,
    cleanup_legacy_config = action_cleanup_legacy_config,
}

local action = type(args) == "table" and args.action or nil
local handler = actions[action]
if not handler then
    return nil, { code = "invalid_argument", message = "unknown action: " .. tostring(action) }
end
return handler()
