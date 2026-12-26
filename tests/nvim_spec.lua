local config = require("pen.config")
local picker = require("pen.picker")
local rpc = require("pen.rpc")
local ui = require("pen.ui")

local function assert_true(cond, msg)
  if not cond then
    error("Assertion failed: " .. tostring(msg))
  end
end

local tmp_root = vim.fn.tempname()
vim.fn.mkdir(tmp_root, "p")
local notes_dir = tmp_root .. "/notes"
local db_path = tmp_root .. "/index.db"

-- 1. Setup silently initializes notes_dir and welcome.md, and discovers the pendrop binary.
require("pen").setup({
  notes_dir = notes_dir,
  db_path = db_path,
})

local bin = config.resolve_binary()
assert_true(bin ~= nil and vim.fn.executable(bin) == 1, "pendrop binary must be auto-discovered")
assert_true(vim.fn.isdirectory(notes_dir) == 1, "notes_dir must be initialized on setup")
assert_true(vim.fn.filereadable(notes_dir .. "/welcome.md") == 1, "welcome.md must exist")

-- 2. Verify :PenNew creates a file, indexes it, and opens it.
vim.cmd("PenNew Headless Integration Note")
local created_ok = vim.wait(4000, function()
  local name = vim.api.nvim_buf_get_name(0)
  return name:match("headless%-integration%-note%.md$") ~= nil
end, 50)
assert_true(created_ok, ":PenNew must create and open the new Markdown note")

-- Add a second note inside a nested notebook for workspace testing.
local err_new, work_note = rpc.run_sync({
  "new",
  "Backend OAuth Fix",
  "--notebook",
  "work/backend",
  "--status",
  "active",
  "--tags",
  "rust,auth",
  "--body",
  "# Fix\n- [x] Done\n- [ ] Pending\n",
})
assert_true(err_new == nil and work_note.path == "work/backend/backend-oauth-fix.md", "nested note creation")

-- 3. Verify :Pen opens a dedicated tabpage with 3 populated panes.
vim.cmd("Pen")
local panes_ok = vim.wait(4000, function()
  local st = ui.panes_state()
  if not (st.open and st.win_left and st.win_mid and st.win_right) then
    return false
  end
  local left_buf = vim.fn.bufnr("^pen://notebooks$")
  local mid_buf = vim.fn.bufnr("^pen://notes$")
  if left_buf == -1 or mid_buf == -1 then
    return false
  end
  local left_text = table.concat(vim.api.nvim_buf_get_lines(left_buf, 0, -1, false), "\n")
  local mid_text = table.concat(vim.api.nvim_buf_get_lines(mid_buf, 0, -1, false), "\n")
  return left_text:find("All Notes", 1, true) ~= nil
    and left_text:find("work", 1, true) ~= nil
    and mid_text:find("Backend OAuth Fix", 1, true) ~= nil
end, 50)
assert_true(panes_ok, ":Pen must open 3-pane layout populated with notebooks and notes")

-- 4. Verify :PenWorkspace locks sidebar & list to `work`.
vim.cmd("PenWorkspace work")
local ws_ok = vim.wait(4000, function()
  local left_buf = vim.fn.bufnr("^pen://notebooks$")
  local mid_buf = vim.fn.bufnr("^pen://notes$")
  local left_text = table.concat(vim.api.nvim_buf_get_lines(left_buf, 0, -1, false), "\n")
  local mid_text = table.concat(vim.api.nvim_buf_get_lines(mid_buf, 0, -1, false), "\n")
  return ui.current_workspace() == "work"
    and left_text:find("PEN %[work%]") ~= nil
    and mid_text:find("Backend OAuth Fix", 1, true) ~= nil
    and mid_text:find("Welcome to pendrop", 1, true) == nil
end, 50)
assert_true(ws_ok, ":PenWorkspace must scope notebooks and note list to subtree")

-- 5. Verify :PenZen hides sidebars and toggling restores 3 panes.
vim.cmd("PenZen")
local st_zen = ui.panes_state()
assert_true(st_zen.zen == true and not st_zen.win_left and not st_zen.win_mid and st_zen.win_right, ":PenZen must hide sidebars")

vim.cmd("PenZen")
local st_restored = ui.panes_state()
assert_true(st_restored.zen == false and st_restored.win_left and st_restored.win_mid and st_restored.win_right, ":PenZen toggle must restore 3 panes")

-- 6. Verify BufWritePost auto-sync updates SQLite index & middle pane when saving a note.
vim.cmd("PenWorkspace!")
vim.wait(2000, function()
  return ui.current_workspace() == nil
end, 50)
vim.cmd("edit " .. vim.fn.fnameescape(work_note.abs_path))
local bufnr = vim.api.nvim_get_current_buf()
vim.api.nvim_buf_set_lines(bufnr, -1, -1, false, { "- [x] Verified live save sync" })
vim.cmd("silent write")
local save_sync_ok = vim.wait(4000, function()
  local mid_buf = vim.fn.bufnr("^pen://notes$")
  if mid_buf == -1 then
    return false
  end
  local extmarks = vim.api.nvim_buf_get_extmarks(mid_buf, -1, 0, -1, { details = true })
  for _, em in ipairs(extmarks) do
    local vt = em[4] and em[4].virt_text
    if vt then
      for _, chunk in ipairs(vt) do
        if chunk[1] and chunk[1]:find("%[2/3%]") then
          return true
        end
      end
    end
  end
  return false
end, 50)
assert_true(save_sync_ok, "saving a note must trigger async sync and update [2/3] task badge")

-- 7. Verify picker detection + :PenSearch execution via mocked vim.ui.select.
local backend = picker.detect_backend()
assert_true(backend == "telescope" or backend == "snacks" or backend == "select", "valid picker backend")
local picked_items = nil
local orig_select = vim.ui.select
vim.ui.select = function(items, _, on_choice)
  picked_items = items
  if items and #items > 0 then
    on_choice(items[1])
  end
end
vim.cmd("PenSearch Backend")
local search_ok = vim.wait(4000, function()
  return picked_items ~= nil and #picked_items >= 1
end, 50)
vim.ui.select = orig_select
assert_true(search_ok, ":PenSearch must populate picker items via RPC")

-- 8. Verify :checkhealth pen runs without errors and records OK checks.
local reports = {}
local orig_health = vim.health
vim.health = {
  start = function(name)
    table.insert(reports, { kind = "start", msg = name })
  end,
  ok = function(msg)
    table.insert(reports, { kind = "ok", msg = msg })
  end,
  info = function(msg)
    table.insert(reports, { kind = "info", msg = msg })
  end,
  warn = function(msg)
    table.insert(reports, { kind = "warn", msg = msg })
  end,
  error = function(msg)
    table.insert(reports, { kind = "error", msg = msg })
  end,
}
require("pen.health").check()
vim.health = orig_health

local ok_count = 0
local err_count = 0
for _, item in ipairs(reports) do
  if item.kind == "ok" then
    ok_count = ok_count + 1
  elseif item.kind == "error" then
    err_count = err_count + 1
  end
end
assert_true(err_count == 0, ":checkhealth pen reported errors: " .. vim.inspect(reports))
assert_true(ok_count >= 3, ":checkhealth pen must report >=3 passing checks")

-- 9. Verify tmux-style :PenAgent vertical split, :PenShip, and feedback diff dispatch.
local agent = require("pen.agent")
local capture_file = tmp_root .. "/agent_stdin.log"
config.options.project_dir = tmp_root
config.options.agent = {
  enabled = true,
  auto_open = false,
  name = "custom",
  cmd = { "sh", "-c", "cat > " .. vim.fn.shellescape(capture_file) },
  width = 48,
  debounce_ms = 50,
  startup_delay_ms = 100,
}

vim.cmd("PenAgent")
assert_true(agent.is_open() and agent.is_running(), ":PenAgent must open the split pane and start interactive process")

-- Focusing the agent pane must have WinEnter/BufEnter auto-Terminal-mode autocmds and <C-w> exit maps.
local agent_buf = nil
for _, win in ipairs(vim.api.nvim_tabpage_list_wins(0)) do
  local b = vim.api.nvim_win_get_buf(win)
  if vim.bo[b].buftype == "terminal" then
    agent_buf = b
    break
  end
end
assert_true(agent_buf ~= nil, "agent split buffer must exist")
local acs = vim.api.nvim_get_autocmds({ group = "PenAgentTerminal", buffer = agent_buf })
assert_true(#acs >= 2, "agent buffer must register WinEnter/BufEnter terminal-mode autocmds")
local tmaps = vim.api.nvim_buf_get_keymap(agent_buf, "t")
local has_cwh = false
for _, km in ipairs(tmaps) do
  if km.lhs == "<C-W>h" or km.lhs == "<C-w>h" then
    has_cwh = true
  end
end
assert_true(has_cwh, "agent buffer must bind <C-w>h in terminal mode")

vim.cmd("PenAgent!")
assert_true(not agent.is_open() and not agent.is_running(), ":PenAgent! must close and stop agent process")

vim.cmd("edit " .. vim.fn.fnameescape(work_note.abs_path))
vim.cmd("PenShip")
local ship_ok = vim.wait(4000, function()
  if vim.fn.filereadable(capture_file) ~= 1 then
    return false
  end
  local txt = table.concat(vim.fn.readfile(capture_file), "\n")
  return txt:find("Read and implement", 1, true) ~= nil
end, 50)
assert_true(ship_ok, ":PenShip must reopen agent pane and send spec prompt directly")

-- Append feedback and save with :w -> debounced BufWritePost must dispatch feedback diff into same pane.
local cur_buf = vim.api.nvim_get_current_buf()
vim.api.nvim_buf_set_lines(cur_buf, -1, -1, false, { "", "## Feedback", "- [ ] Add token revocation" })
vim.cmd("silent write")
local feedback_ok = vim.wait(4000, function()
  local txt = table.concat(vim.fn.readfile(capture_file), "\n")
  return txt:find("New feedback in", 1, true) ~= nil
end, 50)
assert_true(feedback_ok, ":w with new feedback must dispatch diff prompt into the live agent pane")
vim.cmd("PenAgent!")

-- Cleanup test tempdir.
vim.fn.delete(tmp_root, "rf")
print("pen.nvim headless suite PASSED (backend=" .. backend .. ", health_ok=" .. ok_count .. ")")
