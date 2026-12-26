local config = require("pen.config")
local rpc = require("pen.rpc")

local M = {}

local NS_LEFT = vim.api.nvim_create_namespace("pen_ui_left")
local NS_MID = vim.api.nvim_create_namespace("pen_ui_mid")
local AUGROUP = vim.api.nvim_create_augroup("PenSyncAutocmds", { clear = true })
local LIVE_TIMER = nil
local LAST_WATCH_SIG = nil

local S = {
  tabpage = nil,
  win_left = nil,
  win_mid = nil,
  win_right = nil,
  buf_left = nil,
  buf_mid = nil,
  workspace = nil,
  filter = { mode = "all", value = nil, label = "All Notes" },
  collapsed = {},
  left_rows = {},
  mid_notes = {},
  mid_line_to_idx = {},
  active_note_path = nil,
  zen = false,
  last_tree = nil,
}

local function ensure_highlights()
  local links = {
    PenHeader = "Title",
    PenSection = "Statement",
    PenMuted = "Comment",
    PenActiveFilter = "Visual",
    PenStatusActive = "DiagnosticInfo",
    PenStatusOnHold = "DiagnosticWarn",
    PenStatusCompleted = "DiagnosticOk",
    PenStatusDropped = "DiagnosticError",
    PenStatusNone = "Comment",
    PenPinned = "Special",
    PenTaskCount = "Number",
    PenTag = "Identifier",
  }
  for group, target in pairs(links) do
    vim.api.nvim_set_hl(0, group, { link = target, default = true })
  end
end

local function status_hl(status)
  local map = {
    active = "PenStatusActive",
    on_hold = "PenStatusOnHold",
    completed = "PenStatusCompleted",
    dropped = "PenStatusDropped",
    none = "PenStatusNone",
  }
  return map[status] or "PenStatusNone"
end

local function status_icon(status)
  local icons = config.icons()
  return icons[status] or icons.none
end

local function is_valid_win(win)
  return win ~= nil and vim.api.nvim_win_is_valid(win)
end

local function is_valid_buf(buf)
  return buf ~= nil and vim.api.nvim_buf_is_valid(buf)
end

function M.is_open()
  return S.tabpage ~= nil and vim.api.nvim_tabpage_is_valid(S.tabpage)
end

function M.current_workspace()
  return S.workspace
end

function M.current_notebook_context()
  if S.filter.mode == "notebook" and S.filter.value and S.filter.value ~= "" then
    return S.filter.value
  end
  if S.workspace and S.workspace ~= "" then
    return S.workspace
  end
  return nil
end

local function configure_sidebar_window(win, width, title)
  vim.wo[win].number = false
  vim.wo[win].relativenumber = false
  vim.wo[win].signcolumn = "no"
  vim.wo[win].foldcolumn = "0"
  vim.wo[win].wrap = false
  vim.wo[win].cursorline = true
  vim.wo[win].winfixwidth = true
  vim.wo[win].list = false
  vim.wo[win].spell = false
  vim.wo[win].statusline = " " .. title
  vim.api.nvim_win_set_width(win, width)
end

local function create_scratch_buf(name)
  local existing = vim.fn.bufnr("^" .. vim.fn.escape(name, "\\^$.*~[]") .. "$")
  local buf
  if existing ~= -1 and vim.api.nvim_buf_is_valid(existing) then
    buf = existing
  else
    buf = vim.api.nvim_create_buf(false, true)
    pcall(vim.api.nvim_buf_set_name, buf, name)
  end
  vim.bo[buf].buftype = "nofile"
  vim.bo[buf].bufhidden = "hide"
  vim.bo[buf].swapfile = false
  vim.bo[buf].buflisted = false
  vim.bo[buf].modifiable = false
  vim.bo[buf].filetype = "pen-panel"
  return buf
end

local function render_left_pane()
  if not is_valid_buf(S.buf_left) then
    return
  end

  local icons = config.icons()
  local tree = S.last_tree
  local lines = {}
  local highlights = {}
  S.left_rows = {}

  local header = S.workspace and (" PEN [" .. S.workspace .. "]") or " PENDROP"
  table.insert(lines, header)
  table.insert(highlights, { #lines - 1, 0, #header, "PenHeader" })

  table.insert(lines, string.rep("─", math.max(10, config.options.panes.notebooks_width - 2)))
  table.insert(highlights, { #lines - 1, 0, #lines[#lines], "PenMuted" })

  local total = tree and tree.note_count or 0
  local sc = (tree and tree.status_counts) or {}

  local function add_entry(row_meta, text, icon_start, icon_len, icon_hl, count_start, count_len)
    table.insert(lines, text)
    local lnum = #lines
    S.left_rows[lnum] = row_meta
    local active = (S.filter.mode == row_meta.kind and S.filter.value == row_meta.value)
    if active then
      table.insert(highlights, { lnum - 1, 0, #text, "PenActiveFilter" })
    end
    if icon_len > 0 and icon_hl then
      table.insert(highlights, { lnum - 1, icon_start, icon_start + icon_len, icon_hl })
    end
    if count_len > 0 then
      table.insert(highlights, { lnum - 1, count_start, count_start + count_len, "PenMuted" })
    end
  end

  do
    local prefix = " " .. icons.all .. " "
    local count_str = string.format(" (%d)", total)
    local text = prefix .. "All Notes" .. count_str
    add_entry(
      { kind = "all", value = nil, label = "All Notes" },
      text,
      1,
      #icons.all,
      "PenHeader",
      #text - #count_str,
      #count_str
    )
  end

  table.insert(lines, "")
  table.insert(lines, " STATUSES")
  table.insert(highlights, { #lines - 1, 0, #lines[#lines], "PenSection" })

  local statuses = {
    { key = "active", label = "Active", count = sc.active or 0 },
    { key = "on_hold", label = "On Hold", count = sc.on_hold or 0 },
    { key = "completed", label = "Completed", count = sc.completed or 0 },
    { key = "dropped", label = "Dropped", count = sc.dropped or 0 },
  }
  for _, st in ipairs(statuses) do
    local ic = status_icon(st.key)
    local count_str = string.format(" (%d)", st.count)
    local text = " " .. ic .. " " .. st.label .. count_str
    add_entry(
      { kind = "status", value = st.key, label = "Status: " .. st.label },
      text,
      1,
      #ic,
      status_hl(st.key),
      #text - #count_str,
      #count_str
    )
  end

  table.insert(lines, "")
  table.insert(lines, " NOTEBOOKS")
  table.insert(highlights, { #lines - 1, 0, #lines[#lines], "PenSection" })

  local function walk_node(node, depth)
    local has_children = node.children and #node.children > 0
    local collapsed = S.collapsed[node.path] == true
    local arrow = has_children and (collapsed and icons.folder_closed or icons.folder_open)
      or icons.folder_leaf
    local indent = string.rep("  ", depth)
    local name = (node.path == "" and "Root") or node.name
    local count_str = string.format(" (%d)", node.note_count or 0)
    local prefix = " " .. indent .. arrow .. " "
    local text = prefix .. name .. count_str
    add_entry(
      {
        kind = "notebook",
        value = node.path,
        label = "Notebook: " .. (node.path == "" and "Root" or node.path),
        has_children = has_children,
      },
      text,
      1 + #indent,
      #arrow,
      "PenPinned",
      #text - #count_str,
      #count_str
    )

    if has_children and not collapsed then
      for _, child in ipairs(node.children) do
        walk_node(child, depth + 1)
      end
    end
  end

  if tree then
    if S.workspace and S.workspace ~= "" then
      walk_node(tree, 0)
    else
      if (tree.direct_count or 0) > 0 then
        local count_str = string.format(" (%d)", tree.direct_count)
        local text = " " .. icons.folder_leaf .. " (root)" .. count_str
        add_entry(
          { kind = "notebook", value = "", label = "Notebook: (root)", has_children = false },
          text,
          1,
          #icons.folder_leaf,
          "PenMuted",
          #text - #count_str,
          #count_str
        )
      end
      for _, child in ipairs(tree.children or {}) do
        walk_node(child, 0)
      end
    end
  end

  vim.bo[S.buf_left].modifiable = true
  vim.api.nvim_buf_set_lines(S.buf_left, 0, -1, false, lines)
  vim.bo[S.buf_left].modifiable = false

  vim.api.nvim_buf_clear_namespace(S.buf_left, NS_LEFT, 0, -1)
  for _, hl in ipairs(highlights) do
    pcall(vim.api.nvim_buf_add_highlight, S.buf_left, NS_LEFT, hl[4], hl[1], hl[2], hl[3])
  end
end

local function render_mid_pane()
  if not is_valid_buf(S.buf_mid) then
    return
  end

  local icons = config.icons()
  local notes = S.mid_notes or {}
  local lines = {}
  local highlights = {}
  local extmarks = {}
  S.mid_line_to_idx = {}

  local header = string.format(" %s (%d)", S.filter.label or "Notes", #notes)
  table.insert(lines, header)
  table.insert(highlights, { 0, 0, #header, "PenHeader" })

  local sep = string.rep("─", math.max(12, config.options.panes.notes_width - 2))
  table.insert(lines, sep)
  table.insert(highlights, { 1, 0, #sep, "PenMuted" })

  if #notes == 0 then
    table.insert(lines, "")
    table.insert(lines, "  No notes match this filter.")
    table.insert(highlights, { #lines - 1, 0, #lines[#lines], "PenMuted" })
  end

  for idx, note in ipairs(notes) do
    local pin_prefix = note.pinned and (icons.pinned .. " ") or ""
    local st_icon = status_icon(note.status)
    local lead = " " .. pin_prefix .. st_icon .. " "
    local task_badge = ""
    if (note.tasks_total or 0) > 0 then
      task_badge = string.format(" [%d/%d]", note.tasks_done or 0, note.tasks_total or 0)
    end

    local max_title_cols = math.max(12, config.options.panes.notes_width - 8 - #task_badge)
    local title = note.title or note.path
    if vim.fn.strdisplaywidth(title) > max_title_cols then
      title = vim.fn.strcharpart(title, 0, math.max(4, max_title_cols - 1)) .. "…"
    end

    local line1 = lead .. title
    table.insert(lines, line1)
    local lnum1 = #lines
    S.mid_line_to_idx[lnum1] = idx

    if note.pinned then
      table.insert(highlights, { lnum1 - 1, 1, 1 + #icons.pinned, "PenPinned" })
    end
    local st_col = 1 + #pin_prefix
    table.insert(highlights, { lnum1 - 1, st_col, st_col + #st_icon, status_hl(note.status) })
    if S.active_note_path and note.abs_path == S.active_note_path then
      table.insert(highlights, { lnum1 - 1, #lead, #line1, "PenHeader" })
    end
    if task_badge ~= "" then
      table.insert(extmarks, {
        line = lnum1 - 1,
        virt_text = { { task_badge, "PenTaskCount" } },
      })
    end

    local nb_label = (note.notebook and note.notebook ~= "") and note.notebook or "root"
    local line2 = "   " .. nb_label
    table.insert(lines, line2)
    local lnum2 = #lines
    S.mid_line_to_idx[lnum2] = idx
    table.insert(highlights, { lnum2 - 1, 0, #line2, "PenMuted" })

    if note.tags and #note.tags > 0 then
      local virt = {}
      for _, tag in ipairs(note.tags) do
        table.insert(virt, { " #" .. tag, "PenTag" })
      end
      table.insert(extmarks, {
        line = lnum2 - 1,
        virt_text = virt,
      })
    end
  end

  vim.bo[S.buf_mid].modifiable = true
  vim.api.nvim_buf_set_lines(S.buf_mid, 0, -1, false, lines)
  vim.bo[S.buf_mid].modifiable = false

  vim.api.nvim_buf_clear_namespace(S.buf_mid, NS_MID, 0, -1)
  for _, hl in ipairs(highlights) do
    pcall(vim.api.nvim_buf_add_highlight, S.buf_mid, NS_MID, hl[4], hl[1], hl[2], hl[3])
  end
  for _, em in ipairs(extmarks) do
    pcall(vim.api.nvim_buf_set_extmark, S.buf_mid, NS_MID, em.line, 0, {
      virt_text = em.virt_text,
      virt_text_pos = "eol",
    })
  end
end

--- Open an absolute file path inside the Pen Right Pane (or current window if Pen isn't open).
---@param abs_path string
---@param focus_editor boolean|nil
function M.open_note_file(abs_path, focus_editor)
  if not abs_path or abs_path == "" then
    return
  end
  S.active_note_path = abs_path
  if M.is_open() and is_valid_win(S.win_right) then
    vim.api.nvim_set_current_tabpage(S.tabpage)
    vim.api.nvim_set_current_win(S.win_right)
    vim.cmd("edit " .. vim.fn.fnameescape(abs_path))
    if focus_editor == false and is_valid_win(S.win_mid) then
      vim.api.nvim_set_current_win(S.win_mid)
    end
  else
    vim.cmd("edit " .. vim.fn.fnameescape(abs_path))
  end
  render_mid_pane()
end

local function load_middle_notes(cb)
  local filter = { workspace = S.workspace }
  if S.filter.mode == "status" then
    filter.status = S.filter.value
  elseif S.filter.mode == "notebook" then
    filter.notebook = S.filter.value
    filter.recursive = false
  elseif S.filter.mode == "search" then
    rpc.search(S.filter.value, { workspace = S.workspace, limit = 100 }, function(err, hits)
      if not err and type(hits) == "table" then
        S.mid_notes = hits
        render_mid_pane()
      end
      if cb then
        cb(err)
      end
    end)
    return
  end

  rpc.list(filter, function(err, notes)
    if not err and type(notes) == "table" then
      S.mid_notes = notes
      render_mid_pane()
      if is_valid_win(S.win_right) and not S.active_note_path and #notes > 0 then
        local rbuf = vim.api.nvim_win_get_buf(S.win_right)
        local rname = vim.api.nvim_buf_get_name(rbuf)
        if rname == "" and not vim.bo[rbuf].modified and notes[1].abs_path then
          local prev_win = vim.api.nvim_get_current_win()
          vim.api.nvim_set_current_win(S.win_right)
          vim.cmd("edit " .. vim.fn.fnameescape(notes[1].abs_path))
          S.active_note_path = notes[1].abs_path
          if is_valid_win(prev_win) then
            vim.api.nvim_set_current_win(prev_win)
          end
          render_mid_pane()
        end
      end
    end
    if cb then
      cb(err)
    end
  end)
end

function M.refresh(cb)
  if not M.is_open() then
    if cb then
      cb()
    end
    return
  end
  rpc.notebooks(S.workspace, function(err, tree)
    if not err and type(tree) == "table" then
      S.last_tree = tree
      render_left_pane()
    end
    load_middle_notes(cb)
  end)
end

local function selected_mid_note()
  if not is_valid_win(S.win_mid) then
    return nil
  end
  local row = vim.api.nvim_win_get_cursor(S.win_mid)[1]
  local idx = S.mid_line_to_idx[row]
  return idx and S.mid_notes[idx] or nil
end

function M.active_note_path()
  if S.active_note_path and S.active_note_path ~= "" then
    return S.active_note_path
  end
  local selected = nil
  if is_valid_win(S.win_mid) then
    local row = vim.api.nvim_win_get_cursor(S.win_mid)[1]
    local idx = S.mid_line_to_idx[row]
    selected = idx and S.mid_notes[idx] or nil
  end
  return selected and selected.abs_path or nil
end

function M.close()
  if not M.is_open() then
    return
  end
  local ok_agent, agent = pcall(require, "pen.agent")
  local tab_nr = vim.api.nvim_tabpage_get_number(S.tabpage)
  if #vim.api.nvim_list_tabpages() > 1 then
    if ok_agent then
      agent.close(true)
    end
    vim.cmd("tabclose " .. tab_nr)
  else
    if ok_agent then
      agent.close(true)
    end
    if is_valid_win(S.win_left) then
      pcall(vim.api.nvim_win_close, S.win_left, true)
    end
    if is_valid_win(S.win_mid) then
      pcall(vim.api.nvim_win_close, S.win_mid, true)
    end
  end
  if LIVE_TIMER then
    LIVE_TIMER:stop()
    LIVE_TIMER:close()
    LIVE_TIMER = nil
  end
  S.tabpage = nil
  S.win_left = nil
  S.win_mid = nil
  S.win_right = nil
  S.zen = false
end

local function attach_left_keymaps()
  local buf = S.buf_left
  local map = function(lhs, rhs, desc)
    vim.keymap.set("n", lhs, rhs, { buffer = buf, silent = true, nowait = true, desc = desc })
  end

  map("<CR>", function()
    local row = S.left_rows[vim.api.nvim_win_get_cursor(0)[1]]
    if not row then
      return
    end
    S.filter = { mode = row.kind, value = row.value, label = row.label }
    render_left_pane()
    load_middle_notes()
  end, "Select filter or notebook")

  local toggle_fold = function()
    local row = S.left_rows[vim.api.nvim_win_get_cursor(0)[1]]
    if not row or row.kind ~= "notebook" or not row.has_children then
      return
    end
    S.collapsed[row.value] = not S.collapsed[row.value]
    render_left_pane()
  end
  map("<Tab>", toggle_fold, "Toggle notebook fold")
  map("za", toggle_fold, "Toggle notebook fold")

  map("n", function()
    local row = S.left_rows[vim.api.nvim_win_get_cursor(0)[1]]
    local nb = (row and row.kind == "notebook" and row.value) or M.current_notebook_context()
    M.create_note_prompt(nil, nb)
  end, "New note in notebook")

  map("W", function()
    M.select_workspace()
  end, "Switch workspace lock")

  map("r", function()
    rpc.sync(false, function()
      M.refresh()
    end)
  end, "Sync and refresh")

  map("<C-l>", function()
    if is_valid_win(S.win_mid) then
      vim.api.nvim_set_current_win(S.win_mid)
    end
  end, "Focus note list")

  map("q", M.close, "Close Pen workspace")
end

local function attach_mid_keymaps()
  local buf = S.buf_mid
  local map = function(lhs, rhs, desc)
    vim.keymap.set("n", lhs, rhs, { buffer = buf, silent = true, nowait = true, desc = desc })
  end

  map("<CR>", function()
    local note = selected_mid_note()
    if note and note.abs_path then
      M.open_note_file(note.abs_path, true)
    end
  end, "Open note in editor")

  map("P", function()
    config.options.preview_on_move = not config.options.preview_on_move
    vim.notify("pendrop preview_on_move: " .. (config.options.preview_on_move and "ON" or "OFF"))
  end, "Toggle live preview on move")

  map("s", function()
    local note = selected_mid_note()
    if not note then
      return
    end
    vim.ui.select({ "active", "on_hold", "completed", "dropped", "none" }, {
      prompt = "Status for " .. note.title .. ":",
    }, function(choice)
      if choice then
        rpc.set_status(note.id, choice, function(err)
          if not err then
            M.refresh()
          end
        end)
      end
    end)
  end, "Set note status")

  map("p", function()
    local note = selected_mid_note()
    if not note then
      return
    end
    rpc.pin(note.id, "toggle", function(err)
      if not err then
        M.refresh()
      end
    end)
  end, "Toggle pin")

  map("n", function()
    M.create_note_prompt(nil, M.current_notebook_context())
  end, "New note")

  map("d", function()
    local note = selected_mid_note()
    if not note then
      return
    end
    vim.ui.select({ "Move to .trash/", "Cancel" }, {
      prompt = "Trash '" .. note.title .. "'?",
    }, function(choice)
      if choice == "Move to .trash/" then
        rpc.delete(note.id, false, function(err)
          if not err then
            if S.active_note_path == note.abs_path then
              S.active_note_path = nil
            end
            M.refresh()
          end
        end)
      end
    end)
  end, "Move note to .trash/")

  map("/", function()
    vim.ui.input({ prompt = "Filter notes (FTS5): " }, function(query)
      if query and vim.trim(query) ~= "" then
        S.filter = { mode = "search", value = vim.trim(query), label = "Search: " .. vim.trim(query) }
        render_left_pane()
        load_middle_notes()
      end
    end)
  end, "Search notes in list")

  map("r", function()
    rpc.sync(false, function()
      M.refresh()
    end)
  end, "Sync and refresh")

  map("<C-h>", function()
    if is_valid_win(S.win_left) then
      vim.api.nvim_set_current_win(S.win_left)
    end
  end, "Focus notebooks pane")

  map("<C-l>", function()
    if is_valid_win(S.win_right) then
      vim.api.nvim_set_current_win(S.win_right)
    end
  end, "Focus editor pane")

  map("q", M.close, "Close Pen workspace")

  vim.api.nvim_create_autocmd("CursorMoved", {
    group = AUGROUP,
    buffer = buf,
    callback = function()
      if not config.options.preview_on_move then
        return
      end
      local note = selected_mid_note()
      if note and note.abs_path and note.abs_path ~= S.active_note_path then
        M.open_note_file(note.abs_path, false)
      end
    end,
  })
end

local function create_sidebar_panes_around_right()
  if not is_valid_win(S.win_right) then
    return
  end
  if not is_valid_buf(S.buf_left) then
    S.buf_left = create_scratch_buf("pen://notebooks")
    attach_left_keymaps()
  end
  if not is_valid_buf(S.buf_mid) then
    S.buf_mid = create_scratch_buf("pen://notes")
    attach_mid_keymaps()
  end

  vim.api.nvim_set_current_win(S.win_right)
  vim.cmd("topleft vsplit")
  S.win_left = vim.api.nvim_get_current_win()
  vim.api.nvim_win_set_buf(S.win_left, S.buf_left)
  configure_sidebar_window(S.win_left, config.options.panes.notebooks_width, "Notebooks")

  vim.api.nvim_set_current_win(S.win_right)
  vim.cmd("aboveleft vsplit")
  S.win_mid = vim.api.nvim_get_current_win()
  vim.api.nvim_win_set_buf(S.win_mid, S.buf_mid)
  configure_sidebar_window(S.win_mid, config.options.panes.notes_width, "Notes")

  vim.api.nvim_set_current_win(S.win_mid)
end

--- Open or focus the 3-pane `:Pen` workspace in a dedicated tabpage.
---@param opts table|nil { workspace?: string|nil, sync_refresh?: boolean }
function M.open(opts)
  opts = opts or {}
  ensure_highlights()

  if opts.workspace ~= nil then
    if opts.workspace == "" then
      S.workspace = nil
      S.filter = { mode = "all", value = nil, label = "All Notes" }
    else
      S.workspace = opts.workspace
      S.filter = {
        mode = "all",
        value = nil,
        label = "Workspace: " .. opts.workspace,
      }
    end
  end

  if M.is_open() then
    vim.api.nvim_set_current_tabpage(S.tabpage)
    if S.zen then
      S.zen = false
      create_sidebar_panes_around_right()
    elseif not is_valid_win(S.win_left) or not is_valid_win(S.win_mid) then
      if not is_valid_win(S.win_right) then
        S.win_right = vim.api.nvim_get_current_win()
      end
      if is_valid_win(S.win_left) then
        pcall(vim.api.nvim_win_close, S.win_left, true)
      end
      if is_valid_win(S.win_mid) then
        pcall(vim.api.nvim_win_close, S.win_mid, true)
      end
      create_sidebar_panes_around_right()
    end
  else
    vim.cmd("tabnew")
    S.tabpage = vim.api.nvim_get_current_tabpage()
    S.win_right = vim.api.nvim_get_current_win()
    S.zen = false
    create_sidebar_panes_around_right()
  end

  M.refresh()
end

--- Toggle between open Pen workspace and closing it.
function M.toggle()
  if M.is_open() and vim.api.nvim_get_current_tabpage() == S.tabpage then
    M.close()
  else
    M.open()
  end
end

--- Toggle Distraction-Free Mode (`<leader>pz` / `:PenZen`).
function M.toggle_zen()
  if not M.is_open() then
    vim.notify("Open :Pen workspace first to toggle distraction-free mode", vim.log.levels.INFO)
    return
  end

  vim.api.nvim_set_current_tabpage(S.tabpage)
  if not S.zen then
    if is_valid_win(S.win_left) then
      pcall(vim.api.nvim_win_close, S.win_left, true)
    end
    if is_valid_win(S.win_mid) then
      pcall(vim.api.nvim_win_close, S.win_mid, true)
    end
    S.win_left = nil
    S.win_mid = nil
    S.zen = true
    if is_valid_win(S.win_right) then
      vim.api.nvim_set_current_win(S.win_right)
    end
  else
    S.zen = false
    if not is_valid_win(S.win_right) then
      S.win_right = vim.api.nvim_get_current_win()
    end
    create_sidebar_panes_around_right()
    render_left_pane()
    render_mid_pane()
    if is_valid_win(S.win_right) then
      vim.api.nvim_set_current_win(S.win_right)
    end
  end
end

function M.is_zen()
  return S.zen
end

function M.panes_state()
  return {
    open = M.is_open(),
    zen = S.zen,
    workspace = S.workspace,
    tabpage = S.tabpage,
    win_left = is_valid_win(S.win_left),
    win_mid = is_valid_win(S.win_mid),
    win_right = is_valid_win(S.win_right),
  }
end

--- Open `:PenWorkspace` picker or lock immediately to `notebook`.
function M.select_workspace(notebook)
  if notebook ~= nil then
    M.open({ workspace = notebook })
    return
  end

  rpc.notebooks(nil, function(err, tree)
    if err or type(tree) ~= "table" then
      return
    end
    local items = { { label = "All Notes (Clear Workspace)", path = "" } }
    local function flatten(node)
      for _, child in ipairs(node.children or {}) do
        table.insert(items, {
          label = string.format("%s (%d)", child.path, child.note_count or 0),
          path = child.path,
        })
        flatten(child)
      end
    end
    flatten(tree)

    vim.ui.select(items, {
      prompt = "Lock Pen to Workspace:",
      format_item = function(item)
        return item.label
      end,
    }, function(choice)
      if choice then
        M.open({ workspace = choice.path })
      end
    end)
  end)
end

--- Create a new note and open it.
---@param title string|nil
---@param notebook string|nil
---@param cb fun(err: string|nil, created: table|nil)|nil
function M.create_note_prompt(title, notebook, cb)
  local function create_with_title(final_title, final_notebook)
    local body = "# " .. final_title .. "\n\n"
    rpc.new_note({
      title = final_title,
      notebook = final_notebook,
      status = "active",
      body = body,
    }, function(err, created)
      if not err and created and created.abs_path then
        M.open_note_file(created.abs_path, true)
        if M.is_open() then
          M.refresh()
        end
      end
      if cb then
        cb(err, created)
      end
    end)
  end

  if title and vim.trim(title) ~= "" then
    create_with_title(vim.trim(title), notebook or M.current_notebook_context())
    return
  end

  vim.ui.input({ prompt = "New note title: " }, function(input_title)
    if not input_title or vim.trim(input_title) == "" then
      return
    end
    local default_nb = notebook or M.current_notebook_context() or ""
    vim.ui.input({ prompt = "Notebook (optional): ", default = default_nb }, function(input_nb)
      if input_nb == nil then
        return
      end
      local clean_nb = vim.trim(input_nb)
      create_with_title(vim.trim(input_title), clean_nb ~= "" and clean_nb or nil)
    end)
  end)
end

local function is_inside_notes_dir(file_path)
  local notes_dir = config.resolved_notes_dir()
  local real_root = vim.uv.fs_realpath(notes_dir) or notes_dir
  local abs_file = vim.fn.fnamemodify(file_path, ":p")
  local real_file = vim.uv.fs_realpath(abs_file) or abs_file
  return real_file:sub(1, #real_root + 1) == real_root .. "/"
end

local function watch_signature()
  local parts = {}
  local notes_dir = config.resolved_notes_dir()
  local st_dir = vim.uv.fs_stat(notes_dir)
  if st_dir and st_dir.mtime then
    table.insert(parts, tostring(st_dir.mtime.sec) .. ":" .. tostring(st_dir.mtime.nsec))
  end
  if vim.fn.isdirectory(notes_dir) == 1 then
    for name, kind in vim.fs.dir(notes_dir, { depth = 8 }) do
      if not name:match("^%.") and not name:match("/%.") then
        if kind == "directory" or (kind == "file" and name:match("%.md$")) then
          local st = vim.uv.fs_stat(notes_dir .. "/" .. name)
          if st and st.mtime then
            table.insert(parts, name .. "=" .. tostring(st.mtime.sec) .. ":" .. tostring(st.mtime.nsec) .. ":" .. tostring(st.size))
          end
        end
      end
    end
  end
  if config.options.db_path and config.options.db_path ~= "" then
    local db = vim.fn.expand(config.options.db_path)
    for _, p in ipairs({ db, db .. "-wal" }) do
      local st = vim.uv.fs_stat(p)
      if st and st.mtime then
        table.insert(parts, tostring(st.mtime.sec) .. ":" .. tostring(st.mtime.nsec) .. ":" .. tostring(st.size))
      end
    end
  end
  return table.concat(parts, "|")
end

local function poll_external_note_updates()
  local notes_dir = config.resolved_notes_dir()
  local real_root = vim.uv.fs_realpath(notes_dir) or notes_dir
  for _, buf in ipairs(vim.api.nvim_list_bufs()) do
    if vim.api.nvim_buf_is_loaded(buf) and not vim.bo[buf].modified then
      local name = vim.api.nvim_buf_get_name(buf)
      if name ~= "" then
        local real_file = vim.uv.fs_realpath(name) or name
        if real_file:sub(1, #real_root + 1) == real_root .. "/" then
          pcall(vim.cmd, "silent! checktime " .. buf)
        end
      end
    end
  end

  if M.is_open() then
    local sig = watch_signature()
    if sig ~= "" and sig ~= LAST_WATCH_SIG then
      LAST_WATCH_SIG = sig
      M.refresh()
    end
  end
end

function M.ensure_live_timer()
  if LIVE_TIMER then
    return
  end
  LAST_WATCH_SIG = watch_signature()
  LIVE_TIMER = vim.uv.new_timer()
  if LIVE_TIMER then
    LIVE_TIMER:start(
      1000,
      1000,
      vim.schedule_wrap(function()
        local ok_agent, agent = pcall(require, "pen.agent")
        if M.is_open() or (ok_agent and agent.is_running()) then
          poll_external_note_updates()
        end
      end)
    )
  end
end

--- Configure BufWritePost auto-sync and FocusGained reload for files inside notes_dir.
function M.setup_autocmds()
  vim.api.nvim_clear_autocmds({ group = AUGROUP })

  vim.api.nvim_create_autocmd("BufWritePost", {
    group = AUGROUP,
    pattern = "*.md",
    callback = function(ev)
      if is_inside_notes_dir(ev.file) then
        rpc.sync(false, function(err)
          if not err and M.is_open() then
            M.refresh()
          end
        end)
        local ok_agent, agent = pcall(require, "pen.agent")
        if ok_agent and config.options.agent and config.options.agent.enabled then
          agent.on_user_save(ev.file)
        end
      end
    end,
  })

  vim.api.nvim_create_autocmd("FileChangedShellPost", {
    group = AUGROUP,
    pattern = "*.md",
    callback = function(ev)
      if is_inside_notes_dir(ev.file) then
        local ok_agent, agent = pcall(require, "pen.agent")
        if ok_agent and agent.is_running() then
          agent.snapshot_external(ev.file, function()
            if M.is_open() then
              M.refresh()
            end
          end)
        else
          rpc.sync(false, function(err)
            if not err and M.is_open() then
              M.refresh()
            end
          end)
        end
      end
    end,
  })

  vim.api.nvim_create_autocmd({ "BufReadPost", "BufEnter" }, {
    group = AUGROUP,
    pattern = "*.md",
    callback = function(ev)
      if is_inside_notes_dir(ev.file) then
        vim.bo[ev.buf].autoread = true
        pcall(vim.cmd, "silent! checktime " .. ev.buf)
      end
    end,
  })

  vim.api.nvim_create_autocmd("FocusGained", {
    group = AUGROUP,
    pattern = "*.md",
    callback = function(ev)
      if is_inside_notes_dir(ev.file) then
        pcall(vim.cmd, "silent! checktime " .. ev.buf)
      end
    end,
  })
end

return M
