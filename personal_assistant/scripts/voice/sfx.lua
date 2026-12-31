-- Fixed voice prompt for new Dev-page progress.
--
-- Plays the bundled pre-rendered speech WAV once through a dedicated `audio.player` and
-- releases it (plus the shared amplifier reference) as soon as playback
-- finishes. It never changes system volume or mute, ignores unavailable audio
-- hardware with a single warning, and does not touch TTS/music state. Callers
-- decide whether sound is allowed (for example while TTS or music is active).

local time = require("time")
local storage = require("storage")
local paths = require("core.paths")
local amplifier = require("voice.amplifier")

local M = {}

M.AMP_OWNER = "coding_sfx"
M.SOUND_PATH = storage.join_path(paths.APP_ROOT, "assets", "coding_update.wav")
M.MAX_PLAY_MS = 4000
M.IDLE_GRACE_MS = 1200

local state = {
    player = nil,
    started_at = nil,
    audio_module = nil,
    audio_checked = false,
    warned = {},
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

local function close_player(immediate_amp)
    local player = state.player
    state.player = nil
    state.started_at = nil
    if player then
        pcall(player.stop, player)
        pcall(player.close, player)
    end
    if type(amplifier.release) == "function" then
        pcall(amplifier.release, M.AMP_OWNER, immediate_amp == true)
    end
end

-- Start the fixed voice prompt if none is currently playing. Returns true when playback
-- started; a busy or unavailable audio path is reported as false without
-- throwing.
function M.play()
    if state.player then
        return false
    end
    if not storage.exists(M.SOUND_PATH) then
        warn_once("missing", "sfx warning: notification voice prompt is missing")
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
    local ok_play, played, play_err = pcall(player.play, player, M.SOUND_PATH)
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
        close_player(true)
        return true
    end
    local ok, status = pcall(player.status, player)
    if not ok or type(status) ~= "table" then
        close_player(true)
        warn_once("status", "sfx warning: player status unavailable")
        return true
    end
    local player_state = status.state
    if player_state == "finished" then
        close_player(false)
        return true
    elseif player_state == "error" then
        close_player(true)
        warn_once("error", "sfx warning: playback failed: "
            .. error_text(status.last_error or "decode error"))
        return true
    elseif player_state == "idle" or player_state == "stopped" then
        if elapsed >= M.IDLE_GRACE_MS then
            close_player(false)
            return true
        end
    end
    return false
end

function M.close()
    close_player(true)
end

return M
