local agent = require("pen.agent")
local config = require("pen.config")
local picker = require("pen.picker")
local rpc = require("pen.rpc")
local ui = require("pen.ui")

local M = {}

local did_setup = false

local function register_keymaps(opts)
  if opts.keymaps == false then
    return
  end
  local km = opts.keymaps or {}

  if km.toggle and km.toggle ~= false then
    vim.keymap.set("n", km.toggle, function()
      M.open()
    end, { desc = "Toggle Pen workspace" })
  end
  if km.search and km.search ~= false then
    vim.keymap.set("n", km.search, function()
      M.search()
    end, { desc = "Search Pen notes" })
  end
  if km.new and km.new ~= false then
    vim.keymap.set("n", km.new, function()
      M.new_note()
    end, { desc = "New Pen note" })
  end
  if km.workspace and km.workspace ~= false then
    vim.keymap.set("n", km.workspace, function()
      M.workspace()
    end, { desc = "Select Pen workspace" })
  end
  if km.zen and km.zen ~= false then
    vim.keymap.set("n", km.zen, function()
      M.zen()
    end, { desc = "Toggle Pen distraction-free mode" })
  end
  if km.agent and km.agent ~= false then
    vim.keymap.set("n", km.agent, function()
      M.agent()
    end, { desc = "Toggle Pen AI agent runner pane" })
  end
  if km.ship and km.ship ~= false then
    vim.keymap.set("n", km.ship, function()
      M.ship()
    end, { desc = "Dispatch current note to AI agent" })
  end

  local ok_wk, wk = pcall(require, "which-key")
  if ok_wk and type(wk.add) == "function" then
    wk.add({
      { "<leader>p", group = "pendrop" },
    })
  end
end

local function ensure_vault_initialized()
  local notes_dir = config.resolved_notes_dir()
  if vim.fn.isdirectory(notes_dir) == 1 then
    return
  end
  local bin = config.resolve_binary()
  if not bin then
    return
  end
  local err = rpc.init_sync()
  if err then
    vim.notify("pendrop init failed: " .. err, vim.log.levels.WARN)
  end
end

--- Configure pen.nvim, silently initialize the default vault if missing, and register keymaps.
---@param opts table|nil
function M.setup(opts)
  local resolved = config.apply(opts)
  ensure_vault_initialized()
  ui.setup_autocmds()
  register_keymaps(resolved)
  did_setup = true
  return resolved
end

local function ensure_setup()
  if not did_setup then
    M.setup({})
  end
end

function M.open(workspace)
  ensure_setup()
  if workspace ~= nil then
    ui.open({ workspace = workspace })
  else
    ui.toggle()
  end
  if ui.is_open() then
    ui.ensure_live_timer()
    local agent_opts = config.options.agent or {}
    if agent_opts.auto_open then
      agent.open({ focus = false })
    end
  end
end

function M.agent(stop_job)
  ensure_setup()
  agent.toggle(stop_job == true)
  if agent.is_running() then
    ui.ensure_live_timer()
  end
end

function M.ship()
  ensure_setup()
  agent.ship_note(ui.active_note_path())
end

function M.search(opts)
  ensure_setup()
  picker.search(opts)
end

function M.new_note(title)
  ensure_setup()
  ui.create_note_prompt(title, nil)
end

function M.workspace(notebook)
  ensure_setup()
  ui.select_workspace(notebook)
end

function M.zen()
  ensure_setup()
  ui.toggle_zen()
end

function M.sync(full)
  ensure_setup()
  rpc.sync(full == true, function(err, report)
    if not err then
      if ui.is_open() then
        ui.refresh()
      end
      vim.notify(
        string.format(
          "pendrop sync: added=%d updated=%d deleted=%d unchanged=%d",
          report.added or 0,
          report.updated or 0,
          report.deleted or 0,
          report.unchanged or 0
        ),
        vim.log.levels.INFO
      )
    end
  end)
end

return M
