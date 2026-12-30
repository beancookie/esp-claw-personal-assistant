-- Todo section model for personal-assistant.
--
-- Owns the `todo` part of the shared assistant.json file: validation,
-- normalization, legacy migration, item operations, sorting and snapshot
-- shaping. File I/O and the outer state envelope live in assistant/store.lua.

local common = require("core.common")

local M = {}

M.MAX_TODO_TITLE_CHARS = 120
M.MAX_TODO_DUE_CHARS = 32
M.MAX_TODOS = 100

local function normalize_due(raw)
    if type(raw) ~= "string" then
        return nil
    end
    local due = common.single_line(raw)
    if due == "" then
        return nil
    end
    return common.utf8_prefix_chars(due, M.MAX_TODO_DUE_CHARS)
end

function M.normalize(raw)
    local source = type(raw) == "table" and raw or {}
    local items = {}
    local used_ids = {}
    local next_id = 1
    if type(source.items) == "table" then
        for _, item in ipairs(source.items) do
            if #items >= M.MAX_TODOS then
                break
            end
            if type(item) == "table" then
                local title = common.utf8_prefix_chars(common.single_line(item.title or ""), M.MAX_TODO_TITLE_CHARS)
                if title ~= "" then
                    local id = common.integer_value(item.id)
                    if not id or id < 1 or id > 2147483647 or used_ids[id] then
                        id = nil
                    else
                        used_ids[id] = true
                    end
                    local created = common.finite_number(item.created_at_ms)
                    local created_exact = common.timestamp_text(item._created_at_ms)
                        or common.timestamp_text(item.created_at_ms)
                    if not created or created < 0 then
                        created = 0
                        created_exact = "0"
                    end
                    items[#items + 1] = {
                        id = id,
                        title = title,
                        done = item.done == true,
                        due = normalize_due(item.due),
                        created_at_ms = math.floor(created),
                        _created_at_ms = created_exact,
                    }
                end
            end
        end
    end
    for _, item in ipairs(items) do
        if item.id == nil then
            while used_ids[next_id] do
                next_id = next_id + 1
            end
            item.id = next_id
            used_ids[next_id] = true
        end
        if item.id >= next_id then
            next_id = item.id + 1
        end
    end
    local updated_at = common.finite_number(source.updated_at)
    local updated_at_exact = common.timestamp_text(source._updated_at_ms)
        or common.timestamp_text(source.updated_at)
    if not updated_at or updated_at < 0 then
        updated_at = 0
        updated_at_exact = "0"
    end
    return {
        enabled = source.enabled ~= false,
        revision = math.max(0, common.clamp_int(source.revision, 0, 2147483647, 0)),
        updated_at = math.floor(updated_at),
        _updated_at_ms = updated_at_exact,
        items = items,
    }
end

function M.migrate_legacy(raw)
    local todo_raw = type(raw) == "table" and raw or {}
    local items = {}
    if type(todo_raw.items) == "table" then
        for _, item in ipairs(todo_raw.items) do
            if #items >= M.MAX_TODOS then
                break
            end
            if type(item) == "table" and type(item.title) == "string" then
                items[#items + 1] = {
                    id = item.id,
                    title = item.title,
                    done = item.done == true,
                    due = item.due,
                    created_at_ms = item.created_at_ms,
                }
            end
        end
    end
    local todo_updated = common.finite_number(todo_raw.updated_at)
    local updated_value = todo_raw.updated_at
    if not todo_updated or todo_updated < 0 then
        updated_value = 0
    end
    return M.normalize({
        enabled = todo_raw.enabled ~= false,
        revision = 1,
        updated_at = updated_value,
        items = items,
    })
end

function M.title(raw)
    if type(raw) ~= "string" then
        return nil
    end
    local title = common.utf8_prefix_chars(common.single_line(raw), M.MAX_TODO_TITLE_CHARS)
    if title == "" then
        return nil
    end
    return title
end

function M.due(raw)
    if raw == nil then
        return nil
    end
    if type(raw) ~= "string" then
        return nil
    end
    return normalize_due(raw)
end

-- Strict argument validation used by the Assistant MCP Skill. Returns the
-- normalized value, or nil plus a reason ("invalid_type", "empty",
-- "too_long"). For due, nil/blank is valid and returns nil without a reason.
function M.validate_title(raw)
    if type(raw) ~= "string" then
        return nil, "invalid_type"
    end
    local title = common.single_line(raw)
    if title == "" then
        return nil, "empty"
    end
    if common.utf8_char_count(title) > M.MAX_TODO_TITLE_CHARS then
        return nil, "too_long"
    end
    return title
end

function M.validate_due(raw)
    if raw == nil then
        return nil
    end
    if type(raw) ~= "string" then
        return nil, "invalid_type"
    end
    local due = common.single_line(raw)
    if due == "" then
        return nil
    end
    if common.utf8_char_count(due) > M.MAX_TODO_DUE_CHARS then
        return nil, "too_long"
    end
    return due
end

function M.touch(section)
    section.revision = math.min(2147483647, (section.revision or 0) + 1)
    local stamp = common.now_ms_text()
    section.updated_at = tonumber(stamp) or 0
    section._updated_at_ms = stamp
end

function M.add(section, title_raw, due_raw)
    if #section.items >= M.MAX_TODOS then
        return nil, "limit_reached", "待办最多保存 " .. tostring(M.MAX_TODOS) .. " 条"
    end
    local title = M.title(title_raw)
    if not title then
        return nil, "invalid_argument", "待办内容不能为空"
    end
    local max_id = 0
    for _, item in ipairs(section.items) do
        if item.id > max_id then
            max_id = item.id
        end
    end
    local stamp = common.now_ms_text()
    local item = {
        id = max_id + 1,
        title = title,
        done = false,
        due = M.due(due_raw),
        created_at_ms = tonumber(stamp) or 0,
        _created_at_ms = stamp,
    }
    section.items[#section.items + 1] = item
    M.touch(section)
    return item
end

function M.find(section, id)
    local number = common.integer_value(id)
    if not number or number < 1 then
        return nil, "invalid_argument"
    end
    for _, item in ipairs(section.items) do
        if item.id == number then
            return item
        end
    end
    return nil, "not_found"
end

local function todo_less(left, right)
    if left.done ~= right.done then
        return not left.done
    end
    local left_due = left.due or ""
    local right_due = right.due or ""
    if left_due ~= right_due then
        return left_due < right_due
    end
    return left.id < right.id
end

function M.set_enabled(section, enabled)
    section.enabled = enabled == true
    M.touch(section)
    return section
end

function M.update(section, id, changes)
    local item, code = M.find(section, id)
    if not item then
        return nil, code
    end
    if changes.title ~= nil then
        item.title = changes.title
    end
    if changes.due_set then
        item.due = changes.due
    end
    if changes.done ~= nil then
        item.done = changes.done == true
    end
    M.touch(section)
    return item
end

function M.remove(section, id)
    local item, code = M.find(section, id)
    if not item then
        return nil, code
    end
    local removed = {
        id = item.id,
        title = item.title,
        done = item.done,
        due = item.due,
    }
    for position, candidate in ipairs(section.items) do
        if candidate.id == item.id then
            table.remove(section.items, position)
            break
        end
    end
    M.touch(section)
    return removed
end

function M.clear_done(section)
    local kept = {}
    local removed_count = 0
    for _, item in ipairs(section.items) do
        if item.done then
            removed_count = removed_count + 1
        else
            kept[#kept + 1] = item
        end
    end
    if removed_count > 0 then
        section.items = kept
        M.touch(section)
    end
    return removed_count
end

function M.sorted_items(section)
    local todo = M.normalize(section)
    local items = {}
    for _, item in ipairs(todo.items) do
        items[#items + 1] = {
            id = item.id,
            title = item.title,
            done = item.done,
            due = item.due,
            created_at_ms = item.created_at_ms,
        }
    end
    table.sort(items, todo_less)
    return items
end

function M.snapshot(section)
    local todo = M.normalize(section)
    local items = M.sorted_items(todo)
    local open_count = 0
    for _, item in ipairs(items) do
        if not item.done then
            open_count = open_count + 1
        end
    end
    return {
        enabled = todo.enabled,
        available = true,
        updated_at = todo.updated_at,
        updated_at_exact = todo._updated_at_ms,
        revision = todo.revision,
        open_count = open_count,
        done_count = #items - open_count,
        items = items,
        truncated = false,
    }
end

return M
