use crate::{agents, launcher, mcp, watch};
use clap::{Args, Parser, Subcommand};
use pendrop_core::db::Database;
use pendrop_core::model::{ListFilter, NotebookNode, PendropError, SearchQuery, Status};
use pendrop_core::sync::{
    self, CreateNoteInput, PinMode, UpdateNoteInput, sanitize_notebook_subpath,
};
use pendrop_core::PendropConfig;
use std::io::{self, Write};
use std::path::PathBuf;

/// Minimal Markdown note-taking engine and MCP server.
#[derive(Debug, Parser)]
#[command(name = "pendrop", version, about = "Fast Markdown note-taking CLI, agentic project workspace, and MCP server")]
pub struct Cli {
    /// Override notes root directory (defaults to .pendrop/notes in project mode, or $PENDROP_NOTES_DIR / XDG).
    #[arg(long, global = true, value_name = "PATH")]
    pub notes_dir: Option<PathBuf>,

    /// Override SQLite cache database path.
    #[arg(long, global = true, value_name = "PATH")]
    pub db_path: Option<PathBuf>,

    /// Emit machine-readable JSON output.
    #[arg(long, global = true)]
    pub json: bool,

    /// Select or override the AI agent CLI (`agy`, `opencode`, `pi`, `claude`, `codex`, `gemini`, `custom`, `none`).
    #[arg(long, global = true, value_name = "NAME")]
    pub agent: Option<String>,

    /// Custom shell command or executable when using `--agent custom` (or overriding default command).
    #[arg(long, global = true, value_name = "CMD")]
    pub agent_cmd: Option<String>,

    /// Prompt again to choose which installed AI agent to use for this folder.
    #[arg(long, global = true)]
    pub reselect: bool,

    /// Launch only the terminal watcher without opening Neovim.
    #[arg(long, global = true)]
    pub no_nvim: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Open the project workspace (`.pendrop/notes`), select an AI agent, and launch Neovim + watcher.
    Open(OpenArgs),

    /// Watch active notes and dispatch specs/feedback changes to the selected AI agent.
    Watch(WatchArgs),

    /// Internal helper: compute diff/message and snapshot a note before sending to an interactive pane.
    PrepareDispatch(PrepareDispatchArgs),

    /// Internal helper: snapshot an externally modified note so agent context edits do not appear as user diffs.
    Snapshot(SnapshotArgs),

    /// Detect installed AI coding agent CLIs on $PATH.
    Agents,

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

    /// Update an existing note's body, appended context section, status, or tags.
    Update(UpdateArgs),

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

#[derive(Debug, Args, Default)]
pub struct OpenArgs {
    /// Target project folder (defaults to current working directory).
    pub dir: Option<PathBuf>,

    /// Launch Neovim with `-u NONE` (skip user config).
    #[arg(long)]
    pub clean_nvim: bool,
}

#[derive(Debug, Args)]
pub struct WatchArgs {
    /// Project working directory where the AI agent executes (defaults to current directory).
    #[arg(long, value_name = "PATH")]
    pub project_dir: Option<PathBuf>,

    /// Debounce window in milliseconds before dispatching after a file save.
    #[arg(long, value_name = "MS")]
    pub debounce_ms: Option<u64>,

    /// Polling interval in milliseconds.
    #[arg(long, default_value_t = 350, value_name = "MS")]
    pub poll_ms: u64,

    /// Run a single watch/dispatch pass and exit.
    #[arg(long)]
    pub once: bool,
}

#[derive(Debug, Args)]
pub struct PrepareDispatchArgs {
    /// Note ULID, relative path, or file path.
    pub target: String,

    /// Dispatch even if status is not `active`, body is empty, or snapshot is unchanged.
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct SnapshotArgs {
    /// Note ULID, relative path, or file path.
    pub target: String,
}

#[derive(Debug, Args)]
pub struct UpdateArgs {
    /// Note ULID, relative path, or unique filename.
    pub target: String,

    /// Replace the Markdown body content.
    #[arg(long, value_name = "TEXT")]
    pub body: Option<String>,

    /// Append a Markdown section cleanly to the note body (e.g. `## Agent Context...`).
    #[arg(long, value_name = "TEXT")]
    pub append_section: Option<String>,

    /// Update status (`active`, `on_hold`, `completed`, `dropped`, `none`).
    #[arg(long, value_name = "STATUS")]
    pub status: Option<String>,

    /// Replace comma-separated tags.
    #[arg(long, value_delimiter = ',', value_name = "TAGS")]
    pub tags: Option<Vec<String>>,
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
    let command = cli.command.unwrap_or_else(|| Command::Open(OpenArgs::default()));

    match command {
        Command::Open(args) => {
            return launcher::run_open(
                cli.notes_dir,
                cli.db_path,
                launcher::LaunchOptions {
                    dir: args.dir,
                    agent: cli.agent,
                    agent_cmd: cli.agent_cmd,
                    reselect: cli.reselect,
                    no_nvim: cli.no_nvim,
                    clean_nvim: args.clean_nvim,
                },
            );
        }
        Command::Watch(args) => {
            let project_dir = match args.project_dir {
                Some(d) => d,
                None => std::env::current_dir()?,
            };
            let project_dir = std::fs::canonicalize(&project_dir).unwrap_or(project_dir);
            let default_notes = project_dir.join(".pendrop/notes");
            let default_db = project_dir.join(".pendrop/index.db");
            let cfg = if cli.notes_dir.is_some() || cli.db_path.is_some() {
                PendropConfig::resolve(cli.notes_dir, cli.db_path)?
            } else if default_notes.exists() || project_dir.join(".pendrop/config.json").exists() {
                PendropConfig::from_paths(default_notes, default_db)
            } else {
                PendropConfig::resolve(None, None)?
            };
            let stats = watch::run_watch(
                &cfg,
                &watch::WatchOptions {
                    project_dir,
                    agent_override: cli.agent,
                    agent_cmd_override: cli.agent_cmd,
                    debounce_ms: args.debounce_ms,
                    poll_ms: args.poll_ms,
                    once: args.once,
                    json_mode: cli.json,
                },
            )?;
            if cli.json {
                print_json(&serde_json::json!({
                    "dispatched": stats.dispatched,
                    "skipped_drafts": stats.skipped_drafts,
                    "waiting_debounce": stats.waiting_debounce,
                    "failed": stats.failed,
                }))?;
            }
            return Ok(());
        }
        Command::Agents => {
            let detected = agents::detect_installed_agents();
            if cli.json {
                print_json(&detected)?;
            } else if detected.is_empty() {
                emit_line("No known AI agent CLIs found on $PATH (checked: agy, opencode, pi, claude, codex, gemini).")?;
            } else {
                for item in &detected {
                    emit_line(&format!("{} ({}) -> {}", item.id, item.display_name, item.path))?;
                }
            }
            return Ok(());
        }
        _ => {}
    }

    let config = PendropConfig::resolve(cli.notes_dir, cli.db_path)?;
    let is_agent_run = std::env::var_os("PENDROP_AGENT_RUN").is_some();

    match command {
        Command::Open(_) | Command::Watch(_) | Command::Agents => unreachable!(),
        Command::PrepareDispatch(args) => {
            let agent_name = cli.agent.unwrap_or_else(|| "interactive-agent".to_string());
            let prepared = watch::prepare_interactive_dispatch(
                &config,
                &args.target,
                &agent_name,
                args.force,
            )?;
            if cli.json {
                print_json(&prepared)?;
            } else if let Some(msg) = prepared.message {
                emit_line(&msg)?;
            }
        }
        Command::Snapshot(args) => {
            let mut db = open_and_sync(&config, false)?;
            let _ = &mut db;
            let agent_name = cli.agent.unwrap_or_else(|| "interactive-agent".to_string());
            let snap = sync::record_agent_snapshot(&config, &db, &args.target, &agent_name)?;
            if cli.json {
                print_json(&snap)?;
            } else {
                emit_line(&format!("Snapshotted {}", snap.last_path))?;
            }
        }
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
            if is_agent_run {
                let _ = sync::record_agent_snapshot(&config, &db, &created.id, "cli-agent");
            }
            if cli.json {
                print_json(&created)?;
            } else if let Some(abs) = &created.abs_path {
                emit_line(abs)?;
            } else {
                emit_line(&created.path)?;
            }
        }
        Command::Update(args) => {
            let status = parse_opt_status(args.status)?;
            let mut db = open_and_sync(&config, false)?;
            let updated = sync::update_note(
                &config,
                &mut db,
                &args.target,
                UpdateNoteInput {
                    body: args.body,
                    append_section: args.append_section,
                    status,
                    tags: args.tags,
                },
            )?;
            if is_agent_run {
                let _ = sync::record_agent_snapshot(&config, &db, &updated.metadata.id, "cli-agent");
            }
            if cli.json {
                print_json(&updated)?;
            } else {
                emit_line(&format!(
                    "Updated {} (status={})",
                    updated.metadata.path, updated.metadata.status
                ))?;
            }
        }
        Command::SetStatus(args) => {
            let status = args.status.parse::<Status>()?;
            let mut db = open_and_sync(&config, false)?;
            let updated = sync::set_note_status(&config, &mut db, &args.target, status)?;
            if is_agent_run {
                let _ = sync::record_agent_snapshot(&config, &db, &updated.id, "cli-agent");
            }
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
