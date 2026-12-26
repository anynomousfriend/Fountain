# CLI & Query Usage (`pendrop`)

## Global Options

All subcommands accept the following flags (either before or after the subcommand name):

- `--notes-dir <PATH>`: Override notes root directory (defaults to `.pendrop/notes` in `open`/`watch` project mode, or `$PENDROP_NOTES_DIR` / `$XDG_DATA_HOME/pendrop/notes`).
- `--db-path <PATH>`: Override SQLite index cache path (defaults to `.pendrop/index.db` in project mode, or `$PENDROP_DB_PATH` / `$XDG_CACHE_HOME/pendrop/index.db`).
- `--json`: Output machine-readable JSON on `stdout` (errors emit `{"error":"..."}` on `stderr` with exit code `1`).
- `--agent <NAME>`: Select or override the AI agent (`agy`, `opencode`, `pi`, `claude`, `codex`, `gemini`, `custom`, `none`).
- `--agent-cmd <CMD>`: Custom shell command or executable used when `--agent custom` is active.
- `--reselect`: Prompt again to pick which installed AI CLI to save in `.pendrop/config.json`.
- `--no-nvim`: Run `pendrop watch` directly in the terminal without launching Neovim.

---

## Subcommands

### `pendrop` / `pendrop open [DIR]`
Initializes `<DIR>/.pendrop/` (`notes/specs/`, `notes/feedback/`, `index.db`, and informational `welcome.md` with `status: none`), detects installed AI CLIs on `$PATH` (`agy`, `opencode`, `pi`, `claude`, `codex`, `gemini`), saves your selection in `.pendrop/config.json`, and opens Neovim with `pen.nvim` + a clean vertical split pane running the interactive AI CLI directly (e.g. `agy`, `opencode`, `pi`). Saving `active` notes (`:w` or `:PenShip`) computes diffs via `pendrop prepare-dispatch` and sends prompts directly into the live pane without self-triggering when the agent updates note context on disk.

### `pendrop watch [OPTIONS]`
Polls active notes (`status: active`) that contain specification content beyond an H1 title. After the debounce window (default `1200ms`), computes a line diff from the previous dispatched snapshot (`agent_dispatches` table in SQLite), sends the spec or newly added feedback to the selected AI agent, and snapshots post-run content so agent updates to checkboxes or `## Agent Context` do not self-trigger a loop.
- `--project-dir <PATH>`: Working directory where the AI agent executes.
- `--debounce-ms <MS>`: Override save debounce window.
- `--poll-ms <MS>`: Polling interval in milliseconds (default `350`).
- `--once`: Run a single cycle and exit (outputs JSON summary with `--json`).

### `pendrop agents [--json]`
Lists installed AI coding CLIs discovered on `$PATH`.

### `pendrop update <TARGET> [OPTIONS] [--json]`
Updates an existing note's body, appended context section, status, or tags in-place and re-indexes SQLite.
- `--body <TEXT>`: Replace the Markdown body content.
- `--append-section <TEXT>`: Append a Markdown section cleanly (e.g., `## Agent Context`).
- `--status <STATUS>`: Update frontmatter status.
- `--tags <A,B>`: Replace tags.

### `pendrop init`
Creates the notes directory, writes a sample `welcome.md` if no Markdown notes exist yet, and builds the SQLite index. Idempotent.

### `pendrop notebooks [--workspace <PATH>] [--json]`
Returns the nested notebook tree with recursive `note_count`, `direct_count`, and per-status counts (`active`, `on_hold`, `completed`, `dropped`, `none`).

### `pendrop list [OPTIONS] [--json]`
Lists notes sorted with `pinned: true` first, then `updated_at DESC`.
- `--workspace <PATH>`: Recursively scope to `<PATH>` and its descendant sub-notebooks.
- `--notebook <PATH>`: Filter to a specific notebook directory (`""` for root).
- `--recursive`: Include descendant sub-notebooks when filtering by `--notebook`.
- `--status <STATUS>`: Filter by `active`, `on_hold`, `completed`, `dropped`, or `none`.
- `--tag <TAG>`: Filter by exact tag.

### `pendrop search <QUERY> [OPTIONS] [--json]`
Searches `title`, `body`, and `tags` using SQLite FTS5 (`bm25` ranking + `match_snippet`).
- Default query parsing tokenizes punctuation (e.g. `oauth-refresh`) into safe prefix terms (`"oauth"* "refresh"*`).
- `--raw-fts`: Pass `<QUERY>` directly to FTS5 `MATCH`.
- `--workspace <PATH>`, `--notebook <PATH>`, `--recursive`, `--status <STATUS>`, `--limit <N>`.

### `pendrop new <TITLE> [OPTIONS] [--json]`
Creates a slugified `.md` file with ULID YAML frontmatter, indexes it immediately, and prints the absolute file path (or full `NoteMetadata` JSON including `abs_path`).
- `--notebook <PATH>`: Target notebook subdirectory relative to notes root.
- `--status <STATUS>`: Initial status (default `none`).
- `--tags <A,B>`: Comma-separated tag list.
- `--body <TEXT>`: Initial Markdown body.
- `--pin`: Create note pinned.

### `pendrop set-status <TARGET> <STATUS> [--json]`
Updates YAML frontmatter `status` and `updated_at` in-place while preserving custom YAML keys and exact body bytes. `<TARGET>` accepts a ULID, relative path, or unique filename.

### `pendrop pin <TARGET> [--unpin | --toggle] [--json]`
Updates YAML frontmatter `pinned` and `updated_at` in-place.

### `pendrop delete <TARGET> [--hard] [--json]`
Moves `<TARGET>` to `<notes_dir>/.trash/` and removes it from SQLite. Pass `--hard` to delete permanently from disk.

### `pendrop sync [--full] [--json]`
Reconciles disk files with `index.db` using `(mtime_ns, size)` incremental detection (`--full` forces re-parsing all files). Auto-injects missing frontmatter, backfills partial frontmatter, deduplicates copied ULIDs, and reports warnings for malformed YAML files without overwriting them.

---

## JSON Schema Examples

### `NoteMetadata` (`pendrop list --json`, `pendrop new --json`, `pendrop set-status --json`)
```json
{
  "id": "01J9X...",
  "path": "work/backend/fix-oauth-token-refresh.md",
  "abs_path": "/home/user/.local/share/pendrop/notes/work/backend/fix-oauth-token-refresh.md",
  "notebook": "work/backend",
  "title": "Fix OAuth token refresh",
  "status": "active",
  "tags": ["rust", "auth"],
  "pinned": false,
  "tasks_done": 1,
  "tasks_total": 2,
  "snippet": "Context ...",
  "created_at": "2026-01-15T10:00:00Z",
  "updated_at": "2026-01-15T11:30:00Z"
}
```

### `SearchHit` (`pendrop search ... --json`)
Extends `NoteMetadata` with:
- `"rank"`: `f64` BM25 score (lower/more negative = stronger match)
- `"match_snippet"`: Highlighted FTS5 match snippet

---

## MCP Server (`pendrop mcp`)

Start the Model Context Protocol JSON-RPC 2.0 server over `stdio` (optionally scoped to a workspace subtree):

```bash
pendrop mcp
# Or scoped to a single notebook subtree:
pendrop mcp --workspace work/backend
```

### Exposed Tools
1. **`search_notes`**: `{ query: string, notebook?: string, status?: string, limit?: number }`
2. **`read_note`**: `{ id_or_path: string }`
3. **`create_note`**: `{ title: string, body: string, notebook?: string, status?: string, tags?: string[] }`
4. **`update_note`**: `{ id_or_path: string, body?: string, append_section?: string, status?: string, tags?: string[] }`
5. **`update_note_status`**: `{ id_or_path: string, status: "active" | "on_hold" | "completed" | "dropped" | "none" }`
6. **`list_notebooks`**: `{}`
7. **`list_notes`**: `{ notebook?: string, recursive?: boolean, status?: string, tag?: string }`

### Client Setup (Claude Code / Cursor)

**Claude Code (`~/.claude.json` or `.mcp.json`):**
```json
{
  "mcpServers": {
    "pendrop": {
      "command": "/path/to/pendrop",
      "args": ["mcp"]
    }
  }
}
```

**Cursor (`.cursor/mcp.json`):**
```json
{
  "mcpServers": {
    "pendrop": {
      "command": "/path/to/pendrop",
      "args": ["mcp", "--workspace", "work"]
    }
  }
}
```
