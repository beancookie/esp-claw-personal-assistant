-- Coding monitor refresh scheduler for personal-assistant.
--
-- Derives the Hub endpoint (`/v1/coding/status`) from the configured TTS
-- route, polls it with a short-lived child worker while the Dev page is
-- visible, normalizes the bounded JSON snapshot and keeps it in memory only.
-- Nothing is written to assistant.json or any other file.

local time = require("time")
local common = require("core.common")
local paths = require("core.paths")
local weather_data = require("assistant.weather_data")

local M = {}

M.CODING_ENDPOINT_PATH = "/v1/coding/status"
M.REFRESH_MS = 2500
M.RETRY_MIN_MS, M.RETRY_MAX_MS = 2000, 15000
M.WORKER_TIMEOUT_MS = 5000
M.MAX_RESULT_BYTES = 32 * 1024

local state = {
    url = nil,
    active = false,
    snapshot = nil,
    signature = nil,
    has_snapshot = false,
    progress = nil,
    progress_alert = false,
    inflight = nil,
    worker_path = nil,
    thread = nil,
    thread_checked = false,
    next_at = nil,
    next_wait_ms = nil,
    retry_delay_ms = M.RETRY_MIN_MS,
    last_success_at = nil,
    age_bucket = nil,
    error_code = nil,
    error_message = nil,
}

local function text(value, limit)
    return common.utf8_prefix_chars(common.single_line(type(value) == "string" and value or ""),
        limit or 80)
end

local function int(value)
    local number = common.integer_value(value)
    if number and number >= 0 then
        return number
    end
    return 0
end

local function one_of(value, allowed, default)
    if type(value) == "string" then
        for _, item in ipairs(allowed) do
            if item == value then
                return value
            end
        end
    end
    return default
end

local MONITOR_STATES = {
    "connected", "disabled", "disconnected", "stale", "starting", "error",
}
local SESSION_STATES = {
    "running", "idle", "waiting_permission", "error", "no_activity",
}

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

local function resolve_worker_path()
    if state.worker_path then
        return state.worker_path
    end
    state.worker_path = paths.script_path("assistant", "coding_worker.lua")
    return state.worker_path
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

local function normalize(raw)
    if type(raw) ~= "table" or raw.status ~= "ok" then
        return nil
    end
    local monitor = raw.monitor
    if type(monitor) ~= "table" then
        return nil
    end
    local project = type(raw.project) == "table" and raw.project or {}
    local session = type(raw.session) == "table" and raw.session or {}
    local permission = type(raw.permission) == "table" and raw.permission or {}

    local files = {}
    if type(project.files) == "table" then
        for _, item in ipairs(project.files) do
            if #files >= 6 then
                break
            end
            if type(item) == "table" then
                local file = text(item.file, 100)
                if file ~= "" then
                    files[#files + 1] = {
                        file = file,
                        additions = int(item.additions),
                        deletions = int(item.deletions),
                        status = text(item.status, 16),
                    }
                end
            end
        end
    end
    local resources = {}
    if type(permission.resources) == "table" then
        for _, item in ipairs(permission.resources) do
            if #resources >= 3 then
                break
            end
            local value = text(item, 80)
            if value ~= "" then
                resources[#resources + 1] = value
            end
        end
    end
    local tools = {}
    if type(session.tools) == "table" then
        for _, item in ipairs(session.tools) do
            if #tools >= 4 then
                break
            end
            if type(item) == "table" then
                tools[#tools + 1] = {
                    name = text(item.name, 24),
                    status = text(item.status, 16),
                    target = text(item.target, 80),
                }
            end
        end
    end

    local snap = {
        enabled = raw.enabled == true,
        monitor = {
            state = one_of(monitor.state, MONITOR_STATES, "disconnected"),
            stale = monitor.stale == true,
            connected = monitor.connected == true,
            updated_at_ms = int(monitor.updated_at_ms),
            age_ms = int(monitor.age_ms),
            last_error = text(monitor.last_error, 120),
            opencode_version = text(monitor.opencode_version, 24),
        },
        project = {
            name = text(project.name, 48),
            branch = text(project.branch, 48),
            changed_files = int(project.changed_files),
            additions = int(project.additions),
            deletions = int(project.deletions),
            files = files,
        },
        session = {
            status = one_of(session.status, SESSION_STATES, "no_activity"),
            status_label = text(session.status_label, 24),
            title = text(session.title, 60),
            agent = text(session.agent, 24),
            model = text(session.model, 40),
            progress = text(session.progress, 140),
            user_input = text(session.user_input, 140),
            current_tool = text(session.current_tool, 24),
            current_tool_status = text(session.current_tool_status, 16),
            current_file = text(session.current_file, 80),
            updated_at_ms = int(session.updated_at_ms),
            tools = tools,
        },
        permission = {
            pending = permission.pending == true,
            count = int(permission.count),
            action = text(permission.action, 32),
            resources = resources,
            message = text(permission.message, 80),
        },
    }
    local signature = table.concat({
        tostring(snap.enabled),
        snap.monitor.state,
        tostring(snap.monitor.stale),
        tostring(snap.monitor.updated_at_ms),
        snap.monitor.last_error,
        snap.project.name,
        snap.project.branch,
        tostring(snap.project.changed_files),
        tostring(snap.project.additions),
        tostring(snap.project.deletions),
        snap.session.status,
        snap.session.title,
        snap.session.agent,
        snap.session.model,
        snap.session.progress,
        snap.session.user_input,
        snap.session.current_tool,
        snap.session.current_tool_status,
        snap.session.current_file,
        snap.permission.pending and "1" or "0",
        tostring(snap.permission.count),
        snap.permission.action,
        table.concat(snap.permission.resources, ","),
        snap.permission.message,
    }, "|")
    return snap, signature
end

local function current_age_ms()
    local snap = state.snapshot
    if not snap then
        return nil
    end
    local age = snap.monitor.age_ms or 0
    if state.last_success_at then
        local elapsed = time.elapsed_ms(state.last_success_at)
        if elapsed and elapsed > 0 then
            age = age + elapsed
        end
    end
    return age
end

local function age_bucket(age)
    if not age then
        return nil
    end
    return math.floor(age / 5000)
end

local function set_failure(code, message, now)
    code = common.safe_token(code, "request_failed", 48) or "request_failed"
    message = text(message or code, 120)
    if message == "" then
        message = code
    end
    local bucket = age_bucket(current_age_ms())
    local changed = state.error_code ~= code or state.error_message ~= message
        or state.age_bucket ~= bucket
    state.error_code = code
    state.error_message = message
    state.age_bucket = bucket
    state.next_at = now
    state.next_wait_ms = state.retry_delay_ms
    state.retry_delay_ms = math.min(state.retry_delay_ms * 2, M.RETRY_MAX_MS)
    return changed
end

local function clear_failure()
    local changed = state.error_code ~= nil or state.error_message ~= nil
    state.error_code = nil
    state.error_message = nil
    return changed
end

local function reset_schedule()
    state.next_at = nil
    state.next_wait_ms = nil
    state.retry_delay_ms = M.RETRY_MIN_MS
    state.last_success_at = nil
    state.age_bucket = nil
end

function M.configure(speech_url, resolve_url)
    local url = weather_data.derive_endpoint_url(speech_url, M.CODING_ENDPOINT_PATH)
        or weather_data.derive_endpoint_url(resolve_url, M.CODING_ENDPOINT_PATH)
    if state.url ~= url then
        cancel_inflight()
        state.url = url
        state.snapshot = nil
        state.signature = nil
        state.has_snapshot = false
        state.progress = nil
        state.progress_alert = false
        clear_failure()
        reset_schedule()
        return true
    end
    return false
end

function M.set_active(active)
    active = active == true
    if state.active ~= active then
        state.active = active
        if not active then
            cancel_inflight()
        end
        state.next_at = nil
        state.next_wait_ms = nil
        return true
    end
    return false
end

function M.is_active()
    return state.active
end

function M.snapshot()
    return state.snapshot
end

function M.age_ms()
    return current_age_ms()
end

function M.status()
    local status = "empty"
    if not state.url then
        status = "unconfigured"
    elseif state.error_code then
        status = "error"
    elseif state.inflight and not state.has_snapshot then
        status = "loading"
    elseif state.has_snapshot then
        status = "ready"
    elseif state.active then
        status = "loading"
    end
    return {
        state = status,
        error_code = state.error_code,
        error = state.error_message,
        updated_at_ms = state.snapshot and state.snapshot.monitor.updated_at_ms or nil,
        has_snapshot = state.has_snapshot,
    }
end

function M.poll()
    if not state.active then
        return false
    end
    local now = time.millis()
    local thread = get_thread()
    if state.inflight then
        if not thread then
            state.inflight = nil
            return set_failure("worker_unavailable", "thread module is unavailable", now)
        end
        local ok, job = pcall(thread.get, state.inflight.job_id)
        if not ok or type(job) ~= "table" then
            state.inflight = nil
            return set_failure("worker_lost", "coding status worker did not return a result", now)
        end
        local job_status = job.status
        if job_status == "queued" or job_status == "running" or job_status == "stopping" then
            local inflight = state.inflight
            if inflight.started_at
                    and time.elapsed_ms(inflight.started_at) > inflight.timeout_ms + 800 then
                state.inflight = nil
                if thread and type(thread.stop) == "function" then
                    pcall(thread.stop, inflight.job_id)
                end
                return set_failure("timeout", "coding status request timed out", now)
            end
            return false
        end
        state.inflight = nil
        local value = job.value
        if job_status == "done" and type(value) == "table" and value.ok == true then
            local body = type(value.body) == "string" and value.body or ""
            local codec = common.json_module()
            if not codec then
                return set_failure("no_json", "json module is unavailable", now)
            end
            if #body == 0 or #body > M.MAX_RESULT_BYTES then
                return set_failure("invalid_response", "coding status payload is invalid", now)
            end
            local decoded_ok, decoded = pcall(codec.decode, body)
            if not decoded_ok then
                return set_failure("invalid_response", "coding status payload is invalid", now)
            end
            local snap, signature = normalize(decoded)
            if not snap then
                return set_failure("invalid_response", "coding status payload is invalid", now)
            end
            local bucket = age_bucket(snap.monitor.age_ms)
            local changed = not state.has_snapshot or state.signature ~= signature
                or state.error_code ~= nil or state.age_bucket ~= bucket
            local progress = snap.session.progress or ""
            if state.has_snapshot and progress ~= ""
                    and progress ~= state.progress then
                state.progress_alert = true
            end
            state.progress = progress
            state.snapshot = snap
            state.signature = signature
            state.has_snapshot = true
            state.last_success_at = now
            state.age_bucket = bucket
            state.next_at = now
            state.next_wait_ms = M.REFRESH_MS
            state.retry_delay_ms = M.RETRY_MIN_MS
            clear_failure()
            return changed
        end
        local code = type(value) == "table" and value.code or "worker_failed"
        local message = type(value) == "table" and value.message or tostring(job_status)
        return set_failure(code, message, now)
    end

    if not state.url then
        return clear_failure()
    end
    if state.next_at and state.next_wait_ms
            and time.elapsed_ms(state.next_at) < state.next_wait_ms then
        return false
    end
    if not thread then
        return set_failure("worker_unavailable", "thread module is unavailable", now)
    end
    local ok, started = pcall(thread.start, resolve_worker_path(), {
        url = state.url,
    }, {
        timeout_ms = M.WORKER_TIMEOUT_MS,
    })
    if not ok or type(started) ~= "table" or not started.job_id then
        return set_failure("worker_start", "cannot start coding status worker", now)
    end
    state.next_at = nil
    state.next_wait_ms = nil
    state.inflight = {
        job_id = started.job_id,
        started_at = now,
        timeout_ms = M.WORKER_TIMEOUT_MS,
    }
    return false
end

function M.take_progress_alert()
    local pending = state.progress_alert == true
    state.progress_alert = false
    return pending
end

function M.close()
    state.active = false
    state.progress_alert = false
    cancel_inflight()
end

return M
