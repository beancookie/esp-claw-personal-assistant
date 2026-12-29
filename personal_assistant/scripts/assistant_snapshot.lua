-- Local personal-assistant state and weather refresh scheduler.
--
-- Weather configuration/cache and todos live only on the device in
-- `<DATA>/data/personal_assistant/assistant.json` (see `assistant_store.lua`).
-- The page reads that file directly so edits made by the personal-assistant Skill show
-- up while the page is running. When weather is enabled and due, a short-lived
-- child job (`assistant_worker.lua`) asks the LAN service at
-- `<tts host>/v1/assistant/weather` to query Open-Meteo using the local
-- settings; the bounded result is merged back into the local file. No
-- third-party service is contacted from the device and no API key is stored.

local storage = require("storage")
local time = require("time")
local assistant_store = require("assistant_store")

local M = {}

local WORKER_FILE = "assistant_worker.lua"
local REFRESH_MIN_MS, REFRESH_MAX_MS = 10000, 3600000
local RETRY_MIN_MS, RETRY_MAX_MS = 15000, 300000
local POLL_INTERVAL_MS = 100
local WORKER_TIMEOUT_MS = 12000
local MAX_RESULT_BYTES = 64 * 1024

local state = {
    loaded = false,
    data = nil,
    snapshot = nil,
    raw = nil,
    has_raw = false,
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
    local runtime_ok, runtime = pcall(require, "runtime")
    if runtime_ok and type(runtime) == "table" and type(runtime.context) == "function" then
        local ctx_ok, ctx = pcall(runtime.context)
        local script_path = ctx_ok and type(ctx) == "table" and ctx.script_path or nil
        if type(script_path) == "string" then
            local directory = script_path:match("^(.*)[/\\][^/\\]+$")
            if directory then
                state.worker_path = storage.join_path(directory, WORKER_FILE)
                return state.worker_path
            end
        end
    end
    state.worker_path = storage.join_path(storage.get_root_dir(), "apps",
        "personal_assistant", "scripts", WORKER_FILE)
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
        minutes = assistant_store.DEFAULT_REFRESH_MINUTES
    end
    minutes = clamp(math.floor(minutes + 0.5),
        assistant_store.REFRESH_MIN_MINUTES, assistant_store.REFRESH_MAX_MINUTES)
    return minutes * 60000
end

local function seed_success_from_age()
    local weather = state.data and state.data.weather or nil
    if not weather or not weather.data then
        return
    end
    local now_epoch = assistant_store.now_ms()
    local updated = tonumber(weather.updated_at)
    if now_epoch <= 0 or not updated or updated <= 0 then
        return
    end
    local age = now_epoch - updated
    if age < 0 then
        age = 0
    end
    if age <= REFRESH_MAX_MS * 24 * 30 then
        state.last_success_at = time.millis() - age
    end
end

local function set_snapshot(data, raw, mark_raw)
    state.data = data
    state.snapshot = assistant_store.snapshot(data)
    if mark_raw then
        state.raw = raw
        state.has_raw = true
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

local function valid_weather_payload(weather)
    if type(weather) ~= "table" or not finite_number(weather.temperature) then
        return nil
    end
    if weather.unit ~= "celsius" and weather.unit ~= "fahrenheit" then
        return nil
    end
    return weather
end

local function read_weather_result()
    local json_ok, json = pcall(require, "json")
    if not json_ok or type(json) ~= "table" or type(json.decode) ~= "function" then
        return nil, "no_json", "json module is unavailable"
    end
    local raw = assistant_store.read_raw(assistant_store.weather_result_path(), MAX_RESULT_BYTES + 1)
    if type(raw) ~= "string" or #raw == 0 or #raw > MAX_RESULT_BYTES then
        return nil, "invalid_result", "weather result cache could not be read"
    end
    local ok, decoded = pcall(json.decode, raw)
    if not ok or type(decoded) ~= "table" or decoded.ok ~= true
            or tonumber(decoded.version) ~= 1 then
        return nil, "invalid_result", "weather result JSON is invalid"
    end
    local weather = valid_weather_payload(decoded.weather)
    if not weather then
        return nil, "invalid_result", "weather result payload is invalid"
    end
    return weather
end

local function merge_weather_success(request_key)
    local weather, code, message = read_weather_result()
    if not weather then
        return nil, code, message
    end
    local fresh = assistant_store.load()
    if assistant_store.weather_request_key(fresh) ~= request_key then
        -- Settings changed while the request was in flight; discard it.
        return false
    end
    if not assistant_store.set_weather_data(fresh, weather) then
        return nil, "invalid_result", "weather result payload is invalid"
    end
    local encoded, saved = assistant_store.save(fresh)
    if type(encoded) ~= "string" then
        local err = saved
        return nil, "storage_error",
            type(err) == "table" and err.message or "cannot save weather result"
    end
    set_snapshot(saved or fresh, encoded, true)
    return true
end

local function merge_weather_error(request_key, code, message)
    local fresh = assistant_store.load()
    if assistant_store.weather_request_key(fresh) ~= request_key then
        return false
    end
    if not assistant_store.set_weather_error(fresh, code, message) then
        return false
    end
    local encoded, saved = assistant_store.save(fresh)
    if type(encoded) ~= "string" then
        return false
    end
    set_snapshot(saved or fresh, encoded, true)
    return true
end

function M.start()
    if not state.loaded then
        state.loaded = true
        local data, raw = assistant_store.load_with_raw()
        state.request_key = assistant_store.weather_request_key(data)
        set_snapshot(data, raw, true)
        local weather = data.weather
        if weather and weather.error_code then
            state.error_code = weather.error_code
            state.last_error = weather.error_message or weather.error_code
        end
        seed_success_from_age()
    end
    return state.snapshot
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
    local url = assistant_store.derive_endpoint_url(speech_url, assistant_store.WEATHER_ENDPOINT_PATH)
        or assistant_store.derive_endpoint_url(resolve_url, assistant_store.WEATHER_ENDPOINT_PATH)
    if state.url ~= url then
        cancel_inflight()
        state.url = url
        reset_attempt_timing()
        return true
    end
    return false
end

function M.snapshot()
    return state.snapshot
end

function M.data()
    return state.data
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

    local data_path = assistant_store.data_path()
    local raw = assistant_store.read_data_raw()
    if raw == nil and storage.exists(data_path) then
        raw = false
    end
    if not state.has_raw or raw ~= state.raw then
        local data
        if raw == false then
            data = assistant_store.normalize({})
        elseif raw == nil then
            local loaded_raw
            data, loaded_raw = assistant_store.load_with_raw()
            raw = loaded_raw
        else
            data = assistant_store.decode(raw)
            if not data then
                data = assistant_store.normalize({})
            end
        end
        local old_updated = state.data and state.data.weather and state.data.weather.updated_at
        local key = assistant_store.weather_request_key(data)
        local config_changed = state.request_key ~= nil and state.request_key ~= key
        state.request_key = key
        set_snapshot(data, raw, true)
        changed = true
        if config_changed then
            cancel_inflight()
            reset_attempt_timing()
        else
            local weather = data.weather
            if weather.error_code == nil and state.error_code ~= nil and not state.inflight then
                clear_failure()
            end
            if weather.data and weather.updated_at ~= old_updated then
                seed_success_from_age()
            end
        end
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
    local weather = state.data and state.data.weather or {}
    if weather.enabled ~= true or not assistant_store.weather_has_location(state.data) then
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
    local body = assistant_store.weather_request_body(state.data)
    if not body then
        set_failure("invalid_args", "cannot encode weather request", now)
        state.last_attempt_at = now
        return true
    end
    assistant_store.ensure_root()
    local ok, started = pcall(thread.start, resolve_worker_path(), {
        url = state.url,
        body = body,
        path = assistant_store.weather_result_path(),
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
