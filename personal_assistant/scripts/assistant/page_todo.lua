-- Todo page for personal-assistant.
--
-- Owns todo list layout, row measurement, subpage calculation and the current
-- todo subpage index. Data validation and operations live in
-- assistant/todo_data.lua; shared page chrome comes from the renderer.

local rt = require("chat.text")
local theme = require("chat.theme")
local time = require("time")
local store = require("assistant.store")

local M = {}

M.id = "todo"
M.label = { zh = "待办", en = "Todo" }
M.cycle = true

local P = theme.P
local INK = P.ink
local MUTED = P.muted
local ACCENT = P.accent
local NOTICE_MS = 2500

local function round(value)
    return math.floor(value + 0.5)
end

local function clamp(value, low, high)
    return math.max(low, math.min(high, value))
end

local function measure_width(ctx, text, font)
    ctx.font = font
    local metrics = ctx:measureText(text)
    return metrics and metrics.width or 0
end

local function clean_line(value)
    if type(value) ~= "string" then
        return ""
    end
    return rt.single_line(value)
end

local function todo_metrics(L)
    local title_size = clamp(round(L.body_size * 0.9), 14, 28)
    local due_size = clamp(round(L.body_size * 0.5), 9, 16)
    local title_h = math.max(title_size + 4, round(title_size * 1.25))
    local due_h = math.max(due_size + 3, round(due_size * 1.35))
    return {
        title_size = title_size,
        due_size = due_size,
        title_h = title_h,
        due_h = due_h,
        due_gap = clamp(round(due_size * 0.2), 1, 3),
        card_pad_y = clamp(round(title_size * 0.16), 2, 5),
        row_gap = clamp(round(title_size * 0.2), 3, 7),
        check = clamp(round(title_size * 0.78), 10, 22),
        icon_gap = clamp(round(title_size * 0.3), 4, 8),
    }
end

local function todo_entries(renderer, state)
    local snapshot = state.snapshot
    local todo = snapshot and type(snapshot.todo) == "table" and snapshot.todo or nil
    local items = todo and type(todo.items) == "table" and todo.items or {}
    local entries = {}
    for _, item in ipairs(items) do
        if type(item) == "table" then
            local title = clean_line(item.title or "")
            if title == "" then
                title = renderer.has_cjk and "(无标题)" or "(untitled)"
            end
            local due = clean_line(item.due or "")
            if due ~= "" then
                due = (renderer.has_cjk and "截止 " or "Due ") .. due
            end
            entries[#entries + 1] = {
                id = item.id,
                title = title,
                due = due,
                done = item.done == true,
            }
        end
    end
    return todo, entries
end

local function build_todo_pages(renderer, state)
    local L = state.layout
    local metrics = todo_metrics(L)
    local todo, entries = todo_entries(renderer, state)
    local pages = {}
    local current = { rows = {}, used = 0 }
    local available = math.max(1, L.text_bottom - L.text_top)
    for _, entry in ipairs(entries) do
        local content_h = metrics.title_h
        if entry.due ~= "" then
            content_h = content_h + metrics.due_gap + metrics.due_h
        end
        local block_h = content_h + metrics.card_pad_y * 2
        local gap = #current.rows > 0 and metrics.row_gap or 0
        if #current.rows > 0 and current.used + gap + block_h > available then
            pages[#pages + 1] = current
            current = { rows = {}, used = 0 }
            gap = 0
        end
        current.rows[#current.rows + 1] = {
            entry = entry,
            top = current.used + gap,
            block_h = block_h,
        }
        current.used = current.used + gap + block_h
    end
    if #current.rows > 0 then
        pages[#pages + 1] = current
    end
    if #pages == 0 then
        pages[1] = current
    end
    return todo, entries, pages, metrics
end

local function draw_checkbox(renderer, done, x, cy, size)
    local ctx = renderer.ctx
    local left = round(x)
    local top = round(cy - size / 2)
    local radius = clamp(round(size * 0.24), 2, 5)
    local line_width = clamp(round(size * 0.11), 1, 2)
    if done then
        theme.fill_rounded(ctx, left, top, size, size, radius, ACCENT)
        ctx.strokeStyle = P.on_accent
        ctx.lineWidth = math.max(2, line_width)
        ctx.lineCap = "round"
        ctx:line(left + size * 0.25, cy + size * 0.02,
            left + size * 0.44, cy + size * 0.21)
        ctx:line(left + size * 0.44, cy + size * 0.21,
            left + size * 0.78, cy - size * 0.22)
    else
        theme.stroke_rounded(ctx, left, top, size, size, radius, P.dim, line_width)
    end
end

local function draw_todo_item(renderer, state, metrics, row, hitboxes)
    local L = state.layout
    local ctx = renderer.ctx
    local entry = row.entry
    local top = L.text_top + row.top
    local base_left, base_span = renderer.span_at(top, row.block_h)
    local pad = L.text_pad
    local card_inset = clamp(round(pad * 0.25), 2, 4)
    local card_x = base_left + card_inset
    local card_w = math.max(1, base_span - card_inset * 2)
    theme.fill_rounded(ctx, card_x, top, card_w, row.block_h,
        clamp(round(metrics.title_size * 0.28), 4, 10), P.card)

    local available = math.max(1, base_span - pad * 2)
    local max_text = math.max(1, available - metrics.check - metrics.icon_gap)
    local title_font = renderer:font(metrics.title_size)
    local title = rt.fit_text(ctx, entry.title, max_text, title_font)
    local title_w = measure_width(ctx, title, title_font)
    local block_w = metrics.check + metrics.icon_gap + title_w
    local start_x
    if renderer.is_circle then
        start_x = base_left + base_span / 2 - block_w / 2
        local min_x = base_left + pad
        local max_x = base_left + base_span - pad - block_w
        if max_x < min_x then
            start_x = min_x
        else
            start_x = clamp(start_x, min_x, max_x)
        end
    else
        start_x = base_left + pad
    end
    start_x = round(start_x)
    local content_top = top + metrics.card_pad_y
    local title_cy = content_top + metrics.title_h / 2
    draw_checkbox(renderer, entry.done, start_x, title_cy, metrics.check)
    if entry.id then
        local touch_w = math.min(card_w, math.max(44, metrics.check + 16))
        local touch_x = clamp(round(start_x + metrics.check / 2 - touch_w / 2),
            card_x, card_x + card_w - touch_w)
        hitboxes[#hitboxes + 1] = {
            id = entry.id,
            done = entry.done,
            x = touch_x,
            y = top,
            w = touch_w,
            h = row.block_h,
        }
    end
    local text_x = start_x + metrics.check + metrics.icon_gap
    ctx.font = title_font
    ctx.fillStyle = entry.done and MUTED or INK
    ctx.textAlign = "left"
    ctx.textBaseline = "middle"
    ctx:fillText(title, text_x, title_cy)
    if entry.done and title_w > 0 then
        ctx.strokeStyle = MUTED
        ctx.lineWidth = 1
        ctx.lineCap = "round"
        ctx:line(text_x, title_cy, text_x + title_w, title_cy)
    end
    if entry.due ~= "" then
        local due_top = content_top + metrics.title_h + metrics.due_gap
        local due_font = renderer:font(metrics.due_size)
        local max_due_width = math.max(1, (base_left + base_span - pad) - text_x)
        local due = rt.fit_text(ctx, entry.due, max_due_width, due_font)
        ctx.font = due_font
        ctx.fillStyle = P.muted
        ctx.textAlign = "left"
        ctx.textBaseline = "middle"
        ctx:fillText(due, text_x, due_top + metrics.due_h / 2)
    end
end

local function notice_text(renderer, code)
    if code == "not_found" then
        return renderer.has_cjk and "待办已不存在" or "Todo removed"
    elseif code == "storage_error" or code == "too_large" then
        return renderer.has_cjk and "保存失败" or "Save failed"
    end
    return renderer.has_cjk and "无法更新" or "Update failed"
end

function M.new(env)
    local self = setmetatable({
        page = 1,
        hitboxes = {},
        notice_code = nil,
        notice_at = nil,
    }, { __index = M })
    return self
end

function M:clear_notice()
    self.notice_code = nil
    self.notice_at = nil
end

function M:clear_hitboxes()
    self.hitboxes = {}
end

function M:on_enter()
    self.page = 1
    self:clear_hitboxes()
    self:clear_notice()
end

function M:on_leave()
    self.page = 1
    self:clear_hitboxes()
    self:clear_notice()
end

function M:poll()
    if self.notice_code and self.notice_at
            and time.elapsed_ms(self.notice_at) >= NOTICE_MS then
        self:clear_notice()
        return true
    end
    return false
end

function M:on_tap(x, y)
    local chosen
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
    local result, err = store.set_todo_done(chosen.id, not chosen.done)
    if result then
        chosen.done = result.done
        self:clear_notice()
    else
        self.notice_code = type(err) == "table" and tostring(err.code or "")
            or "storage_error"
        self.notice_at = time.millis()
    end
    return true
end

function M:on_snapshot(prev_snapshot, next_snapshot)
    local before = prev_snapshot and prev_snapshot.todo or nil
    local after = next_snapshot and next_snapshot.todo or nil
    if after then
        local before_rev = before and before.revision
        local before_updated = before and (before.updated_at_exact or before.updated_at)
        local after_updated = after.updated_at_exact or after.updated_at
        if before_rev ~= after.revision or before_updated ~= after_updated then
            if self.page ~= 1 then
                self.page = 1
                return true
            end
            self.page = 1
        end
    end
    return false
end

function M:page_count(renderer, state)
    local todo = todo_entries(renderer, state)
    if not todo or todo.enabled == false or not todo.available then
        return 1
    end
    local _, _, pages = build_todo_pages(renderer, state)
    return math.max(1, #pages)
end

function M:turn_page(delta, renderer, state)
    local count = self:page_count(renderer, state)
    local target = self.page + delta
    if target < 1 or target > count or target == self.page then
        return false
    end
    self.page = target
    return true
end

function M:draw(renderer, state)
    self.hitboxes = {}
    local hitboxes = self.hitboxes
    local snapshot = state.snapshot
    local todo = snapshot and type(snapshot.todo) == "table" and snapshot.todo or nil
    local meta1 = renderer:updated_text(state, todo and todo.updated_at,
        todo and todo.updated_at_exact)
    local meta2 = ""
    local chips = nil
    if todo and todo.enabled ~= false then
        if todo.available then
            local open_count = tonumber(todo.open_count) or 0
            local done_count = tonumber(todo.done_count) or 0
            if renderer.has_cjk then
                chips = {
                    { text = string.format("未完成 %d", open_count), color = ACCENT, bg = P.accent_soft },
                    { text = string.format("已完成 %d", done_count), color = P.good, bg = P.good_soft },
                }
            else
                chips = {
                    { text = string.format("%d open", open_count), color = ACCENT, bg = P.accent_soft },
                    { text = string.format("%d done", done_count), color = P.good, bg = P.good_soft },
                }
            end
        elseif todo.error_code then
            meta2 = renderer:error_text(todo.error_code)
        end
    end
    local entries, pages, metrics
    local page_count = 1
    local page_index = 1
    if todo and todo.enabled ~= false and todo.available then
        local _, built_entries, built_pages, built_metrics = build_todo_pages(renderer, state)
        entries, pages, metrics = built_entries, built_pages, built_metrics
        page_count = math.max(1, #pages)
        page_index = clamp(math.floor(tonumber(self.page) or 1), 1, page_count)
        self.page = page_index
    end
    local title = renderer:label("todo")
    if page_count > 1 then
        title = string.format("%s %d/%d", title, page_index, page_count)
    end
    renderer:begin_page(state, title, meta1, meta2,
        chips and { panel = false, meta2_chips = chips } or { panel = false })
    if not todo then
        renderer:draw_message(state, renderer.has_cjk and "尚无待办数据" or "No todo data",
            renderer.has_cjk and "通过对话添加待办" or "Add todos by chat")
    elseif todo.enabled == false then
        renderer:draw_message(state, renderer.has_cjk and "待办未启用" or "Todo disabled",
            renderer.has_cjk and "通过对话开启待办" or "Enable todos by chat")
    elseif not todo.available then
        renderer:draw_message(state, renderer.has_cjk and "暂无待办数据" or "No todo data",
            renderer:error_text(todo.error_code))
    elseif #entries == 0 then
        renderer:draw_message(state, renderer.has_cjk and "暂无待办" or "No todos",
            renderer.has_cjk and "通过对话添加待办" or "Add todos by chat")
    else
        local page = pages[page_index]
        for _, row in ipairs(page.rows) do
            draw_todo_item(renderer, state, metrics, row, hitboxes)
        end
    end
    local footer = string.format("%d/%d · %s", renderer:cycle_index("todo"),
        renderer:cycle_count(), renderer:menu_hint(state))
    if self.notice_code then
        footer = notice_text(renderer, self.notice_code)
    end
    renderer:draw_footer(state, footer)
    renderer.screen:endFrame()
end

return M
