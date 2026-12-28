-- Device-side log collector for the reply viewer.
--
-- Wraps the Lua global `print` so page/TTS log lines still reach the local
-- console job log while also being kept in a small bounded memory queue. The
-- queue is uploaded in batches to the LAN TTS service (`POST /v1/device/logs`)
-- from a short-lived child job, so a slow or offline server never blocks page
-- rendering or audio playback. Failed batches are retried with backoff while
-- newer lines simply replace the oldest queued lines.

local storage = require("storage")
local time = require("time")

local M = {}

local MAX_PENDING_LINES = 200
local MAX_PENDING_BYTES = 24 * 1024
local MAX_LINE_BYTES = 1500
local BATCH_MAX_LINES = 40
local BATCH_MAX_BYTES = 8 * 1024
local FLUSH_INTERVAL_MS = 5000
local RETRY_MIN_MS = 5000
local RETRY_MAX_MS = 60000
local POLL_INTERVAL_MS = 500
local WORKER_TIMEOUT_MS = 9000
local WORKER_FILE = "device_log_worker.lua"
local MAX_URL_BYTES = 512
local MAX_DEVICE_BYTES = 64

local ERROR_WORDS = { "error", "panic", "failed", "failure", "fatal" }
local WARN_WORDS = {
    "warn", "retry", "unavailable", "cannot", "invalid", "ignoring",
    "offline", "disabled", "timeout", "busy",
}

local state = {
    installed = false,
    closed = false,
    source = "reply_viewer",
    device = nil,
    url = nil,
    worker_path = nil,
    original_print = nil,
    thread = nil,
    thread_checked = false,
    pending = {},
    pending_bytes = 0,
    inflight = nil,
    last_flush_at = nil,
    retry_at = nil,
    retry_wait_ms = nil,
    retry_delay_ms = RETRY_MIN_MS,
    poll_at = nil,
}

local function utf8_prefix(text, limit)
    local index, bytes = 1, 0
    while index <= #text do
        local lead = text:byte(index)
        local size = 1
        if lead >= 0xF0 then
            size = 4
        elseif lead >= 0xE0 then
            size = 3
        elseif lead >= 0xC0 then
            size = 2
        end
        if bytes + size > limit then
            break
        end
        bytes = bytes + size
        index = index + size
    end
    return text:sub(1, index - 1)
end

local function classify(line)
    local lower = line:lower()
    for _, word in ipairs(ERROR_WORDS) do
        if lower:find(word, 1, true) then
            return "ERROR"
        end
    end
    for _, word in ipairs(WARN_WORDS) do
        if lower:find(word, 1, true) then
            return "WARN"
        end
    end
    return "INFO"
end

local function entry_size(entry)
    return #entry.message + 24
end

local function enqueue(level, message)
    local entry = { level = level, message = message }
    entry._bytes = entry_size(entry)
    state.pending[#state.pending + 1] = entry
    state.pending_bytes = state.pending_bytes + entry._bytes
    while #state.pending > MAX_PENDING_LINES do
        local dropped = table.remove(state.pending, 1)
        state.pending_bytes = math.max(0, state.pending_bytes - dropped._bytes)
    end
    while state.pending_bytes > MAX_PENDING_BYTES and #state.pending > 1 do
        local dropped = table.remove(state.pending, 1)
        state.pending_bytes = math.max(0, state.pending_bytes - dropped._bytes)
    end
end

local function queue_message(text)
    text = tostring(text):gsub("\r\n", "\n"):gsub("\r", "\n")
    for raw_line in (text .. "\n"):gmatch("(.-)\n") do
        local line = raw_line:gsub("[%c]", " "):gsub("^%s+", ""):gsub("%s+$", "")
        if line ~= "" then
            if #line > MAX_LINE_BYTES then
                line = utf8_prefix(line, MAX_LINE_BYTES - 3) .. "..."
            end
            enqueue(classify(line), line)
        end
    end
end

local function restore_front(entries)
    local combined = {}
    for _, entry in ipairs(entries) do
        combined[#combined + 1] = entry
    end
    for _, entry in ipairs(state.pending) do
        combined[#combined + 1] = entry
    end
    state.pending = combined
    state.pending_bytes = 0
    for _, entry in ipairs(combined) do
        state.pending_bytes = state.pending_bytes + entry._bytes
    end
    while #state.pending > MAX_PENDING_LINES do
        local dropped = table.remove(state.pending, 1)
        state.pending_bytes = math.max(0, state.pending_bytes - dropped._bytes)
    end
    while state.pending_bytes > MAX_PENDING_BYTES and #state.pending > 1 do
        local dropped = table.remove(state.pending, 1)
        state.pending_bytes = math.max(0, state.pending_bytes - dropped._bytes)
    end
end

local function take_batch()
    local batch = {}
    local bytes = 0
    while #state.pending > 0 and #batch < BATCH_MAX_LINES do
        local entry = state.pending[1]
        if #batch > 0 and bytes + entry._bytes > BATCH_MAX_BYTES then
            break
        end
        table.remove(state.pending, 1)
        state.pending_bytes = math.max(0, state.pending_bytes - entry._bytes)
        batch[#batch + 1] = entry
        bytes = bytes + entry._bytes
    end
    return batch
end

local function wire_entries(batch)
    local entries = {}
    for index, entry in ipairs(batch) do
        entries[index] = { level = entry.level, message = entry.message }
    end
    return entries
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

local function capture_print(...)
    local count = select("#", ...)
    local parts = {}
    for index = 1, count do
        local value = select(index, ...)
        if type(value) == "string" then
            parts[index] = value
        else
            local ok, text = pcall(tostring, value)
            parts[index] = ok and text or type(value)
        end
    end
    local line = table.concat(parts, "\t")
    if line ~= "" then
        pcall(queue_message, line)
    end
    return state.original_print(...)
end

local function derive_log_url(speech_url)
    if type(speech_url) ~= "string" or #speech_url > MAX_URL_BYTES then
        return nil
    end
    local base = speech_url:match("^(.-)/v1/audio/speech$")
        or speech_url:match("^(.-)/v1/audio/resolve$")
    if type(base) ~= "string" or not base:match("^https?://") then
        return nil
    end
    return base .. "/v1/device/logs"
end

-- Wrap the global print once. Existing local references to print in modules
-- loaded earlier are not captured, so main.lua installs this before requiring
-- the TTS controller and other reply viewer scripts.
function M.install(opts)
    if state.installed then
        return true
    end
    opts = type(opts) == "table" and opts or {}
    local original = rawget(_G, "print")
    if type(original) ~= "function" then
        return false
    end
    local source = type(opts.source) == "string" and opts.source or "reply_viewer"
    state.source = source:sub(1, 64)
    if type(opts.device) == "string" then
        local device = opts.device:gsub("[%c%[%]]", " "):gsub("^%s+", ""):gsub("%s+$", "")
        if device ~= "" and #device <= MAX_DEVICE_BYTES then
            state.device = device
        end
    end
    state.original_print = original
    state.installed = true
    state.closed = false
    _G.print = capture_print
    return true
end

-- Point uploads at the device's configured TTS speech/resolve URL. The log
-- endpoint is derived from the same allowed host so no extra configuration is
-- required. Invalid or unrelated URLs simply leave uploads untouched.
function M.configure(speech_url)
    local url = derive_log_url(speech_url)
    if not url then
        return false
    end
    if state.url ~= url then
        state.url = url
        clear_retry()
        state.last_flush_at = nil
    end
    return true
end

function M.poll()
    if not state.installed or state.closed then
        return false
    end
    local now = time.millis()
    if state.poll_at ~= nil and time.elapsed_ms(state.poll_at) < POLL_INTERVAL_MS then
        return false
    end
    state.poll_at = now
    local thread = get_thread()
    if not thread then
        return false
    end
    if state.inflight then
        local ok, snapshot = pcall(thread.get, state.inflight.job_id)
        if not ok or type(snapshot) ~= "table" then
            local inflight = state.inflight
            state.inflight = nil
            restore_front(inflight.entries)
            schedule_retry()
            return false
        end
        local status = snapshot.status
        if status == "queued" or status == "running" or status == "stopping" then
            return false
        end
        local inflight = state.inflight
        state.inflight = nil
        local value = snapshot.value
        local success = status == "done" and type(value) == "table" and value.ok == true
        if success then
            clear_retry()
            state.last_flush_at = time.millis()
        else
            restore_front(inflight.entries)
            schedule_retry()
        end
        return success
    end
    if not state.url or #state.pending == 0 then
        return false
    end
    if state.retry_at and time.elapsed_ms(state.retry_at) < (state.retry_wait_ms or RETRY_MIN_MS) then
        return false
    end
    local due = state.last_flush_at == nil
        or time.elapsed_ms(state.last_flush_at) >= FLUSH_INTERVAL_MS
    if not due and #state.pending < BATCH_MAX_LINES and state.pending_bytes < BATCH_MAX_BYTES then
        return false
    end
    local batch = take_batch()
    if #batch == 0 then
        return false
    end
    local args = { url = state.url, entries = wire_entries(batch) }
    if state.device then
        args.device = state.device
    end
    local ok, started = pcall(thread.start, resolve_worker_path(), args, {
        timeout_ms = WORKER_TIMEOUT_MS,
    })
    if not ok or type(started) ~= "table" or not started.job_id then
        restore_front(batch)
        schedule_retry()
        return false
    end
    state.inflight = { job_id = started.job_id, entries = batch }
    return true
end

-- Best-effort synchronous final upload used when the page is exiting. Keep the
-- caller-provided budget short so a stopped page does not hang on a dead server.
function M.flush(timeout_ms)
    if not state.installed or not state.url or #state.pending == 0 then
        return false
    end
    local thread = get_thread()
    if not thread or type(thread.run) ~= "function" then
        return false
    end
    local batch = take_batch()
    if #batch == 0 then
        return false
    end
    local args = { url = state.url, entries = wire_entries(batch) }
    if state.device then
        args.device = state.device
    end
    local timeout = tonumber(timeout_ms) or 1500
    timeout = math.max(500, math.min(3000, math.floor(timeout)))
    local ok, value = pcall(thread.run, resolve_worker_path(), args, {
        timeout_ms = timeout,
    })
    if ok and type(value) == "table" and value.ok == true then
        clear_retry()
        state.last_flush_at = time.millis()
        return true
    end
    restore_front(batch)
    return false
end

function M.close()
    if not state.installed then
        return false
    end
    local flushed = false
    if not state.inflight then
        flushed = M.flush(1500)
    end
    state.closed = true
    return flushed
end

return M
