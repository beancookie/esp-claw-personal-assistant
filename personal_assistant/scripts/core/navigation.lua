-- Page instance creation, switching, menu state and shared assistant polling.

local assistant_pages = require("assistant.pages")
local assistant_store = require("assistant.store")

local M = {}
M.__index = M

function M.new(env)
    local self = setmetatable({}, M)
    self.renderer = env.renderer
    self.on_leave_chat = env.on_leave_chat
    self.instances = {}
    self.order = {}
    self.valid = {}
    self.menu_open = false
    self.menu_page = 1
    self.closed = false

    assistant_store.start_watch()
    local refresh_ms = env.refresh_ms
    for _, descriptor in ipairs(assistant_pages.PAGES) do
        self.valid[descriptor.id] = true
        if descriptor.module then
            local instance = descriptor.module.new({
                refresh_ms = refresh_ms,
                initial_page = env.start_page,
                sound_allowed = env.sound_allowed,
            })
            if instance then
                instance.id = instance.id or descriptor.id
                self.instances[descriptor.id] = instance
                self.order[#self.order + 1] = instance
            end
        end
    end
    self.page_id = env.start_page
    if not self.valid[self.page_id] then
        self.page_id = "chat"
    end
    return self
end

function M:current_page()
    return self.page_id
end

function M:is_chat()
    return self.page_id == "chat"
end

function M:is_menu_open()
    return self.menu_open
end

function M:page(name)
    return self.instances[name]
end

function M:pages()
    return self.order
end

function M:set_page(name)
    if not self.valid[name] then
        return false
    end
    local previous = self.page_id
    local changed = previous ~= name or self.menu_open
    if previous ~= name then
        local old_page = self.instances[previous]
        if old_page and type(old_page.on_leave) == "function" then
            old_page:on_leave()
        end
    end
    self.page_id = name
    self.menu_open = false
    self.menu_page = 1
    if name ~= "chat" and self.on_leave_chat then
        self.on_leave_chat()
    end
    if previous ~= name then
        local new_page = self.instances[name]
        if new_page and type(new_page.on_enter) == "function" then
            new_page:on_enter()
        end
    end
    return changed
end

function M:reset_page(name)
    if self.valid[name] then
        self.page_id = name
        self.menu_open = false
        self.menu_page = 1
    end
end

function M:cycle_page(delta)
    local pages = assistant_pages.CYCLE_PAGES
    local count = #pages
    if count == 0 then
        return false
    end
    local index = nil
    for position, name in ipairs(pages) do
        if name == self.page_id then
            index = position
            break
        end
    end
    if not index then
        return false
    end
    local target = ((index - 1 + delta) % count) + 1
    return self:set_page(pages[target])
end

local function menu_page_count()
    local per_page = math.max(1, assistant_pages.MENU_PER_PAGE or 6)
    return math.max(1, math.ceil(#assistant_pages.PAGES / per_page))
end

function M:current_menu_page()
    return self.menu_page
end

function M:open_menu()
    if not self.menu_open then
        self.menu_open = true
        local per_page = math.max(1, assistant_pages.MENU_PER_PAGE or 6)
        local index = 1
        for position, descriptor in ipairs(assistant_pages.PAGES) do
            if descriptor.id == self.page_id then
                index = position
                break
            end
        end
        self.menu_page = math.floor((index - 1) / per_page) + 1
        if self.renderer then
            self.renderer.menu_boxes = {}
        end
        return true
    end
    return false
end

function M:close_menu()
    if self.menu_open then
        self.menu_open = false
        self.menu_page = 1
        return true
    end
    return false
end

function M:menu_turn_page(delta)
    if not self.menu_open then
        return false
    end
    local count = menu_page_count()
    if count <= 1 then
        return false
    end
    local target = ((self.menu_page - 1 + delta) % count) + 1
    if target == self.menu_page then
        return false
    end
    self.menu_page = target
    if self.renderer then
        self.renderer.menu_boxes = {}
    end
    return true
end

function M:menu_tap(x, y)
    local chosen = self.renderer and self.renderer:menu_hit(x, y) or nil
    if chosen then
        return self:set_page(chosen)
    end
    return self:close_menu()
end

function M:tap_page(x, y)
    local page = self.instances[self.page_id]
    if page and type(page.on_tap) == "function" then
        local ok, handled = pcall(page.on_tap, page, x, y)
        if ok and handled then
            return true
        end
    end
    return false
end

function M:configure_pages(url, resolve_url)
    for _, page in ipairs(self.order) do
        if type(page.configure) == "function" then
            pcall(page.configure, page, url, resolve_url)
        end
    end
end

function M:take_focus_request()
    for _, page in ipairs(self.order) do
        if type(page.take_focus_request) == "function" then
            local ok, name = pcall(page.take_focus_request, page)
            if ok and type(name) == "string" and self.valid[name] then
                return name
            end
        end
    end
    return nil
end

function M:poll_assistant()
    local before_snap = assistant_store.watch_snapshot()
    local changed = assistant_store.poll_watch()
    for _, page in ipairs(self.order) do
        if type(page.poll) == "function" and page:poll() then
            changed = true
        end
    end
    local after_snap = assistant_store.watch_snapshot()
    if after_snap ~= before_snap then
        changed = true
        for _, page in ipairs(self.order) do
            if type(page.on_snapshot) == "function"
                    and page:on_snapshot(before_snap, after_snap) then
                changed = true
            end
        end
    end
    return changed
end

function M:close()
    if self.closed then
        return
    end
    self.closed = true
    for _, page in ipairs(self.order) do
        if type(page.close) == "function" then
            pcall(page.close, page)
        end
    end
end

return M
