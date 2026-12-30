-- Capsule section model for personal-assistant.
--
-- Owns the `capsule` part of the shared assistant.json file: validation,
-- normalization, item operations, sorting and snapshot shaping. Capsules are
-- quick notes captured through conversation and organized on the capsule
-- page; file I/O and the outer state envelope live in assistant/store.lua.

local common = require("core.common")

local M = {}

M.MAX_CAPSULE_TEXT_CHARS = 160
M.MAX_CAPSULES = 30

local function normalize_text(raw)
    if type(raw) ~= "string" then
        return nil
    end
    local text = common.utf8_prefix_chars(common.single_line(raw), M.MAX_CAPSULE_TEXT_CHARS)
    if text == "" then
        return nil
    end
    return text
end

function M.normalize(raw)
    local source = type(raw) == "table" and raw or {}
    local items = {}
    local used_ids = {}
    local next_id = 1
    if type(source.items) == "table" then
        for _, item in ipairs(source.items) do
            if #items >= M.MAX_CAPSULES then
                break
            end
            if type(item) == "table" then
                local text = normalize_text(item.text)
                if text then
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
                        text = text,
                        processed = item.processed == true,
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
        revision = math.max(0, common.clamp_int(source.revision, 0, 2147483647, 0)),
        updated_at = math.floor(updated_at),
        _updated_at_ms = updated_at_exact,
        items = items,
    }
end

function M.migrate_legacy(raw)
    local capsule_raw = type(raw) == "table" and raw or {}
    return M.normalize({
        revision = 1,
        updated_at = capsule_raw.updated_at,
        items = type(capsule_raw.items) == "table" and capsule_raw.items or {},
    })
end

-- Strict argument validation used by the Assistant MCP Skill. Returns the
-- normalized value, or nil plus a reason ("invalid_type", "empty",
-- "too_long").
function M.validate_text(raw)
    if type(raw) ~= "string" then
        return nil, "invalid_type"
    end
    local text = common.single_line(raw)
    if text == "" then
        return nil, "empty"
    end
    if common.utf8_char_count(text) > M.MAX_CAPSULE_TEXT_CHARS then
        return nil, "too_long"
    end
    return text
end

function M.touch(section)
    section.revision = math.min(2147483647, (section.revision or 0) + 1)
    local stamp = common.now_ms_text()
    section.updated_at = tonumber(stamp) or 0
    section._updated_at_ms = stamp
end

function M.add(section, text_raw)
    if #section.items >= M.MAX_CAPSULES then
        return nil, "limit_reached",
            "闪念最多保存 " .. tostring(M.MAX_CAPSULES) .. " 条"
    end
    local text = normalize_text(text_raw)
    if not text then
        return nil, "invalid_argument", "闪念内容不能为空"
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
        text = text,
        processed = false,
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

local function capsule_less(left, right)
    if left.processed ~= right.processed then
        return not left.processed
    end
    return left.id > right.id
end

function M.update(section, id, changes)
    local item, code = M.find(section, id)
    if not item then
        return nil, code
    end
    if changes.text ~= nil then
        item.text = changes.text
    end
    if changes.processed ~= nil then
        item.processed = changes.processed == true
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
        text = item.text,
        processed = item.processed,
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

function M.clear_processed(section)
    local kept = {}
    local removed_count = 0
    for _, item in ipairs(section.items) do
        if item.processed then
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
    local capsule = M.normalize(section)
    local items = {}
    for _, item in ipairs(capsule.items) do
        items[#items + 1] = {
            id = item.id,
            text = item.text,
            processed = item.processed,
            created_at_ms = item.created_at_ms,
            created_at_exact = item._created_at_ms,
        }
    end
    table.sort(items, capsule_less)
    return items
end

function M.snapshot(section)
    local capsule = M.normalize(section)
    local items = {}
    local processed_count = 0
    local sorted = M.sorted_items(capsule)
    for _, item in ipairs(sorted) do
        if item.processed then
            processed_count = processed_count + 1
        end
        items[#items + 1] = {
            id = item.id,
            text = item.text,
            processed = item.processed,
            created_at_ms = item.created_at_ms,
            created_at_exact = item.created_at_exact,
        }
    end
    return {
        available = true,
        updated_at = capsule.updated_at,
        updated_at_exact = capsule._updated_at_ms,
        revision = capsule.revision,
        open_count = #items - processed_count,
        processed_count = processed_count,
        total = #items,
        items = items,
        truncated = false,
    }
end

return M
