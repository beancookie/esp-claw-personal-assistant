-- Device-side personal assistant tool for the assistant_mcp DATA Skill.
--
-- Weather settings/cache, todo items and quick capsules live only on the
-- device in <DATA>/data/personal_assistant/assistant.json. This script reuses
-- the personal_assistant modules: `assistant/store.lua` owns the shared file,
-- `assistant/weather_data.lua` owns weather validation/request shaping,
-- `assistant/todo_data.lua` owns todo validation/operations and
-- `assistant/capsule_data.lua` owns capsule validation/operations. That keeps
-- the Skill identical to the device pages and weather worker.
--
-- Usage (from the Agent via lua_exec):
--   args = { action = "todo_list" }
--   args = { action = "todo_add", title = "买牛奶", due = "2026-12-31" }
--   args = { action = "capsule_add", text = "调研流程自动化方案" }
--
-- Destructive actions (`todo_delete`, `todo_clear_done`, `capsule_delete`,
-- `capsule_clear_processed`) require confirm=true after the user explicitly
-- agrees in the conversation.

local storage = require("storage")
local json_ok, json = pcall(require, "json")
local http_ok, http = pcall(require, "http")

local MAX_RESPONSE_BYTES = 64 * 1024
local HTTP_TIMEOUT_MS = 10000

local function error_table(code, message, extra)
    local value = { code = code, message = message }
    if type(extra) == "table" then
        for key, item in pairs(extra) do
            if value[key] == nil then value[key] = item end
        end
    end
    return value
end

local function load_modules()
    local script_dir = storage.join_path(
        storage.get_root_dir(), "apps", "personal_assistant", "scripts")
    package.path = script_dir .. "/?.lua;" .. package.path
    local ok, store = pcall(require, "assistant.store")
    if not ok or type(store) ~= "table" or type(store.load) ~= "function"
            or type(store.snapshot) ~= "function" then
        return nil, error_table("store_unavailable",
            "personal_assistant assistant/store.lua is unavailable: " .. tostring(store))
    end
    local weather_ok, weather_data = pcall(require, "assistant.weather_data")
    if not weather_ok or type(weather_data) ~= "table"
            or type(weather_data.normalize) ~= "function"
            or type(weather_data.request_body) ~= "function" then
        return nil, error_table("store_unavailable",
            "personal_assistant assistant/weather_data.lua is unavailable: "
                .. tostring(weather_data))
    end
    local todo_ok, todo_data = pcall(require, "assistant.todo_data")
    if not todo_ok or type(todo_data) ~= "table"
            or type(todo_data.normalize) ~= "function"
            or type(todo_data.add) ~= "function" then
        return nil, error_table("store_unavailable",
            "personal_assistant assistant/todo_data.lua is unavailable: "
                .. tostring(todo_data))
    end
    local capsule_ok, capsule_data = pcall(require, "assistant.capsule_data")
    if not capsule_ok or type(capsule_data) ~= "table"
            or type(capsule_data.normalize) ~= "function"
            or type(capsule_data.add) ~= "function" then
        return nil, error_table("store_unavailable",
            "personal_assistant assistant/capsule_data.lua is unavailable: "
                .. tostring(capsule_data))
    end
    return {
        store = store,
        weather_data = weather_data,
        todo_data = todo_data,
        capsule_data = capsule_data,
    }
end

local function require_json()
    if json_ok and type(json) == "table" and type(json.decode) == "function"
            and type(json.encode) == "function" then
        return json
    end
    return nil, error_table("no_json", "json module is unavailable")
end

local function location_error(weather_data, reason)
    if reason == "invalid_type" then
        return error_table("invalid_argument", "location 必须是字符串")
    end
    return error_table("invalid_argument",
        "location 不能超过 " .. tostring(weather_data.MAX_LOCATION_CHARS) .. " 个字符")
end

local function title_error(todo_data, reason)
    if reason == "invalid_type" then
        return error_table("invalid_argument", "title 必须是字符串")
    elseif reason == "too_long" then
        return error_table("invalid_argument",
            "待办内容不能超过 " .. tostring(todo_data.MAX_TODO_TITLE_CHARS) .. " 个字符")
    end
    return error_table("invalid_argument", "待办内容不能为空")
end

local function due_error(todo_data, reason)
    if reason == "invalid_type" then
        return error_table("invalid_argument", "due 必须是字符串")
    end
    return error_table("invalid_argument",
        "due 不能超过 " .. tostring(todo_data.MAX_TODO_DUE_CHARS) .. " 个字符")
end

local function weather_summary(store, state)
    local snapshot = store.snapshot(state)
    local weather = state.weather
    return {
        enabled = weather.enabled,
        location = weather.location,
        latitude = weather.latitude,
        longitude = weather.longitude,
        unit = weather.unit,
        refresh_minutes = weather.refresh_minutes,
        available = snapshot.weather.available,
        stale = snapshot.weather.stale,
        updated_at = weather.updated_at,
        updated_at_exact = weather._updated_at_ms,
        error_code = weather.error_code,
        error = weather.error_message,
        data = weather.enabled and weather.data or nil,
    }
end

local function todo_summary(store, state)
    local snapshot = store.snapshot(state)
    return {
        enabled = state.todo.enabled,
        revision = state.todo.revision,
        updated_at = state.todo.updated_at,
        updated_at_exact = state.todo._updated_at_ms,
        open_count = snapshot.todo.open_count,
        done_count = snapshot.todo.done_count,
        total = snapshot.todo.open_count + snapshot.todo.done_count,
    }
end

local function capsule_summary(store, state)
    local snapshot = store.snapshot(state)
    return {
        revision = state.capsule.revision,
        updated_at = state.capsule.updated_at,
        updated_at_exact = state.capsule._updated_at_ms,
        open_count = snapshot.capsule.open_count,
        processed_count = snapshot.capsule.processed_count,
        total = snapshot.capsule.total,
    }
end

local function capsule_text_error(capsule_data, reason)
    if reason == "invalid_type" then
        return error_table("invalid_argument", "text 必须是字符串")
    elseif reason == "too_long" then
        return error_table("invalid_argument",
            "闪念内容不能超过 " .. tostring(capsule_data.MAX_CAPSULE_TEXT_CHARS) .. " 个字符")
    end
    return error_table("invalid_argument", "闪念内容不能为空")
end

local function action_status(modules)
    local store = modules.store
    local state = store.load()
    return {
        ok = true,
        action = "status",
        weather = weather_summary(store, state),
        todo = todo_summary(store, state),
        capsule = capsule_summary(store, state),
    }
end

local function weather_endpoint(store, weather_data)
    local config = store.load_config()
    if not config then
        return nil
    end
    return weather_data.derive_endpoint_url(config.tts_url, weather_data.WEATHER_ENDPOINT_PATH)
        or weather_data.derive_endpoint_url(config.tts_resolve_url,
            weather_data.WEATHER_ENDPOINT_PATH)
end

local function request_weather(store, weather_data, state)
    if not http_ok or type(http) ~= "table" or type(http.request) ~= "function" then
        return nil, error_table("http_unavailable", "http module is unavailable")
    end
    local codec, codec_err = require_json()
    if not codec then
        return nil, codec_err
    end
    local url = weather_endpoint(store, weather_data)
    if not url then
        return nil, error_table("not_configured",
            "局域网服务地址未配置（/data/personal_assistant/config.json 缺少 tts_url）")
    end
    local body = weather_data.request_body(state.weather)
    if not body then
        return nil, error_table("invalid_args", "无法构造天气请求")
    end
    local response, request_err = http.request({
        url = url,
        method = "POST",
        headers = {
            ["Accept"] = "application/json",
            ["Content-Type"] = "application/json",
        },
        body = body,
        timeout_ms = HTTP_TIMEOUT_MS,
        io_timeout_ms = HTTP_TIMEOUT_MS,
        max_bytes = MAX_RESPONSE_BYTES,
    })
    if not response then
        local code = type(request_err) == "table" and tostring(request_err.code or "request_failed")
            or "request_failed"
        local message = type(request_err) == "table" and tostring(request_err.message or "")
            or tostring(request_err)
        if message == "" then
            message = "天气服务请求失败"
        end
        return nil, error_table(code, message)
    end
    local status = tonumber(response.status) or 0
    local response_body = type(response.body) == "string" and response.body or ""
    if #response_body > MAX_RESPONSE_BYTES then
        return nil, error_table("too_large", "天气服务响应超过设备上限")
    end
    local decoded_ok, decoded = false, nil
    if #response_body > 0 then
        decoded_ok, decoded = pcall(codec.decode, response_body)
    end
    if status < 200 or status >= 300 then
        if decoded_ok and type(decoded) == "table" then
            local code = type(decoded.code) == "string" and decoded.code ~= ""
                and decoded.code or "http_error"
            local message = type(decoded.message) == "string" and decoded.message ~= ""
                and decoded.message or ("天气服务返回 HTTP " .. tostring(status))
            return nil, error_table(code, message)
        end
        return nil, error_table("http_error",
            "天气服务返回 HTTP " .. tostring(status))
    end
    if #response_body == 0 or not decoded_ok or type(decoded) ~= "table" then
        return nil, error_table("invalid_response", "天气服务响应不是有效 JSON")
    end
    if decoded.ok ~= true then
        local code = type(decoded.code) == "string" and decoded.code ~= ""
            and decoded.code or "request_failed"
        local message = type(decoded.message) == "string" and decoded.message ~= ""
            and decoded.message or "天气查询失败"
        return nil, error_table(code, message)
    end
    if tonumber(decoded.version) ~= 1
            or not weather_data.valid_response_payload(decoded.weather) then
        return nil, error_table("invalid_response", "天气服务响应字段无效")
    end
    return decoded.weather
end

local function action_weather_set(modules, args)
    local store, weather_data = modules.store, modules.weather_data
    if args.enabled ~= nil and type(args.enabled) ~= "boolean" then
        return nil, error_table("invalid_argument", "enabled 必须是布尔值")
    end
    local has_lat = args.latitude ~= nil
    local has_lon = args.longitude ~= nil
    if has_lat ~= has_lon then
        return nil, error_table("invalid_argument", "latitude 与 longitude 必须同时提供")
    end

    local has_location_arg = args.location ~= nil
    local validated_location = nil
    if has_lat then
        if not weather_data.valid_latitude(args.latitude) then
            return nil, error_table("invalid_argument", "latitude 必须在 -90 到 90 之间")
        end
        if not weather_data.valid_longitude(args.longitude) then
            return nil, error_table("invalid_argument", "longitude 必须在 -180 到 180 之间")
        end
        if has_location_arg then
            local reason
            validated_location, reason = weather_data.validate_location(args.location)
            if not validated_location then
                return nil, location_error(weather_data, reason)
            end
        end
    else
        if args.clear_coordinates ~= nil and type(args.clear_coordinates) ~= "boolean" then
            return nil, error_table("invalid_argument", "clear_coordinates 必须是布尔值")
        end
        if has_location_arg then
            local reason
            validated_location, reason = weather_data.validate_location(args.location)
            if not validated_location then
                return nil, location_error(weather_data, reason)
            end
        end
    end

    if args.unit ~= nil and not weather_data.valid_unit(args.unit) then
        return nil, error_table("invalid_argument",
            "unit 只能是 celsius 或 fahrenheit")
    end

    local validated_refresh = nil
    if args.refresh_minutes ~= nil then
        validated_refresh = weather_data.validate_refresh_minutes(args.refresh_minutes)
        if not validated_refresh then
            return nil, error_table("invalid_argument",
                "refresh_minutes 必须是 " .. tostring(weather_data.REFRESH_MIN_MINUTES)
                    .. " 到 " .. tostring(weather_data.REFRESH_MAX_MINUTES) .. " 之间的整数")
        end
    end

    local outcome = {}
    local encoded, saved = store.update_section("weather", function(section)
        local weather = weather_data.normalize(section)
        local old_location = weather.location
        local old_latitude = weather.latitude
        local old_longitude = weather.longitude
        local old_unit = weather.unit

        if args.enabled ~= nil then
            weather.enabled = args.enabled
        end
        if has_lat then
            weather.latitude = args.latitude
            weather.longitude = args.longitude
            weather.location = has_location_arg and validated_location or ""
        else
            if args.clear_coordinates == true or has_location_arg then
                weather.latitude = nil
                weather.longitude = nil
            end
            if has_location_arg then
                weather.location = validated_location
            end
        end
        if args.unit ~= nil then
            weather.unit = args.unit
        end
        if validated_refresh ~= nil then
            weather.refresh_minutes = validated_refresh
        end

        local changed_config = weather.location ~= old_location
            or weather.latitude ~= old_latitude
            or weather.longitude ~= old_longitude
            or weather.unit ~= old_unit
        outcome.cache_cleared = changed_config
        if changed_config then
            weather = weather_data.clear_cache(weather)
        end
        return weather
    end, { touch = true })
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "weather_set",
        cache_cleared = outcome.cache_cleared == true,
        weather = weather_summary(store, saved),
        todo = todo_summary(store, saved),
    }
end

local function action_weather_get(modules, args)
    local store, weather_data = modules.store, modules.weather_data
    if args.refresh ~= nil and type(args.refresh) ~= "boolean" then
        return nil, error_table("invalid_argument", "refresh 必须是布尔值")
    end
    local refresh = args.refresh ~= false
    local state = store.load()
    if not refresh then
        if not state.weather.enabled or not state.weather.data then
            return nil, error_table("not_available", "尚无天气缓存数据")
        end
        return {
            ok = true,
            action = "weather_get",
            refreshed = false,
            weather = state.weather.data,
            updated_at = state.weather.updated_at,
            updated_at_exact = state.weather._updated_at_ms,
            stale = state.weather.error_code ~= nil,
            error_code = state.weather.error_code,
            error = state.weather.error_message,
        }
    end
    if not state.weather.enabled then
        return nil, error_table("disabled", "天气未启用，请先使用 weather_set 启用")
    end
    if not weather_data.has_location(state.weather) then
        return nil, error_table("not_configured",
            "尚未配置天气地点或经纬度，请先使用 weather_set 设置")
    end
    local request_key = weather_data.request_key(state.weather)
    local weather, request_err = request_weather(store, weather_data, state)
    if not weather then
        store.update_section("weather", function(section)
            if weather_data.request_key(section) ~= request_key then
                return nil, { code = "stale", message = "weather settings changed" }
            end
            local updated, changed = weather_data.set_error(section,
                request_err.code or "request_failed", request_err.message or "")
            if not changed then
                return nil, { code = "unchanged", message = "weather error unchanged" }
            end
            return updated
        end)
        return nil, request_err
    end
    local outcome = {}
    local encoded, saved = store.update_section("weather", function(section)
        if weather_data.request_key(section) ~= request_key then
            outcome.config_changed = true
            return nil, { code = "config_changed", message = "weather settings changed" }
        end
        local updated = weather_data.set_data(section, weather)
        if not updated then
            outcome.invalid = true
            return nil, { code = "invalid_response", message = "weather payload invalid" }
        end
        return updated
    end, { touch = true })
    if not encoded then
        if outcome.config_changed then
            return nil, error_table("config_changed", "天气设置刚刚发生变化，请重试")
        end
        if outcome.invalid then
            return nil, error_table("invalid_response", "天气服务响应字段无效")
        end
        return nil, saved
    end
    return {
        ok = true,
        action = "weather_get",
        refreshed = true,
        weather = saved.weather.data,
        updated_at = saved.weather.updated_at,
        updated_at_exact = saved.weather._updated_at_ms,
        todo = todo_summary(store, saved),
    }
end

local function action_todo_list(modules, args)
    local store, todo_data = modules.store, modules.todo_data
    local state = store.load()
    local include_done = args.include_done ~= false
    if args.include_done ~= nil and type(args.include_done) ~= "boolean" then
        return nil, error_table("invalid_argument", "include_done 必须是布尔值")
    end
    local limit = 100
    if args.limit ~= nil then
        local value = args.limit
        if type(value) ~= "number" or value ~= value
                or value == math.huge or value == -math.huge
                or value ~= math.floor(value) or value < 1 or value > 100 then
            return nil, error_table("invalid_argument", "limit 必须是 1 到 100 之间的整数")
        end
        limit = value
    end
    local all = todo_data.sorted_items(state.todo)
    local summary = todo_summary(store, state)
    local filtered = {}
    for _, item in ipairs(all) do
        if include_done or not item.done then
            filtered[#filtered + 1] = item
        end
    end
    local items = {}
    for index = 1, math.min(#filtered, limit) do
        items[index] = filtered[index]
    end
    return {
        ok = true,
        action = "todo_list",
        enabled = summary.enabled,
        revision = summary.revision,
        updated_at = summary.updated_at,
        updated_at_exact = summary.updated_at_exact,
        open_count = summary.open_count,
        done_count = summary.done_count,
        total = summary.total,
        truncated = #filtered > #items,
        items = items,
    }
end

local function action_todo_set_enabled(modules, args)
    local store, todo_data = modules.store, modules.todo_data
    if type(args.enabled) ~= "boolean" then
        return nil, error_table("invalid_argument", "enabled 必须是布尔值")
    end
    local encoded, saved = store.update_section("todo", function(section)
        local todo = todo_data.normalize(section)
        return todo_data.set_enabled(todo, args.enabled)
    end, { touch = true })
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "todo_set_enabled",
        todo = todo_summary(store, saved),
    }
end

local function action_todo_add(modules, args)
    local store, todo_data = modules.store, modules.todo_data
    local title, title_reason = todo_data.validate_title(args.title)
    if not title then
        return nil, title_error(todo_data, title_reason)
    end
    local due, due_reason = todo_data.validate_due(args.due)
    if due_reason then
        return nil, due_error(todo_data, due_reason)
    end
    local outcome = {}
    local encoded, saved = store.update_section("todo", function(section)
        local todo = todo_data.normalize(section)
        local item, code, message = todo_data.add(todo, title, due)
        if not item then
            return nil, error_table(code or "invalid_argument", message or "无法添加待办")
        end
        outcome.item = item
        return todo
    end, { touch = true })
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "todo_add",
        item = {
            id = outcome.item.id,
            title = outcome.item.title,
            done = outcome.item.done,
            due = outcome.item.due,
        },
        todo = todo_summary(store, saved),
    }
end

local function action_todo_update(modules, args)
    local store, todo_data = modules.store, modules.todo_data
    local outcome = {}
    local encoded, saved = store.update_section("todo", function(section)
        local todo = todo_data.normalize(section)
        local item, find_code = todo_data.find(todo, args.id)
        if not item then
            if find_code == "not_found" then
                return nil, error_table("not_found", "未找到该待办")
            end
            return nil, error_table("invalid_argument", "id 必须是有效的待办编号")
        end
        local changes = {}
        local changed = false
        if args.title ~= nil then
            local title, reason = todo_data.validate_title(args.title)
            if not title then
                return nil, title_error(todo_data, reason)
            end
            changes.title = title
            changed = true
        end
        if args.clear_due ~= nil and type(args.clear_due) ~= "boolean" then
            return nil, error_table("invalid_argument", "clear_due 必须是布尔值")
        end
        if args.clear_due == true then
            changes.due_set = true
            changes.due = nil
            changed = true
        elseif args.due ~= nil then
            local due, reason = todo_data.validate_due(args.due)
            if reason then
                return nil, due_error(todo_data, reason)
            end
            changes.due_set = true
            changes.due = due
            changed = true
        end
        if args.done ~= nil then
            if type(args.done) ~= "boolean" then
                return nil, error_table("invalid_argument", "done 必须是布尔值")
            end
            changes.done = args.done
            changed = true
        end
        if not changed then
            return nil, error_table("invalid_argument",
                "请至少提供 title、due、clear_due 或 done 之一")
        end
        local updated = todo_data.update(todo, item.id, changes)
        outcome.id = updated.id
        return todo
    end, { touch = true })
    if not encoded then
        return nil, saved
    end
    local updated, _ = todo_data.find(saved.todo, outcome.id)
    return {
        ok = true,
        action = "todo_update",
        item = updated and {
            id = updated.id,
            title = updated.title,
            done = updated.done,
            due = updated.due,
        } or nil,
        todo = todo_summary(store, saved),
    }
end

local function action_todo_delete(modules, args)
    local store, todo_data = modules.store, modules.todo_data
    if args.confirm ~= true then
        return nil, error_table("confirmation_required",
            "删除待办前必须向用户确认，并在用户同意后传入 confirm=true")
    end
    local outcome = {}
    local encoded, saved = store.update_section("todo", function(section)
        local todo = todo_data.normalize(section)
        local removed, code = todo_data.remove(todo, args.id)
        if not removed then
            if code == "not_found" then
                return nil, error_table("not_found", "未找到该待办")
            end
            return nil, error_table("invalid_argument", "id 必须是有效的待办编号")
        end
        outcome.removed = removed
        return todo
    end, { touch = true })
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "todo_delete",
        removed = outcome.removed,
        todo = todo_summary(store, saved),
    }
end

local function action_todo_clear_done(modules, args)
    local store, todo_data = modules.store, modules.todo_data
    if args.confirm ~= true then
        return nil, error_table("confirmation_required",
            "清空已完成待办前必须向用户确认，并在用户同意后传入 confirm=true")
    end
    local outcome = {}
    local encoded, saved = store.update_section("todo", function(section)
        local todo = todo_data.normalize(section)
        local removed_count = todo_data.clear_done(todo)
        outcome.removed_count = removed_count
        if removed_count == 0 then
            outcome.noop = true
            return nil, { code = "noop", message = "no done todos" }
        end
        return todo
    end, { touch = true })
    if not encoded then
        if outcome.noop then
            local current = store.load()
            return {
                ok = true,
                action = "todo_clear_done",
                removed_count = 0,
                todo = todo_summary(store, current),
            }
        end
        return nil, saved
    end
    return {
        ok = true,
        action = "todo_clear_done",
        removed_count = outcome.removed_count,
        todo = todo_summary(store, saved),
    }
end

local function capsule_item(item)
    return {
        id = item.id,
        text = item.text,
        processed = item.processed == true,
        created_at_ms = item.created_at_ms,
        created_at_exact = item.created_at_exact or item._created_at_ms,
    }
end

local function action_capsule_list(modules, args)
    local store, capsule_data = modules.store, modules.capsule_data
    local state = store.load()
    local include_processed = args.include_processed ~= false
    if args.include_processed ~= nil and type(args.include_processed) ~= "boolean" then
        return nil, error_table("invalid_argument", "include_processed 必须是布尔值")
    end
    local limit = 100
    if args.limit ~= nil then
        local value = args.limit
        if type(value) ~= "number" or value ~= value
                or value == math.huge or value == -math.huge
                or value ~= math.floor(value) or value < 1 or value > 100 then
            return nil, error_table("invalid_argument", "limit 必须是 1 到 100 之间的整数")
        end
        limit = value
    end
    local all = capsule_data.sorted_items(state.capsule)
    local summary = capsule_summary(store, state)
    local filtered = {}
    for _, item in ipairs(all) do
        if include_processed or not item.processed then
            filtered[#filtered + 1] = item
        end
    end
    local items = {}
    for index = 1, math.min(#filtered, limit) do
        items[index] = capsule_item(filtered[index])
    end
    return {
        ok = true,
        action = "capsule_list",
        revision = summary.revision,
        updated_at = summary.updated_at,
        updated_at_exact = summary.updated_at_exact,
        open_count = summary.open_count,
        processed_count = summary.processed_count,
        total = summary.total,
        truncated = #filtered > #items,
        items = items,
    }
end

local function action_capsule_add(modules, args)
    local store, capsule_data = modules.store, modules.capsule_data
    local text, reason = capsule_data.validate_text(args.text)
    if not text then
        return nil, capsule_text_error(capsule_data, reason)
    end
    local outcome = {}
    local encoded, saved = store.update_section("capsule", function(section)
        local capsule = capsule_data.normalize(section)
        local item, code, message = capsule_data.add(capsule, text)
        if not item then
            return nil, error_table(code or "invalid_argument", message or "无法添加闪念")
        end
        outcome.item = item
        return capsule
    end, { touch = true })
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "capsule_add",
        item = capsule_item({
            id = outcome.item.id,
            text = outcome.item.text,
            processed = outcome.item.processed,
            created_at_ms = outcome.item.created_at_ms,
            created_at_exact = outcome.item._created_at_ms,
        }),
        capsule = capsule_summary(store, saved),
    }
end

local function action_capsule_update(modules, args)
    local store, capsule_data = modules.store, modules.capsule_data
    local outcome = {}
    local encoded, saved = store.update_section("capsule", function(section)
        local capsule = capsule_data.normalize(section)
        local item, find_code = capsule_data.find(capsule, args.id)
        if not item then
            if find_code == "not_found" then
                return nil, error_table("not_found", "未找到该闪念")
            end
            return nil, error_table("invalid_argument", "id 必须是有效的闪念编号")
        end
        local changes = {}
        local changed = false
        if args.text ~= nil then
            local text, reason = capsule_data.validate_text(args.text)
            if not text then
                return nil, capsule_text_error(capsule_data, reason)
            end
            changes.text = text
            changed = true
        end
        if args.processed ~= nil then
            if type(args.processed) ~= "boolean" then
                return nil, error_table("invalid_argument", "processed 必须是布尔值")
            end
            changes.processed = args.processed
            changed = true
        end
        if not changed then
            return nil, error_table("invalid_argument",
                "请至少提供 text 或 processed 之一")
        end
        local updated = capsule_data.update(capsule, item.id, changes)
        outcome.id = updated.id
        return capsule
    end, { touch = true })
    if not encoded then
        return nil, saved
    end
    local updated, _ = capsule_data.find(saved.capsule, outcome.id)
    return {
        ok = true,
        action = "capsule_update",
        item = updated and capsule_item({
            id = updated.id,
            text = updated.text,
            processed = updated.processed,
            created_at_ms = updated.created_at_ms,
            created_at_exact = updated._created_at_ms,
        }) or nil,
        capsule = capsule_summary(store, saved),
    }
end

local function action_capsule_delete(modules, args)
    local store, capsule_data = modules.store, modules.capsule_data
    if args.confirm ~= true then
        return nil, error_table("confirmation_required",
            "删除闪念前必须向用户确认，并在用户同意后传入 confirm=true")
    end
    local outcome = {}
    local encoded, saved = store.update_section("capsule", function(section)
        local capsule = capsule_data.normalize(section)
        local removed, code = capsule_data.remove(capsule, args.id)
        if not removed then
            if code == "not_found" then
                return nil, error_table("not_found", "未找到该闪念")
            end
            return nil, error_table("invalid_argument", "id 必须是有效的闪念编号")
        end
        outcome.removed = removed
        return capsule
    end, { touch = true })
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "capsule_delete",
        removed = {
            id = outcome.removed.id,
            text = outcome.removed.text,
            processed = outcome.removed.processed == true,
        },
        capsule = capsule_summary(store, saved),
    }
end

local function action_capsule_clear_processed(modules, args)
    local store, capsule_data = modules.store, modules.capsule_data
    if args.confirm ~= true then
        return nil, error_table("confirmation_required",
            "清空已整理闪念前必须向用户确认，并在用户同意后传入 confirm=true")
    end
    local outcome = {}
    local encoded, saved = store.update_section("capsule", function(section)
        local capsule = capsule_data.normalize(section)
        local removed_count = capsule_data.clear_processed(capsule)
        outcome.removed_count = removed_count
        if removed_count == 0 then
            outcome.noop = true
            return nil, { code = "noop", message = "no processed capsules" }
        end
        return capsule
    end, { touch = true })
    if not encoded then
        if outcome.noop then
            local current = store.load()
            return {
                ok = true,
                action = "capsule_clear_processed",
                removed_count = 0,
                capsule = capsule_summary(store, current),
            }
        end
        return nil, saved
    end
    return {
        ok = true,
        action = "capsule_clear_processed",
        removed_count = outcome.removed_count,
        capsule = capsule_summary(store, saved),
    }
end

local actions = {
    status = action_status,
    weather_set = action_weather_set,
    weather_get = action_weather_get,
    todo_list = action_todo_list,
    todo_set_enabled = action_todo_set_enabled,
    todo_add = action_todo_add,
    todo_update = action_todo_update,
    todo_delete = action_todo_delete,
    todo_clear_done = action_todo_clear_done,
    capsule_list = action_capsule_list,
    capsule_add = action_capsule_add,
    capsule_update = action_capsule_update,
    capsule_delete = action_capsule_delete,
    capsule_clear_processed = action_capsule_clear_processed,
}

local function run()
    if type(args) ~= "table" then
        return nil, error_table("invalid_argument", "args 必须是 JSON 对象")
    end
    local action = args.action
    if type(action) ~= "string" or action == "" then
        return nil, error_table("invalid_argument", "args.action 不能为空")
    end
    local handler = actions[action]
    if not handler then
        return nil, error_table("invalid_tool", "未知的个人助手操作：" .. tostring(action))
    end
    local modules, modules_err = load_modules()
    if not modules then
        return nil, modules_err
    end
    return handler(modules, args)
end

local called, result, err = xpcall(run, debug.traceback)
if not called then
    local detail = tostring(result)
    if #detail > 300 then
        detail = detail:sub(1, 300)
    end
    return nil, error_table("internal_error", "个人助手脚本执行失败：" .. detail)
end
return result, err
