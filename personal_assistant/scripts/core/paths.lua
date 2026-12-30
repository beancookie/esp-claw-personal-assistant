-- Stable device path helpers for personal-assistant modules.
--
-- Workers are launched by absolute path, so they must not be located relative
-- to whichever entry script happens to start them. Keep the App script root in
-- one place and derive worker paths from it.

local storage = require("storage")

local M = {}

M.APP_ID = "personal_assistant"
M.APP_ROOT = storage.join_path(storage.get_root_dir(), "apps", M.APP_ID)
M.SCRIPTS_DIR = storage.join_path(M.APP_ROOT, "scripts")

function M.script_path(folder, name)
    if name == nil then
        return storage.join_path(M.SCRIPTS_DIR, folder)
    end
    return storage.join_path(M.SCRIPTS_DIR, folder, name)
end

return M
