-- Shared page notifier for Agent replies and scheduled script pushes.
--
-- `M.push(text, question, label, on_published)` stores one message with an
-- optional paired question or source label (for scheduled task pushes), runs
-- an optional callback right after the reply is committed, marks Chat focus so
-- a running page switches to the newest reply and a newly started page opens on
-- Chat, and opens the page only when no other foreground App is using the
-- screen. If another foreground App owns the screen the focus marker waits on
-- disk without interrupting it. Every step is quick, so callers such as
-- scheduled scripts stay fast.

local app = require("app")

local store = require("chat.store")

local APP_ID = store.APP_ID

local M = {}

function M.push(text, question, label, on_published)
    if type(text) ~= "string" then
        return {status = "ignored", reason = "missing_text"}
    end
    text = text:match("^%s*(.-)%s*$")
    if text == "" then
        return {status = "ignored", reason = "empty_text"}
    end

    local path, store_err = store.publish(text, question, label)
    if not path then
        return nil, store_err
    end
    if type(on_published) == "function" then
        local ok, callback_err = pcall(on_published, path)
        if not ok then
            print("[personal_assistant] warning: publish callback failed: "
                .. tostring(callback_err))
        end
    end
    local focused, focus_err = store.mark_chat_focus()
    if not focused then
        print("[personal_assistant] warning: cannot mark chat focus: "
            .. tostring(type(focus_err) == "table" and focus_err.message or focus_err))
    end

    local holder
    local entries = app.list()
    if type(entries) == "table" then
        for _, entry in ipairs(entries) do
            if type(entry) == "table" and entry.running then
                if entry.app_id == APP_ID then
                    return {status = "queued", app = "running", path = path}
                end
                if entry.run_mode == "foreground" then
                    holder = entry.app_id
                end
            end
        end
    end
    if holder then
        -- Do not cancel another App; the message waits for the next page open.
        return {status = "queued", app = "foreground_busy", holder = holder, path = path}
    end

    local started, start_err = app.start(APP_ID, {replace = false})
    if started then
        return {status = "queued", job_id = started.job_id, path = path}
    end
    if type(start_err) == "table" and start_err.code == "busy" then
        return {status = "queued", app = "busy", path = path}
    end
    return {
        status = "queued",
        app = "unavailable",
        error = type(start_err) == "table" and start_err.code or tostring(start_err),
        path = path,
    }
end

return M
