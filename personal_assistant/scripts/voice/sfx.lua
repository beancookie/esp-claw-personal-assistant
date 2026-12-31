-- Pre-rendered voice prompts for new Dev-page progress.
--
-- Picks one bundled speech WAV at random (without repeating the previous one),
-- plays it once through a dedicated `audio.player` and releases it (plus the
-- shared amplifier reference) as soon as playback finishes. It never changes
-- system volume or mute, ignores unavailable audio hardware with a single
-- warning, and does not touch TTS/music state. Callers decide whether sound is
-- allowed (for example while TTS or music is active).

local time = require("time")
local storage = require("storage")
local paths = require("core.paths")
local amplifier = require("voice.amplifier")

local M = {}

M.AMP_OWNER = "coding_sfx"
M.SOUND_FILES = {
    "coding_update_1.wav",
    "coding_update_2.wav",
    "coding_update_3.wav",
    "coding_update_4.wav",
    "coding_update_5.wav",
    "coding_update_6.wav",
}
M.MAX_PLAY_MS = 5000
M.IDLE_GRACE_MS = 1200

local state = {
    player = nil,
    started_at = nil,
    audio_module = nil,
    audio_checked = false,
    warned = {},
    last_sound = nil,
    random_ready = false,
}

local function warn_once(key, message)
    if state.warned[key] then
        return
    end
    state.warned[key] = true
    print("[personal_assistant] " .. tostring(message))
end

local function error_text(value)
    if type(value) == "table" then
        local code = value.code and (tostring(value.code) .. ": ") or ""
        return code .. tostring(value.message or value)
    end
    return tostring(value)
end

local function ensure_audio()
    if not state.audio_checked then
        state.audio_checked = true
        local ok, audio = pcall(require, "audio")
        if ok and type(audio) == "table" and type(audio.player) == "function" then
            state.audio_module = audio
        end
    end
    if not state.audio_module then
        warn_once("audio", "sfx warning: audio player is unavailable")
        return nil
    end
    return state.audio_module
end

local function close_player()
    local player = state.player
    state.player = nil
    state.started_at = nil
    if player then
        pcall(player.stop, player)
        pcall(player.close, player)
    end
    -- The bundled prompts end in digital silence, so the amplifier can be cut
    -- immediately instead of waiting for the shared turn-off delay. Leaving it
    -- on would amplify idle codec noise into an audible hiss after playback.
    if type(amplifier.release) == "function" then
        pcall(amplifier.release, M.AMP_OWNER, true)
    end
end

local function sound_path(filename)
    return storage.join_path(paths.APP_ROOT, "assets", filename)
end

local function ensure_random()
    if state.random_ready then
        return
    end
    state.random_ready = true
    local seed = math.floor(tonumber(time.millis()) or 0) % 2147483647
    if seed > 0 then
        pcall(math.randomseed, seed)
    end
end

local function pick_sound()
    local count = #M.SOUND_FILES
    if count == 0 then
        return nil, nil
    end
    local candidates = {}
    for index = 1, count do
        if index ~= state.last_sound then
            local path = sound_path(M.SOUND_FILES[index])
            if storage.exists(path) then
                candidates[#candidates + 1] = { index = index, path = path }
            end
        end
    end
    if #candidates == 0 and state.last_sound ~= nil then
        local path = sound_path(M.SOUND_FILES[state.last_sound])
        if storage.exists(path) then
            candidates[1] = { index = state.last_sound, path = path }
        end
    end
    if #candidates == 0 then
        return nil, nil
    end
    ensure_random()
    local choice = candidates[math.random(#candidates)]
    return choice.index, choice.path
end

-- Start one voice prompt if none is currently playing. Returns true when
-- playback started; a busy or unavailable audio path is reported as false
-- without throwing.
function M.play()
    if state.player then
        return false
    end
    local sound_index, sound = pick_sound()
    if not sound then
        warn_once("missing", "sfx warning: notification voice prompts are missing")
        return false
    end
    local audio = ensure_audio()
    if not audio then
        return false
    end
    if type(amplifier.acquire) == "function" then
        pcall(amplifier.acquire, M.AMP_OWNER, {
            tag = "sfx",
            log = function(message)
                print("[personal_assistant] " .. tostring(message))
            end,
            warn_once = function(_, message)
                warn_once("pa", message)
            end,
        })
    end
    local ok_create, player, create_err = pcall(audio.player, { gain = 1 })
    if not ok_create or player == nil then
        if type(amplifier.release) == "function" then
            pcall(amplifier.release, M.AMP_OWNER, true)
        end
        warn_once("create", "sfx warning: cannot create player: "
            .. error_text(ok_create and create_err or player))
        return false
    end
    local ok_play, played, play_err = pcall(player.play, player, sound)
    if not ok_play or not played then
        pcall(player.stop, player)
        pcall(player.close, player)
        if type(amplifier.release) == "function" then
            pcall(amplifier.release, M.AMP_OWNER, true)
        end
        warn_once("play", "sfx warning: cannot play notification sound: "
            .. error_text(ok_play and play_err or played))
        return false
    end
    state.player = player
    state.started_at = time.millis()
    state.last_sound = sound_index
    return true
end

function M.is_playing()
    return state.player ~= nil
end

-- Poll playback progress; call once per main-loop iteration.
function M.poll()
    local player = state.player
    if not player then
        return false
    end
    local elapsed = state.started_at and time.elapsed_ms(state.started_at) or 0
    if elapsed >= M.MAX_PLAY_MS then
        close_player()
        return true
    end
    local ok, status = pcall(player.status, player)
    if not ok or type(status) ~= "table" then
        close_player()
        warn_once("status", "sfx warning: player status unavailable")
        return true
    end
    local player_state = status.state
    if player_state == "finished" then
        close_player()
        return true
    elseif player_state == "error" then
        close_player()
        warn_once("error", "sfx warning: playback failed: "
            .. error_text(status.last_error or "decode error"))
        return true
    elseif player_state == "idle" or player_state == "stopped" then
        if elapsed >= M.IDLE_GRACE_MS then
            close_player()
            return true
        end
    end
    return false
end

function M.close()
    close_player()
end

return M
