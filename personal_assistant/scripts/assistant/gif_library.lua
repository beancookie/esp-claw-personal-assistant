-- Animated GIF frame-package loader for the personal-assistant GIF page.
--
-- The Hub converts an uploaded GIF into JPEG frames plus `manifest.json`
-- under <DATA>/gif/<package> and publishes the active package name in
-- <DATA>/gif/active only after every frame is in place. This module validates
-- that layout without decoding any image; frames are loaded one at a time by
-- page_gif.lua.

local storage = require("storage")

local json_ok, json = pcall(require, "json")

local M = {}

M.DIR_NAME = "gif"
M.ACTIVE_FILE = "active"
M.MANIFEST_FILE = "manifest.json"

local MAX_PACKAGE_BYTES = 80
local MAX_MANIFEST_BYTES = 64 * 1024
local MAX_DISPLAY_SIZE = 360
local MAX_FRAMES = 240
local MAX_FRAME_DURATION_MS = 60000
local MAX_SOURCE_NAME_BYTES = 200

local function read_text(path, max_bytes)
    local file = io.open(path, "rb")
    if not file then
        return nil
    end
    local content = file:read(max_bytes + 1)
    file:close()
    if type(content) ~= "string" or #content > max_bytes then
        return nil
    end
    return content
end

local function trim(value)
    if type(value) ~= "string" then
        return nil
    end
    return (value:match("^%s*(.-)%s*$"))
end

local function valid_package(value)
    if type(value) ~= "string" or value == "" or #value > MAX_PACKAGE_BYTES then
        return false
    end
    return value:match("^[%w_%-]+$") ~= nil
end

local function finite_number(value)
    return type(value) == "number" and value == value
        and value ~= math.huge and value ~= -math.huge
end

local function integer_between(value, low, high)
    return finite_number(value) and value % 1 == 0 and value >= low and value <= high
end

local function stat_file(path)
    local info = storage.stat(path)
    if type(info) ~= "table" or info.type ~= "file" then
        return nil
    end
    return info
end

local function stat_dir(path)
    local info = storage.stat(path)
    if type(info) ~= "table" or info.type ~= "dir" then
        return nil
    end
    return info
end

local function stat_token(info)
    if not info then
        return "missing"
    end
    return tostring(info.mtime or 0) .. ":" .. tostring(info.size or 0)
end

function M.gif_dir()
    return storage.join_path(storage.get_root_dir(), M.DIR_NAME)
end

function M.active_path()
    return storage.join_path(M.gif_dir(), M.ACTIVE_FILE)
end

function M.package_dir(package)
    return storage.join_path(M.gif_dir(), package)
end

-- Cheap change signature: existing package name plus marker, directory and
-- manifest metadata. Frame files are verified by M.load() only when this
-- signature changes, so polling stays inexpensive.
function M.signature()
    local marker_path = M.active_path()
    local marker_stat = stat_file(marker_path)
    if not marker_stat then
        return "missing"
    end
    local marker = read_text(marker_path, MAX_PACKAGE_BYTES + 8)
    local package = trim(marker)
    if not valid_package(package) then
        return "invalid:marker:" .. stat_token(marker_stat)
    end
    local dir = M.package_dir(package)
    local dir_stat = stat_dir(dir)
    if not dir_stat then
        return "invalid:" .. package .. ":dir:missing:" .. stat_token(marker_stat)
    end
    local manifest_path = storage.join_path(dir, M.MANIFEST_FILE)
    local manifest_stat = stat_file(manifest_path)
    if not manifest_stat then
        return "invalid:" .. package .. ":manifest:missing:"
            .. stat_token(marker_stat) .. ":" .. stat_token(dir_stat)
    end
    return table.concat({
        package,
        stat_token(marker_stat),
        stat_token(dir_stat),
        stat_token(manifest_stat),
    }, "|")
end

local function validate_manifest(manifest, expected_package)
    if type(manifest) ~= "table" then
        return nil
    end
    if manifest.version ~= 1 then
        return nil
    end
    if manifest.package ~= expected_package then
        return nil
    end
    if type(manifest.source_name) ~= "string"
            or #manifest.source_name == 0
            or #manifest.source_name > MAX_SOURCE_NAME_BYTES then
        return nil
    end
    if not finite_number(manifest.source_bytes) or manifest.source_bytes < 0 then
        return nil
    end
    if not integer_between(manifest.width, 1, MAX_DISPLAY_SIZE)
            or not integer_between(manifest.height, 1, MAX_DISPLAY_SIZE) then
        return nil
    end
    if not finite_number(manifest.duration_ms) or manifest.duration_ms <= 0 then
        return nil
    end
    if type(manifest.frames) ~= "table" then
        return nil
    end
    local count = #manifest.frames
    if count < 1 or count > MAX_FRAMES then
        return nil
    end
    if not integer_between(manifest.frame_count, 1, MAX_FRAMES)
            or manifest.frame_count ~= count then
        return nil
    end
    local frames = {}
    local total_ms = 0
    for index, frame in ipairs(manifest.frames) do
        if type(frame) ~= "table" then
            return nil
        end
        local expected_file = string.format("f%04d.jpg", index - 1)
        if frame.file ~= expected_file then
            return nil
        end
        if not integer_between(frame.duration_ms, 1, MAX_FRAME_DURATION_MS) then
            return nil
        end
        frames[index] = {
            file = expected_file,
            duration_ms = frame.duration_ms,
        }
        total_ms = total_ms + frame.duration_ms
    end
    if total_ms <= 0 then
        return nil
    end
    return {
        source_name = manifest.source_name,
        source_bytes = manifest.source_bytes,
        width = manifest.width,
        height = manifest.height,
        frame_count = count,
        duration_ms = manifest.duration_ms,
        total_ms = total_ms,
        frames = frames,
    }
end

-- Load and validate the active package. Returns (library, nil) or
-- (nil, "missing"|"invalid"). `library.frames` holds validated frame paths.
function M.load()
    local signature = M.signature()
    if signature == "missing" then
        return nil, "missing"
    end
    if signature:match("^invalid:") then
        return nil, "invalid"
    end
    if not json_ok or type(json) ~= "table" or type(json.decode) ~= "function" then
        return nil, "invalid"
    end
    local package = signature:match("^([^|]+)")
    if not valid_package(package) then
        return nil, "invalid"
    end
    local dir = M.package_dir(package)
    local manifest_path = storage.join_path(dir, M.MANIFEST_FILE)
    local source = read_text(manifest_path, MAX_MANIFEST_BYTES)
    if not source then
        return nil, "invalid"
    end
    local decoded_ok, decoded = pcall(json.decode, source)
    if not decoded_ok then
        return nil, "invalid"
    end
    local parsed = validate_manifest(decoded, package)
    if not parsed then
        return nil, "invalid"
    end
    for _, frame in ipairs(parsed.frames) do
        frame.path = storage.join_path(dir, frame.file)
        local info = stat_file(frame.path)
        if not info or (tonumber(info.size) or 0) <= 0 then
            return nil, "invalid"
        end
    end
    parsed.signature = signature
    parsed.package = package
    parsed.directory = dir
    parsed.manifest_path = manifest_path
    return parsed, nil
end

return M
