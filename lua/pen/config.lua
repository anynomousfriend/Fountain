local M = {}

M.defaults = {
  notes_dir = nil,
  db_path = nil,
  binary = nil,
  icons = "nerd",
  preview_on_move = false,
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

return M
