-- Device and service status sampling for the personal assistant.
--
-- Each page instance creates its own monitor. Battery, Wi-Fi and TTS modules
-- are optional: missing or failing modules leave the page running with the
-- corresponding status marked unavailable/unknown.

local M = {}

local BATTERY_CHARGE_ON_MA = 5
local BATTERY_CHARGE_OFF_MA = 2

local wifi_ok, wifi = pcall(require, "wifi")
if not wifi_ok or type(wifi) ~= "table" then
    wifi = nil
end

local function round(value)
    return math.floor(value + 0.5)
end

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

local Monitor = {}
Monitor.__index = Monitor

function M.new(opts)
    opts = opts or {}
    local self = setmetatable({}, Monitor)
    self.battery_reader = nil
    self.battery_soc = nil
    self.battery_charging = false
    self.battery_module_checked, self.battery_module = false, nil
    self.battery_ready_logged = false
    self.tts_status = nil
    self.tts_status_key = nil
    self.tts_max_chars = opts.tts_max_chars or 300
    self.wifi_state, self.wifi_ssid, self.wifi_ip = "unknown", nil, nil
    return self
end

function Monitor:battery_close()
    if self.battery_reader then
        local reader = self.battery_reader
        self.battery_reader = nil
        pcall(function()
            reader:close()
        end)
    end
end

function Monitor:reset_battery()
    self:battery_close()
    self.battery_soc = nil
    self.battery_charging = false
end

function Monitor:load_battery_module()
    if not self.battery_module_checked then
        self.battery_module_checked = true
        local ok, module = pcall(require, "chat.battery")
        if ok and type(module) == "table" and type(module.open) == "function" then
            self.battery_module = module
        end
    end
    return self.battery_module
end

function Monitor:battery_refresh(show)
    if not show then
        self:battery_close()
        if self.battery_soc ~= nil or self.battery_charging then
            self.battery_soc = nil
            self.battery_charging = false
            return true
        end
        return false
    end
    if not self.battery_reader then
        local module = self:load_battery_module()
        if not module then
            return false
        end
        local ok_open, reader = pcall(module.open)
        if not ok_open or reader == nil then
            return false
        end
        self.battery_reader = reader
    end
    local changed = false
    local ok, soc = pcall(function()
        return self.battery_reader:read_soc()
    end)
    if not ok or type(soc) ~= "number" then
        self:battery_close()
        if self.battery_soc ~= nil or self.battery_charging then
            self.battery_soc = nil
            self.battery_charging = false
            return true
        end
        return false
    end
    soc = clamp(round(soc), 0, 100)
    if self.battery_soc ~= soc then
        self.battery_soc = soc
        changed = true
    end
    local ok_current, current = pcall(function()
        return self.battery_reader:read_current()
    end)
    local charging = false
    local current_ma = nil
    if ok_current and type(current) == "number" then
        current_ma = current
        if current >= BATTERY_CHARGE_ON_MA then
            charging = true
        elseif current <= BATTERY_CHARGE_OFF_MA then
            charging = false
        else
            charging = self.battery_charging
        end
    end
    if charging ~= self.battery_charging then
        self.battery_charging = charging
        changed = true
        if current_ma then
            print(string.format("[personal_assistant] battery %s (%d mA)",
                charging and "charging" or "not charging", current_ma))
        else
            print("[personal_assistant] battery charge state unavailable")
        end
    end
    if not self.battery_ready_logged then
        self.battery_ready_logged = true
        if current_ma then
            print(string.format("[personal_assistant] battery %d%% (%d mA)", soc, current_ma))
        else
            print(string.format("[personal_assistant] battery %d%%", soc))
        end
    end
    return changed
end

function Monitor:refresh_wifi()
    if not wifi or type(wifi.status) ~= "function" then
        local changed = self.wifi_state ~= "unavailable"
        self.wifi_state, self.wifi_ssid, self.wifi_ip = "unavailable", nil, nil
        return changed
    end
    local ok, status = pcall(wifi.status)
    local state, ssid, ip = "unknown", nil, nil
    if ok and type(status) == "table" then
        local sta = status.sta
        if type(sta) == "table" then
            if sta.connected == true then
                state = "connected"
                ssid = type(sta.ssid) == "string" and sta.ssid or nil
                ip = type(sta.ip) == "string" and sta.ip or nil
            else
                state = "disconnected"
            end
        elseif status.mode == "off" then
            state = "off"
        end
    end
    local changed = state ~= self.wifi_state or ssid ~= self.wifi_ssid or ip ~= self.wifi_ip
    self.wifi_state, self.wifi_ssid, self.wifi_ip = state, ssid, ip
    return changed
end

function Monitor:refresh_tts(tts_ctl)
    local status = nil
    if tts_ctl and type(tts_ctl.status) == "function" then
        local ok, value = pcall(tts_ctl.status, tts_ctl)
        if ok and type(value) == "table" then
            status = value
        end
    end
    self.tts_status = status
    if type(status) == "table" then
        local max_chars = tonumber(status.max_chars)
        if max_chars and max_chars >= 20 then
            self.tts_max_chars = max_chars
        end
    end
    local retry_s = nil
    if type(status) == "table" and status.retry_in_ms then
        retry_s = math.ceil((tonumber(status.retry_in_ms) or 0) / 1000)
    end
    local key = table.concat({
        type(status) == "table" and tostring(status.state) or "none",
        type(status) == "table" and tostring(status.server) or "",
        type(status) == "table" and tostring(status.priority) or "",
        retry_s and tostring(retry_s) or "",
    }, "|")
    if key ~= self.tts_status_key then
        self.tts_status_key = key
        return true
    end
    return false
end

function Monitor:close()
    self:battery_close()
end

return M
