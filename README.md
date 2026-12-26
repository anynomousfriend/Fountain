# Fountain.nvim

A clickable Markdown notebook for Neovim. Browse a library, search note cards and edit plain files side by side. Ask an installed coding agent to work with the open note in a terminal split. The layout draws on [Inkdrop’s three-pane interface](https://docs.inkdrop.app/reference/main-user-interface).

## Install with lazy.nvim

Use Neovim 0.11+, current stable Rust with Cargo, and a C compiler for bundled SQLite.

```lua
{
  "anynomousfriend/Fountain",
  main = "fountain",
  build = "cargo build --release --locked",
  opts = {},
}
```

Open `:Fountain`. The plugin uses an existing `.pendrop/notes` in the project or the shared `$XDG_DATA_HOME/pendrop/notes` vault. Set `opts.notes_dir` to choose another directory. Markdown files are the source of truth. The Rust helper indexes them in SQLite and adds missing metadata to imported notes.

## Work with notes

- Click **+ New** and enter a notebook path such as `work/api`. Click a notebook name to include its descendants or its arrow to fold the tree.
- Click a title to edit it, **☆** to pin, the status to change it, or **⋯** for tags, sending and trash. Click a tag to filter the list.
- Click **Search** for full-text search. Click **All Notes** to clear the filter. Use `:FountainZen` to hide or restore both panels.
- Click **Agent** to choose an installed CLI. Click **Send** and enter a request, or run `:FountainSend Summarize the unfinished tasks`. Fountain saves the open note and submits its absolute path and your request to the interactive agent. Ordinary saves only refresh the index. Agent edits reload when the buffer is clean.
- Click **Agent** again to hide or show the session. `:FountainAgent!` stops it. Closing the Fountain workspace also stops its agent.

For a specific agent, set `opts = { agent = { cmd = { "codex" } } }`. Use a CLI you trust with access to your files. Configure its login and permissions in the CLI. See [the help file](doc/fountain.txt) for keyboard shortcuts and options.

## Test locally

```sh
cargo build --release --locked
nvim --headless -u NONE -i NONE -l tests/fountain_spec.lua
cargo test --workspace --locked
```

The Neovim test uses an isolated vault and a local stand-in CLI. The separate Rust live-agent test requires a configured agent and explicitly runs with `cargo test --test watch_loop with_live_llm -- --ignored`.

---

## Companion CLI and legacy Pen interface

Fast, minimal, Inkdrop-inspired Markdown note-taking system and agentic knowledge base backed by a single Rust binary (`pendrop`) and a plug-and-play Neovim Lua plugin (`pen.nvim`).

## Features

- **Project Agent Mode (`cd my-app && pendrop`):** Bare `pendrop` initializes `.pendrop/notes/` (`specs/` & `feedback/`), detects installed AI CLIs (`agy`, `opencode`, `pi`, `claude`, `codex`, `gemini`, or custom), opens Neovim with `pen.nvim` plus a clean tmux-style split pane running the selected interactive CLI directly (no extra wrapper output), and dispatches `active` spec/feedback diffs into that live session on `:w` while ignoring agent self-edits.
- **Zero-Config First Run:** One `lazy.nvim` spec builds `pendrop`, initializes `$XDG_DATA_HOME/pendrop/notes`, creates `welcome.md`, and indexes into SQLite FTS5 automatically.
- **Plain Markdown as Source of Truth:** Subdirectories map to nested notebooks; YAML frontmatter stores `id`, `title`, `status`, `tags`, `pinned`, and timestamps. Dropped `.md` files automatically receive frontmatter on sync.
- **Sub-20ms Incremental Search:** Parallel `mtime_ns` + size sync (`~10ms` on 5,000 notes) and SQLite external-content FTS5 (`~0.8ms` search) with GFM task counting (`- [ ]` / `- [x]`).
- **3-Pane Neovim UI (`pen.nvim`):** Dedicated tabpage with Notebooks/Statuses, Note Cards (badges, `[done/total]`, tag virtual text), standard Neovim Markdown editing with async `:w` sync, and live auto-reload when agents update note context.
- **Built-in MCP Server (`pendrop mcp`):** Exposes `search_notes`, `read_note`, `create_note`, `update_note`, `update_note_status`, `list_notebooks`, and `list_notes` over stdio JSON-RPC 2.0.

---

## Legacy Pen setup

```lua
{
  "anynomousfriend/Fountain",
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
| `:PenAgent[!]` | `<leader>pa` | Toggle interactive AI CLI split pane (`!` stops process) |
| `:PenShip` | `<leader>pS` | Save active note and immediately dispatch to AI agent |
| `:PenSync[!]` | — | Incremental sync (`!` forces full re-index) |
| `:checkhealth pen` | — | Verify binary, vault, SQLite FTS5, and plugins |

### Pane Keymaps
- **Left Pane (Notebooks):** `<CR>` filter, `<Tab>` / `za` collapse/expand, `n` new note, `W` switch workspace, `r` sync, `<C-l>` focus notes, `q` close.
- **Middle Pane (Note List):** `<CR>` open note, `P` toggle live cursor preview, `s` set status, `p` toggle pin, `n` new note, `d` move to `.trash/`, `/` FTS5 filter, `r` sync, `<C-h>`/`<C-l>` switch pane, `q` close.

---

## CLI Quick Reference

```bash
mkdir my-app && cd my-app && pendrop              # Project workspace: detect agents, pick one, launch Neovim + live watcher
pendrop agents --json                             # Detect installed AI coding CLIs on $PATH
pendrop watch --once                              # Single diff-aware watch & dispatch pass
pendrop init                                      # Initialize global vault & index.db
pendrop new "Fix OAuth refresh" --notebook work/backend --status active --tags rust,auth --json
pendrop update fix-oauth-refresh.md --append-section "## Agent Context\nFixed!" --status completed --json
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
