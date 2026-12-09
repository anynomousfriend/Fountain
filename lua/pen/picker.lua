local config = require("pen.config")
local rpc = require("pen.rpc")
local ui = require("pen.ui")

local M = {}

--- Detect available fuzzy picker backend in priority order.
---@return "telescope"|"snacks"|"select"
function M.detect_backend()
  if pcall(require, "telescope") then
    return "telescope"
  end
  if _G.Snacks and type(_G.Snacks.picker) == "table" then
    return "snacks"
  end
  return "select"
end

local function format_note_line(note)
  local icons = config.icons()
  local st = icons[note.status] or icons.none
  local pin = note.pinned and (icons.pinned .. " ") or ""
  local nb = (note.notebook and note.notebook ~= "") and ("[" .. note.notebook .. "] ") or ""
  local tags = (note.tags and #note.tags > 0) and (" #" .. table.concat(note.tags, " #")) or ""
  return string.format("%s%s %s%s%s", pin, st, nb, note.title or note.path, tags)
end

local function open_selected(note)
  if note and note.abs_path then
    ui.open_note_file(note.abs_path, true)
  end
end

local function pick_with_telescope(notes, workspace)
  local pickers = require("telescope.pickers")
  local finders = require("telescope.finders")
  local conf = require("telescope.config").values
  local actions = require("telescope.actions")
  local action_state = require("telescope.actions.state")

  local title = workspace and ("Pen Notes [" .. workspace .. "]") or "Pen Notes"
  pickers
    .new({}, {
      prompt_title = title,
      finder = finders.new_table({
        results = notes,
        entry_maker = function(note)
          local display = format_note_line(note)
          return {
            value = note,
            display = display,
            ordinal = display .. " " .. (note.snippet or ""),
            path = note.abs_path,
          }
        end,
      }),
      sorter = conf.generic_sorter({}),
      previewer = conf.file_previewer({}),
      attach_mappings = function(prompt_bufnr)
        actions.select_default:replace(function()
          actions.close(prompt_bufnr)
          local selection = action_state.get_selected_entry()
          if selection and selection.value then
            open_selected(selection.value)
          end
        end)
        return true
      end,
    })
    :find()
end

local function pick_with_snacks(notes, workspace)
  local items = {}
  for idx, note in ipairs(notes) do
    local display = format_note_line(note)
    table.insert(items, {
      idx = idx,
      text = display .. " " .. (note.snippet or ""),
      file = note.abs_path,
      note = note,
      display_label = display,
    })
  end

  local title = workspace and ("Pen Notes [" .. workspace .. "]") or "Pen Notes"
  _G.Snacks.picker.pick({
    source = "pen",
    title = title,
    items = items,
    format = function(item)
      return { { item.display_label } }
    end,
    confirm = function(picker, item)
      picker:close()
      if item and item.note then
        open_selected(item.note)
      end
    end,
  })
end

local function pick_with_ui_select(notes, workspace)
  local prompt = workspace and ("Search Pen [" .. workspace .. "]:") or "Search Pen Notes:"
  vim.ui.select(notes, {
    prompt = prompt,
    format_item = format_note_line,
  }, function(choice)
    if choice then
      open_selected(choice)
    end
  end)
end

--- Open `:PenSearch` using Telescope, Snacks, or vim.ui.select fallback.
---@param opts table|nil { workspace?: string|nil, query?: string|nil }
function M.search(opts)
  opts = opts or {}
  local workspace = opts.workspace
  if workspace == nil then
    workspace = ui.current_workspace()
  elseif workspace == "" then
    workspace = nil
  end

  local handle_results = function(err, results)
    if err or type(results) ~= "table" then
      return
    end
    if #results == 0 then
      vim.notify("pendrop: no matching notes found", vim.log.levels.INFO)
      return
    end

    local backend = M.detect_backend()
    if backend == "telescope" then
      pick_with_telescope(results, workspace)
    elseif backend == "snacks" then
      pick_with_snacks(results, workspace)
    else
      pick_with_ui_select(results, workspace)
    end
  end

  if opts.query and vim.trim(opts.query) ~= "" then
    rpc.search(vim.trim(opts.query), { workspace = workspace, limit = 100 }, handle_results)
  else
    rpc.list({ workspace = workspace }, handle_results)
  end
end

return M
