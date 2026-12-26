use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Workflow status of a note, matching Inkdrop-style task states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    OnHold,
    Completed,
    Dropped,
    #[default]
    None,
}

impl Status {
    /// Returns the canonical snake_case string representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            Status::Active => "active",
            Status::OnHold => "on_hold",
            Status::Completed => "completed",
            Status::Dropped => "dropped",
            Status::None => "none",
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Status {
    type Err = PendropError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "active" => Ok(Status::Active),
            "on_hold" | "on-hold" | "onhold" => Ok(Status::OnHold),
            "completed" | "complete" | "done" => Ok(Status::Completed),
            "dropped" | "drop" => Ok(Status::Dropped),
            "none" | "" => Ok(Status::None),
            other => Err(PendropError::InvalidStatus(other.to_string())),
        }
    }
}

/// Core metadata fields stored in note YAML frontmatter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteFrontmatter {
    pub id: String,
    pub title: String,
    pub status: Status,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Indexed note summary returned by list and query operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteMetadata {
    pub id: String,
    /// Relative path from the notes root using `/` separators.
    pub path: String,
    /// Absolute path on disk when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abs_path: Option<String>,
    /// Relative notebook directory path (`""` for notes at root).
    pub notebook: String,
    pub title: String,
    pub status: Status,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub tasks_done: u32,
    pub tasks_total: u32,
    pub snippet: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Full note document including parsed frontmatter JSON and Markdown body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteDocument {
    #[serde(flatten)]
    pub metadata: NoteMetadata,
    pub frontmatter: BTreeMap<String, serde_json::Value>,
    pub body: String,
}

/// Ranked FTS5 search hit with match snippet and BM25 score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    #[serde(flatten)]
    pub note: NoteMetadata,
    pub rank: f64,
    pub match_snippet: String,
}

/// Per-status counts aggregated for a notebook or subtree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StatusBreakdown {
    pub active: usize,
    pub on_hold: usize,
    pub completed: usize,
    pub dropped: usize,
    pub none: usize,
}

impl StatusBreakdown {
    /// Increment the counter corresponding to `status`.
    pub fn record(&mut self, status: Status, count: usize) {
        match status {
            Status::Active => self.active += count,
            Status::OnHold => self.on_hold += count,
            Status::Completed => self.completed += count,
            Status::Dropped => self.dropped += count,
            Status::None => self.none += count,
        }
    }

    /// Add another breakdown's counts into this one.
    pub fn merge(&mut self, other: &Self) {
        self.active += other.active;
        self.on_hold += other.on_hold;
        self.completed += other.completed;
        self.dropped += other.dropped;
        self.none += other.none;
    }

    /// Total notes across all statuses.
    pub fn total(&self) -> usize {
        self.active + self.on_hold + self.completed + self.dropped + self.none
    }
}

/// Hierarchical notebook tree node returned by `pendrop notebooks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotebookNode {
    /// Leaf folder name (or `"root"` for top-level container when returned).
    pub name: String,
    /// Relative directory path (`""` for root).
    pub path: String,
    /// Total notes in this notebook and all descendant sub-notebooks.
    pub note_count: usize,
    /// Notes directly inside this notebook directory.
    pub direct_count: usize,
    /// Recursive status counts across this notebook and its children.
    pub status_counts: StatusBreakdown,
    /// Direct status counts for this notebook only.
    pub direct_status_counts: StatusBreakdown,
    pub children: Vec<NotebookNode>,
}

/// Non-fatal issue encountered while scanning or parsing a note during sync.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncWarning {
    pub path: String,
    pub message: String,
}

/// Summary statistics from an incremental or full directory sync.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SyncReport {
    pub added: usize,
    pub updated: usize,
    pub deleted: usize,
    pub unchanged: usize,
    pub frontmatter_injected: usize,
    pub frontmatter_backfilled: usize,
    pub ids_deduplicated: usize,
    pub warnings: Vec<SyncWarning>,
}

/// Parameters for listing notes from SQLite.
#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    pub workspace: Option<String>,
    pub notebook: Option<String>,
    pub recursive: bool,
    pub status: Option<Status>,
    pub tag: Option<String>,
}

/// Parameters for searching notes via FTS5.
#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    pub query: String,
    pub workspace: Option<String>,
    pub notebook: Option<String>,
    pub recursive: bool,
    pub status: Option<Status>,
    pub limit: Option<usize>,
    pub raw_fts: bool,
}

/// Snapshot of the last note state processed by an AI agent run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDispatchRecord {
    pub note_id: String,
    pub last_path: String,
    pub last_content: String,
    pub last_content_hash: String,
    pub last_status: Status,
    pub last_agent: String,
    pub last_run_at: String,
}

/// Errors produced by `pendrop-core`.
#[derive(Debug, Error)]
pub enum PendropError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("YAML error: {0}")]
    Yaml(#[from] serde_yaml_ng::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("invalid status '{0}' (expected active, on_hold, completed, dropped, or none)")]
    InvalidStatus(String),

    #[error("note not found: {0}")]
    NotFound(String),

    #[error("ambiguous note identifier '{0}': matches {1}")]
    AmbiguousIdentifier(String, String),

    #[error("invalid path '{0}': {1}")]
    InvalidPath(String, String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("unable to determine home directory for XDG paths")]
    MissingHomeDir,
}
