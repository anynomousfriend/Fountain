local M = {}

M.defaults = {
  notes_dir = nil,
  db_path = nil,
  binary = nil,
  project_dir = nil,
  icons = "nerd",
  preview_on_move = false,
  agent = {
    enabled = false,
    auto_open = false,
    name = nil,
    cmd = nil,
    width = nil,
    debounce_ms = 1200,
  },
  panes = {
    notebooks_width = 26,
    notes_width = 38,
  },
  keymaps = {
    toggle = "<leader>pp",
    search = "<leader>ps",
    new = "<leader>pn",
    workspace = "<leader>pw",
    zen = "<leader>pz",
    agent = "<leader>pa",
    ship = "<leader>pS",
  },
}

M.icon_sets = {
  nerd = {
    active = "●",
    on_hold = "⏸",
    completed = "✓",
    dropped = "✕",
    none = "○",
    pinned = "★",
    folder_open = "▾",
    folder_closed = "▸",
    folder_leaf = "•",
    all = "◈",
  },
  ascii = {
    active = "[A]",
    on_hold = "[H]",
    completed = "[C]",
    dropped = "[D]",
    none = "[ ]",
    pinned = "*",
    folder_open = "-",
    folder_closed = "+",
    folder_leaf = " ",
    all = "#",
  },
}

M.options = vim.deepcopy(M.defaults)

--- Merge user setup options with defaults.
---@param opts table|nil
---@return table
function M.apply(opts)
  M.options = vim.tbl_deep_extend("force", vim.deepcopy(M.defaults), opts or {})
  return M.options
end

--- Return the active icon lookup table.
---@return table
function M.icons()
  local mode = M.options.icons
  if type(mode) == "table" then
    return vim.tbl_extend("force", M.icon_sets.nerd, mode)
  end
  return M.icon_sets[mode] or M.icon_sets.nerd
end

--- Determine the root directory of the pen.nvim plugin repository.
---@return string
function M.plugin_root()
  local src = debug.getinfo(1, "S").source
  if src:sub(1, 1) == "@" then
    src = src:sub(2)
  end
  -- lua/pen/config.lua -> repo root (3 levels up)
  return vim.fn.fnamemodify(src, ":p:h:h:h")
end

--- Locate the compiled `pendrop` binary in plugin target dirs or $PATH.
---@return string|nil
function M.resolve_binary()
  if M.options.binary and M.options.binary ~= "" then
    local expanded = vim.fn.expand(M.options.binary)
    if vim.fn.executable(expanded) == 1 then
      return expanded
    end
  end

  local root = M.plugin_root()
  local suffix = vim.fn.has("win32") == 1 and ".exe" or ""
  local candidates = {
    root .. "/target/release/pendrop" .. suffix,
    root .. "/target/debug/pendrop" .. suffix,
  }
  for _, path in ipairs(candidates) do
    if vim.fn.executable(path) == 1 then
      return path
    end
  end

  local in_path = vim.fn.exepath("pendrop")
  if in_path ~= nil and in_path ~= "" then
    return in_path
  end

  return nil
end

--- Resolve the effective notes root directory matching pendrop-core precedence.
---@return string
function M.resolved_notes_dir()
  if M.options.notes_dir and M.options.notes_dir ~= "" then
    return vim.fn.fnamemodify(vim.fn.expand(M.options.notes_dir), ":p"):gsub("/+$", "")
  end
  local env_dir = vim.env.PENDROP_NOTES_DIR
  if env_dir and env_dir ~= "" then
    return vim.fn.fnamemodify(vim.fn.expand(env_dir), ":p"):gsub("/+$", "")
  end
  local data_home = vim.env.XDG_DATA_HOME
  if not data_home or data_home == "" then
    data_home = vim.fn.expand("~/.local/share")
  end
  return vim.fn.fnamemodify(data_home .. "/pendrop/notes", ":p"):gsub("/+$", "")
end

--- Resolve the SQLite index path if explicitly configured or set in env.
---@return string|nil
function M.resolved_db_path()
  if M.options.db_path and M.options.db_path ~= "" then
    return vim.fn.fnamemodify(vim.fn.expand(M.options.db_path), ":p"):gsub("/+$", "")
  end
  local env_db = vim.env.PENDROP_DB_PATH
  if env_db and env_db ~= "" then
    return vim.fn.fnamemodify(vim.fn.expand(env_db), ":p"):gsub("/+$", "")
  end
  return nil
end

--- Resolve the project working directory for agent execution.
---@return string
function M.resolved_project_dir()
  if M.options.project_dir and M.options.project_dir ~= "" then
    return vim.fn.fnamemodify(vim.fn.expand(M.options.project_dir), ":p"):gsub("/+$", "")
  end
  local env_dir = vim.env.PENDROP_PROJECT_DIR
  if env_dir and env_dir ~= "" then
    return vim.fn.fnamemodify(vim.fn.expand(env_dir), ":p"):gsub("/+$", "")
  end
  return vim.fn.getcwd()
end

return M
