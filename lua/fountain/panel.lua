-- Render text and its click targets together. Highlights use byte offsets,
-- whereas the mouse and the available width use terminal display cells.
local api = vim.api
local ns = api.nvim_create_namespace("fountain.panels")
local Panel = {}
Panel.__index = Panel

local function clip(text, width)
  if vim.fn.strdisplaywidth(text) <= width then return text end
  if width <= 1 then return "…" end
  local lo, hi = 0, vim.fn.strchars(text)
  while lo < hi do
    local mid = math.ceil((lo + hi) / 2)
    if vim.fn.strdisplaywidth(vim.fn.strcharpart(text, 0, mid)) < width then
      lo = mid
    else
      hi = mid - 1
    end
  end
  return vim.fn.strcharpart(text, 0, lo) .. "…"
end

function Panel.new(win, name)
  local buf = api.nvim_create_buf(false, true)
  local self = setmetatable({ buf = buf, win = win, rows = {} }, Panel)
  if name then api.nvim_buf_set_name(buf, "fountain://" .. name .. "/" .. buf) end
  vim.bo[buf].bufhidden = "wipe"
  vim.bo[buf].filetype = "fountain"
  vim.bo[buf].modifiable = false
  api.nvim_win_set_buf(win, buf)
  local wo = vim.wo[win]
  wo.number, wo.relativenumber, wo.wrap, wo.list = false, false, false, false
  wo.signcolumn, wo.foldcolumn, wo.winbar = "no", "0", ""
  wo.cursorline, wo.winfixwidth, wo.spell = true, true, false
  wo.statuscolumn = ""
  wo.statusline = " " .. (name or "Fountain")
  self:map("<CR>", function()
    local row = self.rows[api.nvim_win_get_cursor(win)[1]]
    if row and row.action then row.action() end
  end)
  -- Repeated clicks on a disclosure arrow should not start Visual mode.
  for clicks = 2, 4 do
    self:map("<" .. clicks .. "-LeftMouse>", "<LeftMouse>")
  end
  -- Let Neovim handle the press so a click from the editor first focuses
  -- the destination pane. A release below the last row must do nothing.
  local function activate()
    local pos = vim.fn.getmousepos()
    if pos.winid ~= win or pos.line == 0 then return end
    local row = self.rows[pos.line]
    if not row then return end
    for _, region in ipairs(row.regions) do
      if pos.wincol >= region.first and pos.wincol <= region.last then
        region.action()
        return
      end
    end
    if row.action then row.action() end
  end
  self:map("<LeftRelease>", activate)
  for clicks = 2, 4 do self:map("<" .. clicks .. "-LeftRelease>", activate) end
  return self
end

function Panel:map(key, action)
  vim.keymap.set("n", key, action, { buffer = self.buf, silent = true, nowait = true })
end

function Panel:draw(rows)
  if not api.nvim_win_is_valid(self.win) or not api.nvim_buf_is_valid(self.buf) then return end
  self.rows = rows
  local width = api.nvim_win_get_width(self.win)
  local lines, marks = {}, {}
  for i, row in ipairs(rows) do
    local text, cells = "", 0
    row.regions = {}
    for _, part in ipairs(row) do
      local free = width - cells
      if free <= 0 then break end
      local raw = tostring(part[1]):gsub("%c", " ")
      local segment = clip(raw, free)
      local size = vim.fn.strdisplaywidth(segment)
      if part[2] then
        table.insert(marks, { i - 1, #text, { end_col = #text + #segment, hl_group = part[2] } })
      end
      if part[3] then
        table.insert(row.regions, { first = cells + 1, last = cells + size, action = part[3] })
      end
      cells = cells + size
      text = text .. segment
    end
    if row.selected then
      table.insert(marks, { i - 1, 0, { line_hl_group = "FountainSelected" } })
    end
    lines[i] = text
  end
  vim.bo[self.buf].modifiable = true
  api.nvim_buf_set_lines(self.buf, 0, -1, false, lines)
  vim.bo[self.buf].modifiable = false
  api.nvim_buf_clear_namespace(self.buf, ns, 0, -1)
  for _, mark in ipairs(marks) do
    api.nvim_buf_set_extmark(self.buf, ns, mark[1], mark[2], mark[3])
  end
end

function Panel.menu(title, choices)
  local width = math.min(40, vim.o.columns - 4)
  local height = math.min(#choices, math.max(1, vim.o.lines - 5))
  local win = api.nvim_open_win(0, true, {
    relative = "editor", style = "minimal", border = "rounded",
    title = " " .. title .. " ", title_pos = "center",
    width = width, height = height,
    row = math.floor((vim.o.lines - height) / 2) - 1,
    col = math.floor((vim.o.columns - width) / 2) - 1,
  })
  local menu = Panel.new(win)
  local function close()
    if api.nvim_win_is_valid(win) then api.nvim_win_close(win, true) end
  end
  local rows = {}
  for i, item in ipairs(choices) do
    rows[i] = { { "  " .. item[1], item[3] or "NormalFloat" }, action = function()
      close()
      item[2]()
    end }
  end
  menu:draw(rows)
  menu:map("<Esc>", close)
  menu:map("q", close)
  api.nvim_create_autocmd("WinLeave", { buffer = menu.buf, once = true, callback = vim.schedule_wrap(close) })
end

return Panel
