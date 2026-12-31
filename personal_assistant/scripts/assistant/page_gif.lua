-- Animated GIF page for personal-assistant.
--
-- Plays the single active JPEG frame package prepared by the Hub under
-- <DATA>/gif. Frames are loaded one at a time and released immediately after
-- drawing so memory use stays bounded. The page also supports a temporary
-- overlay mode used by the idle auto-enter flow in main.lua: the overlay keeps
-- the previous page/menu/question state untouched and only draws over it.

local time = require("time")
local gif_library = require("assistant.gif_library")

local image_ok, image = pcall(require, "image")
if not image_ok or type(image) ~= "table" then
    image = nil
end

local M = {}

M.id = "gif"
M.label = { zh = "动图", en = "GIF" }
M.cycle = false

local SCAN_INTERVAL_MS = 2000
local FRAME_RETRY_MS = 2000

local function round(value)
    return math.floor(value + 0.5)
end

function M.new(env)
    local self = setmetatable({
        closed = false,
        active = false,
        overlay = false,
        library = nil,
        error_code = nil,
        signature = nil,
        scan_at = nil,
        started_at = nil,
        last_frame_index = nil,
        frame_failed_path = nil,
        frame_retry_at = nil,
        hitboxes = {},
    }, { __index = M })
    self.scan_at = time.millis()
    self:refresh_library(true)
    return self
end

function M:visible()
    return self.active or self.overlay
end

function M:has_valid_gif()
    return not self.closed and self.library ~= nil
end

function M:refresh_library(force)
    local signature = gif_library.signature()
    if not force and signature == self.signature then
        return false
    end
    local old_signature = self.signature
    local old_library = self.library
    local old_package = old_library and old_library.package or nil
    self.signature = signature
    local library, err = gif_library.load()
    if library then
        self.library = library
        self.error_code = nil
        if old_signature ~= signature or not old_library
                or old_package ~= library.package then
            self.started_at = time.millis()
            self.last_frame_index = nil
            self.frame_failed_path = nil
            self.frame_retry_at = nil
        end
    else
        self.library = nil
        self.error_code = err or "invalid"
        self.started_at = nil
        self.last_frame_index = nil
        self.frame_failed_path = nil
        self.frame_retry_at = nil
    end
    local new_package = self.library and self.library.package or nil
    return old_signature ~= signature
        or (old_library ~= nil) ~= (self.library ~= nil)
        or old_package ~= new_package
end

function M:on_enter()
    if self.closed then
        return
    end
    self.active = true
    self.overlay = false
    self.hitboxes = {}
    self.scan_at = time.millis()
    self:refresh_library(true)
    self.started_at = time.millis()
    self.last_frame_index = nil
end

function M:on_leave()
    self.active = false
    self.overlay = false
    self.hitboxes = {}
    self.last_frame_index = nil
end

function M:start_overlay()
    if self.closed or not self.library then
        return false
    end
    self.overlay = true
    self.started_at = time.millis()
    self.last_frame_index = nil
    return true
end

function M:stop_overlay()
    self.overlay = false
    self.last_frame_index = nil
end

function M:close()
    self.closed = true
    self.active = false
    self.overlay = false
    self.library = nil
    self.hitboxes = {}
end

local function normalize_meta(self, zh)
    if not self.library then
        return "", ""
    end
    local meta1 = self.library.source_name
    local meta2 = string.format("%dx%d · %d%s",
        self.library.width, self.library.height, self.library.frame_count,
        zh and " 帧" or " frames")
    return meta1, meta2
end

function M:frame_index(now)
    local library = self.library
    if not library then
        return nil
    end
    if not self.started_at then
        self.started_at = now
    end
    local elapsed = now - self.started_at
    if elapsed < 0 then
        elapsed = 0
    end
    local total = library.total_ms
    if not total or total <= 0 then
        return 1
    end
    local position = elapsed % total
    local accumulated = 0
    for index, frame in ipairs(library.frames) do
        accumulated = accumulated + frame.duration_ms
        if position < accumulated then
            return index
        end
    end
    return #library.frames
end

function M:poll()
    if self.closed then
        return false
    end
    local now = time.millis()
    local changed = false
    if not self.scan_at or time.elapsed_ms(self.scan_at) >= SCAN_INTERVAL_MS then
        self.scan_at = now
        if self:refresh_library(false) then
            changed = true
        end
    end
    if self:visible() and self.library then
        local index = self:frame_index(now)
        if index ~= self.last_frame_index then
            self.last_frame_index = index
            changed = true
        end
    else
        self.last_frame_index = nil
        if self:visible() and not self.library and changed == false
                and self.error_code == nil then
            changed = true
        end
    end
    return changed
end

local function draw_invalid(self, renderer, state, footer_text, meta1, meta2)
    local zh = renderer.has_cjk
    renderer:begin_page(state, renderer:label(self.id),
        meta1 or "", meta2 or "", { panel = false })
    if self.error_code == "missing" then
        renderer:draw_message(state,
            zh and "暂无动图" or "No GIF",
            zh and "请在 Hub 管理台上传" or "Upload one in the Hub console")
    else
        renderer:draw_message(state,
            zh and "动图数据无效" or "Invalid GIF",
            zh and "请在 Hub 管理台重新上传" or "Re-upload it in the Hub console")
    end
    renderer:draw_footer(state, footer_text, { arrows = false })
    renderer.screen:endFrame()
end

function M:draw(renderer, state)
    if self.closed then
        return
    end
    local zh = renderer.has_cjk
    local overlay = state.gif_overlay == true or self.overlay
    local footer_text = overlay
        and (zh and "轻触返回" or "Tap to return")
        or renderer:menu_hint(state)
    if not self.library then
        draw_invalid(self, renderer, state, footer_text)
        return
    end
    local library = self.library
    local now = time.millis()
    local index = self:frame_index(now) or 1
    if index ~= self.last_frame_index then
        self.last_frame_index = index
    end
    local meta1, meta2 = normalize_meta(self, zh)
    renderer:begin_page(state, renderer:label(self.id), meta1, meta2,
        { panel = false })

    local L = state.layout
    local top = L.text_top
    local bottom = L.text_bottom
    local body_h = math.max(1, bottom - top)
    local left, span = renderer.span_at(top, body_h)
    local pad = 2
    local avail_w = math.max(1, span - pad * 2)
    local avail_h = math.max(1, body_h - pad * 2)
    local scale = math.min(avail_w / library.width, avail_h / library.height)
    local dest_w = math.max(1, round(library.width * scale))
    local dest_h = math.max(1, round(library.height * scale))
    local dest_x = round(left + span / 2 - dest_w / 2)
    local dest_y = round(top + body_h / 2 - dest_h / 2)

    local frame_info = library.frames[index] or library.frames[1]
    local drawn = false
    local failure_message = nil
    if not image or type(image.load_file) ~= "function" then
        failure_message = zh and "无法显示动图" or "Cannot show GIF"
    elseif frame_info then
        local retry_blocked = self.frame_failed_path == frame_info.path
            and self.frame_retry_at and now < self.frame_retry_at
        if not retry_blocked then
            local loaded_ok, frame = pcall(image.load_file, frame_info.path)
            if loaded_ok and frame ~= nil then
                pcall(function()
                    renderer.ctx:drawImage(frame, dest_x, dest_y, dest_w, dest_h)
                end)
                if type(frame.release) == "function" then
                    pcall(frame.release, frame)
                end
                self.frame_failed_path = nil
                self.frame_retry_at = nil
                drawn = true
            else
                self.frame_failed_path = frame_info.path
                self.frame_retry_at = now + FRAME_RETRY_MS
            end
        end
        if not drawn then
            failure_message = zh and "无法加载动图帧" or "Cannot load frame"
        end
    end
    if failure_message then
        renderer:draw_message(state, failure_message, "")
    end
    renderer:draw_footer(state, footer_text, { arrows = false })
    renderer.screen:endFrame()
end

return M
