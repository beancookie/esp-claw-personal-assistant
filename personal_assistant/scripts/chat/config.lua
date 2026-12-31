-- Configuration loading and validation for the personal assistant.
--
-- Settings come from <DATA>/data/personal_assistant/config.json and fall back to launch
-- args, then built-in defaults. Invalid values are ignored with the same log
-- messages as before.

local storage = require("storage")
local store = require("chat.store")

local json_ok, json = pcall(require, "json")

local M = {}

local CONFIG_FILE = "config.json"
local CONFIG_FONT_KEY = "font_size"
local CONFIG_BATTERY_SHOW_KEY = "battery_show"
local CONFIG_BATTERY_MS_KEY = "battery_interval_ms"
local CONFIG_IDLE_SCREENSAVER_KEY = "idle_screensaver"
local CONFIG_IDLE_DELAY_KEY = "idle_delay_ms"
local CONFIG_GIF_IDLE_DELAY_KEY = "gif_idle_delay_ms"
local CONFIG_START_PAGE_KEY = "start_page"
local CONFIG_ASSISTANT_REFRESH_KEY = "assistant_refresh_ms"
local FONT_MIN = 16
local BATTERY_MS_DEFAULT = 5000
local BATTERY_MS_MIN, BATTERY_MS_MAX = 1000, 600000
local IDLE_DELAY_DEFAULT = 60000
local IDLE_DELAY_MIN, IDLE_DELAY_MAX = 1000, 3600000
local GIF_IDLE_DELAY_DEFAULT = 60000
local ASSISTANT_REFRESH_MIN, ASSISTANT_REFRESH_MAX = 10000, 3600000
local START_PAGE_DEFAULT = "chat"
local VALID_START_PAGES = {
    chat = true,
    weather = true,
    todo = true,
    capsule = true,
    music = true,
    coding = true,
    gif = true,
}

local function round(value)
    return math.floor(value + 0.5)
end

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

local function config_path()
    return storage.join_path(store.root_dir(), CONFIG_FILE)
end

function M.load()
    local raw = store.read(config_path())
    if not raw then
        return nil
    end
    if not json_ok or type(json) ~= "table" or type(json.decode) ~= "function" then
        return nil
    end
    local ok, decoded = pcall(json.decode, raw)
    if not ok or type(decoded) ~= "table" then
        print("[personal_assistant] ignoring invalid " .. CONFIG_FILE)
        return nil
    end
    return decoded
end

local function sanitize_interval(value, low, high)
    local number
    if type(value) == "number" then
        number = value
    elseif type(value) == "string" then
        number = tonumber(value)
    end
    if type(number) ~= "number" or number ~= number or number == math.huge or number == -math.huge then
        return nil
    end
    return clamp(round(number), low, high)
end

local function sanitize_font_size(value, max_font)
    local number
    if type(value) == "number" then
        number = value
    elseif type(value) == "string" then
        number = tonumber(value)
    end
    if type(number) ~= "number" or number ~= number or number == math.huge or number == -math.huge then
        return nil
    end
    return clamp(round(number), FONT_MIN, max_font)
end

function M.resolve_font_size(app_args, auto_font, max_font)
    local config = M.load()
    if type(config) == "table" and config[CONFIG_FONT_KEY] ~= nil then
        local size = sanitize_font_size(config[CONFIG_FONT_KEY], max_font)
        if size then
            return size
        end
        print("[personal_assistant] ignoring invalid " .. CONFIG_FONT_KEY .. " in " .. CONFIG_FILE)
    end
    if app_args[CONFIG_FONT_KEY] ~= nil then
        local size = sanitize_font_size(app_args[CONFIG_FONT_KEY], max_font)
        if size then
            return size
        end
    end
    return auto_font
end

local function resolve_battery_show(app_args, config)
    if type(config) == "table" and config[CONFIG_BATTERY_SHOW_KEY] ~= nil then
        if type(config[CONFIG_BATTERY_SHOW_KEY]) == "boolean" then
            return config[CONFIG_BATTERY_SHOW_KEY]
        end
        print("[personal_assistant] ignoring invalid " .. CONFIG_BATTERY_SHOW_KEY .. " in " .. CONFIG_FILE)
    end
    if type(app_args[CONFIG_BATTERY_SHOW_KEY]) == "boolean" then
        return app_args[CONFIG_BATTERY_SHOW_KEY]
    end
    return true
end

local function resolve_battery_interval(app_args, config)
    if type(config) == "table" and config[CONFIG_BATTERY_MS_KEY] ~= nil then
        local interval = sanitize_interval(config[CONFIG_BATTERY_MS_KEY], BATTERY_MS_MIN, BATTERY_MS_MAX)
        if interval then
            return interval
        end
        print("[personal_assistant] ignoring invalid " .. CONFIG_BATTERY_MS_KEY .. " in " .. CONFIG_FILE)
    end
    if app_args[CONFIG_BATTERY_MS_KEY] ~= nil then
        local interval = sanitize_interval(app_args[CONFIG_BATTERY_MS_KEY], BATTERY_MS_MIN, BATTERY_MS_MAX)
        if interval then
            return interval
        end
    end
    return BATTERY_MS_DEFAULT
end

function M.resolve_battery_settings(app_args)
    local config = M.load()
    return resolve_battery_show(app_args, config), resolve_battery_interval(app_args, config)
end

function M.resolve_idle_settings(app_args)
    local config = M.load()
    local enabled = false
    if type(config) == "table" and config[CONFIG_IDLE_SCREENSAVER_KEY] ~= nil then
        if type(config[CONFIG_IDLE_SCREENSAVER_KEY]) == "boolean" then
            enabled = config[CONFIG_IDLE_SCREENSAVER_KEY]
        else
            print("[personal_assistant] ignoring invalid " .. CONFIG_IDLE_SCREENSAVER_KEY .. " in " .. CONFIG_FILE)
        end
    elseif type(app_args[CONFIG_IDLE_SCREENSAVER_KEY]) == "boolean" then
        enabled = app_args[CONFIG_IDLE_SCREENSAVER_KEY]
    end
    local delay = IDLE_DELAY_DEFAULT
    if type(config) == "table" and config[CONFIG_IDLE_DELAY_KEY] ~= nil then
        local value = sanitize_interval(config[CONFIG_IDLE_DELAY_KEY], IDLE_DELAY_MIN, IDLE_DELAY_MAX)
        if value then
            delay = value
        else
            print("[personal_assistant] ignoring invalid " .. CONFIG_IDLE_DELAY_KEY .. " in " .. CONFIG_FILE)
        end
    elseif app_args[CONFIG_IDLE_DELAY_KEY] ~= nil then
        local value = sanitize_interval(app_args[CONFIG_IDLE_DELAY_KEY], IDLE_DELAY_MIN, IDLE_DELAY_MAX)
        if value then
            delay = value
        end
    end
    return enabled, delay
end

function M.resolve_gif_idle_settings(app_args)
    local config = M.load()
    local delay = GIF_IDLE_DELAY_DEFAULT
    if type(config) == "table" and config[CONFIG_GIF_IDLE_DELAY_KEY] ~= nil then
        local value = sanitize_interval(config[CONFIG_GIF_IDLE_DELAY_KEY],
            IDLE_DELAY_MIN, IDLE_DELAY_MAX)
        if value then
            delay = value
        else
            print("[personal_assistant] ignoring invalid " .. CONFIG_GIF_IDLE_DELAY_KEY
                .. " in " .. CONFIG_FILE)
        end
    elseif app_args[CONFIG_GIF_IDLE_DELAY_KEY] ~= nil then
        local value = sanitize_interval(app_args[CONFIG_GIF_IDLE_DELAY_KEY],
            IDLE_DELAY_MIN, IDLE_DELAY_MAX)
        if value then
            delay = value
        end
    end
    return delay
end

local function sanitize_start_page(value)
    if type(value) ~= "string" then
        return nil
    end
    local normalized = value:match("^%s*(.-)%s*$"):lower()
    if normalized == "home" or normalized == "schedule" then
        return "chat"
    end
    if VALID_START_PAGES[normalized] then
        return normalized
    end
    return nil
end

function M.resolve_start_page(app_args)
    local config = M.load()
    if type(config) == "table" and config[CONFIG_START_PAGE_KEY] ~= nil then
        local page = sanitize_start_page(config[CONFIG_START_PAGE_KEY])
        if page then
            return page
        end
        print("[personal_assistant] ignoring invalid " .. CONFIG_START_PAGE_KEY .. " in " .. CONFIG_FILE)
    end
    if app_args[CONFIG_START_PAGE_KEY] ~= nil then
        local page = sanitize_start_page(app_args[CONFIG_START_PAGE_KEY])
        if page then
            return page
        end
    end
    return START_PAGE_DEFAULT
end

function M.resolve_assistant_refresh_ms(app_args)
    local config = M.load()
    if type(config) == "table" and config[CONFIG_ASSISTANT_REFRESH_KEY] ~= nil then
        local interval = sanitize_interval(config[CONFIG_ASSISTANT_REFRESH_KEY],
            ASSISTANT_REFRESH_MIN, ASSISTANT_REFRESH_MAX)
        if interval then
            return interval
        end
        print("[personal_assistant] ignoring invalid " .. CONFIG_ASSISTANT_REFRESH_KEY .. " in " .. CONFIG_FILE)
    end
    if app_args[CONFIG_ASSISTANT_REFRESH_KEY] ~= nil then
        local interval = sanitize_interval(app_args[CONFIG_ASSISTANT_REFRESH_KEY],
            ASSISTANT_REFRESH_MIN, ASSISTANT_REFRESH_MAX)
        if interval then
            return interval
        end
    end
    -- Absent legacy override: use the weather refresh interval stored locally
    -- in assistant.json (5..360 minutes).
    return nil
end

return M
