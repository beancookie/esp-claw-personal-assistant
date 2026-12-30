-- Capsule page for personal-assistant.
--
-- Shows quick notes captured through conversation. The page participates in
-- the weather/todo/capsule swipe cycle and is also reachable from the page
-- menu. Data operations live in assistant/capsule_data.lua; shared page chrome
-- comes from assistant/render.lua.

local rt = require("chat.text")
local theme = require("chat.theme")
local time = require("time")
local common = require("core.common")
local store = require("assistant.store")

local M = {}

M.id = "capsule"
M.label = { zh = "闪念", en = "Capsule" }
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

local function clean_line(value)
    if type(value) ~= "string" then
        return ""
    end
    return rt.single_line(value)
end

local function capsule_metrics(L)
    local text_size = clamp(round(L.body_size * 0.66), 12, 21)
    local line_h = math.max(text_size + 2, round(text_size * 1.22))
    local time_size = clamp(round(L.body_size * 0.48), 9, 14)
    local time_h = math.max(time_size + 3, round(time_size * 1.3))
    return {
        text_size = text_size,
        line_h = line_h,
        time_size = time_size,
        time_h = time_h,
        time_gap = clamp(round(time_size * 0.25), 1, 3),
        card_pad_y = clamp(round(text_size * 0.22), 3, 7),
        row_gap = clamp(round(text_size * 0.28), 3, 8),
        radius = clamp(round(text_size * 0.32), 4, 10),
    }
end

local function format_time(entry)
    local seconds = common.timestamp_seconds(entry.created_at_exact or entry.created_at_ms)
    if not seconds or seconds < 1704067200 then
        return ""
    end
    local ok, text = pcall(os.date, "%m-%d %H:%M", seconds)
    if ok and type(text) == "string" then
        return text
    end
    return ""
end

local function capsule_entries(renderer, state)
    local snapshot = state.snapshot
    local capsule = snapshot and type(snapshot.capsule) == "table" and snapshot.capsule or nil
    local items = capsule and type(capsule.items) == "table" and capsule.items or {}
    local entries = {}
    for _, item in ipairs(items) do
        if type(item) == "table" then
            local text = clean_line(item.text or "")
            if text == "" then
                text = renderer.has_cjk and "(无内容)" or "(empty)"
            end
            entries[#entries + 1] = {
                id = item.id,
                text = text,
                processed = item.processed == true,
                created_at_ms = item.created_at_ms,
                created_at_exact = item.created_at_exact,
            }
        end
    end
    return capsule, entries
end

local function wrap_text_lines(ctx, text, max_width, font, max_lines)
    ctx.font = font
    local wrapped = rt.wrap_lines(text, ctx, font, { max_width }, 1)
    local lines = {}
    for index = 1, math.min(#wrapped, max_lines) do
        lines[index] = wrapped[index]
    end
    if #lines == 0 then
        lines[1] = ""
    end
    if #wrapped > max_lines then
        local last = lines[max_lines] or ""
        lines[max_lines] = rt.fit_text(ctx, last .. "…", max_width, font)
    end
    return lines
end

local function build_capsule_pages(renderer, state)
    local L = state.layout
    local metrics = capsule_metrics(L)
    local capsule, entries = capsule_entries(renderer, state)
    local available = math.max(1, L.text_bottom - L.text_top)
    local max_lines = 2
    local two_line_min = metrics.line_h * 2 + metrics.time_gap + metrics.time_h
        + metrics.card_pad_y * 2
    if two_line_min > available then
        max_lines = 1
    end
    local pages = {}
    local current = { rows = {}, used = 0 }

    local function layout_row(entry, top_in_page)
        local block_est = metrics.line_h * max_lines + metrics.time_gap
            + metrics.time_h + metrics.card_pad_y * 2
        local left, span = renderer.span_at(L.text_top + top_in_page, block_est)
        local card_inset = clamp(round(L.text_pad * 0.25), 2, 4)
        local card_w = math.max(1, span - card_inset * 2)
        local bar_w = clamp(round(metrics.text_size * 0.16), 2, 4)
        local bar_gap = clamp(round(metrics.text_size * 0.3), 3, 6)
        local text_max = math.max(1, card_w - L.text_pad * 2 - bar_w - bar_gap)
        local font = renderer:font(metrics.text_size)
        local lines = wrap_text_lines(renderer.ctx, entry.text, text_max, font, max_lines)
        local content_h = #lines * metrics.line_h + metrics.time_gap + metrics.time_h
        local block_h = content_h + metrics.card_pad_y * 2
        return {
            entry = entry,
            lines = lines,
            top = top_in_page,
            block_h = block_h,
            text_max = text_max,
            card_inset = card_inset,
            bar_w = bar_w,
            bar_gap = bar_gap,
            left = left,
        }
    end

    for _, entry in ipairs(entries) do
        local gap = #current.rows > 0 and metrics.row_gap or 0
        local row = layout_row(entry, current.used + gap)
        if #current.rows > 0 and current.used + gap + row.block_h > available then
            pages[#pages + 1] = current
            current = { rows = {}, used = 0 }
            gap = 0
            row = layout_row(entry, 0)
        end
        row.top = current.used + gap
        current.rows[#current.rows + 1] = row
        current.used = current.used + gap + row.block_h
    end
    if #current.rows > 0 then
        pages[#pages + 1] = current
    end
    if #pages == 0 then
        pages[1] = current
    end
    return capsule, entries, pages, metrics
end

local function status_text(renderer, processed)
    if processed then
        return renderer.has_cjk and "已整理" or "Done"
    end
    return renderer.has_cjk and "未整理" or "Open"
end

local function draw_capsule_item(renderer, state, metrics, row, hitboxes)
    local L = state.layout
    local ctx = renderer.ctx
    local entry = row.entry
    local top = L.text_top + row.top
    local base_left, base_span = renderer.span_at(top, row.block_h)
    local card_x = base_left + row.card_inset
    local card_w = math.max(1, base_span - row.card_inset * 2)
    theme.fill_rounded(ctx, card_x, top, card_w, row.block_h,
        metrics.radius, entry.processed and P.card_soft or P.card)

    local content_top = top + metrics.card_pad_y
    local content_h = #row.lines * metrics.line_h + metrics.time_gap + metrics.time_h
    local bar_x = round(card_x + L.text_pad)
    theme.fill_rounded(ctx, bar_x, content_top, row.bar_w,
        math.max(1, content_h), math.floor(row.bar_w / 2),
        entry.processed and P.good or ACCENT)
    local text_x = bar_x + row.bar_w + row.bar_gap
    local text_font = renderer:font(metrics.text_size)
    ctx.font = text_font
    ctx.fillStyle = entry.processed and MUTED or INK
    ctx.textAlign = "left"
    ctx.textBaseline = "middle"
    for index, line in ipairs(row.lines) do
        local cy = content_top + (index - 1) * metrics.line_h + metrics.line_h / 2
        ctx.font = text_font
        ctx.fillStyle = entry.processed and MUTED or INK
        ctx:fillText(rt.fit_text(ctx, line, row.text_max, text_font),
            round(text_x), round(cy))
    end

    local time_text = format_time(entry)
    local meta = status_text(renderer, entry.processed)
    if time_text ~= "" then
        meta = meta .. " · " .. time_text
    end
    local meta_font = renderer:font(metrics.time_size)
    local meta_cy = content_top + #row.lines * metrics.line_h + metrics.time_gap
        + metrics.time_h / 2
    ctx.font = meta_font
    ctx.fillStyle = entry.processed and P.good or ACCENT
    ctx.textAlign = "left"
    ctx.textBaseline = "middle"
    ctx:fillText(rt.fit_text(ctx, meta, row.text_max, meta_font),
        round(text_x), round(meta_cy))

    if entry.id then
        hitboxes[#hitboxes + 1] = {
            id = entry.id,
            processed = entry.processed,
            x = card_x,
            y = top,
            w = card_w,
            h = row.block_h,
        }
    end
end

local function notice_text(renderer, code)
    if code == "not_found" then
        return renderer.has_cjk and "闪念已不存在" or "Capsule removed"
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
    local result, err = store.set_capsule_processed(chosen.id, not chosen.processed)
    if result then
        chosen.processed = result.processed
        self:clear_notice()
    else
        self.notice_code = type(err) == "table" and tostring(err.code or "")
            or "storage_error"
        self.notice_at = time.millis()
    end
    return true
end

function M:on_snapshot(prev_snapshot, next_snapshot)
    local before = prev_snapshot and prev_snapshot.capsule or nil
    local after = next_snapshot and next_snapshot.capsule or nil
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
    local capsule = capsule_entries(renderer, state)
    if not capsule or not capsule.available then
        return 1
    end
    local _, _, pages = build_capsule_pages(renderer, state)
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
    local capsule = snapshot and type(snapshot.capsule) == "table" and snapshot.capsule or nil
    local meta1 = renderer:updated_text(state, capsule and capsule.updated_at,
        capsule and capsule.updated_at_exact)
    local meta2 = ""
    local chips = nil
    if capsule and capsule.available then
        local open_count = tonumber(capsule.open_count) or 0
        local processed_count = tonumber(capsule.processed_count) or 0
        if renderer.has_cjk then
            chips = {
                { text = string.format("未整理 %d", open_count), color = ACCENT, bg = P.accent_soft },
                { text = string.format("已整理 %d", processed_count), color = P.good, bg = P.good_soft },
            }
        else
            chips = {
                { text = string.format("%d open", open_count), color = ACCENT, bg = P.accent_soft },
                { text = string.format("%d done", processed_count), color = P.good, bg = P.good_soft },
            }
        end
    end
    local entries, pages, metrics
    local page_count = 1
    local page_index = 1
    if capsule and capsule.available then
        local _, built_entries, built_pages, built_metrics = build_capsule_pages(renderer, state)
        entries, pages, metrics = built_entries, built_pages, built_metrics
        page_count = math.max(1, #pages)
        page_index = clamp(math.floor(tonumber(self.page) or 1), 1, page_count)
        self.page = page_index
    end
    local title = renderer:label("capsule")
    if page_count > 1 then
        title = string.format("%s %d/%d", title, page_index, page_count)
    end
    renderer:begin_page(state, title, meta1, meta2,
        chips and { panel = false, meta2_chips = chips } or { panel = false })
    if not capsule then
        renderer:draw_message(state, renderer.has_cjk and "尚无闪念数据" or "No capsule data",
            renderer.has_cjk and "通过对话记录闪念" or "Capture capsules by chat")
    elseif #entries == 0 then
        renderer:draw_message(state, renderer.has_cjk and "暂无闪念" or "No capsules",
            renderer.has_cjk and "通过对话记录闪念" or "Capture capsules by chat")
    else
        local page = pages[page_index]
        for _, row in ipairs(page.rows) do
            draw_capsule_item(renderer, state, metrics, row, hitboxes)
        end
    end
    local footer = string.format("%d/%d · %s", renderer:cycle_index("capsule"),
        renderer:cycle_count(), renderer:menu_hint(state))
    if self.notice_code then
        footer = notice_text(renderer, self.notice_code)
    end
    renderer:draw_footer(state, footer)
    renderer.screen:endFrame()
end

return M
