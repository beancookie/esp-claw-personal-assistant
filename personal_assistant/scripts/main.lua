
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
local config = require("chat.config")
local layout_builder = require("chat.layout")
local monitor_mod = require("chat.monitor")
local render = require("chat.render")
local chat_controller = require("chat.controller")
local input_mod = require("core.input")
local navigation_mod = require("core.navigation")
local assistant_store = require("assistant.store")
local assistant_render = require("assistant.render")

local tts_ok, tts = pcall(require, "voice.tts")
if not tts_ok or type(tts) ~= "table" then
    tts = nil
end

local amplifier_ok, amplifier = pcall(require, "voice.amplifier")
if not amplifier_ok or type(amplifier) ~= "table" then
    amplifier = nil
end

local sfx_ok, sfx = pcall(require, "voice.sfx")
if not sfx_ok or type(sfx) ~= "table" then
    sfx = nil
end

local FONT_PATH = "/system/fonts/NotoSansSC-Regular-sub.ttf"
local FONT_FAMILY = "ReplySC"
local FALLBACK_FAMILY = "sans-serif"

local FONT_RATIO = 30 / 360
local MIN_FONT, MAX_FONT = 16, 48
local POLL_MS = 400
local WAIT_MS = 120
local WIFI_POLL_MS = 3000
local TTS_CONFIG_POLL_MS = 3000
local MIN_SIZE = 160

local app_args = type(args) == "table" and args or {}

local active_navigation = nil

local function close_active_pages()
    local navigation = active_navigation
    active_navigation = nil
    if navigation then
        pcall(navigation.close, navigation)
    end
    if sfx and type(sfx.close) == "function" then
        pcall(sfx.close)
    end
    if amplifier and type(amplifier.close) == "function" then
        pcall(amplifier.close)
    end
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
    local thinking_title = has_cjk and render.THINKING_TITLE_ZH or render.THINKING_TITLE_EN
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

    local battery_show, battery_interval_ms = config.resolve_battery_settings(app_args)
    local idle_screensaver, idle_delay_ms = config.resolve_idle_settings(app_args)
    local gif_idle_delay_ms = config.resolve_gif_idle_settings(app_args)
    local battery_poll_at = 0
    local wifi_poll_at = 0
    local tts_config_poll_at = 0
    local last_tts_route = nil
    local dirty = true
    local running, stopped = true, false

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
        thinking_title = thinking_title,
        span_at = span_at,
        is_circle = is_circle,
    })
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

    local input, controller, navigation
    local gif_page = nil
    local gif_overlay = false

    local function sync_gif_overlay()
        local wanted = input ~= nil and input:is_gif_idle() or false
        if wanted then
            if not gif_page or type(gif_page.has_valid_gif) ~= "function"
                    or not gif_page:has_valid_gif() then
                wanted = false
            end
        end
        if wanted == gif_overlay then
            return false
        end
        if wanted then
            if type(gif_page.start_overlay) == "function" then
                local ok, started = pcall(gif_page.start_overlay, gif_page)
                if not ok or started == false then
                    return false
                end
            end
            gif_overlay = true
        else
            if gif_page and type(gif_page.stop_overlay) == "function" then
                pcall(gif_page.stop_overlay, gif_page)
            end
            gif_overlay = false
        end
        return true
    end

    local function tts_is_active()
        if not tts_ctl then
            return false
        end
        local ok, status = pcall(tts_ctl.status, tts_ctl)
        if not ok or type(status) ~= "table" then
            return false
        end
        local state = status.state
        return state == "waiting" or state == "synthesizing"
            or state == "playing" or state == "retry_wait"
            or status.resolving == true or status.queued ~= nil
    end

    local function music_is_playing()
        if not navigation then
            return false
        end
        local music = navigation:page("music")
        if not music then
            return false
        end
        if type(music.is_playing) == "function" then
            local ok, playing = pcall(music.is_playing, music)
            return ok and playing == true
        end
        return music.player ~= nil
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
        if navigation then
            navigation:configure_pages(settings.url, settings.resolve_url)
        end
        if changed and reason == "poll" and controller then
            local current_name, raw_reply_text, raw_reply_label = controller:current_reply()
            if current_name and raw_reply_text and not controller:thinking_view() then
                pcall(tts_ctl.play_reply, tts_ctl, current_name,
                    raw_reply_text, raw_reply_label, settings)
            end
        end
        return settings, changed
    end

    local function switch_to_page(name)
        local nav_changed = navigation:set_page(name)
        local input_changed = input:wake_for_page()
        local overlay_changed = sync_gif_overlay()
        if nav_changed or input_changed or overlay_changed then
            dirty = true
        end
        return nav_changed or input_changed or overlay_changed
    end

    local function switch_to_chat()
        return switch_to_page("chat")
    end

    controller = chat_controller.new({
        ctx = ctx,
        monitor = monitor,
        tts_ctl = tts_ctl,
        app_args = app_args,
        auto_font = auto_font,
        max_font = max_font,
        title = title,
        make_layout = make_layout,
        resolve_tts_settings = resolve_tts_settings,
        on_settings_reload = function()
            local show, battery_ms = config.resolve_battery_settings(app_args)
            if show ~= battery_show or battery_ms ~= battery_interval_ms then
                battery_show, battery_interval_ms = show, battery_ms
                battery_poll_at = time.millis() - battery_interval_ms
                if not battery_show then
                    monitor:reset_battery()
                end
            end
            input:configure_idle(config.resolve_idle_settings(app_args))
            input:configure_gif_idle(config.resolve_gif_idle_settings(app_args))
        end,
        on_new_reply = function(reload_font)
            input:on_new_reply()
            if reload_font then
                switch_to_chat()
                store.consume_chat_focus()
            elseif navigation:is_chat() then
                store.consume_chat_focus()
            end
        end,
    })

    navigation = navigation_mod.new({
        renderer = assistant_renderer,
        refresh_ms = config.resolve_assistant_refresh_ms(app_args),
        start_page = config.resolve_start_page(app_args),
        sound_allowed = function()
            return not tts_is_active() and not music_is_playing()
        end,
        on_leave_chat = function()
            controller:close_question()
        end,
    })
    active_navigation = navigation
    gif_page = navigation:page("gif")

    local function assistant_state()
        return {
            page = navigation:current_page(),
            current_page = navigation:current_page(),
            layout = controller:layout(),
            snapshot = assistant_store.watch_snapshot(),
            battery_soc = monitor.battery_soc,
            battery_charging = monitor.battery_charging,
            gif_overlay = gif_overlay,
        }
    end

    input = input_mod.new({
        width = width,
        height = height,
        idle_enabled = idle_screensaver,
        idle_delay_ms = idle_delay_ms,
        gif_delay_ms = gif_idle_delay_ms,
        gif_available = function()
            return gif_page ~= nil and not gif_page.closed
                and type(gif_page.has_valid_gif) == "function"
                and gif_page:has_valid_gif() == true
        end,
        gif_auto_allowed = function()
            return navigation ~= nil and navigation:current_page() ~= "gif"
        end,
        can_long_press = function()
            if navigation:is_menu_open() then
                return false
            elseif navigation:is_chat() then
                return not controller:thinking_view()
            end
            return navigation:current_page() == "coding"
        end,
        on_long_press = function()
            if navigation:is_chat() then
                local replayed = controller:replay_current_reply()
                print(string.format("[personal_assistant] long press replay %s (%s)",
                    controller:reply_name() or "?", replayed and "started" or "ignored"))
                return
            end
            if navigation:current_page() ~= "coding" then
                return
            end
            local page = navigation:page("coding")
            local text = nil
            if page and type(page.speech_text) == "function" then
                local ok, value = pcall(page.speech_text, page, assistant_renderer)
                if ok and type(value) == "string" then
                    text = value
                end
            end
            local started = false
            if text and text ~= "" and tts_ctl and tts
                    and type(tts_ctl.replay_reply) == "function" then
                local settings = resolve_tts_settings("long_press")
                if settings then
                    local speech_settings = {}
                    for key, value in pairs(settings) do
                        speech_settings[key] = value
                    end
                    speech_settings.max_chars = page.SPEECH_MAX_CHARS or 1600
                    speech_settings.preserve_spoken = true
                    local name = page.SPEECH_NAME or "coding_status"
                    local ok, started_value = pcall(tts_ctl.replay_reply, tts_ctl,
                        name, text, nil, speech_settings)
                    started = ok and started_value == true
                end
            end
            print(string.format("[personal_assistant] long press coding speech (%s)",
                started and "started" or "ignored"))
        end,
        on_tap = function(x, y)
            if navigation:is_menu_open() then
                if navigation:menu_tap(x, y) then
                    dirty = true
                end
            elseif navigation:is_chat() then
                if controller:tap(x, y, width) then
                    dirty = true
                end
            elseif navigation:tap_page(x, y) then
                dirty = true
            end
        end,
        on_swipe = function(event)
            local start_y = tonumber(event.y)
            if not navigation:is_menu_open() and event.direction == "down"
                    and start_y and start_y <= input:top_menu_zone() then
                if navigation:open_menu() then
                    dirty = true
                end
                return
            end
            if navigation:is_menu_open() then
                if event.direction == "left" then
                    if navigation:menu_turn_page(1) then
                        dirty = true
                    end
                elseif event.direction == "right" then
                    if navigation:menu_turn_page(-1) then
                        dirty = true
                    end
                end
                return
            end
            if navigation:is_chat() then
                if controller:thinking_view() then
                    return
                end
                if event.direction == "left" then
                    if controller:turn(1) then
                        dirty = true
                    end
                elseif event.direction == "right" then
                    if controller:turn(-1) then
                        dirty = true
                    end
                elseif event.direction == "down" or event.direction == "up" then
                    if start_y and start_y < height - input:bottom_zone() then
                        local changed
                        if event.direction == "down" then
                            changed = controller:step_history(-1)
                        else
                            changed = controller:step_history(1)
                        end
                        if changed then
                            dirty = true
                        end
                    end
                end
            elseif event.direction == "up" or event.direction == "down" then
                local page = navigation:page(navigation:current_page())
                if page and type(page.turn_page) == "function" then
                    if not start_y or start_y < height - input:bottom_zone() then
                        if page:turn_page(event.direction == "up" and 1 or -1,
                                assistant_renderer, assistant_state()) then
                            dirty = true
                        end
                    end
                end
            elseif event.direction == "left" then
                if navigation:cycle_page(1) then
                    dirty = true
                end
            elseif event.direction == "right" then
                if navigation:cycle_page(-1) then
                    dirty = true
                end
            end
        end,
    })

    local function draw()
        if gif_overlay and gif_page and type(gif_page.draw) == "function" then
            local state = assistant_state()
            state.gif_overlay = true
            gif_page:draw(assistant_renderer, state)
        elseif input:is_screensaver() then
            renderer:draw(controller:view_state(input:is_screensaver()))
        elseif navigation:is_menu_open() then
            assistant_renderer:draw_menu({
                layout = controller:layout(),
                current_page = navigation:current_page(),
                menu_page = navigation:current_menu_page(),
                battery_soc = monitor.battery_soc,
                battery_charging = monitor.battery_charging,
            })
        elseif navigation:is_chat() then
            renderer:draw(controller:view_state(input:is_screensaver()))
        else
            local page = navigation:page(navigation:current_page())
            if page and type(page.draw) == "function" then
                page:draw(assistant_renderer, assistant_state())
            end
        end
    end

    monitor:refresh_wifi()
    wifi_poll_at = time.millis()
    resolve_tts_settings("startup")
    tts_config_poll_at = time.millis()
    if store.chat_focus_pending() then
        navigation:reset_page("chat")
        store.consume_chat_focus()
    end
    if controller:refresh(false) then
        dirty = true
    end
    monitor:battery_refresh(battery_show)
    battery_poll_at = time.millis()
    if tts_ctl then
        monitor:refresh_tts(tts_ctl)
    end
    dirty = true
    local layout = controller:layout()
    print(string.format("[personal_assistant] page ready on %dx%d %s, font %dpx, %d lines/page",
        width, height, frame and frame.shape or "screen", layout.body_size, layout.lines_per_page))

    local function sync_music_tts()
        local music = navigation and navigation:page("music")
        if not music then
            return false
        end
        if tts_is_active() then
            if type(music.pause_for_tts) == "function"
                    and music:pause_for_tts() then
                return true
            end
        elseif type(music.resume_after_tts) == "function"
                and music:resume_after_tts() then
            return true
        end
        return false
    end

    local poll_at = 0
    while running do
        local chat_focus_handled = false
        for event in screen:events() do
            if input:handle(event) then
                dirty = true
            end
        end
        input:fire_long_press()
        if sync_gif_overlay() then
            dirty = true
        end

        local now = time.millis()
        if time.elapsed_ms(poll_at) >= POLL_MS then
            poll_at = now
            if store.stop_requested() then
                stopped = true
                running = false
            else
                if controller:refresh_thinking() then
                    dirty = true
                end
                if controller:refresh(true) then
                    dirty = true
                end
                if store.chat_focus_pending() then
                    store.consume_chat_focus()
                    chat_focus_handled = true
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
        if sync_music_tts() then
            dirty = true
        end
        if sfx and type(sfx.poll) == "function" then
            pcall(sfx.poll)
        end
        if amplifier and type(amplifier.poll) == "function" then
            pcall(amplifier.poll)
        end
        if device_log and type(device_log.poll) == "function" then
            pcall(device_log.poll)
        end
        if navigation:poll_assistant() then
            dirty = true
        end
        local focus_page = navigation:take_focus_request()
        if focus_page then
            if chat_focus_handled or store.chat_focus_pending() then
                if not chat_focus_handled then
                    store.consume_chat_focus()
                    chat_focus_handled = true
                    if switch_to_chat() then
                        dirty = true
                    end
                end
            else
                if switch_to_page(focus_page) then
                    dirty = true
                end
                local focus_target = navigation:page(focus_page)
                if focus_target and type(focus_target.play_progress_alert) == "function" then
                    focus_target:play_progress_alert()
                end
            end
        end
        if monitor:refresh_tts(tts_ctl) then
            dirty = true
        end
        if not input:is_screensaver() and controller:sync_tts_page() then
            dirty = true
        end
        if input:tick() then
            dirty = true
        end
        if sync_gif_overlay() then
            dirty = true
        end

        if dirty then
            draw()
            dirty = false
        end
        if running then
            local event = screen:poll(WAIT_MS)
            if event then
                if input:handle(event) then
                    dirty = true
                end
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
