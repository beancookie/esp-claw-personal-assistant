-- Weather section model for personal-assistant.
--
-- Owns the `weather` part of the shared assistant.json file: validation,
-- normalization, legacy migration, request shaping and snapshot shaping.
-- File I/O and the outer state envelope live in assistant/store.lua.

local common = require("core.common")

local M = {}

M.WEATHER_RESULT_FILE = "assistant_weather.json"
M.WEATHER_ENDPOINT_PATH = "/v1/assistant/weather"
M.MAX_WEATHER_RESULT_BYTES = 64 * 1024
M.MAX_LOCATION_CHARS = 80
M.DEFAULT_REFRESH_MINUTES = 15
M.REFRESH_MIN_MINUTES, M.REFRESH_MAX_MINUTES = 5, 360

local function normalize_data(raw)
    if type(raw) ~= "table" then
        return nil
    end
    local temperature = common.finite_number(raw.temperature)
    if not temperature then
        return nil
    end
    local data = {
        location = common.utf8_prefix_chars(common.single_line(raw.location or ""), 120),
        temperature = common.round1(temperature),
        condition = common.utf8_prefix_chars(common.single_line(raw.condition or ""), 64),
        condition_en = common.utf8_prefix_chars(common.single_line(raw.condition_en or ""), 64),
        icon = common.utf8_prefix_chars(common.safe_token(raw.icon, "", 32), 32),
        unit = raw.unit == "fahrenheit" and "fahrenheit" or "celsius",
    }
    if data.location == "" then
        data.location = "?"
    end
    local apparent = common.finite_number(raw.apparent_temperature)
    if apparent then data.apparent_temperature = common.round1(apparent) end
    local humidity = common.finite_number(raw.humidity)
    if humidity then data.humidity = common.round1(humidity) end
    local wind = common.finite_number(raw.wind_kmh)
    if wind then data.wind_kmh = common.round1(wind) end
    local high = common.finite_number(raw.high)
    if high then data.high = common.round1(high) end
    local low = common.finite_number(raw.low)
    if low then data.low = common.round1(low) end
    local code = common.integer_value(raw.weather_code)
    if code then data.weather_code = code end
    if type(raw.is_day) == "boolean" then data.is_day = raw.is_day end
    if type(raw.source) == "string" and raw.source ~= "" then
        data.source = common.utf8_prefix_chars(common.single_line(raw.source), 32)
    end
    local daily = {}
    if type(raw.daily) == "table" then
        for _, item in ipairs(raw.daily) do
            if #daily >= 4 then
                break
            end
            if type(item) == "table" and type(item.date) == "string" and item.date ~= "" then
                local day = {
                    date = common.utf8_prefix_chars(common.single_line(item.date), 16),
                    condition = common.utf8_prefix_chars(common.single_line(item.condition or ""), 64),
                    condition_en = common.utf8_prefix_chars(common.single_line(item.condition_en or ""), 64),
                    icon = common.utf8_prefix_chars(common.safe_token(item.icon, "", 32), 32),
                }
                local day_code = common.integer_value(item.weather_code)
                if day_code then day.weather_code = day_code end
                local day_high = common.finite_number(item.high)
                if day_high then day.high = common.round1(day_high) end
                local day_low = common.finite_number(item.low)
                if day_low then day.low = common.round1(day_low) end
                local precip = common.finite_number(item.precip_probability)
                if precip then day.precip_probability = common.round1(precip) end
                daily[#daily + 1] = day
            end
        end
    end
    data.daily = daily
    return data
end

function M.normalize(raw)
    local source = type(raw) == "table" and raw or {}
    local location = common.utf8_prefix_chars(common.single_line(source.location or ""), M.MAX_LOCATION_CHARS)
    local latitude = common.finite_number(source.latitude)
    local longitude = common.finite_number(source.longitude)
    if not common.valid_latitude(latitude) or not common.valid_longitude(longitude) then
        latitude, longitude = nil, nil
    end
    local data = normalize_data(source.data)
    local updated_at = common.finite_number(source.updated_at)
    local updated_at_exact = common.timestamp_text(source._updated_at_ms)
        or common.timestamp_text(source.updated_at)
    if not data then
        updated_at = nil
        updated_at_exact = nil
    elseif not updated_at or updated_at < 0 then
        updated_at = 0
        updated_at_exact = "0"
    end
    return {
        enabled = source.enabled == true,
        location = location,
        latitude = latitude,
        longitude = longitude,
        unit = source.unit == "fahrenheit" and "fahrenheit" or "celsius",
        refresh_minutes = common.clamp_int(source.refresh_minutes, M.REFRESH_MIN_MINUTES,
            M.REFRESH_MAX_MINUTES, M.DEFAULT_REFRESH_MINUTES),
        data = data,
        updated_at = updated_at,
        _updated_at_ms = updated_at_exact,
        error_code = common.safe_token(source.error_code, nil, 64),
        error_message = common.safe_text(source.error_message, 200),
    }
end

function M.migrate_legacy(raw)
    local weather_raw = type(raw) == "table" and raw or {}
    local data = nil
    if weather_raw.available == true then
        data = normalize_data(weather_raw)
    end
    return M.normalize({
        enabled = weather_raw.enabled == true,
        location = type(weather_raw.location) == "string" and weather_raw.location or "",
        unit = weather_raw.unit == "fahrenheit" and "fahrenheit" or "celsius",
        refresh_minutes = M.DEFAULT_REFRESH_MINUTES,
        data = data,
        updated_at = data and weather_raw.updated_at or nil,
        error_code = weather_raw.error_code,
    })
end

-- Strict argument validation used by the Assistant MCP Skill. Unlike
-- M.normalize(), these reject invalid input instead of truncating or falling
-- back to defaults, so the Skill can report actionable errors.
function M.validate_location(raw)
    if type(raw) ~= "string" then
        return nil, "invalid_type"
    end
    local location = common.single_line(raw)
    if common.utf8_char_count(location) > M.MAX_LOCATION_CHARS then
        return nil, "too_long"
    end
    return location
end

function M.valid_latitude(value)
    return type(value) == "number" and common.finite_number(value) ~= nil
        and value >= -90 and value <= 90
end

function M.valid_longitude(value)
    return type(value) == "number" and common.finite_number(value) ~= nil
        and value >= -180 and value <= 180
end

function M.valid_unit(value)
    return value == "celsius" or value == "fahrenheit"
end

function M.validate_refresh_minutes(raw)
    if type(raw) ~= "number" or raw ~= raw
            or raw == math.huge or raw == -math.huge
            or raw ~= math.floor(raw)
            or raw < M.REFRESH_MIN_MINUTES
            or raw > M.REFRESH_MAX_MINUTES then
        return nil
    end
    return raw
end

function M.request_key(section)
    local w = type(section) == "table" and section or {}
    return table.concat({
        tostring(w.enabled == true),
        tostring(w.location or ""),
        tostring(w.latitude or ""),
        tostring(w.longitude or ""),
        tostring(w.unit or "celsius"),
        tostring(w.refresh_minutes or M.DEFAULT_REFRESH_MINUTES),
    }, "|")
end

function M.has_location(section)
    local w = type(section) == "table" and section or {}
    if common.valid_latitude(w.latitude) and common.valid_longitude(w.longitude) then
        return true
    end
    return type(w.location) == "string" and common.trim(w.location) ~= ""
end

function M.request_body(section)
    local codec = common.json_module()
    if not codec then
        return nil
    end
    local w = type(section) == "table" and section or {}
    local payload = {
        location = common.trim(w.location or ""),
        unit = w.unit == "fahrenheit" and "fahrenheit" or "celsius",
    }
    if common.valid_latitude(w.latitude) and common.valid_longitude(w.longitude) then
        payload.latitude = w.latitude
        payload.longitude = w.longitude
    end
    local ok, encoded = pcall(codec.encode, payload)
    if not ok or type(encoded) ~= "string" then
        return nil
    end
    return encoded
end

function M.set_data(section, raw_data)
    local data = normalize_data(raw_data)
    if not data then
        return nil
    end
    local updated = M.normalize(section)
    local stamp = common.now_ms_text()
    updated.data = data
    updated.updated_at = tonumber(stamp) or 0
    updated._updated_at_ms = stamp
    updated.error_code = nil
    updated.error_message = nil
    return updated
end

function M.set_error(section, code, message)
    local updated = M.normalize(section)
    local next_code = common.safe_token(code, "request_failed", 64)
    local next_message = common.safe_text(message, 200) or next_code
    if updated.error_code == next_code and updated.error_message == next_message then
        return updated, false
    end
    updated.error_code = next_code
    updated.error_message = next_message
    return updated, true
end

function M.clear_cache(section)
    local updated = M.normalize(section)
    updated.data = nil
    updated.updated_at = nil
    updated._updated_at_ms = nil
    updated.error_code = nil
    updated.error_message = nil
    return updated
end

function M.derive_endpoint_url(speech_url, endpoint_path)
    if type(speech_url) ~= "string" or speech_url == "" or #speech_url > 512 then
        return nil
    end
    endpoint_path = type(endpoint_path) == "string" and endpoint_path or M.WEATHER_ENDPOINT_PATH
    if endpoint_path:sub(1, 1) ~= "/" then
        return nil
    end
    local base = speech_url:match("^(.-)/v1/audio/speech$")
        or speech_url:match("^(.-)/v1/audio/resolve$")
    if type(base) == "string" and base:match("^https?://[^/]+") then
        return base .. endpoint_path
    end
    local origin = speech_url:match("^(https?://[^/?#]+)")
    if not origin then
        return nil
    end
    return origin .. endpoint_path
end

function M.valid_payload(weather)
    if type(weather) ~= "table" or type(weather.temperature) ~= "number"
            or not common.finite_number(weather.temperature) then
        return nil
    end
    if weather.unit ~= "celsius" and weather.unit ~= "fahrenheit" then
        return nil
    end
    return weather
end

-- Strict response schema validation for the Assistant MCP Skill's direct
-- weather request. The device refresh worker performs the same schema check.
function M.valid_response_payload(weather)
    if not M.valid_payload(weather) then
        return false
    end
    if weather.location ~= nil and type(weather.location) ~= "string" then
        return false
    end
    if weather.condition ~= nil and type(weather.condition) ~= "string" then
        return false
    end
    if weather.daily ~= nil then
        if type(weather.daily) ~= "table" or #weather.daily > 4 then
            return false
        end
        for _, day in ipairs(weather.daily) do
            if type(day) ~= "table" or type(day.date) ~= "string" then
                return false
            end
        end
    end
    return true
end

function M.read_result(path)
    local codec = common.json_module()
    if not codec then
        return nil, "no_json", "json module is unavailable"
    end
    local raw = common.read_file(path, M.MAX_WEATHER_RESULT_BYTES + 1)
    if type(raw) ~= "string" or #raw == 0 or #raw > M.MAX_WEATHER_RESULT_BYTES then
        return nil, "invalid_result", "weather result cache could not be read"
    end
    local ok, decoded = pcall(codec.decode, raw)
    if not ok or type(decoded) ~= "table" or decoded.ok ~= true
            or tonumber(decoded.version) ~= 1 then
        return nil, "invalid_result", "weather result JSON is invalid"
    end
    local weather = M.valid_payload(decoded.weather)
    if not weather then
        return nil, "invalid_result", "weather result payload is invalid"
    end
    return weather
end

function M.snapshot(section)
    local w = M.normalize(section)
    local weather = {
        enabled = w.enabled,
        available = w.enabled and w.data ~= nil,
        stale = w.enabled and w.data ~= nil and w.error_code ~= nil,
        updated_at = (w.enabled and w.data) and w.updated_at or nil,
        updated_at_exact = (w.enabled and w.data) and w._updated_at_ms or nil,
        error_code = w.error_code,
        error = w.error_message,
        location = w.location,
    }
    if w.enabled and w.data then
        for key, value in pairs(w.data) do
            weather[key] = value
        end
        if weather.location == nil or weather.location == "" then
            weather.location = w.location
        end
    end
    return weather
end

return M
