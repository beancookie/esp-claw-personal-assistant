-- Page registry for personal-assistant.
--
-- Chat is rendered by the existing reply renderer and is represented here for
-- menu/navigation metadata. Feature pages are self-contained modules with
-- their own draw and lifecycle hooks. To add a new feature page, add its
-- module to FEATURE_PAGES below.

local weather_page = require("assistant.page_weather")
local todo_page = require("assistant.page_todo")
local capsule_page = require("assistant.page_capsule")
local music_page = require("assistant.page_music")
local coding_page = require("assistant.page_coding")
local gif_page = require("assistant.page_gif")

local M = {}

local FEATURE_PAGES = {
    weather_page,
    todo_page,
    capsule_page,
    music_page,
    coding_page,
    gif_page,
}

local pages = {
    { id = "chat", label = { zh = "对话", en = "Chat" }, cycle = false },
}
local by_id = { chat = pages[1] }
local cycle_pages = {}

for _, module in ipairs(FEATURE_PAGES) do
    local descriptor = {
        id = module.id,
        label = module.label,
        cycle = module.cycle == true,
        module = module,
    }
    pages[#pages + 1] = descriptor
    by_id[descriptor.id] = descriptor
    if descriptor.cycle then
        cycle_pages[#cycle_pages + 1] = descriptor.id
    end
end

M.PAGES = pages
M.CYCLE_PAGES = cycle_pages
M.MENU_COLS = 3
M.MENU_ROWS = 2
M.MENU_PER_PAGE = M.MENU_COLS * M.MENU_ROWS

function M.get(id)
    return by_id[id]
end

function M.cycle_index(id)
    for index, name in ipairs(cycle_pages) do
        if name == id then
            return index
        end
    end
    return 1
end

function M.cycle_count()
    return #cycle_pages
end

return M
