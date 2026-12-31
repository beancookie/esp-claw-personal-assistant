-- MP3 library scanning for the personal-assistant music page.
--
-- Music files live under <DATA>/music (/sdcard/music on the device). The
-- library is a plain directory scan: only regular .mp3 files are listed,
-- sorted case-insensitively by file name. Missing or unreadable directories
-- yield an empty list instead of throwing, so the page can still render.

local storage = require("storage")

local M = {}

M.DIR_NAME = "music"

function M.music_dir()
    return storage.join_path(storage.get_root_dir(), M.DIR_NAME)
end

local function valid_name(name)
    if type(name) ~= "string" or name == "" then
        return false
    end
    if name:sub(1, 1) == "." or name:sub(1, 1) == "~" then
        return false
    end
    if name:find("[/\\]") or name:find("%c") then
        return false
    end
    return name:lower():match("%.mp3$") ~= nil and #name > 4
end

local function title_for(name)
    return name:sub(1, #name - 4)
end

-- Return a stable, sorted array of `{ name, path, title, size }` tracks.
function M.scan(dir)
    dir = dir or M.music_dir()
    local items = storage.listdir(dir)
    if type(items) ~= "table" then
        return {}
    end
    local tracks = {}
    for _, entry in ipairs(items) do
        if type(entry) == "table" and entry.type == "file" and valid_name(entry.name) then
            tracks[#tracks + 1] = {
                name = entry.name,
                path = storage.join_path(dir, entry.name),
                title = title_for(entry.name),
                size = tonumber(entry.size) or 0,
            }
        end
    end
    table.sort(tracks, function(a, b)
        local al, bl = a.name:lower(), b.name:lower()
        if al == bl then
            return a.name < b.name
        end
        return al < bl
    end)
    return tracks
end

-- Locate a track by file name, returning its index in `tracks`.
function M.index_of(tracks, name)
    if type(name) ~= "string" or type(tracks) ~= "table" then
        return nil
    end
    for index, track in ipairs(tracks) do
        if track.name == name then
            return index, track
        end
    end
    return nil
end

-- Refresh an existing list while keeping the current track selected by file
-- name. Returns the new list, the new index and whether the list changed.
function M.refresh(current_tracks, current_name)
    local tracks = M.scan()
    local changed = type(current_tracks) ~= "table" or #current_tracks ~= #tracks
    if not changed then
        for index, track in ipairs(tracks) do
            local old = current_tracks[index]
            if not old or old.name ~= track.name or (old.size or 0) ~= (track.size or 0) then
                changed = true
                break
            end
        end
    end
    local index = M.index_of(tracks, current_name)
    return tracks, index, changed
end

return M
