-- Gesture recognition, long-press detection and screensaver state for the page.
--
-- Semantic actions (menu navigation, page turns, history swipes and replay)
-- are delegated through callbacks so the page coordinator can stay small.

local time = require("time")

local LONG_PRESS_MS = 600
local LONG_PRESS_SLOP_RATIO = 0.08
local LONG_PRESS_SLOP_MIN = 12
local GESTURE_ZONE_RATIO = 0.12
local TOP_MENU_ZONE_RATIO = 0.16
local GESTURE_ZONE_MIN = 24

local M = {}
M.__index = M

local function round(value)
    return math.floor(value + 0.5)
end

function M.new(env)
    local self = setmetatable({}, M)
    self.width = env.width
    self.height = env.height
    self.idle_enabled = env.idle_enabled == true
    self.idle_delay_ms = tonumber(env.idle_delay_ms) or 0
    local gif_delay = tonumber(env.gif_delay_ms)
    if not gif_delay or gif_delay < 0 then
        gif_delay = 60000
    end
    self.gif_delay_ms = gif_delay
    self.gif_available = env.gif_available
    self.gif_auto_allowed = env.gif_auto_allowed
    self.on_long_press = env.on_long_press
    self.on_tap = env.on_tap
    self.on_swipe = env.on_swipe
    self.can_long_press = env.can_long_press
    self.long_press_slop = math.max(LONG_PRESS_SLOP_MIN,
        round(math.min(self.width, self.height) * LONG_PRESS_SLOP_RATIO))
    self.last_activity_at = time.millis()
    self.last_screensaver_tick = nil
    self.long_press = nil
    self.suppress_tap = false
    self.wake_consumed = false
    self.screensaver_active = false
    self.gif_idle_active = false
    return self
end

local function callback_true(callback)
    if type(callback) ~= "function" then
        return false
    end
    local ok, value = pcall(callback)
    return ok and value == true
end

function M:is_screensaver()
    return self.screensaver_active
end

function M:is_gif_idle()
    return self.gif_idle_active
end

function M:gif_available_now()
    return callback_true(self.gif_available)
end

function M:gif_auto_now()
    return callback_true(self.gif_auto_allowed)
end

function M:configure_gif_idle(delay_ms)
    local delay = tonumber(delay_ms)
    if not delay or delay < 0 then
        delay = 60000
    end
    if delay ~= self.gif_delay_ms then
        self.gif_delay_ms = delay
        self.last_activity_at = time.millis()
        return true
    end
    return false
end

function M:top_menu_zone()
    return math.max(GESTURE_ZONE_MIN, round(self.height * TOP_MENU_ZONE_RATIO))
end

function M:bottom_zone()
    return math.max(GESTURE_ZONE_MIN, round(self.height * GESTURE_ZONE_RATIO))
end

function M:configure_idle(enabled, delay_ms)
    if enabled ~= self.idle_enabled or delay_ms ~= self.idle_delay_ms then
        self.idle_enabled = enabled
        self.idle_delay_ms = delay_ms
        self.last_activity_at = time.millis()
        return true
    end
    return false
end

function M:on_new_reply()
    self.screensaver_active = false
    self.gif_idle_active = false
    self.wake_consumed = false
    self.suppress_tap = false
    self.last_activity_at = time.millis()
end

function M:wake_for_page()
    local changed = false
    if self.screensaver_active then
        self.screensaver_active = false
        self.wake_consumed = false
        changed = true
    end
    if self.gif_idle_active then
        self.gif_idle_active = false
        self.wake_consumed = false
        changed = true
    end
    self.long_press = nil
    self.last_activity_at = time.millis()
    return changed
end

function M:switch_to_chat()
    return self:wake_for_page()
end

function M:long_press_distance(x, y)
    local dx = x - self.long_press.x
    local dy = y - self.long_press.y
    return dx * dx + dy * dy
end

function M:fire_long_press()
    if not self.long_press or self.long_press.fired then
        return false
    end
    if self.can_long_press and not self.can_long_press() then
        return false
    end
    if time.elapsed_ms(self.long_press.started) < LONG_PRESS_MS then
        return false
    end
    self.long_press.fired = true
    self.suppress_tap = true
    if self.on_long_press then
        self.on_long_press()
    end
    return true
end

function M:handle(event)
    if self.wake_consumed then
        if event.type == "down" then
            self.wake_consumed = false
        else
            return false
        end
    end
    if self.gif_idle_active then
        if event.type ~= "down" then
            return false
        end
        self.last_activity_at = time.millis()
        self.gif_idle_active = false
        self.wake_consumed = true
        self.long_press = nil
        self.suppress_tap = true
        return true
    end
    if self.screensaver_active then
        if event.type ~= "down" then
            return false
        end
        self.last_activity_at = time.millis()
        self.screensaver_active = false
        self.wake_consumed = true
        self.long_press = nil
        self.suppress_tap = true
        return true
    end
    if event.type == "down" then
        self.last_activity_at = time.millis()
        self.suppress_tap = false
        self.long_press = {
            id = event.id,
            x = event.x,
            y = event.y,
            started = time.millis(),
            fired = false,
        }
    elseif event.type == "move" then
        self.last_activity_at = time.millis()
        if self.long_press and not self.long_press.fired
                and (event.id == self.long_press.id or event.id == nil)
                and self:long_press_distance(event.x, event.y)
                    > self.long_press_slop * self.long_press_slop then
            self.long_press = nil
        end
    elseif event.type == "up" then
        self.last_activity_at = time.millis()
        if self.long_press and (event.id == self.long_press.id or event.id == nil) then
            self:fire_long_press()
            self.long_press = nil
        end
    elseif event.type == "tap" then
        self.last_activity_at = time.millis()
        if self.suppress_tap then
            self.suppress_tap = false
        elseif self.on_tap then
            self.on_tap(event.x, event.y)
        end
    elseif event.type == "swipe" then
        self.last_activity_at = time.millis()
        local long_press_fired = self.long_press and self.long_press.fired
        self.long_press = nil
        self.suppress_tap = false
        if not long_press_fired and self.on_swipe then
            self.on_swipe(event)
        end
    end
    return false
end

function M:tick()
    local gif_available = self:gif_available_now()
    if self.gif_idle_active then
        if not gif_available then
            self.gif_idle_active = false
            return true
        end
        return false
    end
    if gif_available then
        local changed = false
        if self.screensaver_active then
            self.screensaver_active = false
            self.wake_consumed = false
            self.last_screensaver_tick = nil
            changed = true
        end
        if self:gif_auto_now()
                and time.elapsed_ms(self.last_activity_at) >= self.gif_delay_ms then
            self.gif_idle_active = true
            self.wake_consumed = false
            self.long_press = nil
            self.suppress_tap = true
            return true
        end
        return changed
    end
    if self.idle_enabled then
        if not self.screensaver_active then
            if time.elapsed_ms(self.last_activity_at) >= self.idle_delay_ms then
                self.screensaver_active = true
                self.wake_consumed = false
                self.long_press = nil
                self.suppress_tap = true
                self.last_screensaver_tick = nil
                return true
            end
        else
            local tick = math.floor(time.millis() / 1000)
            if tick ~= self.last_screensaver_tick then
                self.last_screensaver_tick = tick
                return true
            end
        end
    elseif self.screensaver_active then
        self.screensaver_active = false
        self.wake_consumed = false
        return true
    end
    return false
end

return M
