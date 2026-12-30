-- File transport between the router relay and the visible chat page.
--
-- Each Agent reply becomes one file under `<DATA>/data/personal_assistant/replies/`.
-- The relay writes a `.part` file and renames it when complete, so the page never
-- reads a half-written reply. Names use the uptime millisecond stamp as
-- zero-padded hex; the epoch-seconds `time_<stamp>.txt` sidecar provides the
-- arrival order because uptime resets on reboot.

local storage = require("storage")
local time = require("time")

local M = {}

M.APP_ID = "personal_assistant"
M.DATA_PARENT = "data"
M.DATA_DIR = "personal_assistant"
M.REPLY_DIR = "replies"
M.PENDING_DIR = "pending"
M.THINKING_DIR = "thinking"
M.STOP_MARKER = "stop"
M.CHAT_FOCUS_MARKER = "chat_focus"

-- One reply is displayed up to this many bytes on a UTF-8 boundary.
M.TEXT_MAX_BYTES = 24576
M.QUESTION_MAX_BYTES = 8192
M.LABEL_MAX_BYTES = 512
M.REPLY_PATTERN = "^reply_%x+%.txt$"
M.QUESTION_PATTERN = "^question_%x+%.txt$"
M.LABEL_PATTERN = "^label_%x+%.txt$"
M.TIME_PATTERN = "^time_%x+%.txt$"
M.THINKING_PATTERN = "^thinking_%x+%.txt$"
M.THINKING_TTL_MS = 120000
M.PART_SUFFIX = ".part"
M.MAX_NAME_ATTEMPTS = 1000
M.DEFAULT_HISTORY_LIMIT = 1
M.HISTORY_LIMIT_MIN, M.HISTORY_LIMIT_MAX = 1, 50
M.CONFIG_FILE = "config.json"

local function mkdir_dir(path)
    local made, err = storage.mkdir(path)
    if not made and not storage.exists(path) then
        return nil, err
    end
    return true
end

function M.root_dir()
    local parent = storage.join_path(storage.get_root_dir(), M.DATA_PARENT)
    return storage.join_path(parent, M.DATA_DIR)
end

function M.ensure_root()
    local parent = storage.join_path(storage.get_root_dir(), M.DATA_PARENT)
    local ok, err = mkdir_dir(parent)
    if not ok then
        return nil, {
            code = "storage_error",
            message = "cannot create " .. parent,
            detail = err and err.message,
        }
    end
    ok, err = mkdir_dir(M.root_dir())
    if not ok then
        return nil, {
            code = "storage_error",
            message = "cannot create " .. M.root_dir(),
            detail = err and err.message,
        }
    end
    return true
end

function M.reply_dir()
    return storage.join_path(M.root_dir(), M.REPLY_DIR)
end

function M.reply_path(name)
    return storage.join_path(M.reply_dir(), name)
end

function M.pending_dir()
    return storage.join_path(M.root_dir(), M.PENDING_DIR)
end

function M.thinking_dir()
    return storage.join_path(M.root_dir(), M.THINKING_DIR)
end

function M.question_name(reply_name)
    local stamp = type(reply_name) == "string" and reply_name:match("^reply_(%x+)%.txt$") or nil
    if not stamp then
        return nil
    end
    return "question_" .. stamp .. ".txt"
end

function M.question_path(reply_name)
    local name = M.question_name(reply_name)
    if not name then
        return nil
    end
    return storage.join_path(M.reply_dir(), name)
end

function M.label_name(reply_name)
    local stamp = type(reply_name) == "string" and reply_name:match("^reply_(%x+)%.txt$") or nil
    if not stamp then
        return nil
    end
    return "label_" .. stamp .. ".txt"
end

function M.label_path(reply_name)
    local name = M.label_name(reply_name)
    if not name then
        return nil
    end
    return storage.join_path(M.reply_dir(), name)
end

function M.time_name(reply_name)
    local stamp = type(reply_name) == "string" and reply_name:match("^reply_(%x+)%.txt$") or nil
    if not stamp then
        return nil
    end
    return "time_" .. stamp .. ".txt"
end

function M.time_path(reply_name)
    local name = M.time_name(reply_name)
    if not name then
        return nil
    end
    return storage.join_path(M.reply_dir(), name)
end

function M.config_path()
    return storage.join_path(M.root_dir(), M.CONFIG_FILE)
end

-- Pending questions and thinking markers are keyed by IM channel and chat so a
-- reply from one chat is paired with the question asked in that same chat.
local function session_hash(channel, chat_id)
    if type(channel) ~= "string" or channel == "" or type(chat_id) ~= "string" or chat_id == "" then
        return nil
    end
    local key = channel .. "\0" .. chat_id
    local hash = 0
    for index = 1, #key do
        hash = (hash * 131 + key:byte(index)) % 2147483647
    end
    return string.format("%08x", hash)
end

function M.pending_path(channel, chat_id)
    local hash = session_hash(channel, chat_id)
    if not hash then
        return nil
    end
    return storage.join_path(M.pending_dir(), "pending_" .. hash .. ".txt")
end

function M.thinking_path(channel, chat_id)
    local hash = session_hash(channel, chat_id)
    if not hash then
        return nil
    end
    return storage.join_path(M.thinking_dir(), "thinking_" .. hash .. ".txt")
end

function M.stop_path()
    return storage.join_path(M.root_dir(), M.STOP_MARKER)
end

function M.chat_focus_path()
    return storage.join_path(M.root_dir(), M.CHAT_FOCUS_MARKER)
end

function M.ensure_dirs()
    local made, err = M.ensure_root()
    if not made then
        return nil, err
    end
    local created, mkdir_err = mkdir_dir(M.reply_dir())
    if not created then
        return nil, {
            code = "storage_error",
            message = "cannot create " .. M.reply_dir(),
            detail = mkdir_err and mkdir_err.message,
        }
    end
    return true
end

-- Return the longest prefix of `text` whose UTF-8 encoding fits in `limit`
-- bytes, so a clip never splits a codepoint.
function M.utf8_prefix(text, limit)
    local index, bytes = 1, 0
    while index <= #text do
        local lead = text:byte(index)
        local size = 1
        if lead >= 0xF0 then
            size = 4
        elseif lead >= 0xE0 then
            size = 3
        elseif lead >= 0xC0 then
            size = 2
        end
        if bytes + size > limit then
            break
        end
        bytes = bytes + size
        index = index + size
    end
    return text:sub(1, index - 1)
end

local function reply_time_key(name)
    local path = M.time_path(name)
    local raw = path and M.read(path) or nil
    local stamp = type(raw) == "string" and tonumber(raw:match("^%s*(%d+)%s*$")) or nil
    if not stamp then
        stamp = tonumber(name:match("^reply_(%x+)%.txt$"), 16) or 0
    end
    return stamp
end

-- Reply file names, oldest first.
function M.names()
    local items = storage.listdir(M.reply_dir())
    if not items then
        return {}
    end
    local replies = {}
    for _, entry in ipairs(items) do
        if entry.type == "file" and entry.name:match(M.REPLY_PATTERN) then
            replies[#replies + 1] = {
                name = entry.name,
                time = reply_time_key(entry.name),
            }
        end
    end
    table.sort(replies, function(a, b)
        if a.time ~= b.time then
            return a.time < b.time
        end
        return a.name < b.name
    end)
    local names = {}
    for index, item in ipairs(replies) do
        names[index] = item.name
    end
    return names
end

-- Newest committed reply name, or nil when nothing was received yet.
function M.latest_name()
    local names = M.names()
    return names[#names]
end

-- Read `history_limit` from `<DATA>/data/personal_assistant/config.json`, defaulting to
-- one reply. The relay uses this to prune old reply groups on publish.
function M.history_limit()
    local raw = M.read(M.config_path())
    if type(raw) ~= "string" or raw == "" then
        return M.DEFAULT_HISTORY_LIMIT
    end
    local ok_json, json = pcall(require, "json")
    if not ok_json or type(json) ~= "table" or type(json.decode) ~= "function" then
        return M.DEFAULT_HISTORY_LIMIT
    end
    local ok, decoded = pcall(json.decode, raw)
    if not ok or type(decoded) ~= "table" then
        return M.DEFAULT_HISTORY_LIMIT
    end
    local value = decoded.history_limit
    if type(value) == "string" then
        value = tonumber(value)
    end
    if type(value) ~= "number" or value ~= value
            or value == math.huge or value == -math.huge then
        return M.DEFAULT_HISTORY_LIMIT
    end
    value = math.floor(value + 0.5)
    return math.max(M.HISTORY_LIMIT_MIN, math.min(M.HISTORY_LIMIT_MAX, value))
end

-- Keep the newest `limit` reply groups (reply text plus question, label and
-- time sidecars). Best effort: a failure never affects the reply that was just
-- stored, and an in-flight `.part` file is left for its writer to finish.
function M.prune(keep_name, limit)
    limit = tonumber(limit) or M.DEFAULT_HISTORY_LIMIT
    limit = math.floor(limit + 0.5)
    limit = math.max(M.HISTORY_LIMIT_MIN, math.min(M.HISTORY_LIMIT_MAX, limit))
    local names = M.names()
    local keep_names = {}
    local keep_stamps = {}
    local function keep(name)
        if type(name) == "string" and name ~= "" then
            keep_names[name] = true
            local stamp = name:match("^reply_(%x+)%.txt$")
            if stamp then
                keep_stamps[stamp] = true
            end
        end
    end
    for index = math.max(1, #names - limit + 1), #names do
        keep(names[index])
    end
    if type(keep_name) == "string" and keep_name:match(M.REPLY_PATTERN) then
        keep(keep_name)
    end
    local items = storage.listdir(M.reply_dir())
    if not items then
        return
    end
    for _, entry in ipairs(items) do
        if entry.type == "file" then
            local name = entry.name
            if name:match(M.REPLY_PATTERN) then
                if not keep_names[name] then
                    os.remove(M.reply_path(name))
                end
            else
                local stamp = name:match("^question_(%x+)%.txt$")
                    or name:match("^label_(%x+)%.txt$")
                    or name:match("^time_(%x+)%.txt$")
                if stamp and not keep_stamps[stamp] then
                    os.remove(M.reply_path(name))
                end
            end
        end
    end
end

function M.save_pending_question(channel, chat_id, text)
    if type(text) ~= "string" then
        return nil, {code = "invalid_argument", message = "question text is required"}
    end
    text = text:match("^%s*(.-)%s*$")
    if text == "" then
        return nil, {code = "invalid_argument", message = "question text is empty"}
    end
    local path = M.pending_path(channel, chat_id)
    if not path then
        return nil, {code = "invalid_argument", message = "channel and chat_id are required"}
    end
    local made, err = M.ensure_root()
    if not made then
        return nil, err
    end
    local created, mkdir_err = mkdir_dir(M.pending_dir())
    if not created then
        return nil, {
            code = "storage_error",
            message = "cannot create " .. M.pending_dir(),
            detail = mkdir_err and mkdir_err.message,
        }
    end
    if #text > M.QUESTION_MAX_BYTES then
        text = M.utf8_prefix(text, M.QUESTION_MAX_BYTES)
    end
    local partial = path .. M.PART_SUFFIX
    local file, open_err = io.open(partial, "wb")
    if not file then
        return nil, {code = "storage_error", message = "cannot write " .. partial, detail = tostring(open_err)}
    end
    local wrote, write_err = file:write(text)
    local closed, close_err = file:close()
    if not wrote or not closed then
        os.remove(partial)
        return nil, {
            code = "storage_error",
            message = "cannot write " .. partial,
            detail = tostring(write_err or close_err),
        }
    end
    if not os.rename(partial, path) then
        -- FatFS cannot rename onto an existing file; replace the old pending
        -- question explicitly so each chat keeps only its latest question.
        os.remove(path)
        if not os.rename(partial, path) then
            os.remove(partial)
            return nil, {code = "storage_error", message = "cannot publish " .. path}
        end
    end
    return path
end

function M.read_pending_question(channel, chat_id)
    local path = M.pending_path(channel, chat_id)
    if not path then
        return nil
    end
    local text = M.read(path)
    if type(text) ~= "string" then
        return nil
    end
    text = text:match("^%s*(.-)%s*$")
    if text == "" then
        return nil
    end
    return text
end

local function normalize_meta(value, limit)
    if type(value) ~= "string" then
        return nil
    end
    value = value:match("^%s*(.-)%s*$")
    if value == "" then
        return nil
    end
    if #value > limit then
        value = M.utf8_prefix(value, limit)
    end
    return value
end

local function write_complete(path, content)
    local partial = path .. M.PART_SUFFIX
    local file, open_err = io.open(partial, "wb")
    if not file then
        return nil, {code = "storage_error", message = "cannot write " .. partial, detail = tostring(open_err)}
    end
    local wrote, write_err = file:write(content)
    local closed, close_err = file:close()
    if not wrote or not closed then
        os.remove(partial)
        return nil, {
            code = "storage_error",
            message = "cannot write " .. partial,
            detail = tostring(write_err or close_err),
        }
    end
    if not os.rename(partial, path) then
        os.remove(partial)
        return nil, {code = "storage_error", message = "cannot publish " .. path}
    end
    return true
end

local function write_replace(path, content)
    local partial = path .. M.PART_SUFFIX
    local file, open_err = io.open(partial, "wb")
    if not file then
        return nil, {code = "storage_error", message = "cannot write " .. partial, detail = tostring(open_err)}
    end
    local wrote, write_err = file:write(content)
    local closed, close_err = file:close()
    if not wrote or not closed then
        os.remove(partial)
        return nil, {
            code = "storage_error",
            message = "cannot write " .. partial,
            detail = tostring(write_err or close_err),
        }
    end
    if not os.rename(partial, path) then
        os.remove(path)
        if not os.rename(partial, path) then
            os.remove(partial)
            return nil, {code = "storage_error", message = "cannot publish " .. path}
        end
    end
    return true
end

-- Mark that a new conversation reply should bring a running or newly started
-- page to the Chat view. The marker is consumed when the page handles it; while
-- another foreground App owns the screen it simply stays on disk.
function M.mark_chat_focus()
    local made, err = M.ensure_root()
    if not made then
        return nil, err
    end
    local path = M.chat_focus_path()
    local ok, write_err = write_replace(path, tostring(time.millis()))
    if not ok then
        return nil, write_err
    end
    return path
end

function M.chat_focus_pending()
    return storage.exists(M.chat_focus_path())
end

function M.consume_chat_focus()
    local path = M.chat_focus_path()
    local existed = storage.exists(path)
    os.remove(path)
    os.remove(path .. M.PART_SUFFIX)
    return existed
end

-- Mark that the Agent is working on a question from this channel/chat. The
-- marker uses the shared uptime clock so the page can expire abandoned turns.
function M.mark_thinking(channel, chat_id)
    local path = M.thinking_path(channel, chat_id)
    if not path then
        return nil, {code = "invalid_argument", message = "channel and chat_id are required"}
    end
    local made, err = M.ensure_root()
    if not made then
        return nil, err
    end
    local created, mkdir_err = mkdir_dir(M.thinking_dir())
    if not created then
        return nil, {
            code = "storage_error",
            message = "cannot create " .. M.thinking_dir(),
            detail = mkdir_err and mkdir_err.message,
        }
    end
    local ok, write_err = write_replace(path, tostring(time.millis()))
    if not ok then
        return nil, write_err
    end
    return path
end

function M.clear_thinking(channel, chat_id)
    local path = M.thinking_path(channel, chat_id)
    if not path then
        return nil
    end
    os.remove(path)
    os.remove(path .. M.PART_SUFFIX)
    return true
end

-- True while any session has a non-expired thinking marker. Expired or
-- malformed markers are removed while scanning.
function M.thinking_active()
    local items = storage.listdir(M.thinking_dir())
    if not items then
        return false
    end
    local active = false
    for _, entry in ipairs(items) do
        if entry.type == "file" and entry.name:match(M.THINKING_PATTERN) then
            local path = storage.join_path(M.thinking_dir(), entry.name)
            local raw = M.read(path)
            local text = type(raw) == "string" and raw:match("^%s*(.-)%s*$") or nil
            local stamp = text and tonumber(text) or nil
            local elapsed = stamp and time.elapsed_ms(stamp) or nil
            if stamp and stamp == stamp and stamp ~= math.huge and stamp ~= -math.huge
                    and elapsed and elapsed >= 0 and elapsed < M.THINKING_TTL_MS then
                active = true
            else
                os.remove(path)
            end
        end
    end
    return active
end

-- Store one reply and its optional question/label sidecars, returning the
-- committed reply path.
function M.publish(text, question, label)
    if type(text) ~= "string" or text == "" then
        return nil, {code = "invalid_argument", message = "text is required"}
    end
    local made, err = M.ensure_dirs()
    if not made then
        return nil, err
    end
    if #text > M.TEXT_MAX_BYTES then
        text = M.utf8_prefix(text, M.TEXT_MAX_BYTES)
    end
    question = normalize_meta(question, M.QUESTION_MAX_BYTES)
    label = normalize_meta(label, M.LABEL_MAX_BYTES)

    local epoch = os.time and os.time() or 0
    if type(epoch) ~= "number" or epoch ~= epoch then
        epoch = 0
    end
    local reply_time = tostring(math.floor(epoch))

    local stamp = time.millis()
    local name, final, qname, qfinal, lname, lfinal, tname, tfinal
    for _ = 1, M.MAX_NAME_ATTEMPTS do
        name = string.format("reply_%08x.txt", stamp)
        final = storage.join_path(M.reply_dir(), name)
        qname = question and M.question_name(name) or nil
        qfinal = qname and storage.join_path(M.reply_dir(), qname) or nil
        lname = label and M.label_name(name) or nil
        lfinal = lname and storage.join_path(M.reply_dir(), lname) or nil
        tname = M.time_name(name)
        tfinal = tname and storage.join_path(M.reply_dir(), tname) or nil
        if not storage.exists(final) and
                (not qfinal or not storage.exists(qfinal)) and
                (not lfinal or not storage.exists(lfinal)) and
                (not tfinal or not storage.exists(tfinal)) then
            break
        end
        stamp = stamp + 1
        final, qname, qfinal, lname, lfinal, tname, tfinal = nil, nil, nil, nil, nil, nil, nil
    end
    if not final then
        return nil, {code = "storage_error", message = "cannot allocate a reply file name"}
    end

    -- Commit the sidecars first so the page never observes a new reply without
    -- the question, source label or reply time that produced it.
    local committed = {}
    local function cleanup_sidecars()
        for _, path in ipairs(committed) do
            os.remove(path)
        end
    end
    for _, item in ipairs({
        {path = qfinal, content = question},
        {path = lfinal, content = label},
        {path = tfinal, content = reply_time},
    }) do
        if item.path then
            local ok, write_err = write_complete(item.path, item.content)
            if not ok then
                cleanup_sidecars()
                return nil, write_err
            end
            committed[#committed + 1] = item.path
        end
    end

    local ok, write_err = write_complete(final, text)
    if not ok then
        cleanup_sidecars()
        return nil, write_err
    end

    M.prune(name, M.history_limit())
    return final
end

function M.read(path)
    local file = io.open(path, "rb")
    if not file then
        return nil
    end
    local text = file:read("a")
    file:close()
    if type(text) ~= "string" then
        return nil
    end
    return text
end

function M.stop_requested()
    return storage.exists(M.stop_path())
end

function M.request_stop()
    local made, err = M.ensure_dirs()
    if not made then
        return nil, err
    end
    local file = io.open(M.stop_path(), "wb")
    if not file then
        return nil, {code = "storage_error", message = "cannot write " .. M.stop_path()}
    end
    file:close()
    return true
end

function M.clear_stop()
    os.remove(M.stop_path())
end

return M
