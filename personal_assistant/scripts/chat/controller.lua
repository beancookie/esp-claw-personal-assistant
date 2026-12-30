-- Chat reply state: history, pagination, question toggle, TTS follow/replay
-- and view state passed to the Chat renderer.

local config = require("chat.config")
local render = require("chat.render")
local store = require("chat.store")
local rt = require("chat.text")

local markdown_ok, markdown = pcall(require, "chat.markdown")
if not markdown_ok or type(markdown) ~= "table" then
    markdown = nil
end

local M = {}
M.__index = M

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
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

local function thinking_view(controller)
    return render.thinking_view(controller.thinking_active, controller.monitor.tts_status)
end

local function play_reply_tts(controller, name, value, label)
    local resolver = controller.env.resolve_tts_settings
    local settings = resolver and resolver() or nil
    if not settings or not controller.tts_ctl then
        return false
    end
    pcall(controller.tts_ctl.play_reply, controller.tts_ctl, name, value, label, settings)
    return true
end

local function flush_pending_tts(controller)
    local pending = controller.pending_tts
    controller.pending_tts = nil
    if not pending then
        return false
    end
    if pending.name ~= controller.current_name then
        return false
    end
    if thinking_view(controller) then
        controller.pending_tts = pending
        return false
    end
    return play_reply_tts(controller, pending.name, pending.value, pending.label)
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

function M.new(env)
    local self = setmetatable({}, M)
    self.env = env
    self.ctx = env.ctx
    self.monitor = env.monitor
    self.tts_ctl = env.tts_ctl
    self.app_args = env.app_args or {}
    self.auto_font = env.auto_font
    self.max_font = env.max_font
    self.title = env.title
    self.layout_data = env.make_layout(config.resolve_font_size(
        self.app_args, self.auto_font, self.max_font))
    self.text = ""
    self.current_name = nil
    self.lines = {}
    self.pages = 1
    self.page = 1
    self.raw_reply_text = nil
    self.raw_reply_label = nil
    self.page_char_ranges = {}
    self.reply_chars = 0
    self.question = ""
    self.label = ""
    self.question_lines = {}
    self.question_pages = 1
    self.question_page = 1
    self.question_open = false
    self.header_text = env.title
    self.tts_follow = true
    self.history_names = {}
    self.history_limit = store.history_limit()
    self.latest_seen = nil
    self.thinking_active = store.thinking_active()
    self.pending_tts = nil
    return self
end

function M:layout()
    return self.layout_data
end

function M:reply_name()
    return self.current_name
end

function M:current_reply()
    return self.current_name, self.raw_reply_text, self.raw_reply_label
end

function M:thinking_view()
    return thinking_view(self)
end

function M:refresh_thinking()
    local thinking = store.thinking_active()
    local changed = false
    if thinking ~= self.thinking_active then
        self.thinking_active = thinking
        changed = true
    end
    if not self.thinking_active and self.pending_tts then
        flush_pending_tts(self)
    end
    return changed
end

function M:showing_question()
    return self.question_open and self.question ~= ""
end

function M:close_question()
    self.question_open = false
end

function M:update_header()
    if self.question ~= "" then
        self.header_text = rt.fit_text(self.ctx, rt.single_line(self.question),
            self.layout_data.header_max_width, self.layout_data.title_font)
    elseif self.label ~= "" then
        self.header_text = rt.fit_text(self.ctx, rt.single_line(self.label),
            self.layout_data.header_max_width, self.layout_data.title_font)
    else
        self.header_text = rt.fit_text(self.ctx, self.title,
            self.layout_data.header_max_width, self.layout_data.title_font)
    end
end

function M:apply_reply(value, question_value, label_value)
    self.raw_reply_text = value
    self.raw_reply_label = label_value
    local display_value = value
    if markdown and type(markdown.to_display) == "function" then
        local md_ok, rendered = pcall(markdown.to_display, value)
        if md_ok and type(rendered) == "string" and rendered:match("%S") then
            display_value = rendered
        end
    end
    self.text = rt.normalize(display_value)
    self.question = rt.normalize(question_value or "")
    self.label = rt.normalize(label_value or "")
    self.pages = 1
    self.page = 1
    self.question_open = false
    self.question_page = 1
    self.tts_follow = true
    if self.text == "" then
        self.lines = {}
        self.page_char_ranges = {}
        self.reply_chars = 0
    else
        self.lines = rt.wrap_lines(self.text, self.ctx, self.layout_data.body_font,
            self.layout_data.row_widths, self.layout_data.lines_per_page)
        self.pages = math.max(1, math.ceil(#self.lines / self.layout_data.lines_per_page))
        self.page_char_ranges, self.reply_chars = build_page_ranges(
            self.lines, self.pages, self.layout_data.lines_per_page)
    end
    if self.question == "" then
        self.question_lines = {}
        self.question_pages = 1
    else
        self.question_lines = rt.wrap_lines(self.question, self.ctx, self.layout_data.body_font,
            self.layout_data.row_widths, self.layout_data.lines_per_page)
        self.question_pages = math.max(1,
            math.ceil(#self.question_lines / self.layout_data.lines_per_page))
    end
    self:update_header()
end

function M:load_reply(name)
    local value, question_value, label_value = read_reply(name)
    if value == nil then
        return false
    end
    self.current_name = name
    self:apply_reply(value, question_value, label_value)
    return true, value, label_value
end

function M:history_position()
    local count = #self.history_names
    if count == 0 then
        return 0, 0
    end
    local index = count
    for position, name in ipairs(self.history_names) do
        if name == self.current_name then
            index = position
            break
        end
    end
    return index, count
end

function M:step_history(delta)
    if #self.history_names <= 1 then
        return false
    end
    local index = self:history_position()
    if index < 1 then
        index = #self.history_names
    end
    local target = index + delta
    if target < 1 or target > #self.history_names then
        return false
    end
    local name = self.history_names[target]
    local loaded = self:load_reply(name)
    if not loaded then
        return false
    end
    print(string.format("[personal_assistant] history %d/%d %s",
        target, #self.history_names, name))
    return true
end

function M:replay_current_reply()
    if not self.tts_ctl or type(self.current_name) ~= "string"
            or self.current_name == ""
            or type(self.raw_reply_text) ~= "string" then
        return false
    end
    if type(self.tts_ctl.replay_reply) ~= "function" then
        return false
    end
    local settings = self.env.resolve_tts_settings
        and self.env.resolve_tts_settings() or nil
    if not settings then
        return false
    end
    local ok, replayed = pcall(self.tts_ctl.replay_reply, self.tts_ctl,
        self.current_name, self.raw_reply_text, self.raw_reply_label, settings)
    return ok and replayed == true
end

function M:refresh(reload_font)
    if reload_font then
        self.history_limit = store.history_limit()
    end
    local names = store.names()
    if #names == 0 then
        self.history_names = {}
        return false
    end
    local limit = self.history_limit
    if #names > limit then
        local trimmed = {}
        local first = #names - limit + 1
        for index = first, #names do
            trimmed[#trimmed + 1] = names[index]
        end
        names = trimmed
    end
    self.history_names = names
    local newest = names[#names]
    if newest == nil then
        return false
    end

    if newest ~= self.latest_seen then
        self.latest_seen = newest
        if reload_font then
            local body_size = config.resolve_font_size(
                self.app_args, self.auto_font, self.max_font)
            if body_size ~= self.layout_data.body_size then
                self.layout_data = self.env.make_layout(body_size)
                print(string.format("[personal_assistant] font %dpx", body_size))
            end
            if self.env.on_settings_reload then
                self.env.on_settings_reload()
            end
        end
        local loaded, value, label_value = self:load_reply(newest)
        if not loaded then
            return false
        end
        if self.env.on_new_reply then
            self.env.on_new_reply(reload_font == true)
        end
        if self.env.resolve_tts_settings and self.tts_ctl then
            if thinking_view(self) then
                self.pending_tts = { name = newest, value = value, label = label_value }
            else
                self.pending_tts = nil
                play_reply_tts(self, newest, value, label_value)
            end
        else
            self.pending_tts = nil
        end
        return true
    end

    local current_valid = false
    for _, name in ipairs(names) do
        if name == self.current_name then
            current_valid = true
            break
        end
    end
    if not current_valid then
        local loaded = self:load_reply(newest)
        return loaded
    end
    return false
end

function M:turn(delta)
    if self:showing_question() then
        local target = self.question_page + delta
        if target >= 1 and target <= self.question_pages and target ~= self.question_page then
            self.question_page = target
            return true
        end
    else
        local target = self.page + delta
        if target >= 1 and target <= self.pages and target ~= self.page then
            self.page = target
            self.tts_follow = false
            return true
        end
    end
    return false
end

function M:tap(x, y, width)
    if self:thinking_view() then
        return false
    end
    if self.question ~= "" and y <= self.layout_data.header_hit_bottom then
        self.question_open = not self.question_open
        if self.question_open then
            self.question_page = 1
        end
        return true
    elseif x < width / 2 then
        return self:turn(-1)
    else
        return self:turn(1)
    end
end

function M:page_for_char(index)
    local fallback = 1
    for p = 1, self.pages do
        local range = self.page_char_ranges[p]
        if range then
            fallback = p
            if index < range.finish then
                return p
            end
        end
    end
    return fallback
end

function M:sync_tts_page()
    if not self.tts_ctl or not self.tts_follow or self.text == "" or self.pages <= 1
            or self:showing_question() or self.reply_chars <= 0 then
        return false
    end
    if type(self.tts_ctl.progress) ~= "function" then
        return false
    end
    local ok, progress = pcall(self.tts_ctl.progress, self.tts_ctl)
    if not ok or type(progress) ~= "table" or progress.reply ~= self.current_name then
        return false
    end
    local ratio = tonumber(progress.ratio)
    if not ratio or ratio ~= ratio then
        return false
    end
    local limit = math.min(self.reply_chars, self.monitor.tts_max_chars)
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
        char_index = math.min(spoken - 1, self.reply_chars - 1)
    end
    local target = self:page_for_char(char_index)
    if target ~= self.page then
        self.page = target
        return true
    end
    return false
end

function M:view_state(screensaver_active)
    local history_index, history_count = self:history_position()
    return {
        layout = self.layout_data,
        text = self.text,
        lines = self.lines,
        page = self.page,
        pages = self.pages,
        question = self.question,
        question_lines = self.question_lines,
        question_pages = self.question_pages,
        question_page = self.question_page,
        question_open = self.question_open,
        header_text = self.header_text,
        label = self.label,
        history_index = history_index,
        history_count = history_count,
        thinking_active = self.thinking_active,
        tts_status = self.monitor.tts_status,
        wifi_state = self.monitor.wifi_state,
        wifi_ssid = self.monitor.wifi_ssid,
        wifi_ip = self.monitor.wifi_ip,
        battery_soc = self.monitor.battery_soc,
        battery_charging = self.monitor.battery_charging,
        screensaver_active = screensaver_active == true,
    }
end

return M
