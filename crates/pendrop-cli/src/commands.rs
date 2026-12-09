use crate::mcp;
use clap::{Args, Parser, Subcommand};
use pendrop_core::db::Database;
use pendrop_core::model::{ListFilter, NotebookNode, PendropError, SearchQuery, Status};
use pendrop_core::sync::{
    self, CreateNoteInput, PinMode, sanitize_notebook_subpath,
};
use pendrop_core::PendropConfig;
use std::io::{self, Write};
use std::path::PathBuf;

/// Minimal Markdown note-taking engine and MCP server.
#[derive(Debug, Parser)]
#[command(name = "pendrop", version, about = "Fast Markdown note-taking CLI and MCP server")]
pub struct Cli {
    /// Override notes root directory (defaults to $PENDROP_NOTES_DIR or $XDG_DATA_HOME/pendrop/notes).
    #[arg(long, global = true, value_name = "PATH")]
    pub notes_dir: Option<PathBuf>,

    /// Override SQLite cache database path.
    #[arg(long, global = true, value_name = "PATH")]
    pub db_path: Option<PathBuf>,

    /// Emit machine-readable JSON output.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Initialize notes directory, welcome note, and SQLite index (idempotent).
    Init,

    /// Show nested notebook hierarchy with note counts and status breakdowns.
    Notebooks(NotebooksArgs),

    /// List notes sorted by pinned first, then updated_at descending.
    List(ListArgs),

    /// Search notes using SQLite FTS5 ranking and snippets.
    Search(SearchArgs),

    /// Create a new Markdown note with YAML frontmatter.
    New(NewArgs),

    /// Update a note's status in-place without clobbering body content.
    SetStatus(SetStatusArgs),

    /// Pin, unpin, or toggle a note's pinned state.
    Pin(PinArgs),

    /// Move a note to .trash/ (or permanently delete with --hard).
    Delete(DeleteArgs),

    /// Reconcile notes directory on disk against the SQLite index.
    Sync(SyncArgs),

    /// Start the Model Context Protocol server over stdio.
    Mcp(McpArgs),
}

#[derive(Debug, Args)]
pub struct NotebooksArgs {
    /// Scope notebook tree to a specific notebook subtree.
    #[arg(long, value_name = "PATH")]
    pub workspace: Option<String>,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Filter by notebook directory path.
    #[arg(long, value_name = "PATH")]
    pub notebook: Option<String>,

    /// Include nested child notebooks when filtering by --notebook.
    #[arg(long)]
    pub recursive: bool,

    /// Filter by note status (active, on_hold, completed, dropped, none).
    #[arg(long, value_name = "STATUS")]
    pub status: Option<String>,

    /// Filter by tag.
    #[arg(long, value_name = "TAG")]
    pub tag: Option<String>,

    /// Lock query to a notebook subtree.
    #[arg(long, value_name = "PATH")]
    pub workspace: Option<String>,
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    /// Search query text.
    pub query: String,

    /// Lock search to a notebook subtree.
    #[arg(long, value_name = "PATH")]
    pub workspace: Option<String>,

    /// Restrict search to a notebook path.
    #[arg(long, value_name = "PATH")]
    pub notebook: Option<String>,

    /// Include nested child notebooks when filtering by --notebook.
    #[arg(long)]
    pub recursive: bool,

    /// Filter search results by status.
    #[arg(long, value_name = "STATUS")]
    pub status: Option<String>,

    /// Maximum number of results to return.
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,

    /// Pass query directly to SQLite FTS5 MATCH without safe prefix tokenization.
    #[arg(long)]
    pub raw_fts: bool,
}

#[derive(Debug, Args)]
pub struct NewArgs {
    /// Title of the new note.
    pub title: String,

    /// Target notebook subdirectory relative to notes root.
    #[arg(long, value_name = "PATH")]
    pub notebook: Option<String>,

    /// Initial note status.
    #[arg(long, value_name = "STATUS", default_value = "none")]
    pub status: String,

    /// Comma-separated tags (e.g. rust,auth).
    #[arg(long, value_delimiter = ',', value_name = "TAGS")]
    pub tags: Vec<String>,

    /// Optional initial Markdown body content.
    #[arg(long, default_value = "")]
    pub body: String,

    /// Pin the newly created note.
    #[arg(long)]
    pub pin: bool,
}

#[derive(Debug, Args)]
pub struct SetStatusArgs {
    /// Note ULID, relative path, or unique filename.
    pub target: String,

    /// New status (active, on_hold, completed, dropped, none).
    pub status: String,
}

#[derive(Debug, Args)]
pub struct PinArgs {
    /// Note ULID, relative path, or unique filename.
    pub target: String,

    /// Unpin the note instead of pinning it.
    #[arg(long, conflicts_with = "toggle")]
    pub unpin: bool,

    /// Toggle the current pinned state.
    #[arg(long)]
    pub toggle: bool,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    /// Note ULID, relative path, or unique filename.
    pub target: String,

    /// Permanently delete the file instead of moving it to .trash/.
    #[arg(long)]
    pub hard: bool,
}

#[derive(Debug, Args)]
pub struct SyncArgs {
    /// Force full re-read and re-index of all Markdown files.
    #[arg(long)]
    pub full: bool,
}

#[derive(Debug, Args)]
pub struct McpArgs {
    /// Optional notebook subtree to scope all MCP tool calls.
    #[arg(long, value_name = "PATH")]
    pub workspace: Option<String>,
}

/// Execute the parsed CLI command and return exit status or error.
pub fn run(cli: Cli) -> Result<(), PendropError> {
    let config = PendropConfig::resolve(cli.notes_dir, cli.db_path)?;

    match cli.command {
        Command::Init => {
            let report = sync::init_vault(&config)?;
            if cli.json {
                print_json(&report)?;
            } else {
                emit_line(&format!(
                    "Initialized pendrop vault at {} (welcome={}, added={}, unchanged={})",
                    report.notes_dir,
                    report.created_welcome_note,
                    report.sync.added,
                    report.sync.unchanged
                ))?;
            }
        }
        Command::Notebooks(args) => {
            let workspace = parse_opt_notebook(args.workspace)?;
            let mut db = open_and_sync(&config, false)?;
            let tree = sync::list_notebooks_with_dirs(&config, &db, workspace.as_deref())?;
            let _ = &mut db;
            if cli.json {
                print_json(&tree)?;
            } else {
                print_notebook_tree(&tree, 0)?;
            }
        }
        Command::List(args) => {
            let filter = ListFilter {
                workspace: parse_opt_notebook(args.workspace)?,
                notebook: parse_opt_notebook(args.notebook)?,
                recursive: args.recursive,
                status: parse_opt_status(args.status)?,
                tag: args.tag,
            };
            let db = open_and_sync(&config, false)?;
            let notes = db.list_notes(&filter, Some(&config.notes_dir))?;
            if cli.json {
                print_json(&notes)?;
            } else {
                for note in &notes {
                    let pin = if note.pinned { "*" } else { " " };
                    emit_line(&format!(
                        "{} [{}] {} ({}/{}) - {}",
                        pin,
                        note.status,
                        note.title,
                        note.tasks_done,
                        note.tasks_total,
                        note.path
                    ))?;
                }
            }
        }
        Command::Search(args) => {
            let query = SearchQuery {
                query: args.query,
                workspace: parse_opt_notebook(args.workspace)?,
                notebook: parse_opt_notebook(args.notebook)?,
                recursive: args.recursive,
                status: parse_opt_status(args.status)?,
                limit: args.limit,
                raw_fts: args.raw_fts,
            };
            let db = open_and_sync(&config, false)?;
            let hits = db.search_notes(&query, Some(&config.notes_dir))?;
            if cli.json {
                print_json(&hits)?;
            } else {
                for hit in &hits {
                    emit_line(&format!(
                        "[{}] {} ({}) :: {}",
                        hit.note.status, hit.note.title, hit.note.path, hit.match_snippet
                    ))?;
                }
            }
        }
        Command::New(args) => {
            let status = args.status.parse::<Status>()?;
            let mut db = open_and_sync(&config, false)?;
            let created = sync::create_note(
                &config,
                &mut db,
                CreateNoteInput {
                    title: args.title,
                    body: args.body,
                    notebook: args.notebook,
                    status,
                    tags: args.tags,
                    pinned: args.pin,
                },
            )?;
            if cli.json {
                print_json(&created)?;
            } else if let Some(abs) = &created.abs_path {
                emit_line(abs)?;
            } else {
                emit_line(&created.path)?;
            }
        }
        Command::SetStatus(args) => {
            let status = args.status.parse::<Status>()?;
            let mut db = open_and_sync(&config, false)?;
            let updated = sync::set_note_status(&config, &mut db, &args.target, status)?;
            if cli.json {
                print_json(&updated)?;
            } else {
                emit_line(&format!("Updated {} status -> {}", updated.path, updated.status))?;
            }
        }
        Command::Pin(args) => {
            let mode = if args.unpin {
                PinMode::Unpin
            } else if args.toggle {
                PinMode::Toggle
            } else {
                PinMode::Pin
            };
            let mut db = open_and_sync(&config, false)?;
            let updated = sync::set_note_pinned(&config, &mut db, &args.target, mode)?;
            if cli.json {
                print_json(&updated)?;
            } else {
                emit_line(&format!("Updated {} pinned -> {}", updated.path, updated.pinned))?;
            }
        }
        Command::Delete(args) => {
            let mut db = open_and_sync(&config, false)?;
            let deleted = sync::delete_note(&config, &mut db, &args.target, args.hard)?;
            if cli.json {
                print_json(&deleted)?;
            } else if let Some(dest) = &deleted.trashed_to {
                emit_line(&format!("Moved {} -> {}", deleted.path, dest))?;
            } else {
                emit_line(&format!("Permanently deleted {}", deleted.path))?;
            }
        }
        Command::Sync(args) => {
            let report = open_and_sync_with_report(&config, args.full)?;
            if cli.json {
                print_json(&report)?;
            } else {
                emit_line(&format!(
                    "Synced {}: added={}, updated={}, deleted={}, unchanged={}, injected={}, backfilled={}, dedup={}, warnings={}",
                    config.notes_dir.display(),
                    report.added,
                    report.updated,
                    report.deleted,
                    report.unchanged,
                    report.frontmatter_injected,
                    report.frontmatter_backfilled,
                    report.ids_deduplicated,
                    report.warnings.len()
                ))?;
                for w in &report.warnings {
                    eprintln!("warning [{}]: {}", w.path, w.message);
                }
            }
        }
        Command::Mcp(args) => {
            mcp::run_stdio(&config, args.workspace)?;
        }
    }

    Ok(())
}

fn open_and_sync(config: &PendropConfig, full: bool) -> Result<Database, PendropError> {
    let mut db = Database::open(&config.db_path)?;
    let report = sync::sync_vault(&config.notes_dir, &mut db, full)?;
    for w in &report.warnings {
        eprintln!("pendrop warning [{}]: {}", w.path, w.message);
    }
    Ok(db)
}

fn open_and_sync_with_report(
    config: &PendropConfig,
    full: bool,
) -> Result<pendrop_core::SyncReport, PendropError> {
    let mut db = Database::open(&config.db_path)?;
    sync::sync_vault(&config.notes_dir, &mut db, full)
}

fn parse_opt_status(raw: Option<String>) -> Result<Option<Status>, PendropError> {
    match raw {
        Some(s) => Ok(Some(s.parse::<Status>()?)),
        None => Ok(None),
    }
}

fn parse_opt_notebook(raw: Option<String>) -> Result<Option<String>, PendropError> {
    match raw {
        Some(s) => Ok(Some(sanitize_notebook_subpath(&s)?)),
        None => Ok(None),
    }
}

fn emit_line(line: &str) -> Result<(), PendropError> {
    let mut out = io::stdout().lock();
    match writeln!(out, "{line}") {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(PendropError::Io(err)),
    }
}

fn print_json<T: serde::Serialize>(value: &T) -> Result<(), PendropError> {
    emit_line(&serde_json::to_string_pretty(value)?)
}

fn print_notebook_tree(node: &NotebookNode, depth: usize) -> Result<(), PendropError> {
    let indent = "  ".repeat(depth);
    let label = if node.path.is_empty() { "All Notes" } else { &node.name };
    emit_line(&format!(
        "{}{} ({} total, {} direct | active={}, on_hold={}, completed={}, dropped={})",
        indent,
        label,
        node.note_count,
        node.direct_count,
        node.status_counts.active,
        node.status_counts.on_hold,
        node.status_counts.completed,
        node.status_counts.dropped
    ))?;
    for child in &node.children {
        print_notebook_tree(child, depth + 1)?;
    }
    Ok(())
}
