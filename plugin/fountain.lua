if vim.g.loaded_fountain then return end
vim.g.loaded_fountain = true

local function command(name, run, opts)
  vim.api.nvim_create_user_command("Fountain" .. name, function(args)
    run(require("fountain"), args)
  end, opts or {})
end

command("", function(f, args) f.toggle(args.args) end, { nargs = "?" })
command("New", function(f, args) f.new_note(args.args) end, { nargs = "*" })
command("Search", function(f, args) f.search(args.args) end, { nargs = "*" })
command("Agent", function(f, args) f.agent(args.bang) end, { bang = true })
command("Send", function(f, args) f.send(args.args) end, { nargs = "*" })
command("Sync", function(f) f.refresh() end)
command("Zen", function(f) f.zen() end)
