-- Shared device-local state for personal-assistant.
--
-- Weather, todos and capsules live together in the single file
-- <DATA>/data/personal_assistant/assistant.json. This module owns only the
-- outer file format, atomic persistence, legacy snapshot migration, state
-- compositing and raw-byte change detection. Feature schemas and operations
-- live in assistant/weather_data.lua, assistant/todo_data.lua and
-- assistant/capsule_data.lua; the public methods kept here preserve
-- compatibility for the DATA Skill and older callers.

local storage = require("storage")
local common = require("core.common")
local weather_data = require("assistant.weather_data")
local todo_data = require("assistant.todo_data")
local capsule_data = require("assistant.capsule_data")

local M = {}

M.DATA_FILE = "assistant.json"
M.LEGACY_SNAPSHOT_FILE = "assistant_snapshot.json"
M.WEATHER_RESULT_FILE = weather_data.WEATHER_RESULT_FILE
M.CONFIG_FILE = "config.json"
M.WEATHER_ENDPOINT_PATH = weather_data.WEATHER_ENDPOINT_PATH
M.MAX_FILE_BYTES = 64 * 1024
M.MAX_WEATHER_RESULT_BYTES = weather_data.MAX_WEATHER_RESULT_BYTES
M.MAX_LOCATION_CHARS = weather_data.MAX_LOCATION_CHARS
M.MAX_TODO_TITLE_CHARS = todo_data.MAX_TODO_TITLE_CHARS
M.MAX_TODO_DUE_CHARS = todo_data.MAX_TODO_DUE_CHARS
M.MAX_TODOS = todo_data.MAX_TODOS
M.MAX_CAPSULE_TEXT_CHARS = capsule_data.MAX_CAPSULE_TEXT_CHARS
M.MAX_CAPSULES = capsule_data.MAX_CAPSULES
M.DEFAULT_REFRESH_MINUTES = weather_data.DEFAULT_REFRESH_MINUTES
M.REFRESH_MIN_MINUTES, M.REFRESH_MAX_MINUTES =
    weather_data.REFRESH_MIN_MINUTES, weather_data.REFRESH_MAX_MINUTES

local FEATURES = {
    { name = "weather", module = weather_data },
    { name = "todo", module = todo_data },
    { name = "capsule", module = capsule_data },
}
local FEATURE_BY_NAME = {}
for _, feature in ipairs(FEATURES) do
    FEATURE_BY_NAME[feature.name] = feature.module
end

local function normalize_state(raw)
    local source = type(raw) == "table" and raw or {}
    local updated_at = common.finite_number(source.updated_at)
    local updated_at_exact = common.timestamp_text(source._updated_at_ms)
        or common.timestamp_text(source.updated_at)
    if not updated_at or updated_at < 0 then
        updated_at = 0
        updated_at_exact = "0"
    end
    local state = {
        version = 1,
        updated_at = math.floor(updated_at),
        _updated_at_ms = updated_at_exact,
    }
    for _, feature in ipairs(FEATURES) do
        state[feature.name] = feature.module.normalize(source[feature.name])
    end
    return state
end

local function snapshot_state(state)
    local normalized = normalize_state(state)
    local snapshot = {
        ok = true,
        version = 1,
        generated_at = normalized.updated_at,
        generated_at_exact = normalized._updated_at_ms,
    }
    for _, feature in ipairs(FEATURES) do
        snapshot[feature.name] = feature.module.snapshot(normalized[feature.name])
    end
    return snapshot
end

local watch = {
    loaded = false,
    state = nil,
    snapshot = nil,
    raw = nil,
    has_raw = false,
    version = 0,
}

local function set_watch(data, raw, mark_raw)
    watch.state = data
    watch.snapshot = snapshot_state(data)
    if mark_raw then
        watch.raw = raw
        watch.has_raw = true
        watch.version = watch.version + 1
    end
end

function M.data_parent_dir()
    return storage.join_path(storage.get_root_dir(), "data")
end

function M.root_dir()
    return storage.join_path(M.data_parent_dir(), "personal_assistant")
end

function M.ensure_root()
    local parent = M.data_parent_dir()
    local ok, err = common.mkdir_dir(parent)
    if not ok then
        return nil, "cannot create " .. parent .. ": " .. tostring(err)
    end
    ok, err = common.mkdir_dir(M.root_dir())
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

function M.now_ms()
    return common.now_ms()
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
    local codec = common.json_module()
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
    return common.read_file(path or M.data_path(), max_bytes or (M.MAX_FILE_BYTES + 1))
end

function M.read_data_raw()
    return common.read_file(M.data_path(), M.MAX_FILE_BYTES + 1)
end

-- Encode the state while emitting exact decimal timestamp tokens. The device
-- JSON decoder returns large integers as strings when single-precision floats
-- cannot hold them exactly, so the canonical decimal text is kept privately
-- and written back as an unquoted JSON number to preserve the file schema.
local function encode_state(codec, state)
    local function sanitize(node, tokens)
        if type(node) ~= "table" then
            return node
        end
        local out = {}
        for key, value in pairs(node) do
            local skip = type(key) == "string" and key:sub(1, 1) == "_"
            if not skip then
                if type(value) == "table" then
                    out[key] = sanitize(value, tokens)
                elseif tokens and (key == "updated_at" or key == "created_at_ms") then
                    local hidden = key == "updated_at" and node._updated_at_ms
                        or node._created_at_ms
                    local exact = common.timestamp_text(hidden)
                    if exact then
                        local sentinel = "__pa_timestamp_" .. tostring(#tokens + 1) .. "__"
                        tokens[#tokens + 1] = {
                            key = key,
                            sentinel = sentinel,
                            exact = exact,
                        }
                        out[key] = sentinel
                    else
                        out[key] = value
                    end
                else
                    out[key] = value
                end
            end
        end
        return out
    end
    local tokens = {}
    local ok, encoded = pcall(codec.encode, sanitize(state, tokens))
    if not ok or type(encoded) ~= "string" then
        return nil
    end
    for _, item in ipairs(tokens) do
        local pattern = '"' .. item.key .. '"%s*:%s*"' .. item.sentinel .. '"'
        local start, finish = encoded:find(pattern)
        if not start then
            -- Unexpected encoder formatting: fall back to saving the numeric
            -- fields directly instead of failing the write.
            local fallback_ok, fallback = pcall(codec.encode, sanitize(state, nil))
            if fallback_ok and type(fallback) == "string" then
                return fallback
            end
            return nil
        end
        local replaced = '"' .. item.key .. '":' .. item.exact
        encoded = encoded:sub(1, start - 1) .. replaced .. encoded:sub(finish + 1)
    end
    return encoded
end

function M.save(raw)
    local codec = common.json_module()
    if not codec then
        return nil, { code = "no_json", message = "json module is unavailable" }
    end
    local state = normalize_state(raw)
    local encoded = encode_state(codec, state)
    if type(encoded) ~= "string" then
        return nil, { code = "storage_error", message = "cannot encode assistant data" }
    end
    if #encoded > M.MAX_FILE_BYTES then
        return nil, { code = "too_large", message = "assistant data exceeds the device limit" }
    end
    local made, mkdir_err = M.ensure_root()
    if not made then
        return nil, { code = "storage_error", message = mkdir_err }
    end
    local written, write_err = common.atomic_write(M.data_path(), encoded)
    if not written then
        return nil, write_err
    end
    return encoded, state
end

function M.commit(raw)
    if type(raw) ~= "table" then
        return nil, { code = "invalid_argument", message = "assistant state is invalid" }
    end
    local stamp = common.now_ms_text()
    raw.updated_at = tonumber(stamp) or 0
    raw._updated_at_ms = stamp
    return M.save(raw)
end

-- Update one feature section against the freshest on-disk state. This keeps a
-- background weather merge from overwriting a recent todo edit (and vice
-- versa); the top-level updated_at is left unchanged unless the caller uses
-- commit().
function M.update_section(name, updater, opts)
    local feature = FEATURE_BY_NAME[name]
    if not feature then
        return nil, { code = "invalid_argument", message = "unknown assistant section: " .. tostring(name) }
    end
    local state = M.load()
    local updated, extra = updater(state[name])
    if updated == nil then
        return nil, extra or { code = "aborted", message = "assistant update was aborted" }
    end
    state[name] = feature.normalize(updated)
    if type(opts) == "table" and opts.touch then
        local stamp = common.now_ms_text()
        state.updated_at = tonumber(stamp) or 0
        state._updated_at_ms = stamp
    end
    local encoded, saved = M.save(state)
    if not encoded then
        return nil, saved
    end
    if watch.loaded then
        set_watch(saved, encoded, true)
    end
    return encoded, saved
end

local function migrate_legacy(legacy)
    local weather = weather_data.migrate_legacy(legacy.weather)
    local todo = todo_data.migrate_legacy(legacy.todo)
    local capsule = capsule_data.migrate_legacy(legacy.capsule)
    local generated = common.finite_number(legacy.generated_at)
    local generated_value = legacy.generated_at
    if not generated or generated < 0 then
        generated_value = todo._updated_at_ms or todo.updated_at
    end
    return normalize_state({
        updated_at = generated_value,
        weather = weather,
        todo = todo,
        capsule = capsule,
    })
end

function M.load_with_raw()
    local raw = common.read_file(M.data_path(), M.MAX_FILE_BYTES + 1)
    if type(raw) == "string" and #raw > 0 then
        if #raw <= M.MAX_FILE_BYTES then
            local state = M.decode(raw)
            if state then
                return state, raw
            end
        end
        -- A present but unreadable local file is not replaced from the legacy
        -- cache; keep showing an empty state until the next write repairs it.
        return normalize_state({}), raw
    end
    -- FAT rename cannot replace an existing file, so atomic_write briefly
    -- removes assistant.json before renaming its completed .part into place.
    -- During that gap load the completed .part instead of treating the missing
    -- file as first-run setup, which would overwrite newer data with the legacy
    -- snapshot.
    local partial_raw = common.read_file(M.data_path() .. ".part", M.MAX_FILE_BYTES + 1)
    if type(partial_raw) == "string" and #partial_raw > 0 and #partial_raw <= M.MAX_FILE_BYTES then
        local partial_state = M.decode(partial_raw)
        if partial_state then
            return partial_state, partial_raw
        end
    end
    local legacy_raw = common.read_file(M.legacy_snapshot_path(), 128 * 1024)
    if type(legacy_raw) == "string" and #legacy_raw > 0 then
        local codec = common.json_module()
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
    local raw = common.read_file(M.config_path(), 64 * 1024)
    if type(raw) ~= "string" or raw == "" then
        return nil
    end
    local codec = common.json_module()
    if not codec then
        return nil
    end
    local ok, decoded = pcall(codec.decode, raw)
    if not ok or type(decoded) ~= "table" then
        return nil
    end
    return decoded
end

-- Live state watcher used by the page loop. Reading and raw-byte comparison
-- happen once per poll regardless of how many feature pages are registered.
function M.start_watch()
    if not watch.loaded then
        watch.loaded = true
        local data, raw = M.load_with_raw()
        set_watch(data, raw, true)
    end
    return watch.snapshot
end

function M.watch_state()
    if not watch.loaded then
        M.start_watch()
    end
    return watch.state
end

function M.watch_snapshot()
    if not watch.loaded then
        M.start_watch()
    end
    return watch.snapshot
end

function M.watch_version()
    return watch.version
end

function M.poll_watch()
    if not watch.loaded then
        M.start_watch()
    end
    local data_path = M.data_path()
    local raw = common.read_file(data_path, M.MAX_FILE_BYTES + 1)
    if raw == nil and storage.exists(data_path) then
        raw = false
    end
    if watch.has_raw and raw == watch.raw then
        return false
    end
    local data
    if raw == false then
        data = normalize_state({})
    elseif raw == nil then
        local loaded_raw
        data, loaded_raw = M.load_with_raw()
        raw = loaded_raw
    else
        data = M.decode(raw)
        if not data then
            data = normalize_state({})
        end
    end
    set_watch(data, raw, true)
    return true
end

function M.snapshot(state)
    return snapshot_state(state)
end

-- Compatibility facade for weather operations.
function M.derive_endpoint_url(speech_url, endpoint_path)
    return weather_data.derive_endpoint_url(speech_url, endpoint_path)
end

function M.weather_endpoint_from_config()
    local config = M.load_config()
    if not config then
        return nil
    end
    return weather_data.derive_endpoint_url(config.tts_url, M.WEATHER_ENDPOINT_PATH)
        or weather_data.derive_endpoint_url(config.tts_resolve_url, M.WEATHER_ENDPOINT_PATH)
end

function M.weather_request_key(state)
    local section = type(state) == "table" and state.weather or nil
    return weather_data.request_key(section)
end

function M.weather_has_location(state)
    local section = type(state) == "table" and state.weather or nil
    return weather_data.has_location(section)
end

function M.weather_request_body(state)
    local section = type(state) == "table" and state.weather or nil
    return weather_data.request_body(section)
end

function M.set_weather_data(state, raw_data)
    if type(state) ~= "table" then
        return false
    end
    local updated = weather_data.set_data(state.weather, raw_data)
    if not updated then
        return false
    end
    state.weather = updated
    return true
end

function M.set_weather_error(state, code, message)
    if type(state) ~= "table" then
        return false
    end
    local updated, changed = weather_data.set_error(state.weather, code, message)
    state.weather = updated
    return changed
end

function M.clear_weather_cache(state)
    if type(state) ~= "table" then
        return
    end
    state.weather = weather_data.clear_cache(state.weather)
end

-- Compatibility facade for todo operations.
function M.todo_title(raw)
    return todo_data.title(raw)
end

function M.todo_due(raw)
    return todo_data.due(raw)
end

function M.touch_todo(state)
    if type(state) ~= "table" then
        return
    end
    state.todo = todo_data.normalize(state.todo)
    todo_data.touch(state.todo)
end

function M.add_todo(state, title_raw, due_raw)
    if type(state) ~= "table" then
        return nil, "invalid_argument", "助手数据无效"
    end
    state.todo = todo_data.normalize(state.todo)
    local item, code, message = todo_data.add(state.todo, title_raw, due_raw)
    return item, code, message
end

function M.find_todo(state, id)
    local number = common.integer_value(id)
    if type(state) ~= "table" or not number or number < 1 then
        return nil, "invalid_argument"
    end
    state.todo = todo_data.normalize(state.todo)
    return todo_data.find(state.todo, id)
end

function M.sorted_todo_items(state)
    local section = type(state) == "table" and state.todo or nil
    return todo_data.sorted_items(section)
end

function M.set_todo_done(id, done)
    if type(done) ~= "boolean" then
        return nil, { code = "invalid_argument", message = "done must be boolean" }
    end
    local result = {}
    local encoded, saved = M.update_section("todo", function(section)
        local todo = todo_data.normalize(section)
        local item, code = todo_data.find(todo, id)
        if not item then
            return nil, { code = code or "not_found", message = "todo not found" }
        end
        result.id = item.id
        result.changed = item.done ~= done
        if result.changed then
            local updated, update_code = todo_data.update(todo, item.id, { done = done })
            if not updated then
                return nil, {
                    code = update_code or "storage_error",
                    message = "cannot update todo",
                }
            end
        end
        return todo
    end)
    if not encoded then
        return nil, saved
    end
    local item, code = todo_data.find(saved.todo, result.id)
    if not item then
        return nil, { code = code or "not_found", message = "todo not found" }
    end
    return {
        id = item.id,
        done = item.done,
        changed = result.changed == true,
    }
end

-- Capsule operations used by the capsule page for lightweight on-device
-- triage. Updates re-read the freshest file so agent edits are preserved.
function M.set_capsule_processed(id, processed)
    if type(processed) ~= "boolean" then
        return nil, { code = "invalid_argument", message = "processed must be boolean" }
    end
    local result = {}
    local encoded, saved = M.update_section("capsule", function(section)
        local capsule = capsule_data.normalize(section)
        local item, code = capsule_data.find(capsule, id)
        if not item then
            return nil, { code = code or "not_found", message = "capsule not found" }
        end
        result.id = item.id
        result.changed = item.processed ~= processed
        if result.changed then
            local updated, update_code = capsule_data.update(capsule, item.id,
                { processed = processed })
            if not updated then
                return nil, {
                    code = update_code or "storage_error",
                    message = "cannot update capsule",
                }
            end
        end
        return capsule
    end)
    if not encoded then
        return nil, saved
    end
    local item, code = capsule_data.find(saved.capsule, result.id)
    if not item then
        return nil, { code = code or "not_found", message = "capsule not found" }
    end
    return {
        id = item.id,
        processed = item.processed,
        changed = result.changed == true,
    }
end

return M
