# Project Specification: `ink` — Minimal Rust + Neovim Note-Taking & Agentic Workflow

> **Audience:** Autonomous AI Coding Agents (e.g., Claude Code, Codex, Cursor) and human maintainers.
> **Goal:** Build a fast, minimal, Inkdrop-inspired Markdown note-taking system backed by a single Rust binary (`ink`) and a plug-and-play Neovim Lua plugin (`ink.nvim`), featuring nested notebooks, task statuses, instant SQLite FTS5 search, and a built-in MCP server.

---

## 1. Core Philosophy & Plug-and-Play Mandate

1. **Zero-Config First Run:** Installing the Neovim plugin via `lazy.nvim` (with a `build` hook) must automatically compile the Rust binary, initialize the default notes directory (`~/ink-notes` or `$XDG_DATA_HOME/ink/notes`), create the SQLite index, and work immediately with zero manual config.
2. **Plain Files as Source of Truth:** Every note is a standard `.md` file with YAML frontmatter on disk. SQLite (`index.db`) is strictly a rebuildable cache/index. If `index.db` is deleted, `ink` rebuilds it transparently on startup.
3. **Neovim is the Editor:** Do not build a custom text editor. Neovim handles editing, Treesitter, motions, and Markdown rendering. Rust handles indexing, querying, frontmatter mutations, file watching, and MCP.
4. **Minimal v1 Scope (Non-Goals):** Do *not* build custom E2EE cloud sync, a plugin marketplace, web clippers, or inline AI ghost-text. Users can sync plain Markdown files via Git or Syncthing.

---

## 2. Repository & Architecture Layout

Use a **monorepo** structure so users can point `lazy.nvim` directly at the repository URL and get both the Lua plugin and the Rust binary in one step.

```text
ink/
├── Cargo.toml                  # Cargo workspace root
├── README.md                   # Living user-facing overview & quickstart
├── docs/
│   ├── INSTALL.md              # Plug-and-play installation & troubleshooting
│   ├── USAGE.md                # Keymaps, workflows, Workspace View, MCP setup
│   └── ARCHITECTURE.md         # Internal design & JSON contract
├── crates/
│   ├── ink-core/               # Pure Rust library: FS, frontmatter, SQLite FTS5, queries
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── config.rs       # XDG paths, zero-config defaults
│   │       ├── model.rs        # Note, Notebook, Status, Tag structs
│   │       ├── parser.rs       # YAML frontmatter + Markdown task counter
│   │       ├── db.rs           # SQLite + FTS5 schema, migrations, queries
│   │       └── sync.rs         # Directory scanner & incremental re-indexer
│   └── ink-cli/                # Single binary `ink`: CLI (JSON API) + `ink mcp` server
│       ├── Cargo.toml
│       └── src/
│           ├── main.rs         # Clap CLI entry point
│           ├── commands.rs     # Subcommands outputting clean JSON
│           └── mcp.rs          # Model Context Protocol server over stdio
├── lua/
│   └── ink/                    # Neovim Lua plugin
│       ├── init.lua            # setup(), auto-binary discovery, default keymaps
│       ├── rpc.lua             # Async vim.system() wrapper around `ink --json`
│       ├── ui.lua              # 3-pane layout (Notebooks | Note List | Editor)
│       ├── picker.lua          # Telescope / Snacks / vim.ui.select integration
│       └── health.lua          # :checkhealth ink diagnostics
├── plugin/
│   └── ink.lua                 # User commands (:Ink, :InkSearch, :InkNew, :InkWorkspace)
├── doc/
│   └── ink.txt                 # Vimdoc help file (:help ink)
└── tests/                      # End-to-end integration tests
```

---

## 3. Data Model & Storage Specification

### 3.1 On-Disk Markdown Format
Notebooks map directly to **subdirectories** inside the notes root (e.g., `~/ink-notes/work/backend/auth-bug.md` -> notebook `work/backend`).

Every note has YAML frontmatter:

```markdown
---
id: "01J9X..."                 # ULID generated on creation
title: "Fix OAuth token refresh"
status: "active"               # active | on_hold | completed | dropped | none
tags: ["rust", "auth"]
pinned: false
created_at: "2026-01-15T10:00:00Z"
updated_at: "2026-01-15T11:30:00Z"
---

# Context
- [x] Reproduce token expiry
- [ ] Add retry backoff
```

* **Graceful Parsing:** If a user drops an existing `.md` file without frontmatter into the folder, `ink-core` must still index it (deriving `title` from the first `# Heading` or filename, `status: "none"`, `tags: []`).

### 3.2 SQLite + FTS5 Schema (`index.db`)
Stored at `$XDG_CACHE_HOME/ink/index.db`.

```sql
CREATE TABLE IF NOT EXISTS notes (
    id TEXT PRIMARY KEY,
    path TEXT UNIQUE NOT NULL,          -- Relative path from notes root
    notebook TEXT NOT NULL,             -- Relative dir path ("" for root)
    title TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'none',
    pinned INTEGER NOT NULL DEFAULT 0,
    tasks_total INTEGER NOT NULL DEFAULT 0,
    tasks_done INTEGER NOT NULL DEFAULT 0,
    snippet TEXT NOT NULL DEFAULT '',   -- First ~160 chars of body
    mtime INTEGER NOT NULL,             -- File modified timestamp for fast incremental sync
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS note_tags (
    note_id TEXT NOT NULL,
    tag TEXT NOT NULL,
    PRIMARY KEY (note_id, tag),
    FOREIGN KEY (note_id) REFERENCES notes(id) ON DELETE CASCADE
);

CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(
    title,
    body,
    tags,
    content='',
    tokenize='porter unicode61'
);
```

---

## 4. CLI & Neovim JSON Contract (`ink` binary)

All commands must execute in `< 20ms` on 5,000 notes, automatically run a fast `mtime`-based incremental sync before querying, and support `--json` for machine-readable output.

| Command | Behavior |
| :--- | :--- |
| `ink init` | Creates default notes dir, sample welcome note, and `index.db` if missing. Idempotent. |
| `ink notebooks --json` | Returns nested notebook tree with note counts and status breakdowns. |
| `ink list [--notebook <path>] [--status <s>] [--tag <t>] [--workspace <path>] --json` | Returns sorted notes (pinned first, then `updated_at DESC`) with `id`, `path`, `title`, `status`, `tags`, `tasks_done`, `tasks_total`, `snippet`. |
| `ink search <query> [--workspace <path>] --json` | Runs SQLite FTS5 query and returns ranked note metadata + match snippets. |
| `ink new <title> [--notebook <path>] [--status <s>] [--tags <a,b>] --json` | Creates the `.md` file with frontmatter, indexes it, and returns the absolute file path. |
| `ink set-status <path_or_id> <status> --json` | Updates frontmatter `status` and `updated_at` in-place without clobbering body content. |
| `ink sync` | Forces a full directory reconciliation against `index.db`. |
| `ink mcp` | Starts the Model Context Protocol server over `stdio`. |

---

## 5. MCP Server Specification (`ink mcp`)

Expose the local knowledge base to coding agents (Claude Code, Cursor, etc.) over `stdio` JSON-RPC 2.0:

### Tools to Implement
1. **`search_notes`**: `{ query: string, notebook?: string, status?: string, limit?: number }` -> Returns ranked notes with paths, statuses, and snippets.
2. **`read_note`**: `{ id_or_path: string }` -> Returns full Markdown content and parsed frontmatter.
3. **`create_note`**: `{ title: string, body: string, notebook?: string, status?: string, tags?: string[] }` -> Creates a new note and updates the index.
4. **`update_note_status`**: `{ id_or_path: string, status: "active" | "on_hold" | "completed" | "dropped" | "none" }` -> Updates status in frontmatter.
5. **`list_notebooks`**: `{}` -> Returns the notebook hierarchy and note counts.

---

## 6. Neovim Plugin Specification (`ink.nvim`)

### 6.1 Plug-and-Play Installation Target
The user must be able to install the entire stack with this single `lazy.nvim` block:

```lua
{
  "your-org/ink",
  build = "cargo build --release",
  config = function()
    require("ink").setup()
  end,
}
```

* `lua/ink/init.lua` must automatically locate the compiled binary in `<plugin_root>/target/release/ink` (falling back to `ink` in `$PATH`).
* Run `ink init` silently on first launch if the notes directory does not exist.

### 6.2 UI & Ergonomics
* **3-Pane Layout (`:Ink`):**
  * **Left Pane (Notebooks & Statuses):** Fixed width (~24 cols). Shows `All Notes`, Status filters (`Active`, `On Hold`, `Completed`, `Dropped`), and collapsible nested Notebooks with counts.
  * **Middle Pane (Note List):** Fixed width (~36 cols). Displays note cards: Title, Status icon/badge, `[2/4]` task counter, and colored tag virtual text.
  * **Right Pane (Editor):** Standard Neovim Markdown buffer. Saving (`:w`) triggers an async `ink sync` and refreshes the middle/left panes.
* **Workspace View (`:InkWorkspace`):** Locks the sidebar, note list, and search picker to a single notebook subtree (e.g., `work/project-a`).
* **Distraction-Free Mode (`<leader>iz`):** Closes the left and middle panes, leaving only the active Markdown buffer.
* **Fuzzy Picker (`:InkSearch`):** Auto-detects `telescope.nvim` or `snacks.nvim`; gracefully falls back to `vim.ui.select` if neither is installed.
* **Health Check (`:checkhealth ink`):** Verifies binary presence, Rust/Cargo version (if building), notes directory writability, SQLite index health, and optional rendering plugins (`render-markdown.nvim`, `diagram.nvim`).

---

## 7. Phased Implementation Plan & Testing Strategy

Execute the build strictly in phases. **Do not move to the next phase until all tests for the current phase pass and a clean commit is made.**

### Phase 1: Workspace Bootstrap & `ink-core` Data Layer
* **Build:** Set up Cargo workspace, `config.rs`, `model.rs`, `parser.rs` (YAML frontmatter + GFM task checkbox counter), and `db.rs` (SQLite + FTS5).
* **Test:**
  * Unit tests for frontmatter parsing (valid YAML, missing frontmatter, malformed YAML, task counting `- [ ]` / `- [x]`).
  * In-memory SQLite tests for FTS5 search ranking, tag filtering, and nested notebook queries.
* **Docs:** Create initial `README.md` and `docs/ARCHITECTURE.md`.

### Phase 2: Incremental Sync & `ink-cli`
* **Build:** Implement `sync.rs` (`mtime`-based incremental scan + deleted file cleanup) and all `ink` CLI subcommands with `--json` output.
* **Test:**
  * Integration tests using `tempfile::TempDir`: create notes, search via FTS5, update status in-place (verify body is untouched), delete a file on disk, and verify `sync` removes it from SQLite.
* **Docs:** Document all CLI flags and JSON schemas in `docs/USAGE.md`.

### Phase 3: Built-in MCP Server (`ink mcp`)
* **Build:** Implement `mcp.rs` over `stdio` supporting `initialize`, `tools/list`, and `tools/call` for all 5 tools.
* **Test:**
  * Integration test spawning `ink mcp` as a child process, piping newline-delimited JSON-RPC requests to `stdin`, and asserting valid JSON-RPC responses on `stdout`.
* **Docs:** Add copy-paste MCP config snippets for Claude Code / Cursor to `docs/USAGE.md`.

### Phase 4: Plug-and-Play Neovim Plugin (`lua/ink/`)
* **Build:** Implement `init.lua`, `rpc.lua` (async `vim.system`), `ui.lua` (3-pane layout + Workspace View + Distraction-Free toggle), `picker.lua`, `health.lua`, and `plugin/ink.lua`.
* **Test:**
  * Headless Neovim test script (`nvim --headless -u tests/minimal_init.lua -c "lua require('ink').setup(...)"`) verifying binary discovery, `:InkNew`, `:Ink` buffer creation, and `:checkhealth ink`.
* **Docs:** Write `docs/INSTALL.md`, `doc/ink.txt` (Vimdoc), and finalize `README.md` with keymap tables and quickstart.

---

## 8. Agent Operating Rules: Git & Living Documentation

### 8.1 Commit History Rules
Follow **Conventional Commits** strictly. Every commit must compile and pass all tests (`cargo test`).

* Format: `<type>(<scope>): <short imperative summary>`
* Allowed types: `feat`, `fix`, `refactor`, `test`, `docs`, `chore`
* Examples:
  * `chore(workspace): initialize cargo workspace for ink-core and ink-cli`
  * `feat(core): add YAML frontmatter parser and GFM task counter`
  * `feat(db): implement SQLite FTS5 schema and incremental mtime sync`
  * `feat(mcp): expose note search and CRUD tools over stdio`
  * `feat(nvim): implement 3-pane layout and workspace view`
  * `docs(install): add plug-and-play lazy.nvim and MCP setup guide`

**Never** squash everything into one giant commit at the end. Commit logically at the end of each sub-feature or phase.

### 8.2 Living Documentation Mandate
Documentation is part of the Definition of Done for every phase:
1. Whenever a CLI flag, keymap, or MCP tool is added or changed, update `README.md`, `docs/USAGE.md`, and `doc/ink.txt` in the **same commit** (or immediately following `docs(...)` commit).
2. Keep `docs/INSTALL.md` focused on the fastest possible path (zero-config `lazy.nvim` snippet + optional standalone `cargo install`).
3. Verify that every command shown in `README.md` actually works against the current build before finishing.