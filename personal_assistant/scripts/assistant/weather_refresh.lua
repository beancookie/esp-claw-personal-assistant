-- Weather background refresh scheduler for personal-assistant.
--
-- Reads the current weather section through assistant_store, derives the
-- proxy URL from the configured TTS route, launches the short-lived weather
-- worker and merges its bounded result back into the shared state file.
-- Local state is always usable while offline; no third-party API key is
-- stored on the device.

local storage = require("storage")
local time = require("time")
local common = require("core.common")
local paths = require("core.paths")
local store = require("assistant.store")
local weather_data = require("assistant.weather_data")

local M = {}
local REFRESH_MIN_MS, REFRESH_MAX_MS = 10000, 3600000
local RETRY_MIN_MS, RETRY_MAX_MS = 15000, 300000
local POLL_INTERVAL_MS = 100
local WORKER_TIMEOUT_MS = 12000
local MAX_RESULT_BYTES = weather_data.MAX_WEATHER_RESULT_BYTES

local state = {
    loaded = false,
    data = nil,
    weather_updated_at = nil,
    watch_version = nil,
    url = nil,
    refresh_override = nil,
    request_key = nil,
    worker_path = nil,
    thread = nil,
    thread_checked = false,
    inflight = nil,
    polled_at = nil,
    last_attempt_at = nil,
    last_success_at = nil,
    retry_at = nil,
    retry_wait_ms = nil,
    retry_delay_ms = RETRY_MIN_MS,
    error_code = nil,
    last_error = nil,
    reported_error = nil,
}

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

local function finite_number(value)
    return type(value) == "number" and value == value
        and value ~= math.huge and value ~= -math.huge
end

local function get_thread()
    if not state.thread_checked then
        state.thread_checked = true
        local ok, module = pcall(require, "thread")
        if ok and type(module) == "table" and type(module.start) == "function"
                and type(module.get) == "function" then
            state.thread = module
        end
    end
    return state.thread
end

local function cancel_inflight()
    local inflight = state.inflight
    state.inflight = nil
    if inflight then
        local thread = get_thread()
        if thread and type(thread.stop) == "function" then
            pcall(thread.stop, inflight.job_id)
        end
    end
end

local function resolve_worker_path()
    if state.worker_path then
        return state.worker_path
    end
    state.worker_path = paths.script_path("assistant", "weather_worker.lua")
    return state.worker_path
end

local function reset_attempt_timing()
    state.last_attempt_at = nil
    state.last_success_at = nil
    state.retry_at = nil
    state.retry_wait_ms = nil
    state.retry_delay_ms = RETRY_MIN_MS
    state.error_code = nil
    state.last_error = nil
    state.reported_error = nil
end

local function effective_refresh_ms(weather)
    if state.refresh_override then
        return clamp(math.floor(state.refresh_override + 0.5), REFRESH_MIN_MS, REFRESH_MAX_MS)
    end
    local minutes = weather and tonumber(weather.refresh_minutes)
    if not finite_number(minutes) then
        minutes = weather_data.DEFAULT_REFRESH_MINUTES
    end
    minutes = clamp(math.floor(minutes + 0.5),
        weather_data.REFRESH_MIN_MINUTES, weather_data.REFRESH_MAX_MINUTES)
    return minutes * 60000
end

local function seed_success_from_age()
    local weather = state.data and state.data.weather or nil
    if not weather or not weather.data then
        return
    end
    local now_seconds = common.timestamp_seconds(common.now_ms_text())
    local updated_seconds = common.timestamp_seconds(weather._updated_at_ms)
    if not updated_seconds and weather.updated_at then
        updated_seconds = math.floor(weather.updated_at / 1000)
    end
    if not now_seconds or now_seconds <= 0
            or not updated_seconds or updated_seconds <= 0 then
        return
    end
    local age_seconds = now_seconds - updated_seconds
    if age_seconds < 0 then
        age_seconds = 0
    end
    -- Compare ages in seconds so the 30-day window never overflows a 32-bit
    -- integer, and only convert to uptime milliseconds when it fits.
    if age_seconds <= 30 * 24 * 60 * 60 then
        local now_ms = time.millis()
        if age_seconds <= math.floor(now_ms / 1000) and age_seconds <= 2147483 then
            state.last_success_at = now_ms - age_seconds * 1000
        end
    end
end

local function schedule_retry(now)
    state.retry_at = now
    state.retry_wait_ms = state.retry_delay_ms
    state.retry_delay_ms = math.min(state.retry_delay_ms * 2, RETRY_MAX_MS)
end

local function clear_failure()
    local changed = state.error_code ~= nil or state.last_error ~= nil
    state.error_code = nil
    state.last_error = nil
    state.reported_error = nil
    state.retry_at = nil
    state.retry_wait_ms = nil
    state.retry_delay_ms = RETRY_MIN_MS
    return changed
end

local function set_failure(code, message, now)
    code = tostring(code or "worker_failed")
    message = tostring(message or code)
    local changed = state.error_code ~= code or state.last_error ~= message
    state.error_code = code
    state.last_error = message
    schedule_retry(now)
    if state.reported_error ~= code then
        state.reported_error = code
        print("[personal_assistant] assistant weather failed: " .. code .. " " .. message)
    end
    return changed or true
end

local function current_error_code()
    if state.error_code then
        return state.error_code
    end
    local weather = state.data and state.data.weather or nil
    return weather and weather.error_code or nil
end

local function merge_weather_success(request_key)
    local weather, code, message = weather_data.read_result(store.weather_result_path())
    if not weather then
        return nil, code, message
    end
    local outcome = {}
    local encoded, saved = store.update_section("weather", function(section)
        if weather_data.request_key(section) ~= request_key then
            -- Settings changed while the request was in flight; discard it.
            outcome.stale = true
            return nil, { code = "stale", message = "weather settings changed" }
        end
        local updated = weather_data.set_data(section, weather)
        if not updated then
            outcome.invalid = true
            return nil, { code = "invalid_result", message = "weather result payload is invalid" }
        end
        return updated
    end)
    if not encoded then
        if outcome.stale then
            return false
        end
        if outcome.invalid then
            return nil, "invalid_result", "weather result payload is invalid"
        end
        local err = saved
        return nil, "storage_error",
            type(err) == "table" and err.message or "cannot save weather result"
    end
    state.data = saved
    state.weather_updated_at = saved.weather._updated_at_ms or saved.weather.updated_at
    state.watch_version = store.watch_version()
    return true
end

local function merge_weather_error(request_key, code, message)
    local outcome = {}
    local encoded, saved = store.update_section("weather", function(section)
        if weather_data.request_key(section) ~= request_key then
            outcome.stale = true
            return nil, { code = "stale", message = "weather settings changed" }
        end
        local updated, changed = weather_data.set_error(section, code, message)
        if not changed then
            outcome.unchanged = true
            return nil, { code = "unchanged", message = "weather error unchanged" }
        end
        return updated
    end)
    if not encoded then
        return false
    end
    state.data = saved
    state.weather_updated_at = saved.weather._updated_at_ms or saved.weather.updated_at
    state.watch_version = store.watch_version()
    return true
end

function M.start()
    if not state.loaded then
        state.loaded = true
        local data = store.watch_state()
        state.data = data
        local weather = data.weather
        state.request_key = weather_data.request_key(weather)
        state.weather_updated_at = weather._updated_at_ms or weather.updated_at
        state.watch_version = store.watch_version()
        if weather and weather.error_code then
            state.error_code = weather.error_code
            state.last_error = weather.error_message or weather.error_code
        end
        seed_success_from_age()
    end
    return store.watch_snapshot()
end

function M.set_refresh_ms(ms)
    if ms == nil then
        if state.refresh_override ~= nil then
            state.refresh_override = nil
            return true
        end
        return false
    end
    ms = tonumber(ms)
    if not finite_number(ms) then
        return false
    end
    ms = clamp(math.floor(ms + 0.5), REFRESH_MIN_MS, REFRESH_MAX_MS)
    if ms ~= state.refresh_override then
        state.refresh_override = ms
        return true
    end
    return false
end

function M.configure(speech_url, resolve_url)
    local url = weather_data.derive_endpoint_url(speech_url, weather_data.WEATHER_ENDPOINT_PATH)
        or weather_data.derive_endpoint_url(resolve_url, weather_data.WEATHER_ENDPOINT_PATH)
    if state.url ~= url then
        cancel_inflight()
        state.url = url
        reset_attempt_timing()
        return true
    end
    return false
end

function M.status()
    local weather = state.data and state.data.weather or {}
    local status = "empty"
    if not state.url then
        status = "unconfigured"
    elseif state.inflight then
        status = "loading"
    elseif current_error_code() then
        status = "error"
    elseif weather.enabled and weather.data then
        status = "ready"
    end
    return {
        state = status,
        error_code = current_error_code(),
        error = state.last_error or weather.error_message,
        updated_at = weather.updated_at,
        has_snapshot = weather.data ~= nil,
    }
end

function M.poll()
    if not state.loaded then
        M.start()
    end
    local now = time.millis()
    if state.polled_at and time.elapsed_ms(state.polled_at) < POLL_INTERVAL_MS then
        return false
    end
    state.polled_at = now
    local changed = false

    local data = store.watch_state()
    local weather = data.weather
    local old_updated = state.weather_updated_at
    local old_request_key = state.request_key
    local watch_version = store.watch_version()
    local file_changed = state.watch_version ~= watch_version
    state.watch_version = watch_version
    local key = weather_data.request_key(weather)
    local config_changed = old_request_key ~= nil and old_request_key ~= key
    local updated_token = weather._updated_at_ms or weather.updated_at
    state.data = data
    state.request_key = key
    if config_changed then
        cancel_inflight()
        reset_attempt_timing()
    elseif file_changed then
        if weather.error_code == nil and state.error_code ~= nil and not state.inflight then
            changed = clear_failure() or changed
        end
        if updated_token ~= old_updated then
            if weather.data then
                seed_success_from_age()
            end
        end
    end
    if updated_token ~= old_updated then
        state.weather_updated_at = updated_token
    end

    if state.inflight then
        local thread = get_thread()
        if not thread then
            local inflight = state.inflight
            state.inflight = nil
            set_failure("worker_unavailable", "thread module is unavailable", now)
            merge_weather_error(inflight.request_key, state.error_code, state.last_error)
            state.last_attempt_at = now
            return true
        end
        local ok, job = pcall(thread.get, state.inflight.job_id)
        if not ok or type(job) ~= "table" then
            local inflight = state.inflight
            state.inflight = nil
            set_failure("worker_lost", "assistant weather worker did not return a result", now)
            merge_weather_error(inflight.request_key, state.error_code, state.last_error)
            state.last_attempt_at = now
            return true
        end
        local job_status = job.status
        if job_status == "queued" or job_status == "running" or job_status == "stopping" then
            return changed
        end
        local inflight = state.inflight
        state.inflight = nil
        state.last_attempt_at = now
        local value = job.value
        if job_status == "done" and type(value) == "table" and value.ok == true then
            local merged, code, message = merge_weather_success(inflight.request_key)
            if merged then
                clear_failure()
                state.last_success_at = now
            elseif merged == nil then
                set_failure(code or "invalid_result", message or "weather result is invalid", now)
                merge_weather_error(inflight.request_key, state.error_code, state.last_error)
            end
            return true
        end
        local code = type(value) == "table" and value.code or "worker_failed"
        local message = type(value) == "table" and value.message or tostring(job_status)
        set_failure(code, message, now)
        merge_weather_error(inflight.request_key, state.error_code, state.last_error)
        return true
    end

    if not state.url then
        if state.error_code then
            changed = clear_failure() or changed
        end
        return changed
    end
    weather = state.data and state.data.weather or {}
    if weather.enabled ~= true or not weather_data.has_location(weather) then
        if state.error_code then
            changed = clear_failure() or changed
        end
        return changed
    end

    local error_code = current_error_code()
    local refresh_ms = effective_refresh_ms(weather)
    if error_code then
        if state.retry_at and time.elapsed_ms(state.retry_at) < (state.retry_wait_ms or RETRY_MIN_MS) then
            return changed
        end
    else
        if state.last_success_at and time.elapsed_ms(state.last_success_at) < refresh_ms then
            return changed
        end
        if not state.last_success_at and state.last_attempt_at
                and time.elapsed_ms(state.last_attempt_at) < RETRY_MIN_MS then
            return changed
        end
    end

    local thread = get_thread()
    if not thread then
        set_failure("worker_unavailable", "thread module is unavailable", now)
        state.last_attempt_at = now
        return true
    end
    local body = weather_data.request_body(weather)
    if not body then
        set_failure("invalid_args", "cannot encode weather request", now)
        state.last_attempt_at = now
        return true
    end
    store.ensure_root()
    local ok, started = pcall(thread.start, resolve_worker_path(), {
        url = state.url,
        body = body,
        path = store.weather_result_path(),
    }, {
        timeout_ms = WORKER_TIMEOUT_MS,
    })
    state.last_attempt_at = now
    if not ok or type(started) ~= "table" or not started.job_id then
        set_failure("worker_start", "cannot start assistant weather worker", now)
        return true
    end
    state.inflight = {
        job_id = started.job_id,
        started_at = now,
        request_key = state.request_key,
    }
    return changed
end

function M.close()
    cancel_inflight()
end

return M
