local api = vim.api
local config = require("pen.config")
local rpc = require("pen.rpc")
local runner = require("pen.agent")
local view = require("fountain.view")
local menu = require("fountain.panel").menu

local M = {}
local s, options
local function warn(message) vim.notify("Fountain: " .. message, vim.log.levels.WARN) end
local function valid(win) return win and api.nvim_win_is_valid(win) end
local function library() return { kind = "all", label = "All Notes" } end
local function draw() if s then view.draw(s, M) end end

function M.setup(opts)
  if s then M.close() end
  opts = vim.deepcopy(opts or {})
  opts.project_dir = vim.fs.abspath(opts.project_dir or vim.fn.getcwd())
  local project = opts.project_dir .. "/.pendrop"
  if not opts.notes_dir and not vim.env.PENDROP_NOTES_DIR and vim.fn.isdirectory(project .. "/notes") == 1 then
    opts.notes_dir = project .. "/notes"
    opts.db_path = opts.db_path or project .. "/index.db"
  end
  options = config.apply(opts)
  options.notes_dir = config.resolved_notes_dir()
  options.db_path = config.resolved_db_path()
  local agent = options.agent
  if agent.name and agent.name ~= "none" and not agent.cmd then agent.cmd = { agent.name } end
  if agent.cmd and not agent.name then agent.name = agent.cmd[1] end
  return options
end

local function setup_vault()
  if not options then M.setup() end
  if not config.resolve_binary() then
    warn("Run cargo build --release in the plugin directory or set binary in setup().")
    return false
  end
  if vim.fn.isdirectory(options.notes_dir) == 0 then
    vim.fn.mkdir(options.notes_dir, "p")
    local err = rpc.run_sync({ "new", "Welcome to Fountain", "--tags", "guide", "--body",
      "# Welcome to Fountain\n\nUse **+ New** to write a note. Enter a path like work/api to create nested notebooks.\n\n"
      .. "- [ ] Click a star to pin a note.\n- [ ] Click its status to change it.\n- [ ] Select Agent, then Send to ask about the open file.\n" })
    if err then warn(err) return false end
  end
  return true
end

local function editor_buf()
  if not s or not valid(s.editor) then return end
  return api.nvim_win_get_buf(s.editor)
end

-- Keep the editor a regular file buffer, including its undo history.
function M.edit(note)
  if not s or not valid(s.editor) then return end
  local buf = vim.fn.bufadd(note.abs_path)
  vim.fn.bufload(buf)
  vim.bo[buf].buflisted = true
  vim.bo[buf].autoread = true
  api.nvim_win_set_buf(s.editor, buf)
  api.nvim_set_current_win(s.editor)
  s.path = note.abs_path
  vim.cmd("silent checktime " .. buf)
  local lines = api.nvim_buf_get_lines(buf, 0, 100, false)
  if lines[1] == "---" and api.nvim_win_get_cursor(s.editor)[1] == 1 then
    for i = 2, #lines do
      if lines[i] == "---" then
        if vim.wo.foldmethod == "manual" and vim.fn.foldlevel(1) == 0 then
          vim.cmd("silent 1," .. i .. "fold")
        end
        api.nvim_win_set_cursor(s.editor, { math.min(i + 2, #lines), 0 })
        break
      end
    end
  end
  draw()
end

local function load_search()
  local session, filter = s, s.filter
  rpc.search(filter.value, { workspace = s.workspace, limit = 100 }, function(err, hits)
    if err or s ~= session or filter ~= s.filter then return end
    s.hits = hits
    draw()
  end)
end

function M.refresh()
  if not s then return end
  local session = s
  s.version = s.version + 1
  local version = s.version
  rpc.notebooks(s.workspace, function(err, tree)
    if err or session ~= s or version ~= s.version then return end
    rpc.list({ workspace = s.workspace }, function(list_err, notes)
      if list_err or session ~= s or version ~= s.version then return end
      s.tree, s.notes = tree, notes
      if s.filter.kind == "search" then load_search() end
      local buf = editor_buf()
      if buf and not s.path and notes[1] and api.nvim_buf_get_name(buf) == "" and not vim.bo[buf].modified then
        local prev = api.nvim_get_current_win()
        M.edit(notes[1])
        if valid(prev) then api.nvim_set_current_win(prev) end
      end
      draw()
    end)
  end)
end

function M.filter(kind, value, label)
  s.filter, s.hits = { kind = kind, value = value, label = label }, nil
  if s.mid and valid(s.mid.win) then api.nvim_win_set_cursor(s.mid.win, { 1, 0 }) end
  draw()
end

function M.search(query)
  if not s or s.tab ~= api.nvim_get_current_tabpage() then M.open() end
  if not s then return end
  local session = s
  local function apply(q)
    if not q or s ~= session then return end
    q = vim.trim(q)
    if q == "" then M.filter("all", nil, "All Notes") return end
    s.filter = { kind = "search", value = q, label = "Search · " .. q }
    s.hits = {}
    load_search()
    draw()
  end
  if query and query ~= "" then apply(query)
  else vim.ui.input({ prompt = "Search notes: " }, apply) end
end

function M.new_note(title)
  if not s or s.tab ~= api.nvim_get_current_tabpage() then M.open() end
  if not s then return end
  local session = s
  local notebook = s.filter.kind == "notebook" and s.filter.value or s.workspace or ""
  local function create(name, folder)
    if s ~= session or not folder or vim.trim(name) == "" then return end
    if s.workspace and folder ~= s.workspace and not vim.startswith(folder, s.workspace .. "/") then
      warn("Choose a notebook within " .. s.workspace)
      return
    end
    rpc.new_note({ title = vim.trim(name), notebook = folder, status = "active",
      body = "# " .. vim.trim(name) .. "\n\n" }, function(err, note)
      if err or session ~= s then return end
      M.filter("all", nil, "All Notes")
      M.edit(note)
      M.refresh()
    end)
  end
  if title and title ~= "" then create(title, notebook) return end
  vim.ui.input({ prompt = "Note title: " }, function(name)
    if not name or vim.trim(name) == "" then return end
    vim.ui.input({ prompt = "Notebook: ", default = notebook }, function(path)
      if path then create(name, vim.trim(path)) end
    end)
  end)
end

local function change(note, args)
  local buf = vim.fn.bufnr(note.abs_path)
  if buf ~= -1 and vim.bo[buf].modified then
    warn("Save changes to " .. note.title .. " first.")
    return
  end
  local session = s
  rpc.run(args, function(err)
    if err or s ~= session then return end
    if args[1] == "delete" then
      if s.path == note.abs_path then
        s.path = nil
        if valid(s.editor) then api.nvim_win_set_buf(s.editor, api.nvim_create_buf(false, true)) end
      end
      if api.nvim_buf_is_valid(buf) and not vim.bo[buf].modified then api.nvim_buf_delete(buf, {}) end
    elseif api.nvim_buf_is_valid(buf) then
      vim.cmd("silent checktime " .. buf)
    end
    M.refresh()
  end)
end

function M.pin(note) change(note, { "pin", note.id, "--toggle" }) end

function M.status(note)
  local choices = {}
  for _, st in ipairs(view.statuses) do
    table.insert(choices, { st[3] .. "  " .. st[2], function()
      change(note, { "set-status", note.id, st[1] })
    end, st[4] })
  end
  menu("Status", choices)
end

function M.tags(note)
  vim.ui.input({ prompt = "Tags, comma separated: ", default = table.concat(note.tags, ",") }, function(input)
    if input then change(note, { "update", note.id, "--tags", input }) end
  end)
end

function M.options(note)
  menu("Note actions", {
    { "Open", function() M.edit(note) end },
    { note.pinned and "Unpin" or "Pin", function() M.pin(note) end },
    { "Set status", function() M.status(note) end },
    { "Edit tags", function() M.tags(note) end },
    { "Send to agent", function() M.edit(note) M.send() end },
    { "Move to trash", function()
      menu("Trash this note?", {
        { "Cancel", function() end },
        { "Move to trash", function() change(note, { "delete", note.id }) end, "DiagnosticError" },
      })
    end, "DiagnosticError" },
  })
end

local function with_agent(callback)
  local session, agent = s, options.agent
  local function start()
    if session ~= s then return end
    if vim.fn.executable(agent.cmd[1]) ~= 1 then
      warn("Cannot find " .. tostring(agent.cmd[1]) .. " on PATH")
      return
    end
    if agent.horizontal == nil then agent.horizontal = vim.o.columns < 145 end
    if not runner.open({ focus = false }) then return end
    s.agent_name = agent.name
    draw()
    if callback then callback() end
  end
  if agent.cmd and agent.cmd[1] then start() return end
  rpc.run({ "agents" }, function(err, agents)
    if err or session ~= s then return end
    if #agents == 0 then
      warn("No agent CLI detected. Set agent.cmd to an executable and its arguments.")
      return
    end
    local choices = {}
    for _, item in ipairs(agents) do
      table.insert(choices, { item.display_name, function()
        agent.name, agent.cmd = item.id, { item.path }
        start()
      end })
    end
    menu("Choose an agent", choices)
  end)
end

function M.agent(stop)
  if stop then
    if not s then return end
    runner.close(true)
    if s then s.agent_name = nil end
    draw()
    return
  end
  if not s or s.tab ~= api.nvim_get_current_tabpage() then M.open() end
  if not s then return end
  if runner.is_open() then runner.close(false) else with_agent() end
end

function M.send(instruction)
  local buf = editor_buf()
  local path = buf and api.nvim_buf_get_name(buf)
  if not path or path ~= s.path or vim.fn.filereadable(path) ~= 1 then
    warn("Open a note in Fountain before sending.")
    return
  end
  local session = s
  local function submit(text)
    if session ~= s or not text or vim.trim(text) == "" then return end
    with_agent(function()
      if editor_buf() ~= buf or api.nvim_buf_get_name(buf) ~= path then
        warn("The open note changed. Send again.")
        return
      end
      if vim.bo[buf].modified then
        api.nvim_buf_call(buf, function() vim.cmd("write") end)
      end
      local prompt = "Read the Markdown note at " .. vim.json.encode(path) .. ". " .. vim.trim(text)
      runner.send_line((prompt:gsub("%c", " ")))
    end)
  end
  if instruction and instruction ~= "" then submit(instruction)
  else vim.ui.input({ prompt = "Ask about " .. vim.fs.basename(path) .. ": " }, submit) end
end

local function hide_panels()
  for _, panel in ipairs({ s.left, s.mid }) do
    if valid(panel.win) then api.nvim_win_close(panel.win, true) end
  end
  s.left, s.mid = nil, nil
end

function M.zen()
  if not s then return end
  api.nvim_set_current_tabpage(s.tab)
  if s.left then hide_panels() else view.attach(s, M, options.panes) end
  if valid(s.editor) then api.nvim_set_current_win(s.editor) end
end

local function cleanup()
  if not s then return end
  api.nvim_del_augroup_by_id(s.group)
  if s.timer then s.timer:close() end
  if s.mouse then vim.o.mouse = s.mouse end
  s = nil
  runner.close(true)
end

function M.close()
  if not s then return end
  local tab = s.tab
  if valid(s.editor) or #api.nvim_tabpage_list_wins(tab) > 2 then hide_panels() end
  cleanup()
  if api.nvim_tabpage_is_valid(tab) and #api.nvim_list_tabpages() > 1 then
    vim.cmd("tabclose " .. api.nvim_tabpage_get_number(tab))
  end
end

local function watch()
  local session = s
  local function autocmd(events, callback)
    api.nvim_create_autocmd(events, { group = s.group, callback = callback })
  end
  autocmd("TabClosed", function()
    if not api.nvim_tabpage_is_valid(session.tab) then cleanup() end
  end)
  autocmd("TabLeave", function()
    if api.nvim_get_current_tabpage() == s.tab and s.mouse then vim.o.mouse = s.mouse end
  end)
  autocmd("TabEnter", function()
    if api.nvim_get_current_tabpage() == s.tab and s.mouse then vim.o.mouse = "a" end
  end)
  autocmd({ "BufWritePost", "FileChangedShellPost" }, function(ev)
    if vim.startswith(api.nvim_buf_get_name(ev.buf), options.notes_dir .. "/") then M.refresh() end
  end)
  autocmd("WinClosed", function(ev)
    if tonumber(ev.match) == session.editor then
      vim.schedule(function()
        if s == session and not valid(session.editor) then M.close() end
      end)
    end
  end)
  autocmd("WinResized", draw)
  autocmd("FocusGained", M.refresh)
  -- Observe the displayed file, without polling the entire vault every second.
  s.timer = vim.uv.new_timer()
  s.timer:start(1000, 1000, vim.schedule_wrap(function()
    if s ~= session then return end
    local buf = editor_buf()
    if buf and api.nvim_buf_get_name(buf) == s.path and not vim.bo[buf].modified then
      vim.cmd("silent checktime " .. buf)
    end
    if s.agent_name and not runner.is_running() then
      s.agent_name = nil
      draw()
    end
  end))
end

function M.open(workspace)
  if not setup_vault() then return end
  if s then
    api.nvim_set_current_tabpage(s.tab)
    if workspace and workspace ~= "" then
      s.workspace, s.filter, s.hits = workspace, library(), nil
    end
    M.refresh()
    return
  end
  api.nvim_set_hl(0, "FountainButton", { link = "Special", default = true })
  api.nvim_set_hl(0, "FountainSelected", { link = "Visual", default = true })
  vim.cmd("tabnew")
  s = {
    tab = api.nvim_get_current_tabpage(), editor = api.nvim_get_current_win(),
    workspace = workspace and workspace ~= "" and workspace or nil,
    notes = {}, filter = library(), collapsed = {}, version = 0,
    group = api.nvim_create_augroup("FountainWorkspace", { clear = true }),
  }
  if not vim.o.mouse:find("[na]") then s.mouse, vim.o.mouse = vim.o.mouse, "a" end
  view.attach(s, M, options.panes)
  watch()
  M.refresh()
end

function M.toggle(workspace)
  if s and api.nvim_get_current_tabpage() == s.tab and (not workspace or workspace == "") then
    M.close()
  else
    M.open(workspace)
  end
end

return M
