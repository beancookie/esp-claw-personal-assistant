-- Music page for personal-assistant.
--
-- Two sub-views share one page instance:
--   * list:   paginated /sdcard/music MP3 list, current track highlighted.
--   * player: large title, progress, elapsed/total time and prev/play/next.
-- Playback keeps running when other assistant pages are shown. Before speech
-- starts main.lua calls pause_for_tts(); the player and amplifier are released
-- and, after speech ends, resume_after_tts() restarts from the saved position.
-- A manual pause is never resumed automatically.

local rt = require("chat.text")
local theme = require("chat.theme")
local time = require("time")
local storage = require("storage")
local library = require("assistant.music_library")
local amplifier = require("voice.amplifier")

local M = {}

M.id = "music"
M.label = { zh = "音乐", en = "Music" }
M.cycle = true

local P = theme.P
local INK = P.ink
local SOFT_INK = P.soft_ink
local MUTED = P.muted
local ACCENT = P.accent

local NOTICE_MS = 2500
local SCAN_INTERVAL_MS = 2000
local STATUS_INTERVAL_MS = 150
local COMMAND_HOLD_MS = 500
local AMP_OWNER = "music"

local function round(value)
    return math.floor(value + 0.5)
end

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

local function cjk(renderer, zh, en)
    if renderer.has_cjk then
        return zh
    end
    return en
end

local function tracks_signature(tracks)
    local parts = {}
    for index, track in ipairs(tracks) do
        parts[index] = track.name .. "\0" .. tostring(track.size or 0)
    end
    return table.concat(parts, "\n")
end

local function list_metrics(L)
    local row_h = clamp(round(L.list_text_size * 1.42), 32, 54)
    local gap = clamp(round(L.list_text_size * 0.16), 2, 6)
    return row_h, gap
end

local function list_pages_for(tracks, L)
    local row_h, gap = list_metrics(L)
    local available = math.max(1, L.text_bottom - L.text_top)
    local per_page = math.floor((available + gap) / (row_h + gap))
    if per_page < 1 then
        per_page = 1
    end
    local count = #tracks
    local pages = math.max(1, math.ceil(count / per_page))
    return pages, per_page, row_h, gap
end

local function format_time(ms)
    local value = tonumber(ms)
    if not value or value ~= value or value < 0 then
        value = 0
    end
    local total = math.floor(value / 1000)
    local minutes = math.floor(total / 60)
    local seconds = total % 60
    return string.format("%d:%02d", minutes, seconds)
end

local function state_text(renderer, state)
    if state == "playing" then
        return cjk(renderer, "正在播放", "Playing")
    elseif state == "preparing" then
        return cjk(renderer, "正在加载…", "Loading…")
    elseif state == "paused" then
        return cjk(renderer, "已暂停", "Paused")
    elseif state == "error" then
        return cjk(renderer, "播放失败", "Playback failed")
    elseif state == "stopped" then
        return cjk(renderer, "已停止", "Stopped")
    elseif state == "finished" then
        return cjk(renderer, "播放结束", "Finished")
    elseif state == "draining" then
        return cjk(renderer, "正在播放", "Playing")
    end
    return cjk(renderer, "未播放", "Idle")
end

local function notice_text(renderer, code)
    if code == "unavailable" then
        return cjk(renderer, "音频不可用", "Audio unavailable")
    elseif code == "missing" then
        return cjk(renderer, "文件不存在", "File missing")
    end
    return cjk(renderer, "播放失败", "Playback failed")
end

local function fill_triangle(ctx, cx, cy, size, direction, color)
    local half_h = size * 0.5
    local base_x = direction >= 0 and (cx - size * 0.36) or (cx + size * 0.36)
    local apex_x = direction >= 0 and (cx + size * 0.46) or (cx - size * 0.46)
    local rows = math.max(2, round(size))
    ctx.fillStyle = color
    for row = 0, rows - 1 do
        local y = cy - half_h + (row + 0.5) * (size / rows)
        local factor = 1 - math.abs(y - cy) / half_h
        local width = (apex_x - base_x) * factor
        if width ~= 0 then
            local x1 = math.min(base_x, base_x + width)
            local x2 = math.max(base_x, base_x + width)
            local w = round(x2 - x1)
            if w > 0 then
                ctx:fillRect(round(x1), round(y - 0.5), w, 1)
            end
        end
    end
end

local function draw_play_icon(renderer, cx, cy, size, color)
    fill_triangle(renderer.ctx, cx + size * 0.06, cy, size, 1, color)
end

local function draw_pause_icon(renderer, cx, cy, size, color)
    local ctx = renderer.ctx
    local bar_w = math.max(2, round(size * 0.24))
    local gap = math.max(2, round(size * 0.18))
    local bar_h = round(size * 0.84)
    local top = round(cy - bar_h / 2)
    ctx.fillStyle = color
    ctx:fillRect(round(cx - gap / 2 - bar_w), top, bar_w, bar_h)
    ctx:fillRect(round(cx + gap / 2), top, bar_w, bar_h)
end

local function draw_prev_icon(renderer, cx, cy, size, color)
    local ctx = renderer.ctx
    local bar_w = math.max(2, round(size * 0.14))
    local bar_h = round(size * 0.82)
    ctx.fillStyle = color
    ctx:fillRect(round(cx - size * 0.46), round(cy - bar_h / 2), bar_w, bar_h)
    fill_triangle(ctx, cx + size * 0.08, cy, size, -1, color)
end

local function draw_next_icon(renderer, cx, cy, size, color)
    local ctx = renderer.ctx
    local bar_w = math.max(2, round(size * 0.14))
    local bar_h = round(size * 0.82)
    ctx.fillStyle = color
    ctx:fillRect(round(cx + size * 0.46 - bar_w), round(cy - bar_h / 2), bar_w, bar_h)
    fill_triangle(ctx, cx - size * 0.08, cy, size, 1, color)
end

function M.new(env)
    local initial = type(env) == "table" and env.initial_page or nil
    local self = setmetatable({
        active = type(initial) ~= "string" or initial == "music",
        closed = false,
        tracks = {},
        tracks_sig = nil,
        scanned = false,
        scan_at = nil,
        poll_at = nil,
        list_page = 1,
        view = "list",
        current_name = nil,
        player = nil,
        player_state = "idle",
        buffering = false,
        position_ms = 0,
        duration_ms = 0,
        play_started_at = nil,
        command_hold_at = nil,
        command_hold_state = nil,
        manual_paused = false,
        tts_active = false,
        tts_interrupted = false,
        resume_position_ms = 0,
        audio_module = nil,
        audio_checked = false,
        terminal_hold_until = nil,
        amp = amplifier,
        notice_code = nil,
        notice_at = nil,
        hitboxes = {},
        last_sig = nil,
        warned = {},
        log_prefix = "[personal_assistant]",
    }, { __index = M })
    return self
end

function M:_log(message)
    print(self.log_prefix .. " music " .. tostring(message))
end

function M:_warn_once(key, message)
    if not self.warned[key] then
        self.warned[key] = true
        print(self.log_prefix .. " " .. tostring(message))
    end
end

function M:_clear_notice()
    self.notice_code = nil
    self.notice_at = nil
end

function M:_fail(message, code)
    self:_log("play failed: " .. tostring(message))
    self.notice_code = code or "failed"
    self.notice_at = time.millis()
end

function M:_ensure_audio()
    if not self.audio_checked then
        self.audio_checked = true
        local ok, audio = pcall(require, "audio")
        if ok and type(audio) == "table" and type(audio.player) == "function" then
            self.audio_module = audio
        end
    end
    if not self.audio_module then
        self:_warn_once("audio", "music warning: audio player is unavailable")
        return nil
    end
    return self.audio_module
end

function M:_acquire_amp()
    if self.closed or not self.amp then
        return false
    end
    return self.amp.acquire(AMP_OWNER, {
        tag = "music",
        log = function(message)
            print("[personal_assistant] " .. tostring(message))
        end,
        warn_once = function(_, message)
            self:_warn_once("pa", message)
        end,
    })
end

function M:_release_amp(immediate)
    if self.amp then
        self.amp.release(AMP_OWNER, immediate == true)
    end
end

function M:_close_player(immediate_amp)
    local player = self.player
    self.player = nil
    if player then
        pcall(player.stop, player)
        pcall(player.close, player)
    end
    self:_release_amp(immediate_amp)
end

function M:_current_track()
    local _, track = library.index_of(self.tracks, self.current_name)
    return track
end

function M:_read_player_snapshot(player)
    local ok, status = pcall(player.status, player)
    if not ok or type(status) ~= "table" then
        return nil
    end
    local position = tonumber(status.position_ms)
    if position and position >= 0 and position == position then
        self.position_ms = position
    end
    local duration = tonumber(status.duration_ms)
    if duration and duration > 0 and duration == duration then
        self.duration_ms = duration
    end
    return status
end

function M:_play_track(track, start_ms)
    if self.closed or type(track) ~= "table" then
        return false
    end
    start_ms = math.max(0, math.floor(tonumber(start_ms) or 0))
    local same = self.current_name == track.name
    self.current_name = track.name
    self.manual_paused = false
    self.position_ms = start_ms
    if not same or start_ms <= 0 then
        self.duration_ms = 0
    end
    self.buffering = false
    self.play_started_at = time.millis()
    self.command_hold_at = nil
    self.command_hold_state = nil
    if self.tts_active then
        self:_close_player(false)
        self.tts_interrupted = true
        self.resume_position_ms = start_ms
        self.player_state = "paused"
        self:_clear_notice()
        return true
    end
    if not storage.exists(track.path) then
        self:_close_player(true)
        self.player_state = "error"
        self:_fail("missing file " .. tostring(track.name), "missing")
        return false
    end
    local audio = self:_ensure_audio()
    if not audio then
        self:_close_player(true)
        self.player_state = "error"
        self:_fail("audio player is unavailable", "unavailable")
        return false
    end
    self:_acquire_amp()
    if not self.player then
        local ok_create, player, create_err = pcall(audio.player, { gain = 1 })
        if not ok_create or player == nil then
            self.player_state = "error"
            self:_release_amp(true)
            self:_fail("cannot create player: " .. tostring(ok_create and create_err or player))
            return false
        end
        self.player = player
    end
    local options = { start_ms = start_ms }
    self.poll_at = nil
    self.terminal_hold_until = time.millis() + 700
    local ok_play, played, play_err = pcall(self.player.play, self.player, track.path, options)
    if not ok_play or not played then
        local detail = ok_play and play_err or played
        if type(detail) == "table" then
            detail = tostring(detail.code or "") .. (detail.message and (": " .. tostring(detail.message)) or "")
        end
        self:_close_player(true)
        self.player_state = "error"
        self:_fail("cannot play " .. tostring(track.name) .. ": " .. tostring(detail))
        return false
    end
    self.player_state = "preparing"
    self.tts_interrupted = false
    self.manual_paused = false
    self.buffering = false
    self:_clear_notice()
    return true
end

function M:_on_finished()
    if #self.tracks == 0 or self.closed then
        self:_close_player(true)
        self.current_name = nil
        self.player_state = "idle"
        self.position_ms = 0
        self.duration_ms = 0
        self.buffering = false
        self.manual_paused = false
        self.tts_interrupted = false
        self.view = "list"
        return
    end
    local index = library.index_of(self.tracks, self.current_name) or 0
    local next_index = 1
    if index >= 1 and index < #self.tracks then
        next_index = index + 1
    end
    local next_track = self.tracks[next_index]
    self.position_ms = 0
    self.duration_ms = 0
    self.buffering = false
    self.manual_paused = false
    self:_play_track(next_track, 0)
end

function M:_sync_status()
    local player = self.player
    if not player then
        return
    end
    local status = self:_read_player_snapshot(player)
    if not status then
        self:_close_player(true)
        self.player_state = "error"
        self.buffering = false
        self:_fail("player status unavailable")
        return
    end
    local state = status.state
    if self.terminal_hold_until and time.millis() < self.terminal_hold_until
            and (state == "finished" or state == "error"
                or state == "idle" or state == "stopped") then
        return
    end
    if self.terminal_hold_until and time.millis() >= self.terminal_hold_until then
        self.terminal_hold_until = nil
    end
    local buffering = status.buffering == true
    if buffering ~= self.buffering then
        self.buffering = buffering
    end
    if state == "finished" then
        self:_on_finished()
        return
    elseif state == "error" then
        local detail = tostring(status.last_error or "decode error")
        if status.error_code then
            detail = detail .. " (" .. tostring(status.error_code) .. ")"
        end
        if status.http_status then
            detail = detail .. " HTTP " .. tostring(status.http_status)
        end
        local name = self.current_name and (" for " .. tostring(self.current_name)) or ""
        self:_close_player(true)
        self.player_state = "error"
        self.buffering = false
        self:_fail(detail .. name)
        return
    elseif state == "idle" or state == "stopped" then
        local elapsed = self.play_started_at and time.elapsed_ms(self.play_started_at) or 9999
        if elapsed > 1500 then
            self:_close_player(true)
            self.player_state = "stopped"
            self.buffering = false
            self.command_hold_at = nil
            self.command_hold_state = nil
        end
        return
    end
    local next_state = state
    if self.command_hold_at and self.command_hold_state then
        if time.elapsed_ms(self.command_hold_at) < COMMAND_HOLD_MS then
            if state == "playing" or state == "paused" then
                next_state = self.command_hold_state
            end
        else
            self.command_hold_at = nil
            self.command_hold_state = nil
        end
    end
    self.player_state = next_state or self.player_state
end

function M:_refresh_tracks()
    local old_tracks = self.tracks
    local new_tracks = library.scan()
    local new_sig = tracks_signature(new_tracks)
    if self.scanned and new_sig == self.tracks_sig then
        return false
    end
    self.scanned = true
    self.tracks_sig = new_sig
    local current = self.current_name
    local old_index = library.index_of(old_tracks, current)
    local _, current_after = library.index_of(new_tracks, current)
    local was_playing = self.tts_interrupted
        or self.player_state == "playing"
        or self.player_state == "preparing"
        or self.player_state == "draining"
    local was_paused = self.player_state == "paused" or self.manual_paused
    self.tracks = new_tracks
    if current and not current_after then
        self:_close_player(true)
        self.position_ms = 0
        self.duration_ms = 0
        self.buffering = false
        self.command_hold_at = nil
        self.command_hold_state = nil
        if #new_tracks == 0 then
            self:_log("current track removed; music list is empty")
            self.current_name = nil
            self.player_state = "idle"
            self.manual_paused = false
            self.tts_interrupted = false
            self.resume_position_ms = 0
            self.terminal_hold_until = nil
            self.view = "list"
        else
            local target = math.max(1, math.floor(tonumber(old_index) or 1))
            if target > #new_tracks then
                target = 1
            end
            local next_track = new_tracks[target]
            self:_log("current track removed; switching to " .. next_track.name)
            if was_playing then
                if self.tts_active then
                    self.current_name = next_track.name
                    self.player_state = "paused"
                    self.manual_paused = false
                    self.tts_interrupted = true
                    self.resume_position_ms = 0
                else
                    self.tts_interrupted = false
                    self.current_name = next_track.name
                    self:_play_track(next_track, 0)
                end
            else
                self.current_name = next_track.name
                self.player_state = was_paused and "paused" or "idle"
                self.manual_paused = was_paused
                self.tts_interrupted = false
                self.resume_position_ms = 0
            end
        end
    end
    local L = nil
    if self.layout then
        L = self.layout
    end
    if L then
        local pages = list_pages_for(self.tracks, L)
        self.list_page = clamp(self.list_page, 1, pages)
    end
    return true
end

function M:_ui_signature()
    local pos_sec = math.floor((tonumber(self.position_ms) or 0) / 1000)
    local dur_sec = math.floor((tonumber(self.duration_ms) or 0) / 1000)
    return table.concat({
        tostring(self.view),
        tostring(self.current_name),
        tostring(#self.tracks),
        tostring(self.list_page),
        tostring(self.player_state),
        tostring(self.buffering == true),
        tostring(pos_sec),
        tostring(dur_sec),
        tostring(self.notice_code or ""),
        tostring(self.tts_active == true),
        tostring(self.manual_paused == true),
    }, "|")
end

function M:clear_hitboxes()
    self.hitboxes = {}
end

function M:on_enter()
    if self.closed then
        return
    end
    self.active = true
    self.view = "list"
    self:clear_hitboxes()
    self:_clear_notice()
    self.scan_at = time.millis()
    self:_refresh_tracks()
end

function M:on_leave()
    self.active = false
    self:clear_hitboxes()
    self:_clear_notice()
end

function M:is_playing()
    local state = self.player_state
    return self.player ~= nil
        and (state == "playing" or state == "preparing" or state == "draining")
end

function M:poll()
    if self.closed then
        return false
    end
    local changed = false
    local now = time.millis()
    if self.notice_code and self.notice_at
            and time.elapsed_ms(self.notice_at) >= NOTICE_MS then
        self:_clear_notice()
        changed = true
    end
    local should_scan = self.active or self.player ~= nil or self.tts_interrupted
    if should_scan and (not self.scan_at
            or time.elapsed_ms(self.scan_at) >= SCAN_INTERVAL_MS) then
        self.scan_at = now
        if self:_refresh_tracks() then
            changed = true
        end
    end
    if self.player and (not self.poll_at
            or time.elapsed_ms(self.poll_at) >= STATUS_INTERVAL_MS) then
        self.poll_at = now
        self:_sync_status()
    elseif not self.player then
        self.poll_at = nil
    end
    local sig = self:_ui_signature()
    if sig ~= self.last_sig then
        self.last_sig = sig
        changed = true
    end
    return changed
end

function M:pause_for_tts()
    local changed = not self.tts_active
    self.tts_active = true
    if self.closed then
        return changed
    end
    local player = self.player
    if not player then
        return changed
    end
    local state = self.player_state
    local was_playing = self.tts_interrupted or state == "playing"
        or state == "preparing" or state == "draining"
    local was_paused = state == "paused" or self.manual_paused
    self:_read_player_snapshot(player)
    self.resume_position_ms = math.max(0, math.floor(tonumber(self.position_ms) or 0))
    if was_playing then
        self.manual_paused = false
        self.tts_interrupted = true
    else
        self.tts_interrupted = false
    end
    self:_close_player(false)
    if was_playing or was_paused then
        self.player_state = "paused"
    end
    self.buffering = false
    self.command_hold_at = nil
    self.command_hold_state = nil
    return true
end

function M:resume_after_tts()
    local changed = self.tts_active
    self.tts_active = false
    if self.closed then
        return changed
    end
    if not self.tts_interrupted then
        return changed
    end
    self.tts_interrupted = false
    if self.manual_paused or not self.current_name then
        return true
    end
    local _, track = library.index_of(self.tracks, self.current_name)
    if not track then
        return true
    end
    local position = math.max(0, math.floor(tonumber(self.resume_position_ms) or 0))
    self.position_ms = position
    self:_play_track(track, position)
    return true
end

function M:toggle_play()
    if self.closed then
        return false
    end
    local track = self:_current_track()
    if not track then
        if #self.tracks > 0 then
            track = self.tracks[1]
            self.current_name = track.name
        else
            return false
        end
    end
    local state = self.player_state
    local playing = self.player ~= nil
        and (state == "playing" or state == "preparing" or state == "draining")
    if playing then
        self:_read_player_snapshot(self.player)
        local ok, paused = pcall(self.player.pause, self.player)
        if not ok or paused == false then
            self:_fail("cannot pause")
            return true
        end
        self.manual_paused = true
        self.tts_interrupted = false
        self.player_state = "paused"
        self.buffering = false
        self.resume_position_ms = math.max(0, self.position_ms or 0)
        self.command_hold_at = time.millis()
        self.command_hold_state = "paused"
        self:_release_amp(false)
        self:_clear_notice()
        return true
    end
    self.manual_paused = false
    self.tts_interrupted = false
    self:_clear_notice()
    if self.tts_active then
        self.tts_interrupted = true
        local pos = state == "paused" and (self.resume_position_ms or self.position_ms or 0) or 0
        self.resume_position_ms = math.max(0, pos)
        self.position_ms = self.resume_position_ms
        self.player_state = "paused"
        self:_close_player(false)
        return true
    end
    if self.player and state == "paused" then
        self:_acquire_amp()
        local ok, resumed = pcall(self.player.resume, self.player)
        if ok and resumed ~= false then
            self.player_state = "playing"
            self.buffering = false
            self.command_hold_at = time.millis()
            self.command_hold_state = "playing"
            return true
        end
        local pos = math.max(0, tonumber(self.resume_position_ms)
            or tonumber(self.position_ms) or 0)
        self:_close_player(true)
        self.player_state = "paused"
        return self:_play_track(track, pos)
    end
    local start_ms = 0
    if state == "paused" then
        start_ms = math.max(0, tonumber(self.resume_position_ms)
            or tonumber(self.position_ms) or 0)
    end
    return self:_play_track(track, start_ms)
end

function M:_step_track(delta)
    if #self.tracks == 0 then
        return false
    end
    local index = library.index_of(self.tracks, self.current_name)
    if not index then
        index = 1
    end
    local target = ((index - 1 + delta) % #self.tracks) + 1
    local track = self.tracks[target]
    self.manual_paused = false
    self.tts_interrupted = false
    self.resume_position_ms = 0
    self.position_ms = 0
    self.duration_ms = 0
    return self:_play_track(track, 0)
end

function M:on_tap(x, y)
    if self.closed then
        return false
    end
    local chosen = nil
    for _, box in ipairs(self.hitboxes or {}) do
        if x >= box.x and x <= box.x + box.w
                and y >= box.y and y <= box.y + box.h then
            chosen = box
            break
        end
    end
    if not chosen then
        return false
    end
    if chosen.kind == "header" then
        if self.view == "list" then
            if self.current_name and self:_current_track() then
                self.view = "player"
                self:clear_hitboxes()
                return true
            end
            return false
        end
        self.view = "list"
        self:clear_hitboxes()
        return true
    elseif chosen.kind == "track" then
        local name = chosen.name
        if name == self.current_name then
            self:toggle_play()
            self.view = "player"
            self:clear_hitboxes()
            return true
        end
        local _, track = library.index_of(self.tracks, name)
        if not track then
            return false
        end
        self.manual_paused = false
        self.tts_interrupted = false
        self.resume_position_ms = 0
        self.position_ms = 0
        self.duration_ms = 0
        self:_play_track(track, 0)
        return true
    elseif chosen.kind == "prev" then
        self:_step_track(-1)
        return true
    elseif chosen.kind == "next" then
        self:_step_track(1)
        return true
    elseif chosen.kind == "center" then
        self:toggle_play()
        return true
    end
    return false
end

function M:page_count(renderer, state)
    if type(state) ~= "table" or type(state.layout) ~= "table" then
        return 1
    end
    return list_pages_for(self.tracks, state.layout)
end

function M:turn_page(delta, renderer, state)
    if self.view ~= "list" or type(state) ~= "table"
            or type(state.layout) ~= "table" then
        return false
    end
    local count = list_pages_for(self.tracks, state.layout)
    local target = self.list_page + delta
    if target < 1 or target > count or target == self.list_page then
        return false
    end
    self.list_page = target
    return true
end

function M:_draw_list(renderer, state, hitboxes)
    local L = state.layout
    local ctx = renderer.ctx
    local pages, per_page, row_h, row_gap = list_pages_for(self.tracks, L)
    local page_index = clamp(math.floor(tonumber(self.list_page) or 1), 1, pages)
    self.list_page = page_index
    local count = #self.tracks
    local current = self:_current_track()
    local count_text = string.format(
        cjk(renderer, "%d 首", "%d tracks"), count)
    if count == 1 and not renderer.has_cjk then
        count_text = "1 track"
    end
    local meta1
    if current then
        local text = state_text(renderer, self.player_state)
        if self.player_state == "playing" and self.buffering then
            text = cjk(renderer, "缓冲中", "Buffering")
        end
        meta1 = text .. " · " .. current.title
    elseif count == 0 then
        meta1 = cjk(renderer, "暂无音乐", "No music")
    else
        meta1 = count_text
    end
    local meta2 = ""
    if count > 0 then
        meta2 = count_text
        if pages > 1 then
            meta2 = meta2 .. string.format(" · %d/%d", page_index, pages)
        end
    end
    local title = renderer:label("music")
    renderer:begin_page(state, title, meta1, meta2, { panel = false })
    if current then
        hitboxes[#hitboxes + 1] = {
            kind = "header",
            x = 0, y = 0,
            w = renderer.width, h = L.header_hit_bottom,
        }
    end
    if count == 0 then
        renderer:draw_message(state,
            cjk(renderer, "暂无音乐", "No music"),
            cjk(renderer, "通过 Hub 上传 MP3", "Upload MP3 via Hub"))
    else
        local first = (page_index - 1) * per_page + 1
        local last = math.min(count, first + per_page - 1)
        local text_font = renderer:font(L.list_text_size)
        local pad_x = clamp(round(L.text_pad * 0.75), 6, 12)
        for index = first, last do
            local track = self.tracks[index]
            local row = index - first
            local top = L.text_top + row * (row_h + row_gap)
            local left, span = renderer.span_at(top, row_h)
            local inset = clamp(round(L.text_pad * 0.22), 2, 5)
            local card_x = left + inset
            local card_w = math.max(1, span - inset * 2)
            local is_current = track.name == self.current_name
            local playing = is_current and self.player ~= nil
                and (self.player_state == "playing"
                    or self.player_state == "preparing"
                    or self.player_state == "draining")
            local card_color = is_current and P.card_active or P.card
            theme.fill_rounded(ctx, card_x, top, card_w, row_h,
                clamp(round(row_h * 0.26), 5, 10), card_color)
            local badge = clamp(round(row_h * 0.56), 18, 26)
            local badge_x = card_x + pad_x
            local badge_cy = top + row_h / 2
            local badge_color = P.accent_soft
            local icon_color = ACCENT
            if is_current then
                if self.player_state == "error" then
                    badge_color = P.danger
                else
                    badge_color = ACCENT
                end
                icon_color = P.on_accent
            end
            theme.fill_rounded(ctx, badge_x, badge_cy - badge / 2,
                badge, badge, math.floor(badge / 2), badge_color)
            local icon_size = round(badge * 0.52)
            if playing then
                draw_pause_icon(renderer, badge_x + badge / 2, badge_cy,
                    icon_size, icon_color)
            else
                draw_play_icon(renderer, badge_x + badge / 2, badge_cy,
                    icon_size, icon_color)
            end
            local gap = clamp(round(row_h * 0.22), 4, 8)
            local text_x = badge_x + badge + gap
            local max_text = math.max(1, card_x + card_w - pad_x - text_x)
            local title_text = rt.fit_text(ctx, track.title, max_text, text_font)
            ctx.font = text_font
            ctx.fillStyle = is_current and INK or SOFT_INK
            ctx.textAlign = "left"
            ctx.textBaseline = "middle"
            ctx:fillText(title_text, round(text_x), round(badge_cy))
            hitboxes[#hitboxes + 1] = {
                kind = "track",
                name = track.name,
                x = card_x,
                y = top,
                w = card_w,
                h = row_h,
            }
        end
    end
end

function M:_player_layout(renderer, state, title_text)
    local L = state.layout
    local available = math.max(1, L.text_bottom - L.text_top)
    local meta_h = math.max(L.list_meta_size + 4, round(L.list_meta_size * 1.35))
    local bar_h = clamp(round(L.body_size * 0.22), 4, 9)
    local controls_size = clamp(round(available * 0.23), 32, 56)
    local controls_cy = L.text_bottom - 2 - controls_size / 2
    local controls_top = controls_cy - controls_size / 2
    local gap_progress = clamp(round(available * 0.045), 4, 9)
    local progress_bottom = controls_top - gap_progress
    local time_cy = progress_bottom - meta_h / 2
    local bar_gap = clamp(round(meta_h * 0.22), 3, 6)
    local bar_cy = time_cy - meta_h / 2 - bar_gap - bar_h / 2
    local progress_top = bar_cy - bar_h / 2
    local gap_state = clamp(round(available * 0.025), 3, 6)
    local state_cy = (progress_top - gap_state) - meta_h / 2
    local state_top = state_cy - meta_h / 2
    local gap_title = clamp(round(available * 0.03), 3, 8)
    local layout = {
        meta_h = meta_h,
        bar_h = bar_h,
        bar_cy = bar_cy,
        time_cy = time_cy,
        state_cy = state_cy,
        progress_top = progress_top,
        controls_size = controls_size,
        controls_cy = controls_cy,
        controls_top = controls_top,
    }
    local title_top = L.text_top
    local title_bottom = math.max(title_top + 1, state_top - gap_title)
    local title_h = math.max(1, title_bottom - title_top)
    local center_y = (title_top + title_bottom) / 2
    local pad = L.text_pad
    local max_size = clamp(round(L.body_size * 1.05), 18, 34)
    local min_size = clamp(round(L.body_size * 0.68), 16, 24)
    local chosen = nil
    local ctx = renderer.ctx
    for size = max_size, min_size, -1 do
        local line_h = round(size * 1.18)
        local line_gap = clamp(round(size * 0.12), 2, 5)
        local block_two = line_h * 2 + line_gap
        local font = renderer:font(size)
        ctx.font = font
        local metrics = ctx:measureText(title_text)
        local text_w = metrics and metrics.width or 0
        local _, span1 = renderer.span_at(center_y - line_h / 2, line_h)
        local w1 = math.max(1, span1 - pad * 2)
        if text_w <= w1 then
            chosen = {
                font = font,
                size = size,
                line_h = line_h,
                line_gap = 0,
                lines = { title_text },
                widths = { w1 },
                block_h = line_h,
                block_top = center_y - line_h / 2,
            }
            break
        end
        if block_two <= title_h then
            local y1 = center_y - block_two / 2
            local y2 = y1 + line_h + line_gap
            local _, span_a = renderer.span_at(y1, line_h)
            local _, span_b = renderer.span_at(y2, line_h)
            local w_a = math.max(1, span_a - pad * 2)
            local w_b = math.max(1, span_b - pad * 2)
            local lines = rt.wrap_lines(title_text, ctx, font, { w_a, w_b }, 2)
            if #lines <= 2 and #lines > 0 then
                chosen = {
                    font = font,
                    size = size,
                    line_h = line_h,
                    line_gap = line_gap,
                    lines = lines,
                    widths = { w_a, w_b },
                    block_h = block_two,
                    block_top = y1,
                }
                break
            end
        end
    end
    if not chosen then
        local size = min_size
        local line_h = round(size * 1.18)
        local line_gap = clamp(round(size * 0.12), 2, 5)
        local block_two = line_h * 2 + line_gap
        local font = renderer:font(size)
        ctx.font = font
        if block_two <= title_h then
            local y1 = center_y - block_two / 2
            local y2 = y1 + line_h + line_gap
            local _, span_a = renderer.span_at(y1, line_h)
            local _, span_b = renderer.span_at(y2, line_h)
            local w_a = math.max(1, span_a - pad * 2)
            local w_b = math.max(1, span_b - pad * 2)
            local lines = rt.wrap_lines(title_text, ctx, font, { w_a, w_b }, 2)
            if #lines > 2 then
                lines = { lines[1], lines[2] }
                lines[2] = rt.fit_text(ctx, (lines[2] or "") .. "…", w_b, font)
            end
            chosen = {
                font = font,
                lines = lines,
                widths = { w_a, w_b },
                block_top = y1,
                block_h = block_two,
                line_h = line_h,
                line_gap = line_gap,
            }
        else
            local _, span1 = renderer.span_at(center_y - line_h / 2, line_h)
            local w1 = math.max(1, span1 - pad * 2)
            chosen = {
                font = font,
                lines = { rt.fit_text(ctx, title_text, w1, font) },
                widths = { w1 },
                block_top = center_y - line_h / 2,
                block_h = line_h,
                line_h = line_h,
                line_gap = 0,
            }
        end
    end
    layout.title = chosen
    return layout
end

function M:_draw_player(renderer, state, hitboxes)
    local L = state.layout
    local ctx = renderer.ctx
    local current = self:_current_track()
    local title_text = current and current.title
        or cjk(renderer, "未选择歌曲", "No track")
    local index = library.index_of(self.tracks, self.current_name) or 0
    local ordinal = ""
    if current and #self.tracks > 0 then
        ordinal = string.format("%d / %d", index, #self.tracks)
    end
    renderer:begin_page(state,
        cjk(renderer, "播放", "Player"),
        cjk(renderer, "轻触顶部返回列表", "Tap top to return"),
        ordinal,
        { panel = false })
    hitboxes[#hitboxes + 1] = {
        kind = "header",
        x = 0, y = 0,
        w = renderer.width, h = L.header_hit_bottom,
    }
    local layout = self:_player_layout(renderer, state, title_text)
    local title = layout.title
    ctx.font = title.font
    ctx.fillStyle = INK
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    for i, line in ipairs(title.lines) do
        local line_y = title.block_top + (i - 1) * (title.line_h + (title.line_gap or 0))
        local span_left, span = renderer.span_at(line_y, title.line_h)
        local max_w = math.max(1, span - L.text_pad * 2)
        local fitted = rt.fit_text(ctx, line, max_w, title.font)
        ctx.font = title.font
        ctx.fillStyle = INK
        ctx.textAlign = "center"
        ctx.textBaseline = "middle"
        ctx:fillText(fitted, round(span_left + span / 2),
            round(line_y + title.line_h / 2))
    end

    local state_label
    if self.tts_active and self.tts_interrupted then
        state_label = cjk(renderer, "语音播报中", "Speaking")
    elseif self.player_state == "playing" and self.buffering then
        state_label = cjk(renderer, "缓冲中", "Buffering")
    else
        state_label = state_text(renderer, self.player_state)
    end
    local state_font = renderer:font(L.list_meta_size)
    local state_left, state_span = renderer.span_at(layout.state_cy - layout.meta_h / 2, layout.meta_h)
    ctx.font = state_font
    ctx.fillStyle = self.player_state == "error" and P.danger or MUTED
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    ctx:fillText(rt.fit_text(ctx, state_label, math.max(1, state_span - L.text_pad * 2), state_font),
        round(state_left + state_span / 2), round(layout.state_cy))

    local bar_top = layout.bar_cy - layout.bar_h / 2
    local bar_left, bar_span = renderer.span_at(bar_top, layout.bar_h)
    local bar_x = bar_left + L.text_pad
    local bar_w = math.max(1, bar_span - L.text_pad * 2)
    theme.fill_rounded(ctx, bar_x, bar_top, bar_w, layout.bar_h,
        math.floor(layout.bar_h / 2), P.border)
    local duration = tonumber(self.duration_ms) or 0
    local position = tonumber(self.position_ms) or 0
    if duration > 0 then
        if position < 0 then
            position = 0
        elseif position > duration then
            position = duration
        end
        local fill_w = round(bar_w * clamp(position / duration, 0, 1))
        if fill_w > 0 then
            theme.fill_rounded(ctx, bar_x, bar_top, fill_w, layout.bar_h,
                math.floor(layout.bar_h / 2), ACCENT)
        end
    end
    local time_font = renderer:font(L.list_meta_size)
    local time_left, time_span = renderer.span_at(layout.time_cy - layout.meta_h / 2, layout.meta_h)
    local time_x1 = time_left + L.text_pad
    local time_x2 = time_left + time_span - L.text_pad
    local elapsed_text = format_time(position)
    local total_text = duration > 0 and format_time(duration) or "--:--"
    local time_max = math.max(1, time_span * 0.38)
    ctx.font = time_font
    ctx.fillStyle = MUTED
    ctx.textBaseline = "middle"
    ctx.textAlign = "left"
    ctx:fillText(rt.fit_text(ctx, elapsed_text, time_max, time_font),
        round(time_x1), round(layout.time_cy))
    ctx.textAlign = "right"
    ctx:fillText(rt.fit_text(ctx, total_text, time_max, time_font),
        round(time_x2), round(layout.time_cy))
    ctx.textAlign = "left"

    local controls_size = layout.controls_size
    local controls_cy = layout.controls_cy
    local ctrl_left, ctrl_span = renderer.span_at(layout.controls_top, controls_size)
    local center_x = ctrl_left + ctrl_span / 2
    local gap = clamp(round(controls_size * 0.45), 8, 20)
    local max_gap = math.floor((ctrl_span - L.text_pad * 2 - controls_size * 3) / 2)
    if max_gap < gap then
        gap = math.max(4, max_gap)
    end
    local spacing = controls_size + gap
    local prev_x = center_x - spacing
    local next_x = center_x + spacing
    local playing = self.player ~= nil
        and (self.player_state == "playing"
            or self.player_state == "preparing"
            or self.player_state == "draining")
    theme.fill_rounded(ctx, prev_x - controls_size / 2, controls_cy - controls_size / 2,
        controls_size, controls_size, math.floor(controls_size / 2), P.card)
    theme.fill_rounded(ctx, center_x - controls_size / 2, controls_cy - controls_size / 2,
        controls_size, controls_size, math.floor(controls_size / 2), ACCENT)
    theme.fill_rounded(ctx, next_x - controls_size / 2, controls_cy - controls_size / 2,
        controls_size, controls_size, math.floor(controls_size / 2), P.card)
    local icon_size = round(controls_size * 0.42)
    draw_prev_icon(renderer, prev_x, controls_cy, icon_size, INK)
    draw_next_icon(renderer, next_x, controls_cy, icon_size, INK)
    if playing then
        draw_pause_icon(renderer, center_x, controls_cy, icon_size, P.on_accent)
    else
        draw_play_icon(renderer, center_x, controls_cy, icon_size, P.on_accent)
    end
    local touch = controls_size + 8
    local half = touch / 2
    hitboxes[#hitboxes + 1] = {
        kind = "prev",
        x = prev_x - half, y = controls_cy - half, w = touch, h = touch,
    }
    hitboxes[#hitboxes + 1] = {
        kind = "center",
        x = center_x - half, y = controls_cy - half, w = touch, h = touch,
    }
    hitboxes[#hitboxes + 1] = {
        kind = "next",
        x = next_x - half, y = controls_cy - half, w = touch, h = touch,
    }
end

function M:draw(renderer, state)
    if self.closed then
        return
    end
    self.layout = state.layout
    self.hitboxes = {}
    local hitboxes = self.hitboxes
    if self.view == "player" and not self:_current_track() then
        self.view = "list"
    end
    if self.view == "player" then
        self:_draw_player(renderer, state, hitboxes)
    else
        self:_draw_list(renderer, state, hitboxes)
    end
    local footer
    if self.notice_code then
        footer = notice_text(renderer, self.notice_code)
    else
        footer = string.format("%d/%d · %s",
            renderer:cycle_index("music"), renderer:cycle_count(), renderer:menu_hint(state))
    end
    renderer:draw_footer(state, footer)
    renderer.screen:endFrame()
end

function M:close()
    if self.closed then
        return
    end
    self.closed = true
    self.active = false
    self.tts_active = false
    self.tts_interrupted = false
    self.manual_paused = false
    self.command_hold_at = nil
    self.command_hold_state = nil
    self:_close_player(true)
    self:_release_amp(true)
    self.player_state = "idle"
    self.buffering = false
    self.position_ms = 0
    self.duration_ms = 0
    self.current_name = nil
    self.hitboxes = {}
    self.view = "list"
end

return M
