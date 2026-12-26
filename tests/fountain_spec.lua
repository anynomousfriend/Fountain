-- Run with nvim --headless -u NONE -i NONE -l tests/fountain_spec.lua [package-root]
-- The child has a real grid. Exercise mouse hit testing, including moves
-- across splits, instead of invoking the functions bound to those clicks.
local api = vim.api
local package_root = vim.fs.abspath(arg[1] or vim.fn.getcwd())
local tmp = vim.fn.tempname()
vim.fn.mkdir(tmp .. "/bin", "p")
local capture = tmp .. "/received"
local fake = tmp .. "/bin/codex"
vim.fn.writefile({
  "#!/bin/sh",
  "while IFS= read -r line; do",
  '  echo "$line" >> received',
  '  echo "Agent reply" >> "$PENDROP_NOTES_DIR/work/api/test-card.md"',
  "done",
}, fake)
vim.fn.setfperm(fake, "rwx------")
local child = vim.fn.jobstart({ vim.v.progpath, "--embed", "-u", "NONE", "-i", "NONE", "-n" }, {
  rpc = true, cwd = tmp, env = { PATH = tmp .. "/bin" },
})
local function call(method, ...) return vim.rpcrequest(child, "nvim_" .. method, ...) end
local function run(code, ...) return call("exec_lua", code, { ... }) end
local function wait_for(description, check)
  if not vim.wait(4000, check, 25) then
    error(description .. "\n" .. run("return vim.fn.execute('messages') .. vim.v.errmsg"))
  end
end

local function locate(panel, text)
  local result = run([[
    local panel, text = ...
    vim.cmd("redraw")
    for _, w in ipairs(vim.api.nvim_tabpage_list_wins(0)) do
      local b = vim.api.nvim_win_get_buf(w)
      local name = vim.api.nvim_buf_get_name(b)
      if (panel == "menu" and vim.api.nvim_win_get_config(w).relative ~= "")
          or name:find("fountain://" .. panel .. "/", 1, true) then
        for i, line in ipairs(vim.api.nvim_buf_get_lines(b, 0, -1, false)) do
          local pos = line:find(text, 1, true)
          if pos then
            local screen = vim.fn.screenpos(w, i, pos)
            if screen.row > 0 then return {screen.row - 1, screen.col - 1} end
          end
        end
      end
    end
  ]], panel, text)
  if type(result) == "table" then return result end
end

local function expect(panel, text)
  wait_for(panel .. " missing " .. text, function() return locate(panel, text) ~= nil end)
end
local function click(panel, text)
  expect(panel, text)
  local pos = locate(panel, text)
  call("input_mouse", "left", "press", "", 0, pos[1], pos[2])
  call("input_mouse", "left", "release", "", 0, pos[1], pos[2])
  vim.wait(75)
end
local function inputs(...)
  run([[
    local inputs = {...}
    vim.ui.input = function(_, cb) cb(assert(table.remove(inputs, 1))) end
  ]], ...)
end

local function test()
  call("ui_attach", 120, 40, { rgb = true })
  run([[
    local root, tmp = ...
    vim.opt.runtimepath:prepend(root)
    vim.cmd("runtime plugin/fountain.lua")
    vim.o.mouse = ""
    require("fountain").setup({
      project_dir = tmp, notes_dir = tmp .. "/notes", db_path = tmp .. "/notes.db",
      agent = { startup_delay_ms = 30 },
    })
    vim.cmd("Fountain")
  ]], package_root, tmp)
  expect("Notes", "Welcome to Fountain")
  inputs("Test Card", "work/api")
  click("Notes", "+ New")
  expect("Notes", "Test Card")
  click("Library", "▾")
  assert(not locate("Library", "api"), "tree did not collapse")
  click("Library", "▸")
  click("Library", "api")
  expect("Notes", "api  1")
  click("Notes", "☆")
  expect("Notes", "★")
  click("Notes", "Active")
  click("menu", "On Hold")
  expect("Notes", "On Hold")
  inputs("alpha,beta")
  click("Notes", "⋯")
  click("menu", "Edit tags")
  expect("Library", "beta")
  click("Library", "alpha")
  expect("Notes", "alpha  1")
  click("Library", "Pinned")
  expect("Notes", "Pinned  1")
  inputs("Welcome")
  click("Notes", "Search")
  expect("Notes", "Welcome to Fountain")
  click("Notes", "Welcome to Fountain")
  click("Library", "All Notes")
  click("Notes", "Test Card")
  assert(run("return vim.api.nvim_buf_get_name(0)") == tmp .. "/notes/work/api/test-card.md")
  run([[vim.api.nvim_buf_set_lines(0, -1, -1, false, { "Unsaved content" })]])
  click("Library", "Agent")
  click("menu", "OpenAI Codex")
  expect("Library", "codex")
  assert(vim.fn.filereadable(capture) == 0, "opening an agent dispatched a note")
  inputs("Review the note")
  click("Library", "Send")
  wait_for("missing prompt", function() return vim.fn.filereadable(capture) == 1 end)
  local prompt = vim.fn.readfile(capture)[1]
  assert(prompt:find(tmp .. "/notes/work/api/test-card.md", 1, true) and prompt:find("Review the note", 1, true))
  local file = table.concat(vim.fn.readfile(tmp .. "/notes/work/api/test-card.md"), "\n")
  assert(file:find("Unsaved content", 1, true), "send did not save the editor")
  wait_for("agent edit did not reload", function()
    return run([[return vim.fn.getbufline(vim.fn.bufnr("test-card.md"), "$")[1] == "Agent reply"]])
  end)
  run("vim.cmd('FountainAgent!'); vim.cmd('FountainZen')")
  assert(not locate("Notes", "Test Card"))
  run("vim.cmd('FountainZen')")
  expect("Notes", "Test Card")
  click("Notes", "⋯")
  click("menu", "Move to trash")
  click("menu", "Move to trash")
  wait_for("trash failed", function() return not locate("Notes", "Test Card") end)
  assert(vim.fn.isdirectory(tmp .. "/notes/.trash") == 1)
  run("vim.cmd('Fountain')")
  assert(run("return vim.o.mouse") == "", "mouse option not restored")
  assert(run("return vim.v.errmsg") == "", run("return vim.fn.execute('messages')"))
end

local ok, err = xpcall(test, debug.traceback)
vim.fn.jobstop(child)
vim.fn.jobwait({ child }, 1500)
vim.fn.delete(tmp, "rf")
assert(ok, err)
print("Fountain mouse, storage and agent integration passed")
