# Architecture & Internal Design

## Workspace Layout

- `crates/pendrop-core`: Pure Rust library handling XDG path resolution, YAML frontmatter parsing/patching, GFM task counting, SQLite + FTS5 indexing, and directory synchronization.
- `crates/pendrop-cli`: Single `pendrop` executable wrapping `pendrop-core` with `--json` CLI subcommands and a line-delimited JSON-RPC 2.0 MCP server (`pendrop mcp`).
- `lua/pen/`, `plugin/pen.lua`, `doc/pen.txt`: Self-contained Neovim plugin (`pen.nvim`) communicating asynchronously with `pendrop` via `vim.system()`.

## Storage & Path Resolution

1. **Notes Root (`notes_dir`):**
   - Precedence: `--notes-dir` > `$PENDROP_NOTES_DIR` > `$XDG_DATA_HOME/pendrop/notes` > `~/.local/share/pendrop/notes`.
   - Subdirectories map directly to nested notebooks (e.g. `work/backend/auth.md` -> notebook `work/backend`).
   - Hidden files and directories (`.`-prefixed such as `.git/` and `.trash/`) and non-`.md` files are ignored during sync.
2. **SQLite Cache (`db_path`):**
   - Precedence: `--db-path` > `$PENDROP_DB_PATH` > `$XDG_CACHE_HOME/pendrop/index.db` (default vault) or `$XDG_CACHE_HOME/pendrop/vaults/<sha256_prefix>.db` (custom `--notes-dir` / `$PENDROP_NOTES_DIR` overrides).

## YAML Frontmatter & Graceful Parsing

Every managed note uses YAML frontmatter:

```markdown
---
id: "01J9X..."
title: "Fix OAuth token refresh"
status: "active"
tags: ["rust", "auth"]
pinned: false
created_at: "2026-01-15T10:00:00Z"
updated_at: "2026-01-15T11:30:00Z"
---
```

- **Missing frontmatter:** Sync automatically injects YAML frontmatter deriving `title` from the first `# Heading` (or filename stem) and defaulting `status: "none"`.
- **Partial frontmatter:** Sync backfills missing required keys while preserving any custom YAML keys and the exact Markdown body.
- **Duplicate IDs:** If a file is copied on disk with an existing `id`, sync mints a fresh ULID for the newly discovered copy.
- **Malformed YAML:** Files starting with `---` that fail YAML parsing are **never overwritten** on disk; they are indexed gracefully with fallback metadata and emit a sync warning.
- **GFM Task Counting:** Powered by `pulldown-cmark` with `ENABLE_TASKLISTS`, counting `- [ ]` / `- [x]` checkboxes while ignoring code fences.

## SQLite + FTS5 Schema

`pendrop-core` uses `rusqlite` (`bundled`) with external-content FTS5 (`content='notes'`, `content_rowid='rowid'`) and `porter unicode61` tokenization:

- `notes`: Metadata, `body`, `tags_text`, `mtime_ns`, and `size` for sub-second incremental sync.
- `note_tags`: Normalized `(note_id, tag)` pairs with `ON DELETE CASCADE`.
- `notes_fts`: External-content FTS5 index over `(title, body, tags_text)` synchronized via `AFTER INSERT`, `AFTER DELETE`, and `AFTER UPDATE` SQLite triggers, supporting `bm25(notes_fts, 5.0, 1.0, 2.0)` ranking and `snippet()`.
- `agent_dispatches`: Stores per-note `(last_content, last_content_hash, last_status, last_agent, last_run_at)` snapshots used by `pendrop watch` to compute feedback diffs and prevent self-trigger loops when agents update note context.

## Query & JSON Contract

- Default search tokenizes user input into alphanumeric terms with prefix matching (`"tok"*`), avoiding FTS5 syntax errors on hyphens/punctuation (`oauth-refresh`, `c++`), with `--raw-fts` available for explicit boolean FTS5 queries.
- `--workspace <path>` recursively restricts queries and notebook trees to a subtree (`notebook = path OR notebook LIKE 'path/%'`).
- `--notebook <path>` filters exact notebook matches unless `--recursive` is passed.
