local config = require("pen.config")
local picker = require("pen.picker")
local rpc = require("pen.rpc")

local M = {}

function M.check()
  vim.health.start("pen.nvim")

  if vim.fn.has("nvim-0.10") == 1 then
    vim.health.ok("Neovim >= 0.10 detected")
  else
    vim.health.error("Neovim >= 0.10 is required for vim.system()")
  end

  local bin = config.resolve_binary()
  if bin then
    vim.health.ok("pendrop binary found: " .. bin)
    local ver_obj = vim.system({ bin, "--version" }, { text = true }):wait(2000)
    if ver_obj.code == 0 then
      vim.health.info("Version: " .. vim.trim(ver_obj.stdout or ""))
    else
      vim.health.warn("Could not execute `pendrop --version`: " .. vim.trim(ver_obj.stderr or ""))
    end
  else
    vim.health.error("pendrop binary not found", {
      "Run `cargo build --release` inside " .. config.plugin_root(),
      "Or install `pendrop` in $PATH via `cargo install --path crates/pendrop-cli`",
    })
  end

  local cargo = vim.fn.exepath("cargo")
  if cargo ~= "" then
    local cargo_obj = vim.system({ cargo, "--version" }, { text = true }):wait(2000)
    vim.health.ok("Cargo available: " .. vim.trim(cargo_obj.stdout or cargo))
  else
    vim.health.info("Cargo not in $PATH (only required when building from source)")
  end

  local notes_dir = config.resolved_notes_dir()
  if vim.fn.isdirectory(notes_dir) == 1 then
    local writable = vim.uv.fs_access(notes_dir, "RW")
    if writable then
      vim.health.ok("Notes directory writable: " .. notes_dir)
    else
      vim.health.error("Notes directory is not writable: " .. notes_dir)
    end
  else
    vim.health.warn("Notes directory does not exist yet: " .. notes_dir, {
      "Run `:Pen` or `require('pen').setup()` to auto-initialize",
    })
  end

  if bin then
    local err, sync_res = rpc.run_sync({ "sync" })
    if err then
      vim.health.error("SQLite index check failed: " .. err)
    else
      local total = (sync_res.added or 0) + (sync_res.updated or 0) + (sync_res.unchanged or 0)
      vim.health.ok(string.format("SQLite FTS5 index healthy (%d notes indexed)", total))
      if type(sync_res.warnings) == "table" and #sync_res.warnings > 0 then
        for _, w in ipairs(sync_res.warnings) do
          vim.health.warn(string.format("%s: %s", w.path or "note", w.message or "warning"))
        end
      end
    end
  end

  vim.health.info("Active search picker backend: " .. picker.detect_backend())

  local optional = {
    { mod = "snacks", name = "snacks.nvim" },
    { mod = "telescope", name = "telescope.nvim" },
    { mod = "which-key", name = "which-key.nvim" },
    { mod = "render-markdown", name = "render-markdown.nvim" },
    { mod = "diagram", name = "diagram.nvim" },
  }
  for _, plugin in ipairs(optional) do
    if pcall(require, plugin.mod) then
      vim.health.ok("Optional plugin available: " .. plugin.name)
    else
      vim.health.info("Optional plugin not loaded: " .. plugin.name)
    end
  end
end

return M
