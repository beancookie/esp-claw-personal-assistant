-- Deployment helper for personal_assistant, executed from a temporary scheduler rule
-- written by http_deploy.py.
--
-- It performs the device-side steps that the HTTP control plane cannot do
-- directly: stopping the router-started page before an update, storing one
-- test reply, reporting status, starting the page, and installing or removing
-- the router rules.
--
-- Actions: stop, start, show, status, migrate, cleanup_legacy, install_rule,
-- remove_rule, remove_data.

local app = require("app")
local router = require("router")
local runtime = require("runtime")
local storage = require("storage")
local time = require("time")

local APP_ID = "personal_assistant"
local LEGACY_APP_ID = "reply_viewer"
local RULE_ID = "personal_assistant_relay"
local ANCHOR_RULE_ID = "agent_out_message"
local QUESTION_RULE_ID = "personal_assistant_question"
local QUESTION_ANCHOR_RULE_ID = "im_any_message_agent"
local STARTUP_RULE_ID = "personal_assistant_startup"
local LEGACY_RULE_ID = "reply_viewer_relay"
local LEGACY_QUESTION_RULE_ID = "reply_viewer_question"
local LEGACY_STARTUP_RULE_ID = "reply_viewer_startup"

local DATA_ROOT = storage.get_root_dir()
local DATA_PARENT = storage.join_path(DATA_ROOT, "data")
local APP_ROOT = storage.join_path(DATA_ROOT, "apps", APP_ID)
local DATA_DIR = storage.join_path(DATA_PARENT, APP_ID)
local REPLY_DIR = storage.join_path(DATA_DIR, "replies")
local STOP_PATH = storage.join_path(DATA_DIR, "stop")
local LEGACY_APP_ROOT = storage.join_path(DATA_ROOT, "apps", LEGACY_APP_ID)
local LEGACY_DATA_DIR = storage.join_path(DATA_ROOT, LEGACY_APP_ID)
local LEGACY_STOP_PATH = storage.join_path(LEGACY_DATA_DIR, "stop")
local RELAY_PATH = storage.join_path(APP_ROOT, "scripts", "relay.lua")
local QUESTION_PATH = storage.join_path(APP_ROOT, "scripts", "question.lua")
local AUTOSTART_PATH = storage.join_path(APP_ROOT, "scripts", "autostart.lua")
local CONFIG_PATH = storage.join_path(DATA_DIR, "config.json")
local REPLY_PATTERN = "^reply_%x+%.txt$"
local PART_SUFFIX = ".part"
local DEFAULT_HISTORY_LIMIT = 1
local HISTORY_LIMIT_MIN, HISTORY_LIMIT_MAX = 1, 50
local RULE_TIMEOUT_MS = 3000
local DEFAULT_STOP_TIMEOUT_MS = 35000
local SHOW_MAX_BYTES = 24576
local MAX_NAME_ATTEMPTS = 1000

local function mkdir_dir(path)
    local made, err = storage.mkdir(path)
    if not made and not storage.exists(path) then
        return nil, err
    end
    return true
end

local function ensure_data_root()
    local ok, err = mkdir_dir(DATA_PARENT)
    if not ok then
        return nil, {
            code = "storage_error",
            message = "cannot create " .. DATA_PARENT,
            detail = err and err.message,
        }
    end
    ok, err = mkdir_dir(DATA_DIR)
    if not ok then
        return nil, {
            code = "storage_error",
            message = "cannot create " .. DATA_DIR,
            detail = err and err.message,
        }
    end
    return true
end

local function app_entry_by_id(app_id)
    local entries = app.list()
    if type(entries) ~= "table" then
        return nil
    end
    for _, entry in ipairs(entries) do
        if type(entry) == "table" and entry.app_id == app_id then
            return entry
        end
    end
    return nil
end

local function app_entry()
    return app_entry_by_id(APP_ID)
end

local function reply_names()
    local items = storage.listdir(REPLY_DIR)
    if not items then
        return {}
    end
    local names = {}
    for _, entry in ipairs(items) do
        if entry.type == "file" and entry.name:match(REPLY_PATTERN) then
            names[#names + 1] = entry.name
        end
    end
    table.sort(names)
    return names
end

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

local function history_limit()
    local file = io.open(CONFIG_PATH, "rb")
    if not file then
        return DEFAULT_HISTORY_LIMIT
    end
    local raw = file:read("a")
    file:close()
    if type(raw) ~= "string" or raw == "" then
        return DEFAULT_HISTORY_LIMIT
    end
    local ok_json, json = pcall(require, "json")
    if not ok_json or type(json) ~= "table" or type(json.decode) ~= "function" then
        return DEFAULT_HISTORY_LIMIT
    end
    local ok, decoded = pcall(json.decode, raw)
    if not ok or type(decoded) ~= "table" then
        return DEFAULT_HISTORY_LIMIT
    end
    local value = decoded.history_limit
    if type(value) == "string" then
        value = tonumber(value)
    end
    if type(value) ~= "number" or value ~= value
            or value == math.huge or value == -math.huge then
        return DEFAULT_HISTORY_LIMIT
    end
    value = math.floor(value + 0.5)
    return math.max(HISTORY_LIMIT_MIN, math.min(HISTORY_LIMIT_MAX, value))
end

local function write_file(path, content)
    local partial = path .. PART_SUFFIX
    local file = io.open(partial, "wb")
    if not file then
        return nil, {code = "storage_error", message = "cannot write " .. partial}
    end
    local wrote = file:write(content)
    local closed = file:close()
    if not wrote or not closed then
        os.remove(partial)
        return nil, {code = "storage_error", message = "cannot write " .. partial}
    end
    if not os.rename(partial, path) then
        os.remove(partial)
        return nil, {code = "storage_error", message = "cannot publish " .. path}
    end
    return true
end

local function publish(text)
    local ready, root_err = ensure_data_root()
    if not ready then
        return nil, root_err
    end
    local made, mkdir_err = mkdir_dir(REPLY_DIR)
    if not made then
        return nil, {
            code = "storage_error",
            message = "cannot create " .. REPLY_DIR,
            detail = mkdir_err and mkdir_err.message,
        }
    end
    if #text > SHOW_MAX_BYTES then
        text = utf8_prefix(text, SHOW_MAX_BYTES)
    end
    local epoch = os.time and os.time() or 0
    if type(epoch) ~= "number" or epoch ~= epoch then
        epoch = 0
    end
    local reply_time = tostring(math.floor(epoch))

    local stamp = time.millis()
    local name, final, tname, tfinal
    for _ = 1, MAX_NAME_ATTEMPTS do
        name = string.format("reply_%08x.txt", stamp)
        final = storage.join_path(REPLY_DIR, name)
        local hex = name:match("^reply_(%x+)%.txt$")
        tname = hex and ("time_" .. hex .. ".txt") or nil
        tfinal = tname and storage.join_path(REPLY_DIR, tname) or nil
        if not storage.exists(final) and (not tfinal or not storage.exists(tfinal)) then
            break
        end
        stamp = stamp + 1
        final, tname, tfinal = nil, nil, nil
    end
    if not final then
        return nil, {code = "storage_error", message = "cannot allocate a reply file name"}
    end

    local ok, write_err = write_file(tfinal, reply_time)
    if not ok then
        return nil, write_err
    end
    ok, write_err = write_file(final, text)
    if not ok then
        os.remove(tfinal)
        return nil, write_err
    end

    local keep_names, keep_stamps = {}, {}
    local limit = history_limit()
    local names = reply_names()
    for index = math.max(1, #names - limit + 1), #names do
        keep_names[names[index]] = true
        local hex = names[index]:match("^reply_(%x+)%.txt$")
        if hex then
            keep_stamps[hex] = true
        end
    end
    keep_names[name] = true
    local own_hex = name:match("^reply_(%x+)%.txt$")
    if own_hex then
        keep_stamps[own_hex] = true
    end
    for _, entry in ipairs(storage.listdir(REPLY_DIR) or {}) do
        if entry.type == "file" then
            local hex
            if entry.name:match(REPLY_PATTERN) then
                if not keep_names[entry.name] then
                    os.remove(storage.join_path(REPLY_DIR, entry.name))
                end
            else
                hex = entry.name:match("^question_(%x+)%.txt$")
                    or entry.name:match("^label_(%x+)%.txt$")
                    or entry.name:match("^time_(%x+)%.txt$")
                if hex and not keep_stamps[hex] then
                    os.remove(storage.join_path(REPLY_DIR, entry.name))
                end
            end
        end
    end
    return final
end

local function write_stop_marker(path, directory)
    local made, mkdir_err = mkdir_dir(directory)
    if not made then
        return nil, {
            code = "storage_error",
            message = "cannot create " .. directory,
            detail = mkdir_err and mkdir_err.message,
        }
    end
    local file = io.open(path, "wb")
    if not file then
        return nil, {code = "storage_error", message = "cannot write " .. path}
    end
    file:close()
    return true
end

local function action_stop()
    local timeout = tonumber(args.timeout_ms) or DEFAULT_STOP_TIMEOUT_MS
    local targets = {}

    local new_entry = app_entry_by_id(APP_ID)
    if new_entry and new_entry.running then
        local ready, root_err = ensure_data_root()
        if not ready then
            return nil, root_err
        end
        local ok, marker_err = write_stop_marker(STOP_PATH, DATA_DIR)
        if not ok then
            return nil, marker_err
        end
        targets[#targets + 1] = {app_id = APP_ID, stop_path = STOP_PATH}
    else
        os.remove(STOP_PATH)
    end

    local legacy_entry = app_entry_by_id(LEGACY_APP_ID)
    if legacy_entry and legacy_entry.running then
        local ok, marker_err = write_stop_marker(LEGACY_STOP_PATH, LEGACY_DATA_DIR)
        if not ok then
            return nil, marker_err
        end
        targets[#targets + 1] = {app_id = LEGACY_APP_ID, stop_path = LEGACY_STOP_PATH}
    else
        os.remove(LEGACY_STOP_PATH)
    end

    if #targets == 0 then
        local installed = app_entry_by_id(APP_ID) or app_entry_by_id(LEGACY_APP_ID)
        return {status = installed and "not_running" or "not_installed"}
    end

    local began = time.millis()
    while true do
        local remaining = {}
        for _, target in ipairs(targets) do
            local current = app_entry_by_id(target.app_id)
            if current and current.running then
                remaining[#remaining + 1] = target
            end
        end
        if #remaining == 0 then
            local stopped = {}
            for _, target in ipairs(targets) do
                os.remove(target.stop_path)
                stopped[#stopped + 1] = target.app_id
            end
            return {status = "stopped", waited_ms = time.elapsed_ms(began), stopped = stopped}
        end
        if time.elapsed_ms(began) >= timeout then
            local running = {}
            for _, target in ipairs(remaining) do
                running[#running + 1] = target.app_id
            end
            return {
                status = "timeout",
                message = "the page is still running; close it on the device and retry",
                running = running,
            }
        end
        time.sleep_ms(250)
    end
end

local function action_start()
    local entry = app_entry()
    if entry and entry.running then
        return {status = "running", app_id = APP_ID}
    end
    if not storage.exists(APP_ROOT) then
        return nil, {code = "not_found", message = "install the App before starting it"}
    end
    local scripts = {
        "main.lua",
        "relay.lua",
        "question.lua",
        "autostart.lua",
        "core/common.lua",
        "core/input.lua",
        "core/navigation.lua",
        "core/paths.lua",
        "chat/battery.lua",
        "chat/config.lua",
        "chat/controller.lua",
        "chat/layout.lua",
        "chat/markdown.lua",
        "chat/monitor.lua",
        "chat/notify.lua",
        "chat/render.lua",
        "chat/store.lua",
        "chat/text.lua",
        "chat/theme.lua",
        "assistant/capsule_data.lua",
        "assistant/music_library.lua",
        "assistant/page_capsule.lua",
        "assistant/page_music.lua",
        "assistant/page_todo.lua",
        "assistant/page_weather.lua",
        "assistant/pages.lua",
        "assistant/render.lua",
        "assistant/store.lua",
        "assistant/todo_data.lua",
        "assistant/weather_data.lua",
        "assistant/weather_refresh.lua",
        "assistant/weather_worker.lua",
        "voice/amplifier.lua",
        "voice/tts.lua",
        "voice/tts_worker.lua",
        "diagnostics/device_log.lua",
        "diagnostics/device_log_worker.lua",
    }
    for _, name in ipairs(scripts) do
        local path = storage.join_path(APP_ROOT, "scripts", name)
        if not storage.exists(path) then
            return nil, {code = "not_found", message = "missing App script: " .. path}
        end
        local checked, check_err = runtime.check({path = path})
        if not checked then
            return nil, check_err
        end
    end
    local published, publish_err = app.publish(APP_ID)
    if not published then
        return nil, publish_err or {
            code = "publish_failed",
            message = "cannot publish the App package",
        }
    end
    entry = app_entry()
    if not entry then
        return nil, {
            code = "not_found",
            message = "the App package is not registered after publishing",
        }
    end
    local started, err = app.start(APP_ID, {replace = true})
    if not started then
        return nil, err
    end
    local began = time.millis()
    local running = false
    while time.elapsed_ms(began) < 3000 do
        local current = app_entry()
        if current and current.running then
            running = true
            break
        end
        time.sleep_ms(100)
    end
    return {
        status = running and "started" or "starting",
        app_id = APP_ID,
        running = running,
        job_id = started.job_id,
    }
end

local function action_show()
    local text = type(args.text) == "string" and args.text or nil
    if not text then
        return nil, {code = "invalid_argument", message = "args.text is required"}
    end
    text = text:gsub("^%s+", ""):gsub("%s+$", "")
    if text == "" then
        return nil, {code = "invalid_argument", message = "args.text is empty"}
    end
    local path, err = publish(text)
    if not path then
        return nil, err
    end
    return {status = "queued", path = path}
end

local function read_file(path)
    local file = io.open(path, "rb")
    if not file then
        return nil
    end
    local content = file:read("a")
    file:close()
    if type(content) ~= "string" then
        return nil
    end
    return content
end

local function copy_tree(source, target, stats)
    local made, mkdir_err = mkdir_dir(target)
    if not made then
        return nil, {
            code = "storage_error",
            message = "cannot create " .. target,
            detail = mkdir_err and mkdir_err.message,
        }
    end
    local items = storage.listdir(source)
    if not items then
        return nil, {code = "storage_error", message = "cannot list " .. source}
    end
    for _, entry in ipairs(items) do
        local name = entry.name
        if type(name) == "string" and name ~= "stop" and not name:match("%.part$") then
            local from = storage.join_path(source, name)
            local to = storage.join_path(target, name)
            if entry.type == "dir" then
                local ok, copy_err = copy_tree(from, to, stats)
                if not ok then
                    return nil, copy_err
                end
            elseif entry.type == "file" then
                stats.source_files = stats.source_files + 1
                if storage.exists(to) then
                    stats.existing_files = stats.existing_files + 1
                else
                    local content = read_file(from)
                    if content == nil then
                        return nil, {code = "storage_error", message = "cannot read " .. from}
                    end
                    local ok, write_err = write_file(to, content)
                    if not ok then
                        return nil, write_err
                    end
                    stats.copied_files = stats.copied_files + 1
                end
            end
        end
    end
    return true
end

local function action_migrate()
    if not storage.exists(LEGACY_DATA_DIR) then
        return {status = "no_legacy_data", copied_files = 0}
    end
    local ready, root_err = ensure_data_root()
    if not ready then
        return nil, root_err
    end
    local stats = {source_files = 0, copied_files = 0, existing_files = 0}
    local ok, copy_err = copy_tree(LEGACY_DATA_DIR, DATA_DIR, stats)
    if not ok then
        return nil, copy_err
    end
    return {
        status = "migrated",
        source = LEGACY_DATA_DIR,
        target = DATA_DIR,
        source_files = stats.source_files,
        copied_files = stats.copied_files,
        existing_files = stats.existing_files,
    }
end

local function action_remove_legacy_app()
    if not storage.exists(LEGACY_APP_ROOT) then
        return {status = "absent"}
    end
    local removed, remove_err = storage.remove_tree(LEGACY_APP_ROOT)
    if not removed then
        return nil, remove_err
    end
    return {status = "removed"}
end

local function action_cleanup_legacy()
    local rules_removed = {}
    local rules = router.list()
    if type(rules) == "table" then
        local present = {}
        for _, rule in ipairs(rules) do
            present[rule.id] = true
        end
        for _, id in ipairs({LEGACY_RULE_ID, LEGACY_QUESTION_RULE_ID, LEGACY_STARTUP_RULE_ID}) do
            if present[id] then
                local removed, remove_err = router.remove(id)
                if not removed then
                    return nil, remove_err
                end
                rules_removed[#rules_removed + 1] = id
            end
        end
    end
    local app_removed = false
    if storage.exists(LEGACY_APP_ROOT) then
        local removed, remove_err = storage.remove_tree(LEGACY_APP_ROOT)
        if not removed then
            return nil, remove_err
        end
        app_removed = true
    end
    local data_removed = false
    if storage.exists(LEGACY_DATA_DIR) then
        local removed, remove_err = storage.remove_tree(LEGACY_DATA_DIR)
        if not removed then
            return nil, remove_err
        end
        data_removed = true
    end
    return {
        status = "cleaned",
        rules_removed = rules_removed,
        app_removed = app_removed,
        data_removed = data_removed,
    }
end

local function rule_state(rules, rule_id, anchor_id)
    local state = "missing"
    if type(rules) ~= "table" then
        return state
    end
    local rule_index, anchor_index
    for index, rule in ipairs(rules) do
        if rule.id == rule_id then rule_index = index end
        if rule.id == anchor_id then anchor_index = index end
    end
    if rule_index then
        if not anchor_id then
            state = "installed"
        elseif not anchor_index then
            state = "unanchored"
        elseif rule_index < anchor_index then
            state = "installed"
        else
            state = "misplaced"
        end
    end
    return state
end

local function action_status()
    local entry = app_entry()
    local legacy_entry = app_entry_by_id(LEGACY_APP_ID)
    local names = reply_names()
    local latest = names[#names]
    local latest_size, latest_path, latest_question, latest_label, latest_time
    if latest then
        latest_path = storage.join_path(REPLY_DIR, latest)
        local info = storage.stat(latest_path)
        latest_size = info and info.size or nil
        local stamp = latest:match("^reply_(%x+)%.txt$")
        if stamp then
            local question_path = storage.join_path(REPLY_DIR, "question_" .. stamp .. ".txt")
            latest_question = storage.exists(question_path) and question_path or nil
            local label_path = storage.join_path(REPLY_DIR, "label_" .. stamp .. ".txt")
            latest_label = storage.exists(label_path) and label_path or nil
            local time_path = storage.join_path(REPLY_DIR, "time_" .. stamp .. ".txt")
            latest_time = storage.exists(time_path) and time_path or nil
        end
    end

    local rules = router.list()
    local relay_state = rule_state(rules, RULE_ID, ANCHOR_RULE_ID)
    local question_rule_state = rule_state(rules, QUESTION_RULE_ID, QUESTION_ANCHOR_RULE_ID)
    local startup_rule_state = rule_state(rules, STARTUP_RULE_ID)

    return {
        installed = entry ~= nil,
        running = entry and entry.running or false,
        run_mode = entry and entry.run_mode or nil,
        visible = entry and entry.visible or nil,
        rule = relay_state,
        question_rule = question_rule_state,
        startup_rule = startup_rule_state,
        replies = #names,
        latest = latest,
        latest_bytes = latest_size,
        latest_question = latest_question,
        latest_label = latest_label,
        latest_time = latest_time,
        history_limit = history_limit(),
        stop_marker = storage.exists(STOP_PATH),
        relay_present = storage.exists(RELAY_PATH),
        question_script_present = storage.exists(QUESTION_PATH),
        autostart_script_present = storage.exists(AUTOSTART_PATH),
        data_root = DATA_DIR,
        data_present = storage.exists(DATA_DIR),
        config_present = storage.exists(CONFIG_PATH),
        assistant_present = storage.exists(storage.join_path(DATA_DIR, "assistant.json")),
        legacy_installed = legacy_entry ~= nil,
        legacy_running = legacy_entry and legacy_entry.running or false,
        legacy_app_present = storage.exists(LEGACY_APP_ROOT),
        legacy_data_present = storage.exists(LEGACY_DATA_DIR),
        legacy_rule = rule_state(rules, LEGACY_RULE_ID, ANCHOR_RULE_ID),
        legacy_question_rule = rule_state(rules, LEGACY_QUESTION_RULE_ID, QUESTION_ANCHOR_RULE_ID),
        legacy_startup_rule = rule_state(rules, LEGACY_STARTUP_RULE_ID),
    }
end

local function build_rule()
    return {
        id = RULE_ID,
        description = "Show completed Agent replies on the Personal Assistant.",
        enabled = true,
        consume_on_match = false,
        match = {event_type = "out_message", source = "agent", content_type = "text"},
        actions = {{
            type = "run_script",
            fail_open = true,
            input = {
                path = RELAY_PATH,
                args = {
                    text = "{{event.text}}",
                    source_channel = "{{event.source_channel}}",
                    chat_id = "{{event.chat_id}}",
                },
                timeout_ms = RULE_TIMEOUT_MS,
            },
        }},
    }
end

local function build_question_rule()
    return {
        id = QUESTION_RULE_ID,
        description = "Remember the latest user question for the Personal Assistant.",
        enabled = true,
        consume_on_match = false,
        match = {event_type = "message", event_key = "text", content_type = "text"},
        actions = {{
            type = "run_script",
            fail_open = true,
            input = {
                path = QUESTION_PATH,
                args = {
                    text = "{{event.text}}",
                    source_channel = "{{event.source_channel}}",
                    chat_id = "{{event.chat_id}}",
                },
                timeout_ms = RULE_TIMEOUT_MS,
            },
        }},
    }
end

local function build_startup_rule()
    return {
        id = STARTUP_RULE_ID,
        description = "Open the Personal Assistant after the device boots.",
        enabled = true,
        consume_on_match = false,
        match = {source = "app", event_type = "startup", event_key = "boot_completed"},
        actions = {{
            type = "run_script",
            fail_open = true,
            input = {
                path = AUTOSTART_PATH,
                args = {},
                timeout_ms = RULE_TIMEOUT_MS,
            },
        }},
    }
end

local function ensure_rule(rule, anchor_rule_id)
    local rules = router.list()
    if type(rules) ~= "table" then
        return nil, {code = "unavailable", message = "cannot read router rules"}
    end
    local rule_index, anchor_index
    for index, existing in ipairs(rules) do
        if existing.id == rule.id then rule_index = index end
        if existing.id == anchor_rule_id then anchor_index = index end
    end

    local saved, err
    local moved = false
    if rule_index and (not anchor_index or rule_index < anchor_index) then
        saved, err = router.update(rule)
    elseif rule_index then
        -- The default rule consumes the event, so this rule must sit before it.
        -- Remove and reinsert instead of updating in place.
        local removed, remove_err = router.remove(rule.id)
        if not removed then
            return nil, remove_err
        end
        saved, err = router.insert_before(rule, anchor_rule_id)
        if not saved then
            local restored = router.add(rule)
            return nil, {
                code = "not_found",
                message = restored and
                    ("cannot place the rule before " .. anchor_rule_id .. "; it was appended instead") or
                    ("cannot place the rule before " .. anchor_rule_id .. " and restore it"),
                detail = err and err.message,
            }
        end
        moved = true
    elseif anchor_index then
        saved, err = router.insert_before(rule, anchor_rule_id)
    else
        saved, err = router.add(rule)
    end
    if not saved then
        return nil, err
    end
    return {
        status = saved.status,
        rule_id = rule.id,
        before = anchor_index and anchor_rule_id or nil,
        moved = moved,
    }
end

local function action_install_rule()
    for _, path in ipairs({RELAY_PATH, QUESTION_PATH, AUTOSTART_PATH}) do
        if not storage.exists(path) then
            return nil, {code = "not_found", message = "install the App before its rule: " .. path}
        end
        local checked, check_err = runtime.check({path = path})
        if not checked then
            return nil, check_err
        end
    end

    local relay_result, relay_err = ensure_rule(build_rule(), ANCHOR_RULE_ID)
    if not relay_result then
        return nil, relay_err
    end
    local question_result, question_err = ensure_rule(build_question_rule(), QUESTION_ANCHOR_RULE_ID)
    if not question_result then
        return nil, question_err
    end
    local startup_result, startup_err = ensure_rule(build_startup_rule())
    if not startup_result then
        return nil, startup_err
    end
    return {
        status = "installed",
        rule_id = RULE_ID,
        relay = relay_result,
        question_rule = question_result,
        startup_rule = startup_result,
    }
end

local function action_remove_rule()
    local rules = router.list()
    local removed = {}
    if type(rules) == "table" then
        local present = {}
        for _, rule in ipairs(rules) do
            present[rule.id] = true
        end
        for _, id in ipairs({RULE_ID, QUESTION_RULE_ID, STARTUP_RULE_ID}) do
            if present[id] then
                local ok, err = router.remove(id)
                if not ok then
                    return nil, err
                end
                removed[#removed + 1] = id
            end
        end
    end
    return {status = #removed > 0 and "removed" or "absent", removed = removed}
end

local function action_remove_data()
    local removed, err = storage.remove_tree(DATA_DIR)
    if not removed then
        return nil, err
    end
    return {status = "removed"}
end

local actions = {
    stop = action_stop,
    start = action_start,
    show = action_show,
    status = action_status,
    migrate = action_migrate,
    remove_legacy_app = action_remove_legacy_app,
    cleanup_legacy = action_cleanup_legacy,
    install_rule = action_install_rule,
    remove_rule = action_remove_rule,
    remove_data = action_remove_data,
}

local action = type(args) == "table" and args.action or nil
local handler = actions[action]
if not handler then
    return nil, {code = "invalid_argument", message = "unknown action: " .. tostring(action)}
end
return handler()
