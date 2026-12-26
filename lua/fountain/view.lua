local api = vim.api
local Panel = require("fountain.panel")
local M = {}

M.statuses = {
  { "active", "Active", "●", "DiagnosticInfo" },
  { "on_hold", "On Hold", "Ⅱ", "DiagnosticWarn" },
  { "completed", "Completed", "✓", "DiagnosticOk" },
  { "dropped", "Dropped", "×", "DiagnosticError" },
  { "none", "No Status", "○", "Comment" },
}

local function button(label, action)
  return { " " .. label .. " ", "FountainButton", action }
end

local function sidebar(s, actions)
  local rows = {
    { { "  FOUNTAIN", "Title" } },
    { button("Agent", actions.agent), button("Send", actions.send), action = actions.agent },
    { { "  " .. (s.agent_name or "Choose agent"), "Comment" }, action = actions.agent },
    {},
  }
  local function entry(kind, value, label, count, icon, hl, fold)
    local function choose() actions.filter(kind, value, label) end
    local selected = s.filter.kind == kind and s.filter.value == value
    rows[#rows + 1] = {
      { " " .. icon .. " ", hl, fold },
      { label, selected and "Title" or "Normal" },
      { "  " .. count, "Comment" },
      action = choose, fold = fold, selected = selected,
    }
  end
  local tags, pinned = {}, 0
  for _, note in ipairs(s.notes) do
    if note.pinned then pinned = pinned + 1 end
    for _, tag in ipairs(note.tags) do tags[tag] = (tags[tag] or 0) + 1 end
  end
  entry("all", nil, "All Notes", #s.notes, "◆", "Title")
  entry("pinned", nil, "Pinned", pinned, "★", "Special")
  rows[#rows + 1] = {}
  rows[#rows + 1] = { { "  NOTEBOOKS", "Statement" } }
  local function branch(node, depth)
    local children = #node.children > 0
    local fold = children and function()
      s.collapsed[node.path] = not s.collapsed[node.path]
      M.draw(s, actions)
    end or nil
    local icon = children and (s.collapsed[node.path] and "▸" or "▾") or "·"
    entry("notebook", node.path, node.name, node.note_count, string.rep("  ", depth) .. icon, "Directory", fold)
    if not s.collapsed[node.path] then
      for _, child in ipairs(node.children) do branch(child, depth + 1) end
    end
  end
  if s.tree then
    if s.workspace then
      branch(s.tree, 0)
    else
      if s.tree.direct_count > 0 then entry("notebook", "", "Root", s.tree.direct_count, "·", "Directory") end
      for _, child in ipairs(s.tree.children) do branch(child, 0) end
    end
  end
  rows[#rows + 1] = {}
  rows[#rows + 1] = { { "  STATUS", "Statement" } }
  for _, st in ipairs(M.statuses) do
    local counts = s.tree and s.tree.status_counts or {}
    entry("status", st[1], st[2], counts[st[1]] or 0, st[3], st[4])
  end
  if next(tags) then
    rows[#rows + 1] = {}
    rows[#rows + 1] = { { "  TAGS", "Statement" } }
    for _, tag in ipairs(vim.fn.sort(vim.tbl_keys(tags))) do
      entry("tag", tag, tag, tags[tag], "#", "Identifier")
    end
  end
  return rows
end

local function matches(note, f)
  if f.kind == "pinned" then return note.pinned end
  if f.kind == "status" then return note.status == f.value end
  if f.kind == "tag" then return vim.tbl_contains(note.tags, f.value) end
  if f.kind == "notebook" then
    return note.notebook == f.value or (f.value ~= "" and vim.startswith(note.notebook, f.value .. "/"))
  end
  return true
end

local function cards(s, actions)
  local notes = vim.tbl_filter(function(n) return matches(n, s.filter) end, s.hits or s.notes)
  local rows = {
    { button("Search", actions.search), button("+ New", actions.new_note), button("Sync", actions.refresh),
      action = actions.search },
    { { " " .. s.filter.label, "Title" }, { "  " .. #notes, "Comment" } },
    {},
  }
  for _, note in ipairs(notes) do
    local function open() actions.edit(note) end
    local function more() actions.options(note) end
    local selected = s.path == note.abs_path
    local status = M.statuses[5]
    for _, st in ipairs(M.statuses) do
      if note.status == st[1] then status = st end
    end
    local title = {
      { note.pinned and " ★ " or " ☆ ", "Special", function() actions.pin(note) end },
      { note.title, selected and "Title" or "Normal" },
      action = open, note = note, selected = selected,
    }
    rows[#rows + 1] = title
    local meta = {
      { " " .. status[3] .. " " .. status[2], status[4], function() actions.status(note) end },
      { "  ⋯  ", "FountainButton", more },
      action = open, note = note, selected = selected,
    }
    if note.tasks_total > 0 then
      table.insert(meta, { ("[%d/%d] "):format(note.tasks_done, note.tasks_total), "Number" })
    end
    table.insert(meta, { note.notebook ~= "" and note.notebook or "Root", "Comment" })
    rows[#rows + 1] = meta
    local detail = { { "   " .. note.updated_at:sub(1, 10), "Comment" }, action = open, note = note, selected = selected }
    for _, tag in ipairs(note.tags) do
      table.insert(detail, { "  #" .. tag, "Identifier", function() actions.filter("tag", tag, tag) end })
    end
    rows[#rows + 1] = detail
    rows[#rows + 1] = {}
  end
  if #notes == 0 then
    rows[#rows + 1] = { { s.tree and "  No matching notes" or "  Loading…", "Comment" } }
  end
  return rows
end

function M.draw(s, actions)
  if not s.left then return end
  s.left:draw(sidebar(s, actions))
  s.mid:draw(cards(s, actions))
end

function M.attach(s, actions, options)
  local function panel(name, width)
    api.nvim_set_current_win(s.editor)
    vim.cmd("aboveleft vsplit")
    local win = api.nvim_get_current_win()
    local panel = Panel.new(win, name)
    api.nvim_win_set_width(win, width)
    panel:map("q", actions.close)
    panel:map("/", actions.search)
    panel:map("n", actions.new_note)
    panel:map("r", actions.refresh)
    panel:map("a", actions.agent)
    panel:map("S", actions.send)
    panel:map("z", actions.zen)
    return panel
  end
  local cols = vim.o.columns
  s.left = panel("Library", math.min(options.notebooks_width, math.max(14, math.floor(cols * 0.24))))
  s.mid = panel("Notes", math.min(options.notes_width, math.max(20, math.floor(cols * 0.34))))
  s.left:map("<Tab>", function()
    local row = s.left.rows[api.nvim_win_get_cursor(s.left.win)[1]]
    if row and row.fold then row.fold() end
  end)
  for key, action in pairs({ p = actions.pin, s = actions.status, t = actions.tags, m = actions.options }) do
    s.mid:map(key, function()
      local row = s.mid.rows[api.nvim_win_get_cursor(s.mid.win)[1]]
      if row and row.note then action(row.note) end
    end)
  end
  M.draw(s, actions)
end

return M
