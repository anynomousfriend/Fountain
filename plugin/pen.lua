if vim.g.loaded_pen_nvim == 1 then
  return
end
vim.g.loaded_pen_nvim = 1

vim.api.nvim_create_user_command("Pen", function(cmd)
  local arg = vim.trim(cmd.args or "")
  require("pen").open(arg ~= "" and arg or nil)
end, {
  nargs = "?",
  desc = "Toggle the 3-pane Pen workspace (optionally scoped to a notebook)",
})

vim.api.nvim_create_user_command("PenSearch", function(cmd)
  local arg = vim.trim(cmd.args or "")
  require("pen").search({ query = arg ~= "" and arg or nil })
end, {
  nargs = "?",
  desc = "Fuzzy search Pen notes",
})

vim.api.nvim_create_user_command("PenNew", function(cmd)
  local arg = vim.trim(cmd.args or "")
  require("pen").new_note(arg ~= "" and arg or nil)
end, {
  nargs = "?",
  desc = "Create a new Pen Markdown note",
})

vim.api.nvim_create_user_command("PenWorkspace", function(cmd)
  local arg = vim.trim(cmd.args or "")
  local target = cmd.args ~= "" and arg or nil
  if cmd.bang then
    target = ""
  end
  require("pen").workspace(target)
end, {
  nargs = "?",
  bang = true,
  desc = "Lock Pen sidebar, note list, and search to a notebook subtree (:PenWorkspace! clears)",
})

vim.api.nvim_create_user_command("PenSync", function(cmd)
  require("pen").sync(cmd.bang)
end, {
  bang = true,
  desc = "Sync notes directory against SQLite (:PenSync! forces full re-index)",
})

vim.api.nvim_create_user_command("PenZen", function()
  require("pen").zen()
end, {
  desc = "Toggle distraction-free mode inside the Pen workspace",
})

vim.api.nvim_create_user_command("PenAgent", function(cmd)
  require("pen").agent(cmd.bang)
end, {
  bang = true,
  desc = "Toggle the integrated AI agent runner pane (:PenAgent! stops background watcher)",
})

vim.api.nvim_create_user_command("PenShip", function()
  require("pen").ship()
end, {
  desc = "Save and immediately dispatch the active note to the selected AI agent",
})
