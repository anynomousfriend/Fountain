# `pendrop` & `pen.nvim`

Fast, minimal, Inkdrop-inspired Markdown note-taking system and agentic knowledge base backed by a single Rust binary (`pendrop`) and a plug-and-play Neovim Lua plugin (`pen.nvim`).

## Features

- **Zero-Config First Run:** One `lazy.nvim` spec builds `pendrop`, initializes `$XDG_DATA_HOME/pendrop/notes`, creates `welcome.md`, and indexes into SQLite FTS5 automatically.
- **Plain Markdown as Source of Truth:** Subdirectories map to nested notebooks; YAML frontmatter stores `id`, `title`, `status`, `tags`, `pinned`, and timestamps. Dropped `.md` files automatically receive frontmatter on sync.
- **Sub-20ms Incremental Search:** Parallel `mtime_ns` + size sync (`~10ms` on 5,000 notes) and SQLite external-content FTS5 (`~0.8ms` search) with GFM task counting (`- [ ]` / `- [x]`).
- **3-Pane Neovim UI (`pen.nvim`):** Dedicated tabpage with Notebooks/Statuses, Note Cards (badges, `[done/total]`, tag virtual text), and standard Neovim Markdown editing with async `:w` sync.
- **Built-in MCP Server (`pendrop mcp`):** Exposes `search_notes`, `read_note`, `create_note`, `update_note_status`, and `list_notebooks` over stdio JSON-RPC 2.0.

---

## Quickstart (`lazy.nvim`)

```lua
{
  "your-org/pendrop",
  build = "cargo build --release",
  config = function()
    require("pen").setup()
  end,
}
```

See [Installation Guide](docs/INSTALL.md) for local checkout setup and standalone `cargo install`.

---

## Neovim Commands & Default Keymaps

| Command | Keymap | Action |
| :--- | :--- | :--- |
| `:Pen [notebook]` | `<leader>pp` | Toggle 3-pane Pen workspace |
| `:PenSearch [query]` | `<leader>ps` | Fuzzy search (`telescope` / `snacks` / `vim.ui.select`) |
| `:PenNew [title]` | `<leader>pn` | Create new Markdown note |
| `:PenWorkspace [nb]` | `<leader>pw` | Lock UI & search to a notebook subtree (`!` clears) |
| `:PenZen` | `<leader>pz` | Toggle distraction-free mode (hide/restore sidebars) |
| `:PenSync[!]` | — | Incremental sync (`!` forces full re-index) |
| `:checkhealth pen` | — | Verify binary, vault, SQLite FTS5, and plugins |

### Pane Keymaps
- **Left Pane (Notebooks):** `<CR>` filter, `<Tab>` / `za` collapse/expand, `n` new note, `W` switch workspace, `r` sync, `<C-l>` focus notes, `q` close.
- **Middle Pane (Note List):** `<CR>` open note, `P` toggle live cursor preview, `s` set status, `p` toggle pin, `n` new note, `d` move to `.trash/`, `/` FTS5 filter, `r` sync, `<C-h>`/`<C-l>` switch pane, `q` close.

---

## CLI Quick Reference

```bash
pendrop init                                      # Initialize vault & index.db
pendrop new "Fix OAuth refresh" --notebook work/backend --status active --tags rust,auth --json
pendrop list --workspace work --json              # Pinned first, then updated_at DESC
pendrop search "oauth-refresh" --json             # Ranked FTS5 search + snippets
pendrop set-status work/backend/fix-oauth-refresh.md completed --json
pendrop pin work/backend/fix-oauth-refresh.md --toggle --json
pendrop delete work/backend/fix-oauth-refresh.md --json   # Moves safely to .trash/
pendrop notebooks --json                          # Nested counts & status breakdowns
pendrop sync --json                               # Incremental reconciliation
pendrop mcp                                       # Start stdio MCP server
```

See [CLI & MCP Usage](docs/USAGE.md) for full flags, JSON schemas, and Claude Code / Cursor MCP configs.

---

## Documentation

- [Installation Guide](docs/INSTALL.md)
- [CLI & MCP Usage](docs/USAGE.md)
- [Architecture & SQLite Schema](docs/ARCHITECTURE.md)
- [Vimdoc Help](doc/pen.txt) (`:help pen`)
- [Project Specification](docs/SPEC.md)
