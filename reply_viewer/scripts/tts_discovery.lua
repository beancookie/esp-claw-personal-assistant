-- LAN TTS service discovery for the reply viewer.
--
-- Discovery runs in a short-lived child job (`tts_discovery_worker.lua`) so a
-- blocking name lookup never stalls the page loop. The worker first tries an
-- optional firmware UDP broadcast probe, then resolves the mDNS hostname and
-- probes the service port with `net.tcp_probe`. The last successful endpoint
-- is cached as JSON in `<data_dir>/tts_endpoint.json`; loading a stale cache
-- never prevents a fresh lookup on startup or Wi-Fi reconnect. When no
-- endpoint is known, TTS simply stays unavailable until discovery succeeds.

local storage = require("storage")
local time = require("time")

local M = {}

M.DEFAULT_HOST = "esp-claw-tts.local"
M.DEFAULT_PORT = 5000
M.DEFAULT_TIMEOUT_MS = 3000
M.DEFAULT_UDP_PORT = 53535
M.CACHE_FILE = "tts_endpoint.json"
M.WORKER_FILE = "tts_discovery_worker.lua"
M.CACHE_SCHEMA = 1
M.MAX_URL_BYTES = 512
M.RETRY_MIN_MS = 15000
M.RETRY_MAX_MS = 60000
M.MAX_WORKER_TIMEOUT_MS = 15000

local function trim(value)
    return (value:gsub("^%s+", ""):gsub("%s+$", ""))
end

local function error_text(error)
    if type(error) == "table" then
        local code = error.code and (tostring(error.code) .. ": ") or ""
        return code .. tostring(error.message or error)
    end
    return tostring(error)
end

local function valid_url(value)
    if type(value) ~= "string" or #value > M.MAX_URL_BYTES then
        return nil
    end
    if value:find("[%s%c]") or not value:match("^https?://[^/]+") then
        return nil
    end
    return value
end

local function derive_resolve_url(speech_url)
    if type(speech_url) ~= "string" then
        return nil
    end
    local base = speech_url:match("^(.-)/v1/audio/speech$")
    if type(base) ~= "string" or base == "" then
        return nil
    end
    return base .. "/v1/audio/resolve"
end

local function valid_port(value)
    local number = tonumber(value)
    if not number or number ~= math.floor(number) or number < 1 or number > 65535 then
        return nil
    end
    return number
end

local function valid_optional_text(value, max_bytes)
    if type(value) ~= "string" or value == "" or #value > max_bytes or value:find("%c") then
        return nil
    end
    return value
end

local function endpoint_from_table(value)
    if type(value) ~= "table" then
        return nil
    end
    local tts_url = valid_url(value.tts_url)
    if not tts_url then
        return nil
    end
    local resolve_url = valid_url(value.resolve_url) or derive_resolve_url(tts_url)
    return {
        tts_url = tts_url,
        resolve_url = resolve_url,
        source = valid_optional_text(value.source, 32) or "cache",
        host = valid_optional_text(value.host, 253) or M.DEFAULT_HOST,
        ip = valid_optional_text(value.ip, 64),
        port = valid_port(value.port),
        version = valid_optional_text(value.version, 32),
    }
end

local function get_json()
    local ok, json = pcall(require, "json")
    if ok and type(json) == "table" and type(json.encode) == "function"
            and type(json.decode) == "function" then
        return json
    end
    return nil
end

local Controller = {}
Controller.__index = Controller

function M.new(opts)
    opts = type(opts) == "table" and opts or {}
    local data_dir = opts.data_dir or storage.join_path(storage.get_root_dir(), "reply_viewer")
    local worker_path = opts.worker_path
    if type(worker_path) ~= "string" or worker_path == "" then
        local runtime_ok, runtime = pcall(require, "runtime")
        if runtime_ok and type(runtime) == "table" and type(runtime.context) == "function" then
            local ctx_ok, ctx = pcall(runtime.context)
            local script_path = ctx_ok and type(ctx) == "table" and ctx.script_path or nil
            if type(script_path) == "string" then
                local directory = script_path:match("^(.*)[/\\][^/\\]+$")
                if directory then
                    worker_path = storage.join_path(directory, M.WORKER_FILE)
                end
            end
        end
        if type(worker_path) ~= "string" or worker_path == "" then
            worker_path = storage.join_path(storage.get_root_dir(), "apps",
                opts.app_id or "reply_viewer", "scripts", M.WORKER_FILE)
        end
    end
    local self = setmetatable({
        data_dir = data_dir,
        worker_path = worker_path,
        cache_path = storage.join_path(data_dir, M.CACHE_FILE),
        log_prefix = opts.log_prefix or "[reply_viewer]",
        thread_module = nil,
        thread_checked = false,
        worker = nil,
        config = nil,
        last_key = nil,
        discovered = nil,
        last_error = nil,
        retry_at = nil,
        retry_wait_ms = nil,
        retry_attempts = 0,
        warned = {},
        closed = false,
    }, Controller)
    self.discovered = self:_read_cache()
    return self
end

function Controller:_log(message)
    print(self.log_prefix .. " " .. message)
end

function Controller:_log_once(key, message)
    if not self.warned[key] then
        self.warned[key] = true
        self:_log(message)
    end
end

function Controller:_read_cache()
    local file = io.open(self.cache_path, "rb")
    if not file then
        return nil
    end
    local text = file:read("a")
    file:close()
    if type(text) ~= "string" or text == "" then
        return nil
    end
    local json = get_json()
    if not json then
        return nil
    end
    local ok, decoded = pcall(json.decode, text)
    if not ok or type(decoded) ~= "table" then
        return nil
    end
    if decoded.service ~= nil and decoded.service ~= "esp-claw-tts" then
        return nil
    end
    return endpoint_from_table(decoded)
end

function Controller:_write_cache(endpoint)
    local json = get_json()
    if not json then
        self:_log_once("no_json", "tts discovery warning: json module is unavailable; endpoint cache not saved")
        return false
    end
    local record = {
        schema_version = M.CACHE_SCHEMA,
        service = "esp-claw-tts",
        tts_url = endpoint.tts_url,
        resolve_url = endpoint.resolve_url,
        source = endpoint.source,
        host = endpoint.host,
        ip = endpoint.ip,
        port = endpoint.port,
        version = endpoint.version,
        updated_at = os.time(),
    }
    local ok, encoded = pcall(json.encode, record)
    if not ok or type(encoded) ~= "string" then
        self:_log_once("encode", "tts discovery warning: cannot encode endpoint cache")
        return false
    end
    local partial = self.cache_path .. ".part"
    local file = io.open(partial, "wb")
    if not file then
        self:_log_once("write", "tts discovery warning: cannot write endpoint cache")
        return false
    end
    local wrote = file:write(encoded)
    local closed = file:close()
    if not wrote or not closed then
        os.remove(partial)
        self:_log_once("write", "tts discovery warning: cannot write endpoint cache")
        return false
    end
    if not os.rename(partial, self.cache_path) then
        os.remove(self.cache_path)
        if not os.rename(partial, self.cache_path) then
            os.remove(partial)
            self:_log_once("write", "tts discovery warning: cannot write endpoint cache")
            return false
        end
    end
    return true
end

function Controller:_ensure_thread()
    if not self.thread_checked then
        self.thread_checked = true
        local ok, module = pcall(require, "thread")
        if ok and type(module) == "table" and type(module.start) == "function"
                and type(module.get) == "function" and type(module.stop) == "function" then
            self.thread_module = module
        end
    end
    return self.thread_module
end

function Controller:_cancel_worker()
    local worker = self.worker
    self.worker = nil
    if worker and self.thread_module then
        pcall(self.thread_module.stop, worker.job_id)
    end
end

function Controller:_schedule_retry()
    if self.discovered and self.discovered.tts_url then
        self.retry_at = nil
        self.retry_wait_ms = nil
        return
    end
    self.retry_attempts = math.min((self.retry_attempts or 0) + 1, 4)
    local delay = math.min(M.RETRY_MAX_MS, M.RETRY_MIN_MS * (2 ^ (self.retry_attempts - 1)))
    self.retry_at = time.millis()
    self.retry_wait_ms = delay
end

function Controller:_start_worker(reason)
    local config = self.config
    if self.closed or type(config) ~= "table" then
        return false
    end
    if not self:_ensure_thread() then
        self:_log_once("thread", "tts discovery unavailable: thread module is unavailable")
        return false
    end
    local timeout_ms = config.timeout_ms or M.DEFAULT_TIMEOUT_MS
    local worker_timeout = math.min(M.MAX_WORKER_TIMEOUT_MS,
        math.max(5000, timeout_ms * 2 + 2000))
    local started, err = self.thread_module.start(self.worker_path, {
        host = config.host,
        port = config.port,
        timeout_ms = timeout_ms,
        udp_port = config.udp_port,
        reason = reason or "manual",
    }, {timeout_ms = worker_timeout})
    if not started or not started.job_id then
        self.last_error = "cannot start discovery worker: " .. error_text(err)
        self:_log("tts discovery failed: " .. self.last_error)
        self:_schedule_retry()
        return false
    end
    self.worker = {
        job_id = started.job_id,
        key = self.last_key,
        started_at = time.millis(),
    }
    return true
end

function Controller:_fail_worker(message)
    self.last_error = tostring(message)
    self:_log("tts discovery failed: " .. self.last_error)
    self:_schedule_retry()
end

function Controller:endpoint()
    return self.discovered
end

-- Synchronize discovery with resolved TTS settings.
-- `reason` is one of "startup", "wifi", "config", "poll" or "manual".
function Controller:sync(settings, reason)
    if self.closed then
        return false
    end
    local discovery = type(settings) == "table" and settings.discovery or nil
    if type(settings) ~= "table" or settings.enabled == false
            or settings.url_source == "config"
            or type(discovery) ~= "table" or discovery.enabled == false then
        self.config = nil
        self.last_key = nil
        self.retry_at = nil
        self.retry_wait_ms = nil
        self:_cancel_worker()
        return false
    end
    local host = type(discovery.host) == "string" and discovery.host or M.DEFAULT_HOST
    local port = valid_port(discovery.port) or M.DEFAULT_PORT
    local timeout_ms = tonumber(discovery.timeout_ms) or M.DEFAULT_TIMEOUT_MS
    if timeout_ms < 100 or timeout_ms > 10000 or timeout_ms ~= math.floor(timeout_ms) then
        timeout_ms = M.DEFAULT_TIMEOUT_MS
    end
    local udp_port = valid_port(discovery.udp_port) or M.DEFAULT_UDP_PORT
    local config = {
        host = host,
        port = port,
        timeout_ms = timeout_ms,
        udp_port = udp_port,
    }
    local key = string.format("%s|%d|%d|%d", host, port, timeout_ms, udp_port)
    local config_changed = self.last_key ~= key
    self.config = config
    self.last_key = key
    local force = reason == "startup" or reason == "wifi" or reason == "manual"
    if force then
        self.retry_at = nil
        self.retry_wait_ms = nil
        self.retry_attempts = 0
    end
    if self.worker then
        if not config_changed and not force then
            return false
        end
        self:_cancel_worker()
    end
    if config_changed or force then
        return self:_start_worker(reason or "config")
    end
    if not self.discovered and not self.retry_at then
        return self:_start_worker(reason or "config")
    end
    return false
end

function Controller:poll()
    if self.closed then
        return false
    end
    local worker = self.worker
    if not worker then
        if self.config and not self.discovered and self.retry_at and self.retry_wait_ms
                and time.elapsed_ms(self.retry_at) >= self.retry_wait_ms then
            self.retry_at = nil
            self.retry_wait_ms = nil
            self:_start_worker("retry")
        end
        return false
    end
    if not self.thread_module then
        self.worker = nil
        return false
    end
    local snapshot, err = self.thread_module.get(worker.job_id)
    if not snapshot then
        self.worker = nil
        pcall(self.thread_module.stop, worker.job_id)
        self:_fail_worker("worker lost: " .. error_text(err))
        return false
    end
    local status = snapshot.status
    if status == "queued" or status == "running" or status == "stopping" then
        return false
    end
    self.worker = nil
    if status ~= "done" then
        local detail
        if snapshot.error ~= nil then
            detail = error_text(snapshot.error)
        elseif type(snapshot.value) == "table" then
            detail = tostring(snapshot.value.message or snapshot.value.code or "discovery failed")
        elseif snapshot.value ~= nil then
            detail = tostring(snapshot.value)
        else
            detail = "discovery failed"
        end
        self:_fail_worker(tostring(status) .. ": " .. detail)
        return false
    end
    local value = snapshot.value
    if type(value) ~= "table" or value.ok ~= true then
        local reason
        if type(value) == "table" then
            reason = tostring(value.message or value.code or "discovery failed")
            if value.udp_error then
                reason = reason .. " (udp: " .. tostring(value.udp_error) .. ")"
            end
        else
            reason = "invalid worker result"
        end
        self:_fail_worker(reason)
        return false
    end
    local endpoint = endpoint_from_table(value)
    if not endpoint then
        self:_fail_worker("invalid discovery result")
        return false
    end
    self.retry_at = nil
    self.retry_wait_ms = nil
    self.retry_attempts = 0
    self.last_error = nil
    local previous = self.discovered
    local changed = not previous or previous.tts_url ~= endpoint.tts_url
        or previous.resolve_url ~= endpoint.resolve_url
    self.discovered = endpoint
    self:_write_cache(endpoint)
    self:_log(string.format("tts discovery endpoint %s source=%s",
        tostring(endpoint.tts_url), tostring(endpoint.source or "?")))
    return changed
end

function Controller:close()
    if self.closed then
        return
    end
    self.closed = true
    self.config = nil
    self:_cancel_worker()
end

Controller.__close = Controller.close

return M
