# Install Fountain.nvim

See [Fountain setup and first steps](../README.md) for the plugin. To try a checkout with a clean Neovim configuration, run these commands from the repository root.

```sh
cargo build --release --locked
nvim -u NONE --cmd 'set runtimepath^=.' -c 'runtime plugin/fountain.lua' -c Fountain
```

The following instructions are for the older Pen interface, which shares the Rust helper and note format. Use one interface per Neovim session.

# Installation & Setup (`pendrop` + `pen.nvim`)

## Prerequisites

- **Neovim** `>= 0.10` (for `vim.system()`)
- **Rust & Cargo** (`rustc` / `cargo` on `$PATH`, e.g., via `mise use -g rust@stable` or `rustup`)
- A C compiler (`gcc` / `cc`) to compile bundled SQLite (`rusqlite`)

---

## Plug-and-Play via `lazy.nvim` (Recommended)

Add this single plugin spec to your LazyVim / `lazy.nvim` configuration:

```lua
{
  "anynomousfriend/Fountain",
  build = "cargo build --release",
  config = function()
    require("pen").setup()
  end,
}
```

Or if testing from a local checkout:

```lua
{
  dir = vim.fn.expand("~/Projects/Fountain"),
  name = "pen.nvim",
  build = "cargo build --release",
  config = function()
    require("pen").setup()
  end,
}
```

### What happens on first launch?
1. `lazy.nvim` compiles `target/release/pendrop`.
2. `require("pen").setup()` automatically finds `target/release/pendrop` (falling back to `target/debug/pendrop` or `pendrop` in `$PATH`).
3. If `$XDG_DATA_HOME/pendrop/notes` does not exist yet, `pendrop init` runs silently to create the vault, `welcome.md`, and `$XDG_CACHE_HOME/pendrop/index.db`.

---

## Optional Standalone CLI Installation

To install `pendrop` globally onto `$PATH` (useful for terminal workflows and `pendrop mcp` configs):

```bash
cargo install --path crates/pendrop-cli
```

---

## Troubleshooting

1. **Run `:checkhealth pen`** inside Neovim to inspect binary discovery, Cargo availability, notes directory permissions, SQLite index health, and picker/rendering plugins.
2. **`cargo` not found during `lazy.nvim` build:** Ensure `~/.cargo/bin` or your `mise` shims are exported in your login shell `$PATH`.
3. **Resetting the cache:** Delete `$XDG_CACHE_HOME/pendrop/index.db` and run `pendrop sync` (or `:PenSync`); all Markdown files on disk remain untouched and the FTS5 index rebuilds automatically.
