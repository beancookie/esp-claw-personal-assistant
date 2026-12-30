
local device_log_ok, device_log = pcall(require, "diagnostics.device_log")
if not device_log_ok or type(device_log) ~= "table" then
    device_log = nil
end
if device_log and type(device_log.install) == "function" then
    pcall(device_log.install, { source = "personal_assistant" })
end

local display = require("display")
local storage = require("storage")
local time = require("time")

local store = require("chat.store")
local rt = require("chat.text")
local config = require("chat.config")
local layout_builder = require("chat.layout")
local monitor_mod = require("chat.monitor")
local render = require("chat.render")
local assistant_store = require("assistant.store")
local assistant_pages = require("assistant.pages")
local assistant_render = require("assistant.render")

local tts_ok, tts = pcall(require, "voice.tts")
if not tts_ok or type(tts) ~= "table" then
    tts = nil
end

local markdown_ok, markdown = pcall(require, "chat.markdown")
if not markdown_ok or type(markdown) ~= "table" then
    markdown = nil
end

local FONT_PATH = "/system/fonts/NotoSansSC-Regular-sub.ttf"
local FONT_FAMILY = "ReplySC"
local FALLBACK_FAMILY = "sans-serif"

local FONT_RATIO = 30 / 360
local MIN_FONT, MAX_FONT = 16, 48
local POLL_MS = 400
local WAIT_MS = 120
local LONG_PRESS_MS = 600
local LONG_PRESS_SLOP_RATIO = 0.08
local LONG_PRESS_SLOP_MIN = 12
local WIFI_POLL_MS = 3000
local TTS_CONFIG_POLL_MS = 3000
local GESTURE_ZONE_RATIO = 0.12
local TOP_MENU_ZONE_RATIO = 0.16
local GESTURE_ZONE_MIN = 24
local MIN_SIZE = 160

local app_args = type(args) == "table" and args or {}

local active_pages = {}

local function close_active_pages()
    for _, page in ipairs(active_pages) do
        if type(page.close) == "function" then
            pcall(page.close, page)
        end
    end
    active_pages = {}
end

local function round(value)
    return math.floor(value + 0.5)
end

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

local function make_tts_controller()
    if not tts or type(tts.new) ~= "function" then
        return nil
    end
    local made, controller = pcall(tts.new, {
        data_dir = store.root_dir(),
        log_prefix = "[personal_assistant]",
    })
    if made and controller then
        return controller
    end
    print("[personal_assistant] tts unavailable: " .. tostring(controller))
    return nil
end

local function run()
    if store.stop_requested() then
        store.clear_stop()
        if device_log and type(device_log.close) == "function" then
            pcall(device_log.close)
        end
        return {status = "stopped"}
    end

    local dirs_ok, dirs_err = store.ensure_dirs()
    if not dirs_ok then
        print("[personal_assistant] data directory unavailable: " ..
            tostring(dirs_err and dirs_err.message or dirs_err))
    end

    local tts_ctl <close> = make_tts_controller()
    if device_log and tts and type(tts.resolve_settings) == "function" then
        local ok, settings = pcall(tts.resolve_settings, config.load(), app_args, nil)
        if ok and type(settings) == "table" then
            pcall(device_log.configure, settings.url)
        end
    end

    local opened, open_err = display.open()
    if not opened then
        error("display unavailable: " .. tostring(open_err and open_err.message or open_err), 0)
    end
    local screen <close> = opened

    local info = screen:info()
    local width, height = info.width, info.height
    if type(width) ~= "number" or type(height) ~= "number" or width < MIN_SIZE or height < MIN_SIZE then
        error("invalid screen size", 0)
    end
    local ctx = screen:getContext("2d")
    local short_side = math.min(width, height)

    local font_ok, loaded_font = pcall(display.loadFont, FONT_FAMILY, FONT_PATH)
    local face <close> = font_ok and loaded_font or nil
    local family = face and FONT_FAMILY or FALLBACK_FAMILY
    local has_cjk = face ~= nil

    local shape_ok, display_shape = pcall(require, "display_shape")
    local frame
    if shape_ok then
        local made, result = pcall(display_shape.new, width, height)
        if made then
            frame = result
        end
    end

    local function span_at(y, h)
        if frame then
            return frame:span(y, h)
        end
        return 0, width
    end

    local is_circle = frame ~= nil and frame.shape == "circle"
    local max_font = clamp(round(short_side * (MAX_FONT / 360)), MIN_FONT, MAX_FONT)
    local auto_font = clamp(round(short_side * FONT_RATIO), MIN_FONT, max_font)
    local title = has_cjk and render.TITLE_ZH or render.TITLE_EN
    local empty_text = has_cjk and render.EMPTY_ZH or render.EMPTY_EN

    local function make_layout(body_size)
        return layout_builder.make({
            width = width,
            height = height,
            family = family,
            ctx = ctx,
            span_at = span_at,
            frame = frame,
            is_circle = is_circle,
            body_size = body_size,
            empty_text = empty_text,
        })
    end

    local layout = make_layout(config.resolve_font_size(app_args, auto_font, max_font))
    local battery_show, battery_interval_ms = config.resolve_battery_settings(app_args)
    local idle_screensaver, idle_delay_ms = config.resolve_idle_settings(app_args)
    local monitor = monitor_mod.new({
        tts_max_chars = (tts and tonumber(tts.CONFIG_DEFAULT_MAX_CHARS)) or 300,
    })
    local renderer = render.new({
        screen = screen,
        ctx = ctx,
        width = width,
        height = height,
        short_side = short_side,
        family = family,
        has_cjk = has_cjk,
        title = title,
        span_at = span_at,
        is_circle = is_circle,
    })

    local text, current_name, lines, pages, page, dirty = "", nil, {}, 1, 1, true
    local raw_reply_text, raw_reply_label = nil, nil
    local page_char_ranges, reply_chars = {}, 0
    local question = ""
    local label = ""
    local question_lines, question_pages, question_page = {}, 1, 1
    local question_open = false
    local header_text = title
    local tts_follow = true
    local battery_poll_at = 0
    local history_names = {}
    local history_limit = store.history_limit()
    local latest_seen = nil
    local thinking_active = store.thinking_active()
    local wifi_poll_at = 0
    local tts_config_poll_at = 0
    local last_tts_route = nil
    local screensaver_active = false
    local wake_consumed = false
    local last_activity_at = time.millis()
    local last_screensaver_tick = nil
    local long_press_slop = math.max(LONG_PRESS_SLOP_MIN,
        round(math.min(width, height) * LONG_PRESS_SLOP_RATIO))
    local long_press = nil
    local suppress_tap = false
    local running, stopped = true, false

    local assistant_renderer = assistant_render.new({
        screen = screen,
        ctx = ctx,
        width = width,
        height = height,
        short_side = short_side,
        family = family,
        has_cjk = has_cjk,
        is_circle = is_circle,
        span_at = span_at,
    })
    assistant_store.start_watch()
    local assistant_refresh_ms = config.resolve_assistant_refresh_ms(app_args)
    local page_instances, page_order = {}, {}
    active_pages = {}
    for _, descriptor in ipairs(assistant_pages.PAGES) do
        if descriptor.module then
            local instance = descriptor.module.new({
                refresh_ms = assistant_refresh_ms,
            })
            if instance then
                instance.id = instance.id or descriptor.id
                page_instances[descriptor.id] = instance
                page_order[#page_order + 1] = instance
                active_pages[#active_pages + 1] = instance
            end
        end
    end
    local current_page = config.resolve_start_page(app_args)
    local menu_open = false
    local valid_pages = {}
    for _, descriptor in ipairs(assistant_pages.PAGES) do
        valid_pages[descriptor.id] = true
    end
    if not valid_pages[current_page] then
        current_page = "chat"
    end

    local function thinking_view()
        return render.thinking_view(thinking_active, monitor.tts_status)
    end

    local function showing_question()
        return question_open and question ~= ""
    end

    local function set_page(name)
        if not valid_pages[name] then
            return false
        end
        local previous = current_page
        local changed = previous ~= name or menu_open
        if previous ~= name then
            local old_page = page_instances[previous]
            if old_page and type(old_page.on_leave) == "function" then
                old_page:on_leave()
            end
        end
        current_page = name
        menu_open = false
        if name ~= "chat" then
            question_open = false
        end
        if previous ~= name then
            local new_page = page_instances[name]
            if new_page and type(new_page.on_enter) == "function" then
                new_page:on_enter()
            end
        end
        if changed then
            dirty = true
        end
        return changed
    end

    local function cycle_page(delta)
        local pages = assistant_pages.CYCLE_PAGES
        local count = #pages
        if count == 0 then
            return false
        end
        local index = 1
        for position, name in ipairs(pages) do
            if name == current_page then
                index = position
                break
            end
        end
        local target = ((index - 1 + delta) % count) + 1
        return set_page(pages[target])
    end

    local function open_menu()
        if not menu_open then
            menu_open = true
            assistant_renderer.menu_boxes = {}
            dirty = true
        end
    end

    local function close_menu()
        if menu_open then
            menu_open = false
            dirty = true
        end
    end

    local function showing_chat()
        return current_page == "chat"
    end

    local function switch_to_chat()
        local changed = set_page("chat")
        if screensaver_active then
            screensaver_active = false
            wake_consumed = false
            changed = true
        end
        long_press = nil
        last_activity_at = time.millis()
        if changed then
            dirty = true
        end
        return changed
    end

    local function top_menu_zone()
        return math.max(GESTURE_ZONE_MIN, round(height * TOP_MENU_ZONE_RATIO))
    end

    local function build_page_ranges(wrapped_lines, page_count, per_page)
        local ranges = {}
        local total = 0
        for p = 1, page_count do
            local first = (p - 1) * per_page + 1
            local last = math.min(#wrapped_lines, p * per_page)
            local count = 0
            for index = first, last do
                count = count + rt.utf8_char_count(wrapped_lines[index])
            end
            if count > 0 then
                ranges[p] = {start = total, finish = total + count}
                total = total + count
            end
        end
        return ranges, total
    end

    local function update_header()
        if question ~= "" then
            header_text = rt.fit_text(ctx, rt.single_line(question),
                layout.header_max_width, layout.title_font)
        elseif label ~= "" then
            header_text = rt.fit_text(ctx, rt.single_line(label),
                layout.header_max_width, layout.title_font)
        else
            header_text = rt.fit_text(ctx, title, layout.header_max_width, layout.title_font)
        end
    end

    local function apply_reply(value, question_value, label_value)
        raw_reply_text = value
        raw_reply_label = label_value
        local display_value = value
        if markdown and type(markdown.to_display) == "function" then
            local md_ok, rendered = pcall(markdown.to_display, value)
            if md_ok and type(rendered) == "string" and rendered:match("%S") then
                display_value = rendered
            end
        end
        text = rt.normalize(display_value)
        question = rt.normalize(question_value or "")
        label = rt.normalize(label_value or "")
        pages = 1
        page = 1
        question_open = false
        question_page = 1
        tts_follow = true
        if text == "" then
            lines = {}
            page_char_ranges = {}
            reply_chars = 0
        else
            lines = rt.wrap_lines(text, ctx, layout.body_font, layout.row_widths, layout.lines_per_page)
            pages = math.max(1, math.ceil(#lines / layout.lines_per_page))
            page_char_ranges, reply_chars = build_page_ranges(lines, pages, layout.lines_per_page)
        end
        if question == "" then
            question_lines = {}
            question_pages = 1
        else
            question_lines = rt.wrap_lines(question, ctx, layout.body_font, layout.row_widths,
                layout.lines_per_page)
            question_pages = math.max(1, math.ceil(#question_lines / layout.lines_per_page))
        end
        update_header()
        dirty = true
    end

    local function read_reply(name)
        if type(name) ~= "string" or name == "" then
            return nil
        end
        local value = store.read(store.reply_path(name))
        if value == nil then
            return nil
        end
        local question_path = store.question_path(name)
        local question_value = question_path and store.read(question_path) or nil
        local label_path = store.label_path(name)
        local label_value = label_path and store.read(label_path) or nil
        return value, question_value, label_value
    end

    local function load_reply(name)
        local value, question_value, label_value = read_reply(name)
        if value == nil then
            return false
        end
        current_name = name
        apply_reply(value, question_value, label_value)
        return true, value, label_value
    end

    local function history_position()
        local count = #history_names
        if count == 0 then
            return 0, 0
        end
        local index = count
        for position, name in ipairs(history_names) do
            if name == current_name then
                index = position
                break
            end
        end
        return index, count
    end

    local function step_history(delta)
        if #history_names <= 1 then
            return false
        end
        local index = history_position()
        if index < 1 then
            index = #history_names
        end
        local target = index + delta
        if target < 1 or target > #history_names then
            return false
        end
        local name = history_names[target]
        local loaded = load_reply(name)
        if not loaded then
            return false
        end
        print(string.format("[personal_assistant] history %d/%d %s",
            target, #history_names, name))
        return true
    end

    local function resolve_tts_settings(reason)
        if not tts_ctl or not tts or type(tts.resolve_settings) ~= "function" then
            return nil
        end
        local ok, settings = pcall(tts.resolve_settings, config.load(), app_args, nil)
        if not ok or type(settings) ~= "table" then
            return nil
        end
        local route = tostring(settings.url or "") .. "\n" .. tostring(settings.resolve_url or "")
        local changed = last_tts_route ~= nil and last_tts_route ~= route
        last_tts_route = route
        local max_chars = tonumber(settings.max_chars)
        if max_chars and max_chars > 0 then
            monitor.tts_max_chars = max_chars
        end
        if device_log and type(device_log.configure) == "function" then
            pcall(device_log.configure, settings.url)
        end
        for _, page in ipairs(page_order) do
            if type(page.configure) == "function" then
                pcall(page.configure, page, settings.url, settings.resolve_url)
            end
        end
        if changed and reason == "poll" and current_name and raw_reply_text
                and not thinking_view() then
            pcall(tts_ctl.play_reply, tts_ctl, current_name,
                raw_reply_text, raw_reply_label, settings)
        end
        return settings, changed
    end

    local function replay_current_reply()
        if not tts_ctl or type(current_name) ~= "string" or current_name == ""
                or type(raw_reply_text) ~= "string" then
            return false
        end
        if type(tts_ctl.replay_reply) ~= "function" then
            return false
        end
        local settings = resolve_tts_settings()
        if not settings then
            return false
        end
        local ok, replayed = pcall(tts_ctl.replay_reply, tts_ctl,
            current_name, raw_reply_text, raw_reply_label, settings)
        return ok and replayed == true
    end

    local function refresh(reload_font)
        if reload_font then
            history_limit = store.history_limit()
        end
        local names = store.names()
        if #names == 0 then
            history_names = {}
            return false
        end
        local limit = history_limit
        if #names > limit then
            local trimmed = {}
            local first = #names - limit + 1
            for index = first, #names do
                trimmed[#trimmed + 1] = names[index]
            end
            names = trimmed
        end
        history_names = names
        local newest = names[#names]
        if newest == nil then
            return false
        end

        if newest ~= latest_seen then
            latest_seen = newest
            if reload_font then
                local body_size = config.resolve_font_size(app_args, auto_font, max_font)
                if body_size ~= layout.body_size then
                    layout = make_layout(body_size)
                    print(string.format("[personal_assistant] font %dpx", body_size))
                end
                local show, battery_ms = config.resolve_battery_settings(app_args)
                if show ~= battery_show or battery_ms ~= battery_interval_ms then
                    battery_show, battery_interval_ms = show, battery_ms
                    battery_poll_at = time.millis() - battery_interval_ms
                    if not battery_show then
                        monitor:reset_battery()
                    end
                end
                local new_idle, new_delay = config.resolve_idle_settings(app_args)
                if new_idle ~= idle_screensaver or new_delay ~= idle_delay_ms then
                    idle_screensaver, idle_delay_ms = new_idle, new_delay
                    last_activity_at = time.millis()
                end
            end
            local loaded, value, label_value = load_reply(newest)
            if not loaded then
                return false
            end
            screensaver_active = false
            wake_consumed = false
            suppress_tap = false
            last_activity_at = time.millis()
            if reload_font then
                switch_to_chat()
                store.consume_chat_focus()
            elseif current_page == "chat" then
                store.consume_chat_focus()
            end
            local settings = resolve_tts_settings()
            if settings and tts_ctl and not thinking_view() then
                pcall(tts_ctl.play_reply, tts_ctl, newest, value, label_value, settings)
            end
            return true
        end

        local current_valid = false
        for _, name in ipairs(names) do
            if name == current_name then
                current_valid = true
                break
            end
        end
        if not current_valid then
            local loaded = load_reply(newest)
            return loaded
        end
        return false
    end

    local function turn(delta)
        if showing_question() then
            local target = question_page + delta
            if target >= 1 and target <= question_pages and target ~= question_page then
                question_page = target
                dirty = true
                return true
            end
        else
            local target = page + delta
            if target >= 1 and target <= pages and target ~= page then
                page = target
                tts_follow = false
                dirty = true
                return true
            end
        end
        return false
    end

    local function page_for_char(index)
        local fallback = 1
        for p = 1, pages do
            local range = page_char_ranges[p]
            if range then
                fallback = p
                if index < range.finish then
                    return p
                end
            end
        end
        return fallback
    end

    local function sync_tts_page()
        if not tts_ctl or not tts_follow or text == "" or pages <= 1
                or showing_question() or reply_chars <= 0 then
            return false
        end
        if type(tts_ctl.progress) ~= "function" then
            return false
        end
        local ok, progress = pcall(tts_ctl.progress, tts_ctl)
        if not ok or type(progress) ~= "table" or progress.reply ~= current_name then
            return false
        end
        local ratio = tonumber(progress.ratio)
        if not ratio or ratio ~= ratio then
            return false
        end
        local limit = math.min(reply_chars, monitor.tts_max_chars)
        local total_chars = tonumber(progress.total_chars)
        if total_chars and total_chars > 0 then
            limit = math.min(limit, total_chars)
        end
        if limit <= 0 then
            return false
        end
        local spoken = math.floor(clamp(ratio, 0, 1) * limit)
        local char_index = 0
        if spoken > 0 then
            char_index = math.min(spoken - 1, reply_chars - 1)
        end
        local target = page_for_char(char_index)
        if target ~= page then
            page = target
            dirty = true
            return true
        end
        return false
    end

    local function view_state()
        local history_index, history_count = history_position()
        return {
            layout = layout,
            text = text,
            lines = lines,
            page = page,
            pages = pages,
            question = question,
            question_lines = question_lines,
            question_pages = question_pages,
            question_page = question_page,
            question_open = question_open,
            header_text = header_text,
            label = label,
            history_index = history_index,
            history_count = history_count,
            thinking_active = thinking_active,
            tts_status = monitor.tts_status,
            wifi_state = monitor.wifi_state,
            wifi_ssid = monitor.wifi_ssid,
            wifi_ip = monitor.wifi_ip,
            battery_soc = monitor.battery_soc,
            battery_charging = monitor.battery_charging,
            screensaver_active = screensaver_active,
        }
    end

    local function assistant_state()
        return {
            page = current_page,
            current_page = current_page,
            layout = layout,
            snapshot = assistant_store.watch_snapshot(),
            battery_soc = monitor.battery_soc,
            battery_charging = monitor.battery_charging,
        }
    end

    local function draw()
        if screensaver_active then
            renderer:draw(view_state())
        elseif menu_open then
            assistant_renderer:draw_menu({
                layout = layout,
                current_page = current_page,
                battery_soc = monitor.battery_soc,
                battery_charging = monitor.battery_charging,
            })
        elseif current_page == "chat" then
            renderer:draw(view_state())
        else
            local page = page_instances[current_page]
            if page and type(page.draw) == "function" then
                page:draw(assistant_renderer, assistant_state())
            end
        end
    end

    local function long_press_distance(x, y)
        local dx = x - long_press.x
        local dy = y - long_press.y
        return dx * dx + dy * dy
    end

    local function fire_long_press()
        if not long_press or long_press.fired or current_page ~= "chat"
                or menu_open or thinking_view() then
            return false
        end
        if time.elapsed_ms(long_press.started) < LONG_PRESS_MS then
            return false
        end
        long_press.fired = true
        suppress_tap = true
        local replayed = replay_current_reply()
        print(string.format("[personal_assistant] long press replay %s (%s)",
            current_name or "?", replayed and "started" or "ignored"))
        return true
    end

    local function handle(event)
        if wake_consumed then
            if event.type == "down" then
                wake_consumed = false
            else
                return
            end
        end
        if screensaver_active then
            if event.type ~= "down" then
                return
            end
            last_activity_at = time.millis()
            screensaver_active = false
            wake_consumed = true
            long_press = nil
            suppress_tap = true
            dirty = true
            return
        end
        if event.type == "down" then
            last_activity_at = time.millis()
            suppress_tap = false
            long_press = {
                id = event.id,
                x = event.x,
                y = event.y,
                started = time.millis(),
                fired = false,
            }
        elseif event.type == "move" then
            last_activity_at = time.millis()
            if long_press and not long_press.fired
                    and (event.id == long_press.id or event.id == nil)
                    and long_press_distance(event.x, event.y)
                        > long_press_slop * long_press_slop then
                long_press = nil
            end
        elseif event.type == "up" then
            last_activity_at = time.millis()
            if long_press and (event.id == long_press.id or event.id == nil) then
                fire_long_press()
                long_press = nil
            end
        elseif event.type == "tap" then
            last_activity_at = time.millis()
            if suppress_tap then
                suppress_tap = false
            elseif menu_open then
                local chosen = assistant_renderer:menu_hit(event.x, event.y)
                if chosen then
                    set_page(chosen)
                else
                    close_menu()
                end
            elseif showing_chat() then
                if not thinking_view() then
                    if question ~= "" and event.y <= layout.header_hit_bottom then
                        question_open = not question_open
                        if question_open then
                            question_page = 1
                        end
                        dirty = true
                    elseif event.x < width / 2 then
                        turn(-1)
                    else
                        turn(1)
                    end
                end
            else
                if event.x < width / 2 then
                    cycle_page(-1)
                else
                    cycle_page(1)
                end
            end
        elseif event.type == "swipe" then
            last_activity_at = time.millis()
            local long_press_fired = long_press and long_press.fired
            long_press = nil
            suppress_tap = false
            if long_press_fired then
                return
            end
            local start_y = tonumber(event.y)
            if not menu_open and event.direction == "down"
                    and start_y and start_y <= top_menu_zone() then
                open_menu()
                return
            end
            if menu_open then
                return
            end
            if showing_chat() then
                if thinking_view() then
                    return
                end
                if event.direction == "left" then
                    turn(1)
                elseif event.direction == "right" then
                    turn(-1)
                elseif event.direction == "down" or event.direction == "up" then
                    local bottom_zone = math.max(GESTURE_ZONE_MIN,
                        round(height * GESTURE_ZONE_RATIO))
                    if start_y and start_y < height - bottom_zone then
                        if event.direction == "down" then
                            step_history(-1)
                        else
                            step_history(1)
                        end
                    end
                end
            elseif event.direction == "up" or event.direction == "down" then
                local page = page_instances[current_page]
                if page and type(page.turn_page) == "function" then
                    local bottom_zone = math.max(GESTURE_ZONE_MIN,
                        round(height * GESTURE_ZONE_RATIO))
                    if not start_y or start_y < height - bottom_zone then
                        if page:turn_page(event.direction == "up" and 1 or -1,
                                assistant_renderer, assistant_state()) then
                            dirty = true
                        end
                    end
                end
            elseif event.direction == "left" then
                cycle_page(1)
            elseif event.direction == "right" then
                cycle_page(-1)
            end
        end
    end

    monitor:refresh_wifi()
    wifi_poll_at = time.millis()
    resolve_tts_settings("startup")
    tts_config_poll_at = time.millis()
    if store.chat_focus_pending() then
        current_page = "chat"
        menu_open = false
        store.consume_chat_focus()
    end
    refresh(false)
    monitor:battery_refresh(battery_show)
    battery_poll_at = time.millis()
    if tts_ctl then
        monitor:refresh_tts(tts_ctl)
    end
    dirty = true
    print(string.format("[personal_assistant] page ready on %dx%d %s, font %dpx, %d lines/page",
        width, height, frame and frame.shape or "screen", layout.body_size, layout.lines_per_page))

    local poll_at = 0
    while running do
        for event in screen:events() do
            handle(event)
        end
        fire_long_press()

        local now = time.millis()
        if time.elapsed_ms(poll_at) >= POLL_MS then
            poll_at = now
            if store.stop_requested() then
                stopped = true
                running = false
            else
                local thinking = store.thinking_active()
                if thinking ~= thinking_active then
                    thinking_active = thinking
                    dirty = true
                end
                if refresh(true) then
                    dirty = true
                end
                if store.chat_focus_pending() then
                    store.consume_chat_focus()
                    if switch_to_chat() then
                        dirty = true
                    end
                end
            end
        end

        if battery_show and time.elapsed_ms(battery_poll_at) >= battery_interval_ms then
            battery_poll_at = now
            if monitor:battery_refresh(battery_show) then
                dirty = true
            end
        end

        if time.elapsed_ms(wifi_poll_at) >= WIFI_POLL_MS then
            wifi_poll_at = now
            if monitor:refresh_wifi() then
                dirty = true
                if monitor.wifi_state == "connected" then
                    if resolve_tts_settings("wifi") then
                        dirty = true
                    end
                end
            end
        end

        if time.elapsed_ms(tts_config_poll_at) >= TTS_CONFIG_POLL_MS then
            tts_config_poll_at = now
            local settings, changed = resolve_tts_settings("poll")
            if settings and changed then
                dirty = true
            end
        end
        if tts_ctl then
            pcall(tts_ctl.poll, tts_ctl)
        end
        if device_log and type(device_log.poll) == "function" then
            pcall(device_log.poll)
        end
        local before_snap = assistant_store.watch_snapshot()
        local assistant_changed = assistant_store.poll_watch()
        for _, page in ipairs(page_order) do
            if type(page.poll) == "function" and page:poll() then
                assistant_changed = true
            end
        end
        local after_snap = assistant_store.watch_snapshot()
        if after_snap ~= before_snap then
            assistant_changed = true
            for _, page in ipairs(page_order) do
                if type(page.on_snapshot) == "function"
                        and page:on_snapshot(before_snap, after_snap) then
                    assistant_changed = true
                end
            end
        end
        if assistant_changed then
            dirty = true
        end
        if monitor:refresh_tts(tts_ctl) then
            dirty = true
        end
        if not screensaver_active and sync_tts_page() then
            dirty = true
        end

        if idle_screensaver then
            if not screensaver_active then
                if time.elapsed_ms(last_activity_at) >= idle_delay_ms then
                    screensaver_active = true
                    wake_consumed = false
                    long_press = nil
                    suppress_tap = true
                    last_screensaver_tick = nil
                    dirty = true
                end
            else
                local tick = math.floor(time.millis() / 1000)
                if tick ~= last_screensaver_tick then
                    last_screensaver_tick = tick
                    dirty = true
                end
            end
        elseif screensaver_active then
            screensaver_active = false
            wake_consumed = false
            dirty = true
        end

        if dirty then
            draw()
            dirty = false
        end
        if running then
            local event = screen:poll(WAIT_MS)
            if event then
                handle(event)
            end
        end
    end

    close_active_pages()
    monitor:close()
    if stopped then
        store.clear_stop()
    end
    if device_log and type(device_log.close) == "function" then
        pcall(device_log.close)
    end
    return {status = stopped and "stopped" or "closed"}
end

local ok, result = xpcall(run, debug.traceback)
if not ok then
    print("[personal_assistant] ERROR: " .. tostring(result))
    close_active_pages()
    if device_log and type(device_log.close) == "function" then
        pcall(device_log.close)
    end
    error(result, 0)
end
return result
