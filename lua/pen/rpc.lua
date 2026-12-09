local config = require("pen.config")

local M = {}

local function build_cmd(args, json_mode)
  local bin = config.resolve_binary()
  if not bin then
    return nil, "pendrop binary not found (run `cargo build --release` inside pen.nvim)"
  end

  local cmd = { bin }
  if config.options.notes_dir and config.options.notes_dir ~= "" then
    table.insert(cmd, "--notes-dir")
    table.insert(cmd, vim.fn.expand(config.options.notes_dir))
  end
  if config.options.db_path and config.options.db_path ~= "" then
    table.insert(cmd, "--db-path")
    table.insert(cmd, vim.fn.expand(config.options.db_path))
  end
  if json_mode ~= false then
    table.insert(cmd, "--json")
  end
  for _, arg in ipairs(args) do
    table.insert(cmd, arg)
  end
  return cmd, nil
end

local function parse_result(obj, json_mode)
  if obj.code ~= 0 then
    local err_msg = vim.trim(obj.stderr or "")
    if err_msg ~= "" then
      local ok, decoded = pcall(vim.json.decode, err_msg)
      if ok and type(decoded) == "table" and decoded.error then
        err_msg = decoded.error
      end
    else
      err_msg = string.format("pendrop exited with code %d", obj.code)
    end
    return err_msg, nil
  end

  if json_mode == false then
    return nil, obj.stdout or ""
  end

  local stdout = vim.trim(obj.stdout or "")
  if stdout == "" then
    return nil, {}
  end

  local ok, decoded = pcall(vim.json.decode, stdout)
  if not ok then
    return "failed to parse pendrop JSON output: " .. tostring(decoded), nil
  end
  return nil, decoded
end

--- Run a pendrop CLI command asynchronously via `vim.system()`.
---@param args string[]
---@param cb fun(err: string|nil, data: any)
---@param opts table|nil
function M.run(args, cb, opts)
  opts = opts or {}
  local json_mode = opts.json ~= false
  local cmd, err = build_cmd(args, json_mode)
  if not cmd then
    vim.schedule(function()
      cb(err, nil)
    end)
    return
  end

  vim.system(
    cmd,
    { text = true },
    vim.schedule_wrap(function(obj)
      local parse_err, data = parse_result(obj, json_mode)
      if parse_err and not opts.silent then
        vim.notify("pendrop: " .. parse_err, vim.log.levels.ERROR)
      end
      cb(parse_err, data)
    end)
  )
end

--- Run a pendrop CLI command synchronously (used for startup init, healthchecks, and tests).
---@param args string[]
---@param opts table|nil
---@return string|nil err, any data
function M.run_sync(args, opts)
  opts = opts or {}
  local json_mode = opts.json ~= false
  local cmd, err = build_cmd(args, json_mode)
  if not cmd then
    return err, nil
  end

  local obj = vim.system(cmd, { text = true }):wait(opts.timeout_ms or 5000)
  return parse_result(obj, json_mode)
end

function M.init_sync(opts)
  return M.run_sync({ "init" }, opts)
end

function M.notebooks(workspace, cb)
  local args = { "notebooks" }
  if workspace and workspace ~= "" then
    table.insert(args, "--workspace")
    table.insert(args, workspace)
  end
  M.run(args, cb)
end

function M.list(filter, cb)
  filter = filter or {}
  local args = { "list" }
  if filter.workspace and filter.workspace ~= "" then
    table.insert(args, "--workspace")
    table.insert(args, filter.workspace)
  end
  if filter.notebook ~= nil then
    table.insert(args, "--notebook")
    table.insert(args, filter.notebook)
    if filter.recursive then
      table.insert(args, "--recursive")
    end
  end
  if filter.status and filter.status ~= "" then
    table.insert(args, "--status")
    table.insert(args, filter.status)
  end
  if filter.tag and filter.tag ~= "" then
    table.insert(args, "--tag")
    table.insert(args, filter.tag)
  end
  M.run(args, cb)
end

function M.search(query, filter, cb)
  filter = filter or {}
  local args = { "search", query }
  if filter.workspace and filter.workspace ~= "" then
    table.insert(args, "--workspace")
    table.insert(args, filter.workspace)
  end
  if filter.notebook and filter.notebook ~= "" then
    table.insert(args, "--notebook")
    table.insert(args, filter.notebook)
  end
  if filter.status and filter.status ~= "" then
    table.insert(args, "--status")
    table.insert(args, filter.status)
  end
  if filter.limit then
    table.insert(args, "--limit")
    table.insert(args, tostring(filter.limit))
  end
  M.run(args, cb)
end

function M.new_note(opts, cb)
  local args = { "new", opts.title }
  if opts.notebook and opts.notebook ~= "" then
    table.insert(args, "--notebook")
    table.insert(args, opts.notebook)
  end
  if opts.status and opts.status ~= "" then
    table.insert(args, "--status")
    table.insert(args, opts.status)
  end
  if opts.tags and #opts.tags > 0 then
    table.insert(args, "--tags")
    table.insert(args, table.concat(opts.tags, ","))
  end
  if opts.body and opts.body ~= "" then
    table.insert(args, "--body")
    table.insert(args, opts.body)
  end
  if opts.pin then
    table.insert(args, "--pin")
  end
  M.run(args, cb)
end

function M.set_status(target, status, cb)
  M.run({ "set-status", target, status }, cb)
end

function M.pin(target, mode, cb)
  local args = { "pin", target }
  if mode == "unpin" then
    table.insert(args, "--unpin")
  elseif mode == "toggle" then
    table.insert(args, "--toggle")
  end
  M.run(args, cb)
end

function M.delete(target, hard, cb)
  local args = { "delete", target }
  if hard then
    table.insert(args, "--hard")
  end
  M.run(args, cb)
end

function M.sync(full, cb)
  local args = { "sync" }
  if full then
    table.insert(args, "--full")
  end
  M.run(args, cb)
end

return M
