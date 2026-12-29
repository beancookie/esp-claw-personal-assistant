-- Device-local personal assistant data store.
--
-- Weather configuration/cache and todo items live only on the device in
-- <DATA>/data/personal_assistant/assistant.json. The page and the personal-assistant
-- Skill both use this module so validation, limits, atomic writes and legacy
-- snapshot migration stay identical. JSON is always UTF-8 without a BOM.

local storage = require("storage")
local json_ok, json = pcall(require, "json")

local M = {}

M.DATA_FILE = "assistant.json"
M.LEGACY_SNAPSHOT_FILE = "assistant_snapshot.json"
M.WEATHER_RESULT_FILE = "assistant_weather.json"
M.CONFIG_FILE = "config.json"
M.WEATHER_ENDPOINT_PATH = "/v1/assistant/weather"
M.MAX_FILE_BYTES = 64 * 1024
M.MAX_WEATHER_RESULT_BYTES = 64 * 1024
M.MAX_LOCATION_CHARS = 80
M.MAX_TODO_TITLE_CHARS = 120
M.MAX_TODO_DUE_CHARS = 32
M.MAX_TODOS = 100
M.DEFAULT_REFRESH_MINUTES = 15
M.REFRESH_MIN_MINUTES, M.REFRESH_MAX_MINUTES = 5, 360

local function json_module()
    if json_ok and type(json) == "table" and type(json.encode) == "function"
            and type(json.decode) == "function" then
        return json
    end
    return nil
end

local function trim(value)
    if type(value) ~= "string" then
        return ""
    end
    return (value:gsub("^%s+", ""):gsub("%s+$", ""))
end

local function single_line(value)
    if type(value) ~= "string" then
        return ""
    end
    value = value:gsub("[%c]+", " ")
    return trim(value)
end

local function utf8_prefix_chars(text, max_chars)
    if type(text) ~= "string" then
        return ""
    end
    local count, index = 0, 1
    while index <= #text and count < max_chars do
        local lead = text:byte(index) or 0
        local size = 1
        if lead >= 0xF0 then
            size = 4
        elseif lead >= 0xE0 then
            size = 3
        elseif lead >= 0xC0 then
            size = 2
        end
        index = index + size
        count = count + 1
    end
    if index > #text + 1 then
        return text
    end
    return text:sub(1, index - 1)
end

local function finite_number(value)
    if type(value) == "string" then
        value = tonumber(value)
    end
    if type(value) ~= "number" or value ~= value
            or value == math.huge or value == -math.huge then
        return nil
    end
    return value
end

local function integer_value(value)
    local number = finite_number(value)
    if not number then
        return nil
    end
    return math.floor(number + 0.5)
end

local function clamp_int(value, low, high, default)
    local number = integer_value(value)
    if not number then
        return default
    end
    return math.max(low, math.min(high, number))
end

local function round1(value)
    return math.floor(value * 10 + 0.5) / 10
end

local function valid_latitude(value)
    return finite_number(value) ~= nil and value >= -90 and value <= 90
end

local function valid_longitude(value)
    return finite_number(value) ~= nil and value >= -180 and value <= 180
end

local function safe_token(value, default, limit)
    if type(value) ~= "string" then
        return default
    end
    value = trim(value)
    if value == "" then
        return default
    end
    return utf8_prefix_chars(value, limit or 64)
end

local function safe_text(value, limit)
    if type(value) ~= "string" then
        return nil
    end
    value = single_line(value)
    if value == "" then
        return nil
    end
    return utf8_prefix_chars(value, limit or 200)
end

local function read_file(path, max_bytes)
    if type(path) ~= "string" or path == "" then
        return nil
    end
    local file = io.open(path, "rb")
    if not file then
        return nil
    end
    local data = file:read("a")
    file:close()
    if type(data) ~= "string" then
        return nil
    end
    if max_bytes and #data > max_bytes then
        return nil
    end
    return data
end

local function atomic_write(path, content)
    local partial = path .. ".part"
    local file, open_err = io.open(partial, "wb")
    if not file then
        return nil, { code = "storage_error", message = "cannot write " .. partial .. ": " .. tostring(open_err) }
    end
    local wrote, write_err = file:write(content)
    local closed, close_err = file:close()
    if not wrote or not closed then
        os.remove(partial)
        return nil, { code = "storage_error", message = "cannot write " .. partial .. ": " .. tostring(write_err or close_err) }
    end
    if not os.rename(partial, path) then
        os.remove(path)
        if not os.rename(partial, path) then
            os.remove(partial)
            return nil, { code = "storage_error", message = "cannot publish " .. path }
        end
    end
    return true
end

local function normalize_weather_data(raw)
    if type(raw) ~= "table" then
        return nil
    end
    local temperature = finite_number(raw.temperature)
    if not temperature then
        return nil
    end
    local data = {
        location = utf8_prefix_chars(single_line(raw.location or ""), 120),
        temperature = round1(temperature),
        condition = utf8_prefix_chars(single_line(raw.condition or ""), 64),
        condition_en = utf8_prefix_chars(single_line(raw.condition_en or ""), 64),
        icon = utf8_prefix_chars(safe_token(raw.icon, "", 32), 32),
        unit = raw.unit == "fahrenheit" and "fahrenheit" or "celsius",
    }
    if data.location == "" then
        data.location = "?"
    end
    local apparent = finite_number(raw.apparent_temperature)
    if apparent then data.apparent_temperature = round1(apparent) end
    local humidity = finite_number(raw.humidity)
    if humidity then data.humidity = round1(humidity) end
    local wind = finite_number(raw.wind_kmh)
    if wind then data.wind_kmh = round1(wind) end
    local high = finite_number(raw.high)
    if high then data.high = round1(high) end
    local low = finite_number(raw.low)
    if low then data.low = round1(low) end
    local code = integer_value(raw.weather_code)
    if code then data.weather_code = code end
    if type(raw.is_day) == "boolean" then data.is_day = raw.is_day end
    if type(raw.source) == "string" and raw.source ~= "" then
        data.source = utf8_prefix_chars(single_line(raw.source), 32)
    end
    local daily = {}
    if type(raw.daily) == "table" then
        for _, item in ipairs(raw.daily) do
            if #daily >= 4 then
                break
            end
            if type(item) == "table" and type(item.date) == "string" and item.date ~= "" then
                local day = {
                    date = utf8_prefix_chars(single_line(item.date), 16),
                    condition = utf8_prefix_chars(single_line(item.condition or ""), 64),
                    condition_en = utf8_prefix_chars(single_line(item.condition_en or ""), 64),
                    icon = utf8_prefix_chars(safe_token(item.icon, "", 32), 32),
                }
                local day_code = integer_value(item.weather_code)
                if day_code then day.weather_code = day_code end
                local day_high = finite_number(item.high)
                if day_high then day.high = round1(day_high) end
                local day_low = finite_number(item.low)
                if day_low then day.low = round1(day_low) end
                local precip = finite_number(item.precip_probability)
                if precip then day.precip_probability = round1(precip) end
                daily[#daily + 1] = day
            end
        end
    end
    data.daily = daily
    return data
end

local function normalize_weather(raw)
    local source = type(raw) == "table" and raw or {}
    local location = utf8_prefix_chars(single_line(source.location or ""), M.MAX_LOCATION_CHARS)
    local latitude = finite_number(source.latitude)
    local longitude = finite_number(source.longitude)
    if not valid_latitude(latitude) or not valid_longitude(longitude) then
        latitude, longitude = nil, nil
    end
    local data = normalize_weather_data(source.data)
    local updated_at = finite_number(source.updated_at)
    if not data then
        updated_at = nil
    elseif not updated_at or updated_at < 0 then
        updated_at = 0
    end
    return {
        enabled = source.enabled == true,
        location = location,
        latitude = latitude,
        longitude = longitude,
        unit = source.unit == "fahrenheit" and "fahrenheit" or "celsius",
        refresh_minutes = clamp_int(source.refresh_minutes, M.REFRESH_MIN_MINUTES,
            M.REFRESH_MAX_MINUTES, M.DEFAULT_REFRESH_MINUTES),
        data = data,
        updated_at = updated_at,
        error_code = safe_token(source.error_code, nil, 64),
        error_message = safe_text(source.error_message, 200),
    }
end

local function normalize_due(raw)
    if type(raw) ~= "string" then
        return nil
    end
    local due = single_line(raw)
    if due == "" then
        return nil
    end
    return utf8_prefix_chars(due, M.MAX_TODO_DUE_CHARS)
end

local function normalize_todo(raw)
    local source = type(raw) == "table" and raw or {}
    local items = {}
    local used_ids = {}
    local next_id = 1
    if type(source.items) == "table" then
        for _, item in ipairs(source.items) do
            if #items >= M.MAX_TODOS then
                break
            end
            if type(item) == "table" then
                local title = utf8_prefix_chars(single_line(item.title or ""), M.MAX_TODO_TITLE_CHARS)
                if title ~= "" then
                    local id = integer_value(item.id)
                    if not id or id < 1 or id > 2147483647 or used_ids[id] then
                        id = nil
                    else
                        used_ids[id] = true
                    end
                    local created = finite_number(item.created_at_ms)
                    if not created or created < 0 then
                        created = 0
                    end
                    items[#items + 1] = {
                        id = id,
                        title = title,
                        done = item.done == true,
                        due = normalize_due(item.due),
                        created_at_ms = math.floor(created),
                    }
                end
            end
        end
    end
    for _, item in ipairs(items) do
        if item.id == nil then
            while used_ids[next_id] do
                next_id = next_id + 1
            end
            item.id = next_id
            used_ids[next_id] = true
        end
        if item.id >= next_id then
            next_id = item.id + 1
        end
    end
    local updated_at = finite_number(source.updated_at)
    if not updated_at or updated_at < 0 then
        updated_at = 0
    end
    return {
        enabled = source.enabled ~= false,
        revision = math.max(0, clamp_int(source.revision, 0, 2147483647, 0)),
        updated_at = math.floor(updated_at),
        items = items,
    }
end

local function normalize_state(raw)
    local source = type(raw) == "table" and raw or {}
    local updated_at = finite_number(source.updated_at)
    if not updated_at or updated_at < 0 then
        updated_at = 0
    end
    return {
        version = 1,
        updated_at = math.floor(updated_at),
        weather = normalize_weather(source.weather),
        todo = normalize_todo(source.todo),
    }
end

function M.now_ms()
    local seconds = os.time and os.time() or 0
    seconds = finite_number(seconds) or 0
    if seconds < 0 then
        seconds = 0
    end
    return math.floor(seconds) * 1000
end

local function mkdir_dir(path)
    local made, err = storage.mkdir(path)
    if not made and not storage.exists(path) then
        return nil, err
    end
    return true
end

function M.data_parent_dir()
    return storage.join_path(storage.get_root_dir(), "data")
end

function M.root_dir()
    return storage.join_path(M.data_parent_dir(), "personal_assistant")
end

function M.ensure_root()
    local parent = M.data_parent_dir()
    local ok, err = mkdir_dir(parent)
    if not ok then
        return nil, "cannot create " .. parent .. ": " .. tostring(err)
    end
    ok, err = mkdir_dir(M.root_dir())
    if not ok then
        return nil, "cannot create " .. M.root_dir() .. ": " .. tostring(err)
    end
    return true
end

function M.data_path()
    return storage.join_path(M.root_dir(), M.DATA_FILE)
end

function M.legacy_snapshot_path()
    return storage.join_path(M.root_dir(), M.LEGACY_SNAPSHOT_FILE)
end

function M.weather_result_path()
    return storage.join_path(M.root_dir(), M.WEATHER_RESULT_FILE)
end

function M.config_path()
    return storage.join_path(M.root_dir(), M.CONFIG_FILE)
end

function M.default_state()
    return normalize_state({})
end

function M.normalize(raw)
    return normalize_state(raw)
end

function M.decode(raw)
    if type(raw) ~= "string" or raw == "" or #raw > M.MAX_FILE_BYTES then
        return nil
    end
    local codec = json_module()
    if not codec then
        return nil
    end
    local ok, decoded = pcall(codec.decode, raw)
    if not ok or type(decoded) ~= "table" then
        return nil
    end
    return normalize_state(decoded)
end

function M.read_raw(path, max_bytes)
    return read_file(path or M.data_path(), max_bytes or (M.MAX_FILE_BYTES + 1))
end

function M.read_data_raw()
    return read_file(M.data_path(), M.MAX_FILE_BYTES + 1)
end

function M.save(raw)
    local codec = json_module()
    if not codec then
        return nil, { code = "no_json", message = "json module is unavailable" }
    end
    local state = normalize_state(raw)
    local ok, encoded = pcall(codec.encode, state)
    if not ok or type(encoded) ~= "string" then
        return nil, { code = "storage_error", message = "cannot encode assistant data" }
    end
    if #encoded > M.MAX_FILE_BYTES then
        return nil, { code = "too_large", message = "assistant data exceeds the device limit" }
    end
    local made, mkdir_err = M.ensure_root()
    if not made then
        return nil, { code = "storage_error", message = mkdir_err }
    end
    local written, write_err = atomic_write(M.data_path(), encoded)
    if not written then
        return nil, write_err
    end
    return encoded, state
end

function M.commit(raw)
    if type(raw) ~= "table" then
        return nil, { code = "invalid_argument", message = "assistant state is invalid" }
    end
    raw.updated_at = M.now_ms()
    return M.save(raw)
end

local function migrate_legacy(legacy)
    local weather_raw = type(legacy.weather) == "table" and legacy.weather or {}
    local data = nil
    if weather_raw.available == true then
        data = normalize_weather_data(weather_raw)
    end
    local weather = {
        enabled = weather_raw.enabled == true,
        location = type(weather_raw.location) == "string" and weather_raw.location or "",
        unit = weather_raw.unit == "fahrenheit" and "fahrenheit" or "celsius",
        refresh_minutes = M.DEFAULT_REFRESH_MINUTES,
        data = data,
        updated_at = data and finite_number(weather_raw.updated_at) or nil,
        error_code = weather_raw.error_code,
    }
    local todo_raw = type(legacy.todo) == "table" and legacy.todo or {}
    local items = {}
    if type(todo_raw.items) == "table" then
        for _, item in ipairs(todo_raw.items) do
            if #items >= M.MAX_TODOS then
                break
            end
            if type(item) == "table" and type(item.title) == "string" then
                items[#items + 1] = {
                    id = item.id,
                    title = item.title,
                    done = item.done == true,
                    due = item.due,
                }
            end
        end
    end
    local todo_updated = finite_number(todo_raw.updated_at)
    if not todo_updated or todo_updated < 0 then
        todo_updated = 0
    end
    local generated = finite_number(legacy.generated_at)
    if not generated or generated < 0 then
        generated = todo_updated
    end
    return normalize_state({
        updated_at = generated,
        weather = weather,
        todo = {
            enabled = todo_raw.enabled ~= false,
            revision = 1,
            updated_at = todo_updated,
            items = items,
        },
    })
end

function M.load_with_raw()
    local raw = read_file(M.data_path(), M.MAX_FILE_BYTES + 1)
    if type(raw) == "string" and #raw > 0 then
        if #raw <= M.MAX_FILE_BYTES then
            local state = M.decode(raw)
            if state then
                return state, raw
            end
        end
    end
    if type(raw) == "string" and #raw > 0 then
        -- A present but unreadable local file is not replaced from the legacy
        -- cache; keep showing an empty state until the next write repairs it.
        return normalize_state({}), raw
    end
    local legacy_raw = read_file(M.legacy_snapshot_path(), 128 * 1024)
    if type(legacy_raw) == "string" and #legacy_raw > 0 then
        local codec = json_module()
        if codec then
            local ok, legacy = pcall(codec.decode, legacy_raw)
            if ok and type(legacy) == "table" and legacy.ok == true
                    and type(legacy.todo) == "table" then
                local migrated = migrate_legacy(legacy)
                local encoded = M.save(migrated)
                if type(encoded) == "string" then
                    return migrated, encoded
                end
                return migrated, nil
            end
        end
    end
    return normalize_state({}), nil
end

function M.load()
    local state = M.load_with_raw()
    return state
end

function M.load_config()
    local raw = read_file(M.config_path(), 64 * 1024)
    if type(raw) ~= "string" or raw == "" then
        return nil
    end
    local codec = json_module()
    if not codec then
        return nil
    end
    local ok, decoded = pcall(codec.decode, raw)
    if not ok or type(decoded) ~= "table" then
        return nil
    end
    return decoded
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

function M.weather_endpoint_from_config()
    local config = M.load_config()
    if not config then
        return nil
    end
    return M.derive_endpoint_url(config.tts_url, M.WEATHER_ENDPOINT_PATH)
        or M.derive_endpoint_url(config.tts_resolve_url, M.WEATHER_ENDPOINT_PATH)
end

function M.weather_request_key(state)
    local w = type(state) == "table" and type(state.weather) == "table" and state.weather or {}
    return table.concat({
        tostring(w.enabled == true),
        tostring(w.location or ""),
        tostring(w.latitude or ""),
        tostring(w.longitude or ""),
        tostring(w.unit or "celsius"),
        tostring(w.refresh_minutes or M.DEFAULT_REFRESH_MINUTES),
    }, "|")
end

function M.weather_has_location(state)
    local w = type(state) == "table" and type(state.weather) == "table" and state.weather or {}
    if valid_latitude(w.latitude) and valid_longitude(w.longitude) then
        return true
    end
    return type(w.location) == "string" and trim(w.location) ~= ""
end

function M.weather_request_body(state)
    local codec = json_module()
    if not codec then
        return nil
    end
    local w = type(state) == "table" and type(state.weather) == "table" and state.weather or {}
    local payload = {
        location = trim(w.location or ""),
        unit = w.unit == "fahrenheit" and "fahrenheit" or "celsius",
    }
    if valid_latitude(w.latitude) and valid_longitude(w.longitude) then
        payload.latitude = w.latitude
        payload.longitude = w.longitude
    end
    local ok, encoded = pcall(codec.encode, payload)
    if not ok or type(encoded) ~= "string" then
        return nil
    end
    return encoded
end

function M.set_weather_data(state, raw_data)
    if type(state) ~= "table" then
        return false
    end
    local data = normalize_weather_data(raw_data)
    if not data then
        return false
    end
    state.weather = normalize_weather(state.weather)
    state.weather.data = data
    state.weather.updated_at = M.now_ms()
    state.weather.error_code = nil
    state.weather.error_message = nil
    return true
end

function M.set_weather_error(state, code, message)
    if type(state) ~= "table" then
        return false
    end
    state.weather = normalize_weather(state.weather)
    local next_code = safe_token(code, "request_failed", 64)
    local next_message = safe_text(message, 200) or next_code
    if state.weather.error_code == next_code and state.weather.error_message == next_message then
        return false
    end
    state.weather.error_code = next_code
    state.weather.error_message = next_message
    return true
end

function M.clear_weather_cache(state)
    if type(state) ~= "table" then
        return
    end
    state.weather = normalize_weather(state.weather)
    state.weather.data = nil
    state.weather.updated_at = nil
    state.weather.error_code = nil
    state.weather.error_message = nil
end

function M.todo_title(raw)
    if type(raw) ~= "string" then
        return nil
    end
    local title = utf8_prefix_chars(single_line(raw), M.MAX_TODO_TITLE_CHARS)
    if title == "" then
        return nil
    end
    return title
end

function M.todo_due(raw)
    if raw == nil then
        return nil
    end
    if type(raw) ~= "string" then
        return nil
    end
    return normalize_due(raw)
end

function M.touch_todo(state)
    if type(state) ~= "table" then
        return
    end
    state.todo = normalize_todo(state.todo)
    state.todo.revision = math.min(2147483647, (state.todo.revision or 0) + 1)
    state.todo.updated_at = M.now_ms()
end

function M.add_todo(state, title_raw, due_raw)
    if type(state) ~= "table" then
        return nil, "invalid_argument", "助手数据无效"
    end
    state.todo = normalize_todo(state.todo)
    if #state.todo.items >= M.MAX_TODOS then
        return nil, "limit_reached", "待办最多保存 " .. tostring(M.MAX_TODOS) .. " 条"
    end
    local title = M.todo_title(title_raw)
    if not title then
        return nil, "invalid_argument", "待办内容不能为空"
    end
    local max_id = 0
    for _, item in ipairs(state.todo.items) do
        if item.id > max_id then
            max_id = item.id
        end
    end
    local item = {
        id = max_id + 1,
        title = title,
        done = false,
        due = M.todo_due(due_raw),
        created_at_ms = M.now_ms(),
    }
    state.todo.items[#state.todo.items + 1] = item
    M.touch_todo(state)
    return item
end

function M.find_todo(state, id)
    local number = integer_value(id)
    if type(state) ~= "table" or not number or number < 1 then
        return nil, "invalid_argument"
    end
    state.todo = normalize_todo(state.todo)
    for _, item in ipairs(state.todo.items) do
        if item.id == number then
            return item
        end
    end
    return nil, "not_found"
end

local function todo_less(left, right)
    if left.done ~= right.done then
        return not left.done
    end
    local left_due = left.due or ""
    local right_due = right.due or ""
    if left_due ~= right_due then
        return left_due < right_due
    end
    return left.id < right.id
end

function M.sorted_todo_items(state)
    local todo = type(state) == "table" and normalize_todo(state.todo) or normalize_todo({})
    local items = {}
    for _, item in ipairs(todo.items) do
        items[#items + 1] = {
            id = item.id,
            title = item.title,
            done = item.done,
            due = item.due,
            created_at_ms = item.created_at_ms,
        }
    end
    table.sort(items, todo_less)
    return items
end

function M.snapshot(state)
    if type(state) == "table" and type(state.weather) == "table"
            and type(state.todo) == "table" then
        state = normalize_state(state)
    else
        state = normalize_state({})
    end
    local w = state.weather
    local weather = {
        enabled = w.enabled,
        available = w.enabled and w.data ~= nil,
        stale = w.enabled and w.data ~= nil and w.error_code ~= nil,
        updated_at = (w.enabled and w.data) and w.updated_at or nil,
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
    local items = M.sorted_todo_items(state)
    local open_count = 0
    for _, item in ipairs(items) do
        if not item.done then
            open_count = open_count + 1
        end
    end
    local todo = {
        enabled = state.todo.enabled,
        available = true,
        updated_at = state.todo.updated_at,
        revision = state.todo.revision,
        open_count = open_count,
        done_count = #items - open_count,
        items = items,
        truncated = false,
    }
    return {
        ok = true,
        version = 1,
        generated_at = state.updated_at,
        weather = weather,
        todo = todo,
    }
end

return M
