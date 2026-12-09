# `pendrop` & `pen.nvim`

Fast, minimal, Inkdrop-inspired Markdown note-taking system and agentic knowledge base backed by a single Rust binary (`pendrop`) and a plug-and-play Neovim Lua plugin (`pen.nvim`).

## Core Philosophy

- **Plain Markdown as Source of Truth:** Every note is a standard `.md` file with YAML frontmatter stored in `$XDG_DATA_HOME/pendrop/notes` (overridable via `$PENDROP_NOTES_DIR` or `--notes-dir`).
- **Rebuildable SQLite FTS5 Index:** `index.db` (`$XDG_CACHE_HOME/pendrop/index.db`) is a disposable cache rebuilt transparently from disk using nanosecond `mtime` + file size checks.
- **Neovim-First Editing + Agentic MCP:** Neovim (`pen.nvim`) handles editing, motions, Treesitter, and rendering; `pendrop` handles indexing, querying, frontmatter mutations, and exposing notes over Model Context Protocol (`pendrop mcp`).

## Status & Implementation Phases

- [x] **Phase 1:** Cargo workspace & `pendrop-core` (`config`, `model`, YAML frontmatter parser, GFM task counter, SQLite FTS5 index)
- [x] **Phase 2:** Incremental `mtime` directory sync & `pendrop` CLI (`--json`)
- [ ] **Phase 3:** Built-in stdio MCP server (`pendrop mcp`)
- [ ] **Phase 4:** Plug-and-play Neovim plugin (`pen.nvim`)

## Documentation

- [Architecture & SQLite Schema](docs/ARCHITECTURE.md)
- [CLI & Query Usage](docs/USAGE.md)
- [Project Specification](docs/SPEC.md)
