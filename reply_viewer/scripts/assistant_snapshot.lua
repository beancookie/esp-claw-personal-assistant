-- Personal-assistant snapshot cache and non-blocking refresh scheduler.
--
-- The snapshot endpoint is derived from the configured TTS speech/resolve URL
-- so devices still only need `tts_url`; no third-party service is contacted
-- from the device. `assistant_worker.lua` fetches and validates the bounded
-- JSON document in a short-lived child job and atomically replaces the cache
-- file. This module polls that job, keeps the last good snapshot for offline
-- display and backs off after failures.

local storage = require("storage")
local time = require("time")
local store = require("reply_store")

local M = {}

local CACHE_FILE = "assistant_snapshot.json"
local WORKER_FILE = "assistant_worker.lua"
local DEFAULT_REFRESH_MS = 60000
local REFRESH_MIN_MS, REFRESH_MAX_MS = 10000, 3600000
local RETRY_MIN_MS = 15000
local RETRY_MAX_MS = 300000
local POLL_INTERVAL_MS = 100
local WORKER_TIMEOUT_MS = 10000
local MAX_URL_BYTES = 512
local MAX_CACHE_BYTES = 64 * 1024

local state = {
    url = nil,
    refresh_ms = DEFAULT_REFRESH_MS,
    snapshot = nil,
    loaded = false,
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

local function cache_path()
    return storage.join_path(store.root_dir(), CACHE_FILE)
end

local function derive_snapshot_url(speech_url)
    if type(speech_url) ~= "string" or #speech_url == 0 or #speech_url > MAX_URL_BYTES then
        return nil
    end
    local base = speech_url:match("^(.-)/v1/audio/speech$")
        or speech_url:match("^(.-)/v1/audio/resolve$")
    if type(base) == "string" and base:match("^https?://[^/]+") then
        return base .. "/v1/assistant/snapshot"
    end
    -- Any other speech path still belongs to the same LAN host; use its origin
    -- so the snapshot endpoint is derived from the host without extra config.
    local origin = speech_url:match("^(https?://[^/?#]+)")
    if not origin then
        return nil
    end
    return origin .. "/v1/assistant/snapshot"
end

local function valid_snapshot(decoded)
    if type(decoded) ~= "table" then
        return false
    end
    if decoded.ok ~= true or tonumber(decoded.version) ~= 1 then
        return false
    end
    return type(decoded.weather) == "table"
        and type(decoded.schedule) == "table"
        and type(decoded.todo) == "table"
end

local function load_cache()
    local raw = store.read(cache_path())
    if type(raw) ~= "string" or #raw == 0 or #raw > MAX_CACHE_BYTES then
        return nil
    end
    local json_ok, json = pcall(require, "json")
    if not json_ok or type(json) ~= "table" or type(json.decode) ~= "function" then
        return nil
    end
    local ok, decoded = pcall(json.decode, raw)
    if not ok or not valid_snapshot(decoded) then
        return nil
    end
    return decoded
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
        "reply_viewer", "scripts", WORKER_FILE)
    return state.worker_path
end

local function schedule_retry()
    state.retry_at = time.millis()
    state.retry_wait_ms = state.retry_delay_ms
    state.retry_delay_ms = math.min(state.retry_delay_ms * 2, RETRY_MAX_MS)
end

local function clear_retry()
    state.retry_at = nil
    state.retry_wait_ms = nil
    state.retry_delay_ms = RETRY_MIN_MS
end

local function set_failure(code, message)
    code = tostring(code or "worker_failed")
    message = tostring(message or code)
    local changed = state.error_code ~= code
    state.error_code = code
    state.last_error = message
    schedule_retry()
    if state.reported_error ~= code then
        state.reported_error = code
        print("[reply_viewer] assistant snapshot failed: " .. code .. " " .. message)
    end
    return changed or true
end

local function clear_failure()
    local changed = state.error_code ~= nil or state.last_error ~= nil
    state.error_code = nil
    state.last_error = nil
    state.reported_error = nil
    clear_retry()
    return changed
end

function M.start()
    if not state.loaded then
        state.loaded = true
        state.snapshot = load_cache()
    end
    return state.snapshot
end

function M.set_refresh_ms(ms)
    ms = tonumber(ms) or DEFAULT_REFRESH_MS
    ms = clamp(math.floor(ms + 0.5), REFRESH_MIN_MS, REFRESH_MAX_MS)
    if ms ~= state.refresh_ms then
        state.refresh_ms = ms
        return true
    end
    return false
end

function M.configure(speech_url, resolve_url)
    local url = derive_snapshot_url(speech_url) or derive_snapshot_url(resolve_url)
    if state.url ~= url then
        cancel_inflight()
        state.url = url
        state.polled_at = nil
        state.last_attempt_at = nil
        state.last_success_at = nil
        state.retry_at = nil
        state.retry_wait_ms = nil
        state.retry_delay_ms = RETRY_MIN_MS
        state.error_code = nil
        state.last_error = nil
        state.reported_error = nil
        return true
    end
    return false
end

function M.snapshot()
    return state.snapshot
end

function M.status()
    local status = "empty"
    if not state.url then
        status = "unconfigured"
    elseif state.error_code then
        status = "error"
    elseif state.inflight then
        status = "loading"
    elseif state.snapshot then
        status = "ready"
    end
    return {
        state = status,
        error_code = state.error_code,
        error = state.last_error,
        updated_at = state.snapshot and tonumber(state.snapshot.generated_at) or nil,
        has_snapshot = state.snapshot ~= nil,
    }
end

function M.poll()
    state.loaded = true
    local now = time.millis()
    if state.polled_at and time.elapsed_ms(state.polled_at) < POLL_INTERVAL_MS then
        return false
    end
    state.polled_at = now
    if state.inflight then
        local thread = get_thread()
        if not thread then
            state.inflight = nil
            local changed = set_failure("worker_unavailable", "thread module is unavailable")
            state.last_attempt_at = now
            return changed
        end
        local ok, snapshot = pcall(thread.get, state.inflight.job_id)
        if not ok or type(snapshot) ~= "table" then
            state.inflight = nil
            return set_failure("worker_lost", "assistant snapshot worker did not return a result")
        end
        local status = snapshot.status
        if status == "queued" or status == "running" or status == "stopping" then
            return false
        end
        local inflight = state.inflight
        state.inflight = nil
        local value = snapshot.value
        if status == "done" and type(value) == "table" and value.ok == true then
            local decoded = load_cache()
            if decoded then
                local changed = clear_failure() or state.snapshot == nil
                state.snapshot = decoded
                state.last_success_at = now
                state.last_attempt_at = now
                return true or changed
            end
            return set_failure("invalid_cache", "assistant snapshot cache could not be read")
        end
        local code = type(value) == "table" and value.code or "worker_failed"
        local message = type(value) == "table" and value.message or tostring(status)
        return set_failure(code, message)
    end

    if not state.url then
        if state.last_error then
            return clear_failure()
        end
        return false
    end
    if state.error_code then
        if state.retry_at and time.elapsed_ms(state.retry_at) < (state.retry_wait_ms or RETRY_MIN_MS) then
            return false
        end
    elseif state.last_success_at and time.elapsed_ms(state.last_success_at) < state.refresh_ms then
        return false
    elseif state.last_attempt_at and not state.last_success_at
            and time.elapsed_ms(state.last_attempt_at) < RETRY_MIN_MS then
        return false
    end

    local thread = get_thread()
    if not thread then
        local changed = set_failure("worker_unavailable", "thread module is unavailable")
        state.last_attempt_at = now
        return changed
    end
    storage.mkdir(store.root_dir())
    local args = { url = state.url, path = cache_path() }
    local ok, started = pcall(thread.start, resolve_worker_path(), args, {
        timeout_ms = WORKER_TIMEOUT_MS,
    })
    state.last_attempt_at = now
    if not ok or type(started) ~= "table" or not started.job_id then
        return set_failure("worker_start", "cannot start assistant snapshot worker")
    end
    state.inflight = { job_id = started.job_id, started_at = now }
    return false
end

function M.close()
    cancel_inflight()
end

return M
