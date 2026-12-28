-- Child job: locate the LAN TTS service without any hardcoded deployment
-- address. Tries an optional firmware UDP probe first, then resolves the mDNS
-- hostname and verifies the TTS port with `net.tcp_probe`. Returns the
-- discovered speech/resolve URLs or a structured failure; the parent caches
-- successful results and falls back to TTS unavailable on failure.

local net_ok, net = pcall(require, "net")
if not net_ok or type(net) ~= "table" then
    net = nil
end

local SERVICE_NAME = "esp-claw-tts"
local ANNOUNCE_TYPE = "esp-claw-tts/announce"
local PROTOCOL_VERSION = 1
local DEFAULT_HOST = "esp-claw-tts.local"
local DEFAULT_PORT = 5000
local DEFAULT_TIMEOUT_MS = 3000
local DEFAULT_UDP_PORT = 53535
local MAX_URL_BYTES = 512
local MIN_TIMEOUT_MS, MAX_TIMEOUT_MS = 100, 10000

local function fail(code, message)
    return { ok = false, code = code, message = message }
end

local function trim(value)
    return (value:gsub("^%s+", ""):gsub("%s+$", ""))
end

local function valid_host(value)
    if type(value) ~= "string" then
        return nil
    end
    value = trim(value)
    if value == "" or #value > 253 or value:find("[%s/\\%c]") then
        return nil
    end
    if value:find("://", 1, true) or value:find("[?#]") then
        return nil
    end
    return value
end

local function valid_port(value, default)
    if value == nil then
        return default
    end
    local number = tonumber(value)
    if not number or number ~= math.floor(number) or number < 1 or number > 65535 then
        return nil
    end
    return number
end

local function valid_timeout(value)
    if value == nil then
        return DEFAULT_TIMEOUT_MS
    end
    local number = tonumber(value)
    if not number or number ~= math.floor(number)
            or number < MIN_TIMEOUT_MS or number > MAX_TIMEOUT_MS then
        return nil
    end
    return number
end

local function valid_url(value)
    if type(value) ~= "string" or #value > MAX_URL_BYTES then
        return nil
    end
    if value:find("[%s%c]") or not value:match("^https?://[^/]+") then
        return nil
    end
    return value
end

local function derive_resolve_url(speech_url)
    local base = type(speech_url) == "string"
        and speech_url:match("^(.-)/v1/audio/speech$") or nil
    if type(base) ~= "string" or base == "" then
        return nil
    end
    return base .. "/v1/audio/resolve"
end

local function endpoint_from_announce(raw)
    local value = raw
    if type(value) == "string" then
        local json_ok, json = pcall(require, "json")
        if not json_ok or type(json) ~= "table" or type(json.decode) ~= "function" then
            return nil, "json module is unavailable"
        end
        local ok, decoded = pcall(json.decode, value)
        if not ok or type(decoded) ~= "table" then
            return nil, "invalid discovery response JSON"
        end
        value = decoded
    end
    if type(value) ~= "table" then
        return nil, "invalid discovery response"
    end
    if value.service ~= SERVICE_NAME then
        return nil, "unexpected discovery service"
    end
    if value.type ~= nil and value.type ~= ANNOUNCE_TYPE then
        return nil, "unexpected discovery response type"
    end
    if value.protocol ~= nil and tonumber(value.protocol) ~= PROTOCOL_VERSION then
        return nil, "unsupported discovery protocol"
    end
    local tts_url = valid_url(value.tts_url)
    if not tts_url then
        return nil, "discovery response has no valid tts_url"
    end
    local resolve_url = valid_url(value.resolve_url) or derive_resolve_url(tts_url)
    return {
        ok = true,
        tts_url = tts_url,
        resolve_url = resolve_url,
        source = "udp",
        host = type(value.host) == "string" and value.host or DEFAULT_HOST,
        ip = type(value.host) == "string" and value.host or nil,
        port = valid_port(value.port, nil),
        version = type(value.version) == "string" and value.version or nil,
        protocol = PROTOCOL_VERSION,
    }
end

local function probe_udp(options)
    if not net or type(net.udp_probe) ~= "function" then
        return nil, "unavailable"
    end
    local ok, response, err = pcall(net.udp_probe, {
        service = SERVICE_NAME,
        protocol = PROTOCOL_VERSION,
        type = "esp-claw-tts/discover",
        port = options.udp_port,
        timeout_ms = options.timeout_ms,
    })
    if not ok then
        return nil, tostring(response)
    end
    if response == nil then
        if type(err) == "table" then
            return nil, tostring(err.code or err.message or "no response")
        end
        return nil, tostring(err or "no response")
    end
    local endpoint, reason = endpoint_from_announce(response)
    if not endpoint then
        return nil, reason
    end
    return endpoint
end

local function resolve_host(host)
    if type(net.resolve) ~= "function" then
        return nil, "resolve_unavailable"
    end
    local ok, addresses, err = pcall(net.resolve, host, {family = "any"})
    if not ok then
        ok, addresses, err = pcall(net.resolve, host)
    end
    if not ok then
        return nil, tostring(addresses)
    end
    if type(addresses) ~= "table" or #addresses == 0 then
        if type(err) == "table" then
            return nil, tostring(err.code or err.message or "resolve failed")
        end
        return nil, tostring(err or "resolve failed")
    end
    return addresses
end

local function pick_address(addresses)
    for _, address in ipairs(addresses) do
        if type(address) == "string" and address ~= ""
                and not address:find(":", 1, true) and not address:find("%", 1, true) then
            return address
        end
    end
    for _, address in ipairs(addresses) do
        if type(address) == "string" and address ~= ""
                and not address:find("%", 1, true) then
            return address
        end
    end
    return nil
end

local function probe_host(options)
    if not net then
        return fail("net_unavailable", "net module is unavailable")
    end
    if type(net.resolve) ~= "function" or type(net.tcp_probe) ~= "function" then
        return fail("probe_unavailable", "net.resolve or net.tcp_probe is unavailable")
    end
    local addresses, resolve_error = resolve_host(options.host)
    if not addresses then
        return fail("resolve_failed",
            "cannot resolve " .. options.host .. ": " .. tostring(resolve_error))
    end
    local address = pick_address(addresses)
    if not address then
        return fail("resolve_failed", "no usable address for " .. options.host)
    end
    local ok, probe, probe_err = pcall(net.tcp_probe, address, options.port,
        {timeout_ms = options.timeout_ms, family = "any"})
    if not ok then
        ok, probe, probe_err = pcall(net.tcp_probe, address, options.port)
    end
    if not ok then
        return fail("probe_failed", tostring(probe))
    end
    if type(probe) ~= "table" then
        local detail
        if type(probe_err) == "table" then
            detail = tostring(probe_err.code or probe_err.message or "tcp probe failed")
        else
            detail = tostring(probe_err or "tcp probe failed")
        end
        return fail("unreachable", "tcp probe failed for " .. address .. ":"
            .. options.port .. ": " .. detail)
    end
    local resolved = type(probe.address) == "string" and probe.address ~= ""
        and probe.address or address
    if resolved:find("[%s/\\%%]") then
        return fail("resolve_failed", "invalid probe address")
    end
    local host_part = resolved
    if resolved:find(":", 1, true) then
        host_part = "[" .. resolved .. "]"
    end
    local base = "http://" .. host_part .. ":" .. options.port
    return {
        ok = true,
        tts_url = base .. "/v1/audio/speech",
        resolve_url = base .. "/v1/audio/resolve",
        source = "mdns",
        host = options.host,
        ip = resolved,
        port = options.port,
        time_ms = tonumber(probe.time_ms) or nil,
    }
end

local function run(options)
    options = type(options) == "table" and options or {}
    local host = valid_host(options.host == nil and DEFAULT_HOST or options.host)
    local port = valid_port(options.port, DEFAULT_PORT)
    local timeout_ms = valid_timeout(options.timeout_ms)
    local udp_port = valid_port(options.udp_port, DEFAULT_UDP_PORT)
    if not host or not port or not timeout_ms or not udp_port then
        return fail("invalid_args", "invalid discovery parameters")
    end
    local settings = {
        host = host,
        port = port,
        timeout_ms = timeout_ms,
        udp_port = udp_port,
    }
    local udp_error = nil
    if type(net) == "table" and type(net.udp_probe) == "function" then
        local endpoint, reason = probe_udp(settings)
        if endpoint then
            return endpoint
        end
        udp_error = reason
    end
    local result = probe_host(settings)
    if result.ok ~= true and udp_error then
        result.udp_error = udp_error
    end
    return result
end

local ok, value = xpcall(run, debug.traceback, args)
if not ok then
    error(value, 0)
end
return value
