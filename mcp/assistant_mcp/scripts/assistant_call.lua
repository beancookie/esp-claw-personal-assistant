-- Device-side personal assistant tool for the assistant_mcp DATA Skill.
--
-- Weather settings/cache and todo items live only on the device in
-- <DATA>/data/personal_assistant/assistant.json. This script reuses the
-- personal_assistant `assistant_store.lua` module so validation, limits, atomic writes and legacy
-- migration stay identical to the device page and worker.
--
-- Usage (from the Agent via lua_exec):
--   args = { action = "todo_list" }
--   args = { action = "todo_add", title = "买牛奶", due = "2026-12-31" }
--
-- Destructive actions (`todo_delete`, `todo_clear_done`) require confirm=true
-- after the user explicitly agrees in the conversation.

local storage = require("storage")
local json_ok, json = pcall(require, "json")
local http_ok, http = pcall(require, "http")

local MAX_RESPONSE_BYTES = 64 * 1024
local HTTP_TIMEOUT_MS = 10000
local MAX_LOCATION_CHARS = 80
local MAX_TODO_TITLE_CHARS = 120
local MAX_TODO_DUE_CHARS = 32
local MIN_REFRESH_MINUTES = 5
local MAX_REFRESH_MINUTES = 360

local function error_table(code, message, extra)
    local value = { code = code, message = message }
    if type(extra) == "table" then
        for key, item in pairs(extra) do
            if value[key] == nil then value[key] = item end
        end
    end
    return value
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
    return trim((value:gsub("[%c]+", " ")))
end

local function char_count(text)
    if type(text) ~= "string" then
        return 0
    end
    local count = 0
    for _ in text:gmatch("[%z\1-\127\194-\244][\128-\191]*") do
        count = count + 1
    end
    return count
end

local function finite_number(value)
    return type(value) == "number" and value == value
        and value ~= math.huge and value ~= -math.huge
end

local function valid_latitude(value)
    return finite_number(value) and value >= -90 and value <= 90
end

local function valid_longitude(value)
    return finite_number(value) and value >= -180 and value <= 180
end

local function load_store()
    local script_dir = storage.join_path(
        storage.get_root_dir(), "apps", "personal_assistant", "scripts")
    package.path = script_dir .. "/?.lua;" .. package.path
    local ok, module = pcall(require, "assistant_store")
    if not ok or type(module) ~= "table" or type(module.load) ~= "function"
            or type(module.snapshot) ~= "function" then
        return nil, error_table("store_unavailable",
            "personal_assistant assistant_store.lua is unavailable: " .. tostring(module))
    end
    return module
end

local function require_json()
    if json_ok and type(json) == "table" and type(json.decode) == "function"
            and type(json.encode) == "function" then
        return json
    end
    return nil, error_table("no_json", "json module is unavailable")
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
        open_count = snapshot.todo.open_count,
        done_count = snapshot.todo.done_count,
        total = snapshot.todo.open_count + snapshot.todo.done_count,
    }
end

local function action_status(store)
    local state = store.load()
    return {
        ok = true,
        action = "status",
        weather = weather_summary(store, state),
        todo = todo_summary(store, state),
    }
end

local function validate_weather_data(weather)
    if type(weather) ~= "table" then
        return false
    end
    if not finite_number(weather.temperature) then
        return false
    end
    if weather.location ~= nil and type(weather.location) ~= "string" then
        return false
    end
    if weather.unit ~= "celsius" and weather.unit ~= "fahrenheit" then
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

local function request_weather(store, state)
    if not http_ok or type(http) ~= "table" or type(http.request) ~= "function" then
        return nil, error_table("http_unavailable", "http module is unavailable")
    end
    local codec, codec_err = require_json()
    if not codec then
        return nil, codec_err
    end
    local url = store.weather_endpoint_from_config()
    if not url then
        return nil, error_table("not_configured",
            "局域网服务地址未配置（/data/personal_assistant/config.json 缺少 tts_url）")
    end
    local body = store.weather_request_body(state)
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
    if tonumber(decoded.version) ~= 1 or not validate_weather_data(decoded.weather) then
        return nil, error_table("invalid_response", "天气服务响应字段无效")
    end
    return decoded.weather
end

local function action_weather_set(store, args)
    local state = store.load()
    local weather = state.weather
    local changed_config = false

    if args.enabled ~= nil then
        if type(args.enabled) ~= "boolean" then
            return nil, error_table("invalid_argument", "enabled 必须是布尔值")
        end
        weather.enabled = args.enabled
    end

    local has_lat = args.latitude ~= nil
    local has_lon = args.longitude ~= nil
    if has_lat ~= has_lon then
        return nil, error_table("invalid_argument", "latitude 与 longitude 必须同时提供")
    end

    local old_location = weather.location
    local old_latitude = weather.latitude
    local old_longitude = weather.longitude
    local old_unit = weather.unit

    if has_lat then
        if not valid_latitude(args.latitude) then
            return nil, error_table("invalid_argument", "latitude 必须在 -90 到 90 之间")
        end
        if not valid_longitude(args.longitude) then
            return nil, error_table("invalid_argument", "longitude 必须在 -180 到 180 之间")
        end
        weather.latitude = args.latitude
        weather.longitude = args.longitude
        if args.location ~= nil then
            if type(args.location) ~= "string" then
                return nil, error_table("invalid_argument", "location 必须是字符串")
            end
            local location = single_line(args.location)
            if char_count(location) > MAX_LOCATION_CHARS then
                return nil, error_table("invalid_argument",
                    "location 不能超过 " .. tostring(MAX_LOCATION_CHARS) .. " 个字符")
            end
            weather.location = location
        else
            weather.location = ""
        end
    else
        if args.clear_coordinates ~= nil and type(args.clear_coordinates) ~= "boolean" then
            return nil, error_table("invalid_argument", "clear_coordinates 必须是布尔值")
        end
        if args.clear_coordinates == true or args.location ~= nil then
            weather.latitude = nil
            weather.longitude = nil
        end
        if args.location ~= nil then
            if type(args.location) ~= "string" then
                return nil, error_table("invalid_argument", "location 必须是字符串")
            end
            local location = single_line(args.location)
            if char_count(location) > MAX_LOCATION_CHARS then
                return nil, error_table("invalid_argument",
                    "location 不能超过 " .. tostring(MAX_LOCATION_CHARS) .. " 个字符")
            end
            weather.location = location
        end
    end

    if args.unit ~= nil then
        if args.unit ~= "celsius" and args.unit ~= "fahrenheit" then
            return nil, error_table("invalid_argument",
                "unit 只能是 celsius 或 fahrenheit")
        end
        weather.unit = args.unit
    end

    if args.refresh_minutes ~= nil then
        local minutes = args.refresh_minutes
        if not finite_number(minutes) or minutes ~= math.floor(minutes)
                or minutes < MIN_REFRESH_MINUTES or minutes > MAX_REFRESH_MINUTES then
            return nil, error_table("invalid_argument",
                "refresh_minutes 必须是 " .. tostring(MIN_REFRESH_MINUTES)
                    .. " 到 " .. tostring(MAX_REFRESH_MINUTES) .. " 之间的整数")
        end
        weather.refresh_minutes = minutes
    end

    if weather.location ~= old_location or weather.latitude ~= old_latitude
            or weather.longitude ~= old_longitude or weather.unit ~= old_unit then
        changed_config = true
        store.clear_weather_cache(state)
    end
    local encoded, saved = store.commit(state)
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "weather_set",
        cache_cleared = changed_config,
        weather = weather_summary(store, saved),
        todo = todo_summary(store, saved),
    }
end

local function action_weather_get(store, args)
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
            stale = state.weather.error_code ~= nil,
            error_code = state.weather.error_code,
            error = state.weather.error_message,
        }
    end
    if not state.weather.enabled then
        return nil, error_table("disabled", "天气未启用，请先使用 weather_set 启用")
    end
    if not store.weather_has_location(state) then
        return nil, error_table("not_configured",
            "尚未配置天气地点或经纬度，请先使用 weather_set 设置")
    end
    local request_key = store.weather_request_key(state)
    local weather, request_err = request_weather(store, state)
    if not weather then
        local fresh = store.load()
        if store.weather_request_key(fresh) == request_key then
            store.set_weather_error(fresh, request_err.code or "request_failed",
                request_err.message or "")
            store.save(fresh)
        end
        return nil, request_err
    end
    local fresh = store.load()
    if store.weather_request_key(fresh) ~= request_key then
        return nil, error_table("config_changed", "天气设置刚刚发生变化，请重试")
    end
    if not store.set_weather_data(fresh, weather) then
        return nil, error_table("invalid_response", "天气服务响应字段无效")
    end
    local encoded, saved = store.commit(fresh)
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "weather_get",
        refreshed = true,
        weather = saved.weather.data,
        updated_at = saved.weather.updated_at,
        todo = todo_summary(store, saved),
    }
end

local function action_todo_list(store, args)
    local state = store.load()
    local include_done = args.include_done ~= false
    if args.include_done ~= nil and type(args.include_done) ~= "boolean" then
        return nil, error_table("invalid_argument", "include_done 必须是布尔值")
    end
    local limit = 100
    if args.limit ~= nil then
        if not finite_number(args.limit) or args.limit ~= math.floor(args.limit)
                or args.limit < 1 or args.limit > 100 then
            return nil, error_table("invalid_argument", "limit 必须是 1 到 100 之间的整数")
        end
        limit = args.limit
    end
    local all = store.sorted_todo_items(state)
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
        open_count = summary.open_count,
        done_count = summary.done_count,
        total = summary.total,
        truncated = #filtered > #items,
        items = items,
    }
end

local function action_todo_set_enabled(store, args)
    if type(args.enabled) ~= "boolean" then
        return nil, error_table("invalid_argument", "enabled 必须是布尔值")
    end
    local state = store.load()
    state.todo.enabled = args.enabled
    store.touch_todo(state)
    local encoded, saved = store.commit(state)
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "todo_set_enabled",
        todo = todo_summary(store, saved),
    }
end

local function validate_title(raw)
    if type(raw) ~= "string" then
        return nil, error_table("invalid_argument", "title 必须是字符串")
    end
    local title = single_line(raw)
    if title == "" then
        return nil, error_table("invalid_argument", "待办内容不能为空")
    end
    if char_count(title) > MAX_TODO_TITLE_CHARS then
        return nil, error_table("invalid_argument",
            "待办内容不能超过 " .. tostring(MAX_TODO_TITLE_CHARS) .. " 个字符")
    end
    return title
end

local function validate_due(raw)
    if raw == nil then
        return nil
    end
    if type(raw) ~= "string" then
        return nil, error_table("invalid_argument", "due 必须是字符串")
    end
    local due = single_line(raw)
    if due == "" then
        return nil
    end
    if char_count(due) > MAX_TODO_DUE_CHARS then
        return nil, error_table("invalid_argument",
            "due 不能超过 " .. tostring(MAX_TODO_DUE_CHARS) .. " 个字符")
    end
    return due
end

local function action_todo_add(store, args)
    local title, title_err = validate_title(args.title)
    if not title then
        return nil, title_err
    end
    local due, due_err = validate_due(args.due)
    if due_err then
        return nil, due_err
    end
    local state = store.load()
    local item, code, message = store.add_todo(state, title, due)
    if not item then
        return nil, error_table(code or "invalid_argument", message or "无法添加待办")
    end
    local encoded, saved = store.commit(state)
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "todo_add",
        item = {
            id = item.id,
            title = item.title,
            done = item.done,
            due = item.due,
        },
        todo = todo_summary(store, saved),
    }
end

local function action_todo_update(store, args)
    local state = store.load()
    local item, find_code = store.find_todo(state, args.id)
    if not item then
        if find_code == "not_found" then
            return nil, error_table("not_found", "未找到该待办")
        end
        return nil, error_table("invalid_argument", "id 必须是有效的待办编号")
    end
    local changed = false
    if args.title ~= nil then
        local title, title_err = validate_title(args.title)
        if not title then
            return nil, title_err
        end
        item.title = title
        changed = true
    end
    if args.clear_due ~= nil and type(args.clear_due) ~= "boolean" then
        return nil, error_table("invalid_argument", "clear_due 必须是布尔值")
    end
    if args.clear_due == true then
        item.due = nil
        changed = true
    elseif args.due ~= nil then
        local due, due_err = validate_due(args.due)
        if due_err then
            return nil, due_err
        end
        item.due = due
        changed = true
    end
    if args.done ~= nil then
        if type(args.done) ~= "boolean" then
            return nil, error_table("invalid_argument", "done 必须是布尔值")
        end
        item.done = args.done
        changed = true
    end
    if not changed then
        return nil, error_table("invalid_argument",
            "请至少提供 title、due、clear_due 或 done 之一")
    end
    store.touch_todo(state)
    local encoded, saved = store.commit(state)
    if not encoded then
        return nil, saved
    end
    local updated, _ = store.find_todo(saved, item.id)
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

local function action_todo_delete(store, args)
    if args.confirm ~= true then
        return nil, error_table("confirmation_required",
            "删除待办前必须向用户确认，并在用户同意后传入 confirm=true")
    end
    local state = store.load()
    local item, find_code = store.find_todo(state, args.id)
    if not item then
        if find_code == "not_found" then
            return nil, error_table("not_found", "未找到该待办")
        end
        return nil, error_table("invalid_argument", "id 必须是有效的待办编号")
    end
    local removed = {
        id = item.id,
        title = item.title,
        done = item.done,
        due = item.due,
    }
    local index = nil
    for position, candidate in ipairs(state.todo.items) do
        if candidate.id == removed.id then
            index = position
            break
        end
    end
    if index then
        table.remove(state.todo.items, index)
    end
    store.touch_todo(state)
    local encoded, saved = store.commit(state)
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "todo_delete",
        removed = removed,
        todo = todo_summary(store, saved),
    }
end

local function action_todo_clear_done(store, args)
    if args.confirm ~= true then
        return nil, error_table("confirmation_required",
            "清空已完成待办前必须向用户确认，并在用户同意后传入 confirm=true")
    end
    local state = store.load()
    local kept = {}
    local removed_count = 0
    for _, item in ipairs(state.todo.items) do
        if item.done then
            removed_count = removed_count + 1
        else
            kept[#kept + 1] = item
        end
    end
    if removed_count == 0 then
        return {
            ok = true,
            action = "todo_clear_done",
            removed_count = 0,
            todo = todo_summary(store, state),
        }
    end
    state.todo.items = kept
    store.touch_todo(state)
    local encoded, saved = store.commit(state)
    if not encoded then
        return nil, saved
    end
    return {
        ok = true,
        action = "todo_clear_done",
        removed_count = removed_count,
        todo = todo_summary(store, saved),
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
    local store, store_err = load_store()
    if not store then
        return nil, store_err
    end
    return handler(store, args)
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
