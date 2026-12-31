-- Shared speaker amplifier (PA) control for ESP-VoCat GPIO4.
--
-- The TTS controller and the music page both `require` this module, so Lua's
-- require cache gives them a single shared reference count. Owners call
-- acquire(owner, opts) before driving audio output and release(owner) when
-- done. The last release disables PA after a short delay so the output has
-- settled, avoiding an audible turn-off pop. A new acquire cancels the pending
-- disable. The GPIO pin lease stays held for the App lifetime, matching the
-- original TTS behavior, and is cleaned up when the App job exits.

local time = require("time")

local M = {}

M.GPIO_PIN = 4
M.OFF_DELAY_MS = 100

local state = {
    gpio = nil,
    gpio_checked = false,
    enabled = false,
    off_from = nil,
    holders = {},
    holder_count = 0,
    warned = {},
}

local function error_text(value)
    if type(value) == "table" then
        local code = value.code and (tostring(value.code) .. ": ") or ""
        return code .. tostring(value.message or value)
    end
    return tostring(value)
end

local function ensure_gpio()
    if not state.gpio_checked then
        state.gpio_checked = true
        local ok, gpio = pcall(require, "gpio")
        if ok and type(gpio) == "table"
                and type(gpio.set_direction) == "function"
                and type(gpio.set_level) == "function" then
            state.gpio = gpio
        end
    end
    return state.gpio
end

local function report_warning(opts, key, message)
    if opts and type(opts.warn_once) == "function" then
        opts.warn_once(key, message)
        return
    end
    local warn_key = tostring(key or "pa")
    if not state.warned[warn_key] then
        state.warned[warn_key] = true
        print(message)
    end
end

local function disable()
    state.off_from = nil
    if not state.enabled then
        return
    end
    state.enabled = false
    local gpio = state.gpio
    if gpio then
        pcall(gpio.set_level, M.GPIO_PIN, 0)
    end
end

-- Claim the amplifier for `owner`. Re-acquiring as the same owner is
-- idempotent; a different owner while already enabled simply joins the shared
-- reference count. Returns true when the amplifier is enabled for the owner.
function M.acquire(owner, opts)
    owner = owner or "default"
    opts = type(opts) == "table" and opts or {}
    if state.holders[owner] then
        return true
    end
    state.off_from = nil
    if state.enabled then
        state.holders[owner] = true
        state.holder_count = state.holder_count + 1
        return true
    end
    local tag = tostring(opts.tag or "audio")
    local gpio = ensure_gpio()
    if not gpio then
        report_warning(opts, "pa", tag
            .. " warning: gpio module is unavailable; speaker PA not enabled")
        return false
    end
    local ok, err = pcall(function()
        gpio.set_direction(M.GPIO_PIN, "output")
        gpio.set_level(M.GPIO_PIN, 1)
    end)
    if not ok then
        report_warning(opts, "pa", tag
            .. " warning: cannot enable speaker PA on GPIO" .. M.GPIO_PIN
            .. ": " .. error_text(err))
        return false
    end
    state.enabled = true
    state.holders[owner] = true
    state.holder_count = state.holder_count + 1
    local log = type(opts.log) == "function" and opts.log or print
    log(tag .. " PA enabled on GPIO" .. M.GPIO_PIN)
    return true
end

-- Drop one owner's reference. With no remaining owners the amplifier is
-- disabled after OFF_DELAY_MS unless `immediate` is true.
function M.release(owner, immediate)
    owner = owner or "default"
    if not state.holders[owner] then
        if immediate and state.holder_count == 0 then
            disable()
        end
        return
    end
    state.holders[owner] = nil
    state.holder_count = math.max(0, state.holder_count - 1)
    if state.holder_count > 0 then
        return
    end
    if not state.enabled then
        state.off_from = nil
        return
    end
    if immediate then
        disable()
    elseif not state.off_from then
        state.off_from = time.millis()
    end
end

-- Poll the delayed disable timer; call once per page main-loop iteration.
function M.poll()
    if state.off_from and time.elapsed_ms(state.off_from) >= M.OFF_DELAY_MS then
        disable()
    end
end

-- Force the amplifier off and forget all owner references (App shutdown).
function M.close()
    state.holders = {}
    state.holder_count = 0
    state.off_from = nil
    if state.enabled then
        state.enabled = false
        local gpio = state.gpio
        if gpio then
            pcall(gpio.set_level, M.GPIO_PIN, 0)
        end
    end
end

return M
