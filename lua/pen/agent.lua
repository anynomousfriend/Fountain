local config = require("pen.config")
local rpc = require("pen.rpc")

local M = {}

local S = {
  buf = nil,
  win = nil,
  job_id = nil,
  started_at = 0,
  debounce_timers = {},
}

local INTERACTIVE_DEFAULTS = {
  agy = { "agy", "--dangerously-skip-permissions" },
  opencode = { "opencode" },
  pi = { "pi", "-a" },
  claude = { "claude", "--permission-mode", "acceptEdits" },
  codex = { "codex" },
  gemini = { "gemini" },
}

local function is_valid_win(win)
  return win ~= nil and vim.api.nvim_win_is_valid(win)
end

local function is_valid_buf(buf)
  return buf ~= nil and vim.api.nvim_buf_is_valid(buf)
end

function M.is_open()
  return is_valid_win(S.win)
end

function M.is_running()
  return S.job_id ~= nil and S.job_id > 0
end

local function resolve_agent_argv()
  local agent_opts = config.options.agent or {}
  if type(agent_opts.cmd) == "table" and #agent_opts.cmd > 0 then
    return agent_opts.cmd
  end
  local name = agent_opts.name
  if not name or name == "" or name == "none" then
    return nil
  end
  if INTERACTIVE_DEFAULTS[name] then
    return INTERACTIVE_DEFAULTS[name]
  end
  return { name }
end

local function agent_env()
  local env = {
    PENDROP_NOTES_DIR = config.resolved_notes_dir(),
    PENDROP_PROJECT_DIR = config.resolved_project_dir(),
    PENDROP_AGENT_RUN = "1",
  }
  local db = config.resolved_db_path()
  if db and db ~= "" then
    env.PENDROP_DB_PATH = db
  end
  return env
end

local function configure_agent_window(win)
  local agent_opts = config.options.agent or {}
  local width = agent_opts.width or math.max(46, math.floor(vim.o.columns * 0.38))
  vim.wo[win].number = false
  vim.wo[win].relativenumber = false
  vim.wo[win].signcolumn = "no"
  vim.wo[win].foldcolumn = "0"
  if agent_opts.horizontal then
    vim.wo[win].winfixwidth = false
    vim.api.nvim_win_set_height(win, math.max(5, math.floor(vim.o.lines / 3)))
  else
    vim.wo[win].winfixwidth = true
    pcall(vim.api.nvim_win_set_width, win, width)
  end
end

local function enter_terminal_mode_if_focused()
  vim.schedule(function()
    if M.is_running() and is_valid_buf(S.buf) and vim.api.nvim_get_current_buf() == S.buf then
      if vim.api.nvim_get_mode().mode:sub(1, 1) ~= "t" then
        vim.cmd("startinsert")
      end
    end
  end)
end

local function attach_terminal_behavior(buf)
  local group = vim.api.nvim_create_augroup("PenAgentTerminal", { clear = true })
  vim.api.nvim_create_autocmd({ "WinEnter", "BufEnter" }, {
    group = group,
    buffer = buf,
    callback = enter_terminal_mode_if_focused,
  })

  local tmap = function(lhs, rhs, desc)
    vim.keymap.set("t", lhs, rhs, { buffer = buf, silent = true, desc = desc })
  end
  tmap("<C-w>h", [[<C-\><C-n><C-w>h]], "Focus left pane")
  tmap("<C-w>j", [[<C-\><C-n><C-w>j]], "Focus lower pane")
  tmap("<C-w>k", [[<C-\><C-n><C-w>k]], "Focus upper pane")
  tmap("<C-w>l", [[<C-\><C-n><C-w>l]], "Focus right pane")
  tmap("<C-w>w", [[<C-\><C-n><C-w>w]], "Cycle panes")
end

--- Open a clean tmux-style vertical split pane running the selected interactive AI CLI directly.
---@param opts table|nil { focus?: boolean }
function M.open(opts)
  opts = opts or {}

  if M.is_open() and not M.is_running() then
    M.close(false)
  end
  if M.is_open() then
    if opts.focus then
      vim.api.nvim_set_current_win(S.win)
    end
    return true
  end

  local argv = resolve_agent_argv()
  if not argv then
    vim.notify("pendrop: no AI agent configured (set agent.name or agent.cmd)", vim.log.levels.WARN)
    return false
  end

  local prev_win = vim.api.nvim_get_current_win()

  if not is_valid_buf(S.buf) or (not M.is_running() and vim.bo[S.buf].buftype == "terminal") then
    if is_valid_buf(S.buf) then
      pcall(vim.api.nvim_buf_delete, S.buf, { force = true })
    end
    S.buf = vim.api.nvim_create_buf(false, true)
    vim.bo[S.buf].bufhidden = "hide"
    vim.bo[S.buf].swapfile = false
    vim.bo[S.buf].buflisted = false
    attach_terminal_behavior(S.buf)
  end

  vim.cmd(config.options.agent.horizontal and "botright split" or "botright vsplit")
  S.win = vim.api.nvim_get_current_win()
  vim.api.nvim_win_set_buf(S.win, S.buf)
  configure_agent_window(S.win)

  if not M.is_running() then
    local project_dir = config.resolved_project_dir()
    local ok, job_id = pcall(vim.fn.jobstart, argv, {
      term = true,
      cwd = project_dir,
      env = agent_env(),
      on_exit = function(id)
        if S.job_id == id then S.job_id = nil end
      end,
    })
    if ok and type(job_id) == "number" and job_id > 0 then
      S.job_id = job_id
      S.started_at = vim.uv.now()
    else
      M.close(false)
      if is_valid_win(prev_win) then vim.api.nvim_set_current_win(prev_win) end
      vim.notify("pendrop agent: failed to start `" .. tostring(argv[1]) .. "`", vim.log.levels.ERROR)
      return false
    end
  end

  if opts.focus then
    vim.api.nvim_set_current_win(S.win)
    enter_terminal_mode_if_focused()
  elseif is_valid_win(prev_win) then
    vim.api.nvim_set_current_win(prev_win)
  end
  return true
end

--- Close the agent split window (pass `stop_job = true` to terminate the CLI process).
---@param stop_job boolean|nil
function M.close(stop_job)
  if is_valid_win(S.win) then
    pcall(vim.api.nvim_win_close, S.win, true)
  end
  S.win = nil
  if stop_job and M.is_running() then
    pcall(vim.fn.jobstop, S.job_id)
    S.job_id = nil
  end
end

--- Toggle the agent split pane open/hidden (use `stop_job = true` via `:PenAgent!`).
---@param stop_job boolean|nil
function M.toggle(stop_job)
  if stop_job then
    M.close(true)
    return
  end
  if M.is_open() then
    M.close(false)
  else
    M.open({ focus = false })
  end
end

--- Send a single prompt line into the live interactive agent pane and submit it.
---@param text string
function M.send_line(text)
  if not text or text == "" then
    return
  end
  if not M.is_running() then
    if not M.open({ focus = false }) then
      return
    end
  elseif not M.is_open() then
    M.open({ focus = false })
  end

  local elapsed = vim.uv.now() - (S.started_at or 0)
  local startup_delay = tonumber(config.options.agent and config.options.agent.startup_delay_ms) or 2500
  local jid = S.job_id
  local boot_wait = math.max(0, startup_delay - elapsed, (S.next_send or 0) - vim.uv.now())
  S.next_send = vim.uv.now() + boot_wait + 200

  local function dispatch()
    if not jid or S.job_id ~= jid then
      return
    end
    if not pcall(vim.api.nvim_chan_send, jid, text) then
      vim.notify("Could not send prompt to agent", vim.log.levels.ERROR)
      return
    end
    vim.defer_fn(function()
      if S.job_id == jid then
        pcall(vim.api.nvim_chan_send, jid, "\r")
      end
    end, 150)
  end

  if boot_wait > 0 then
    vim.defer_fn(dispatch, boot_wait)
  else
    dispatch()
  end
end

local function cancel_debounce(path)
  local t = S.debounce_timers[path]
  if t then
    pcall(function()
      t:stop()
      t:close()
    end)
    S.debounce_timers[path] = nil
  end
end

local function run_prepare_dispatch(target, force)
  local agent_name = (config.options.agent and config.options.agent.name) or "interactive-agent"
  local args = { "--agent", agent_name, "prepare-dispatch", target }
  if force then
    table.insert(args, "--force")
  end
  rpc.run(args, function(err, res)
    if err then
      vim.notify("pendrop dispatch error: " .. tostring(err), vim.log.levels.WARN)
      return
    end
    if type(res) ~= "table" then
      return
    end
    if res.reactivated then
      pcall(vim.cmd, "silent! checktime")
      local ok_ui, ui = pcall(require, "pen.ui")
      if ok_ui and ui.is_open() then
        ui.refresh()
      end
    end
    if res.dispatch and res.message then
      M.send_line(res.message)
      vim.notify("pendrop: sent " .. tostring(res.note_path) .. " -> " .. agent_name, vim.log.levels.INFO)
    elseif res.mode == "skipped" then
      vim.notify(
        string.format("pendrop: saved (status=%s; press s -> active or :PenShip to dispatch)", tostring(res.status)),
        vim.log.levels.INFO
      )
    end
  end, { silent = true })
end

--- Debounced dispatch triggered when the user saves (`:w`) a note inside Neovim.
---@param abs_path string
function M.on_user_save(abs_path)
  local agent_opts = config.options.agent or {}
  if not agent_opts.enabled then
    return
  end
  if not agent_opts.name or agent_opts.name == "none" then
    if type(agent_opts.cmd) ~= "table" or #agent_opts.cmd == 0 then
      return
    end
  end

  cancel_debounce(abs_path)
  local delay = tonumber(agent_opts.debounce_ms) or 1200
  if delay <= 0 then
    run_prepare_dispatch(abs_path, false)
    return
  end

  local timer = vim.uv.new_timer()
  if not timer then
    run_prepare_dispatch(abs_path, false)
    return
  end
  S.debounce_timers[abs_path] = timer
  timer:start(
    delay,
    0,
    vim.schedule_wrap(function()
      cancel_debounce(abs_path)
      run_prepare_dispatch(abs_path, false)
    end)
  )
end

--- Snapshot an externally edited note (e.g. modified on disk by the live agent) so it won't pollute future diffs.
---@param abs_path string
---@param cb fun()|nil
function M.snapshot_external(abs_path, cb)
  local agent_name = (config.options.agent and config.options.agent.name) or "interactive-agent"
  rpc.run({ "--agent", agent_name, "snapshot", abs_path }, function()
    if cb then
      cb()
    end
  end, { silent = true })
end

--- Save current note, ensure status is active, and send it straight to the live agent pane.
---@param note_path string|nil
function M.ship_note(note_path)
  local target = note_path
  if not target or target == "" then
    local buf = vim.api.nvim_get_current_buf()
    local name = vim.api.nvim_buf_get_name(buf)
    local notes_dir = config.resolved_notes_dir()
    local real_root = vim.uv.fs_realpath(notes_dir) or notes_dir
    local real_file = vim.uv.fs_realpath(name) or name
    if name ~= "" and real_file:sub(1, #real_root + 1) == real_root .. "/" then
      if vim.bo[buf].modified then
        vim.cmd("silent write")
      end
      target = real_file
    end
  end

  if not target or target == "" then
    vim.notify("pendrop: open or select a note first to ship", vim.log.levels.WARN)
    return
  end

  cancel_debounce(target)
  rpc.set_status(target, "active", function(err)
    if err then
      return
    end
    run_prepare_dispatch(target, true)
  end)
end

return M
