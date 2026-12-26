use crate::model::{
    AgentDispatchRecord, ListFilter, NoteMetadata, NotebookNode, PendropError, SearchHit,
    SearchQuery, Status, StatusBreakdown,
};
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const SCHEMA_VERSION: &str = "2";
const TAG_SEP: char = '\x1f';

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS notes (
    id TEXT PRIMARY KEY,
    path TEXT UNIQUE NOT NULL,
    notebook TEXT NOT NULL,
    title TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'none',
    pinned INTEGER NOT NULL DEFAULT 0,
    tasks_total INTEGER NOT NULL DEFAULT 0,
    tasks_done INTEGER NOT NULL DEFAULT 0,
    snippet TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL DEFAULT '',
    tags_text TEXT NOT NULL DEFAULT '',
    tags_raw TEXT NOT NULL DEFAULT '',
    mtime_ns INTEGER NOT NULL,
    size INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_notes_notebook ON notes(notebook);
CREATE INDEX IF NOT EXISTS idx_notes_status ON notes(status);
CREATE INDEX IF NOT EXISTS idx_notes_pinned_updated ON notes(pinned DESC, updated_at DESC);

CREATE TABLE IF NOT EXISTS note_tags (
    note_id TEXT NOT NULL,
    tag TEXT NOT NULL,
    PRIMARY KEY (note_id, tag),
    FOREIGN KEY (note_id) REFERENCES notes(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_note_tags_tag ON note_tags(tag);

CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(
    title,
    body,
    tags_text,
    content='notes',
    content_rowid='rowid',
    tokenize='porter unicode61'
);

CREATE TRIGGER IF NOT EXISTS notes_ai AFTER INSERT ON notes BEGIN
    INSERT INTO notes_fts(rowid, title, body, tags_text)
    VALUES (new.rowid, new.title, new.body, new.tags_text);
END;

CREATE TRIGGER IF NOT EXISTS notes_ad AFTER DELETE ON notes BEGIN
    INSERT INTO notes_fts(notes_fts, rowid, title, body, tags_text)
    VALUES ('delete', old.rowid, old.title, old.body, old.tags_text);
END;

CREATE TRIGGER IF NOT EXISTS notes_au AFTER UPDATE OF title, body, tags_text ON notes BEGIN
    INSERT INTO notes_fts(notes_fts, rowid, title, body, tags_text)
    VALUES ('delete', old.rowid, old.title, old.body, old.tags_text);
    INSERT INTO notes_fts(rowid, title, body, tags_text)
    VALUES (new.rowid, new.title, new.body, new.tags_text);
END;

CREATE TABLE IF NOT EXISTS agent_dispatches (
    note_id TEXT PRIMARY KEY,
    last_path TEXT NOT NULL,
    last_content TEXT NOT NULL,
    last_content_hash TEXT NOT NULL,
    last_status TEXT NOT NULL,
    last_agent TEXT NOT NULL,
    last_run_at TEXT NOT NULL
);
"#;

/// Cached file stat snapshot stored per note path for fast incremental sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CachedFileState {
    pub mtime_ns: i64,
    pub size: i64,
}

/// Complete record payload used to insert or update a note in SQLite.
#[derive(Debug, Clone)]
pub struct NoteUpsert {
    pub id: String,
    pub path: String,
    pub notebook: String,
    pub title: String,
    pub status: Status,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub tasks_total: u32,
    pub tasks_done: u32,
    pub snippet: String,
    pub body: String,
    pub mtime_ns: i64,
    pub size: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// SQLite + FTS5 index wrapper.
pub struct Database {
    conn: Connection,
}

impl Database {
    /// Open (or create) the SQLite index database at `path` and ensure schema is initialized.
    pub fn open(path: &Path) -> Result<Self, PendropError> {
        let already_exists = path.exists();
        if !already_exists && let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let mut db = Self { conn };
        db.configure_pragmas(!already_exists)?;
        db.init_schema()?;
        Ok(db)
    }

    /// Open an isolated in-memory SQLite database (primarily for tests).
    pub fn open_in_memory() -> Result<Self, PendropError> {
        let conn = Connection::open_in_memory()?;
        let mut db = Self { conn };
        db.configure_pragmas(false)?;
        db.init_schema()?;
        Ok(db)
    }

    fn configure_pragmas(&mut self, set_wal: bool) -> Result<(), PendropError> {
        self.conn.busy_timeout(std::time::Duration::from_secs(5))?;
        self.conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")?;
        if set_wal {
            let _: String = self
                .conn
                .query_row("PRAGMA journal_mode = WAL;", [], |row| row.get(0))?;
        }
        Ok(())
    }

    fn init_schema(&mut self) -> Result<(), PendropError> {
        let existing_version: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .optional()
            .unwrap_or(None);

        if existing_version.as_deref() == Some(SCHEMA_VERSION) {
            self.conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS agent_dispatches (
                    note_id TEXT PRIMARY KEY,
                    last_path TEXT NOT NULL,
                    last_content TEXT NOT NULL,
                    last_content_hash TEXT NOT NULL,
                    last_status TEXT NOT NULL,
                    last_agent TEXT NOT NULL,
                    last_run_at TEXT NOT NULL
                );",
            )?;
            return Ok(());
        }

        if existing_version.is_some() {
            self.conn.execute_batch(
                "DROP TRIGGER IF EXISTS notes_ai;
                 DROP TRIGGER IF EXISTS notes_ad;
                 DROP TRIGGER IF EXISTS notes_au;
                 DROP TABLE IF EXISTS notes_fts;
                 DROP TABLE IF EXISTS note_tags;
                 DROP TABLE IF EXISTS notes;
                 DROP TABLE IF EXISTS meta;",
            )?;
        }

        let _: String = self
            .conn
            .query_row("PRAGMA journal_mode = WAL;", [], |row| row.get(0))
            .unwrap_or_default();
        self.conn.execute_batch(SCHEMA_SQL)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', ?1)",
            [SCHEMA_VERSION],
        )?;
        Ok(())
    }

    /// Begin a write transaction on the underlying SQLite connection.
    pub fn transaction(&mut self) -> Result<Transaction<'_>, PendropError> {
        Ok(self.conn.transaction()?)
    }

    /// Load all `(id -> path)` pairs currently indexed in SQLite.
    pub fn load_all_ids(&self) -> Result<HashMap<String, String>, PendropError> {
        let mut stmt = self.conn.prepare("SELECT id, path FROM notes")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut map = HashMap::new();
        for row in rows {
            let (id, path) = row?;
            map.insert(id, path);
        }
        Ok(map)
    }

    /// Load cached `(path -> CachedFileState)` map for incremental mtime checks.
    pub fn load_cached_states(&self) -> Result<HashMap<String, CachedFileState>, PendropError> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, mtime_ns, size FROM notes")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                CachedFileState {
                    mtime_ns: row.get(1)?,
                    size: row.get(2)?,
                },
            ))
        })?;

        let mut map = HashMap::new();
        for row in rows {
            let (path, state) = row?;
            map.insert(path, state);
        }
        Ok(map)
    }

    /// Insert or update a single note inside an immediate transaction.
    pub fn upsert_note(&mut self, note: &NoteUpsert) -> Result<(), PendropError> {
        let tx = self.conn.transaction()?;
        Self::upsert_note_tx(&tx, note)?;
        tx.commit()?;
        Ok(())
    }

    /// Insert or update a note within an existing transaction.
    pub fn upsert_note_tx(tx: &Transaction<'_>, note: &NoteUpsert) -> Result<(), PendropError> {
        // If another note previously lived at this relative path with a different ID, remove it first.
        tx.execute(
            "DELETE FROM notes WHERE path = ?1 AND id != ?2",
            params![note.path, note.id],
        )?;

        let tags_text = note.tags.join(" ");
        let tags_raw = note.tags.join("\x1f");
        tx.execute(
            "INSERT INTO notes (
                id, path, notebook, title, status, pinned,
                tasks_total, tasks_done, snippet, body, tags_text, tags_raw,
                mtime_ns, size, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT(id) DO UPDATE SET
                path = excluded.path,
                notebook = excluded.notebook,
                title = excluded.title,
                status = excluded.status,
                pinned = excluded.pinned,
                tasks_total = excluded.tasks_total,
                tasks_done = excluded.tasks_done,
                snippet = excluded.snippet,
                body = excluded.body,
                tags_text = excluded.tags_text,
                tags_raw = excluded.tags_raw,
                mtime_ns = excluded.mtime_ns,
                size = excluded.size,
                created_at = excluded.created_at,
                updated_at = excluded.updated_at",
            params![
                note.id,
                note.path,
                note.notebook,
                note.title,
                note.status.as_str(),
                if note.pinned { 1i64 } else { 0i64 },
                i64::from(note.tasks_total),
                i64::from(note.tasks_done),
                note.snippet,
                note.body,
                tags_text,
                tags_raw,
                note.mtime_ns,
                note.size,
                note.created_at,
                note.updated_at,
            ],
        )?;

        tx.execute("DELETE FROM note_tags WHERE note_id = ?1", [&note.id])?;
        if !note.tags.is_empty() {
            let mut tag_stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO note_tags (note_id, tag) VALUES (?1, ?2)",
            )?;
            for tag in &note.tags {
                tag_stmt.execute(params![note.id, tag])?;
            }
        }
        Ok(())
    }

    /// Delete a note by relative path inside an existing transaction.
    pub fn delete_note_by_path_tx(tx: &Transaction<'_>, rel_path: &str) -> Result<usize, PendropError> {
        let count = tx.execute("DELETE FROM notes WHERE path = ?1", [rel_path])?;
        Ok(count)
    }

    /// Delete a note by relative path.
    pub fn delete_note_by_path(&mut self, rel_path: &str) -> Result<usize, PendropError> {
        let tx = self.conn.transaction()?;
        let deleted = Self::delete_note_by_path_tx(&tx, rel_path)?;
        tx.commit()?;
        Ok(deleted)
    }

    /// Resolve a note by ULID, exact relative path, or unique filename.
    pub fn resolve_note(
        &self,
        id_or_path: &str,
        notes_dir: Option<&Path>,
    ) -> Result<NoteMetadata, PendropError> {
        let needle = id_or_path.trim().trim_start_matches("./");
        if needle.is_empty() {
            return Err(PendropError::NotFound(id_or_path.to_string()));
        }

        let base_select = "SELECT
            n.id, n.path, n.notebook, n.title, n.status, n.pinned,
            n.tasks_done, n.tasks_total, n.snippet, n.created_at, n.updated_at,
            n.tags_raw
         FROM notes n ";

        // 1. Exact ULID match.
        let by_id_sql = format!("{base_select} WHERE n.id = ?1");
        if let Some(note) = self
            .conn
            .query_row(&by_id_sql, [needle], |row| row_to_metadata(row, notes_dir))
            .optional()?
        {
            return Ok(note);
        }

        // 2. Exact relative path match (also handling absolute path inside notes_dir if provided).
        let normalized_rel = if let Some(root) = notes_dir {
            let needle_path = Path::new(needle);
            if needle_path.is_absolute() {
                needle_path
                    .strip_prefix(root)
                    .map(|p| normalize_rel_path(&p.to_string_lossy()))
                    .unwrap_or_else(|_| normalize_rel_path(needle))
            } else {
                normalize_rel_path(needle)
            }
        } else {
            normalize_rel_path(needle)
        };

        let by_path_sql = format!("{base_select} WHERE n.path = ?1");
        if let Some(note) = self
            .conn
            .query_row(&by_path_sql, [&normalized_rel], |row| {
                row_to_metadata(row, notes_dir)
            })
            .optional()?
        {
            return Ok(note);
        }

        // 3. Unique basename match (only if needle has no `/` separator).
        if !normalized_rel.contains('/') {
            let suffix_pattern = format!("%/{normalized_rel}");
            let by_basename_sql =
                format!("{base_select} WHERE n.path = ?1 OR n.path LIKE ?2 ORDER BY n.path ASC");
            let mut stmt = self.conn.prepare(&by_basename_sql)?;
            let matches: Vec<NoteMetadata> = stmt
                .query_map(params![normalized_rel, suffix_pattern], |row| {
                    row_to_metadata(row, notes_dir)
                })?
                .collect::<Result<Vec<_>, _>>()?;

            match matches.len() {
                0 => {}
                1 => return Ok(matches.into_iter().next().unwrap()),
                _ => {
                    let paths = matches
                        .iter()
                        .map(|m| m.path.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(PendropError::AmbiguousIdentifier(
                        id_or_path.to_string(),
                        paths,
                    ));
                }
            }
        }

        Err(PendropError::NotFound(id_or_path.to_string()))
    }

    /// List notes matching filters, sorted with pinned notes first then `updated_at DESC`.
    pub fn list_notes(
        &self,
        filter: &ListFilter,
        notes_dir: Option<&Path>,
    ) -> Result<Vec<NoteMetadata>, PendropError> {
        let mut sql = String::from(
            "SELECT
                n.id, n.path, n.notebook, n.title, n.status, n.pinned,
                n.tasks_done, n.tasks_total, n.snippet, n.created_at, n.updated_at,
                n.tags_raw
             FROM notes n
             WHERE 1=1",
        );
        let mut params: Vec<SqlValue> = Vec::new();
        append_scope_clauses(
            &mut sql,
            &mut params,
            filter.workspace.as_deref(),
            filter.notebook.as_deref(),
            filter.recursive,
            filter.status,
            filter.tag.as_deref(),
        );
        sql.push_str(" ORDER BY n.pinned DESC, n.updated_at DESC, n.path ASC");

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |row| {
            row_to_metadata(row, notes_dir)
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Run an FTS5 search query with BM25 ranking and match snippets.
    pub fn search_notes(
        &self,
        query: &SearchQuery,
        notes_dir: Option<&Path>,
    ) -> Result<Vec<SearchHit>, PendropError> {
        let Some(fts_expr) = build_fts_query(&query.query, query.raw_fts) else {
            return Ok(Vec::new());
        };

        let mut sql = String::from(
            "SELECT
                n.id, n.path, n.notebook, n.title, n.status, n.pinned,
                n.tasks_done, n.tasks_total, n.snippet, n.created_at, n.updated_at,
                n.tags_raw,
                bm25(notes_fts, 5.0, 1.0, 2.0) AS rank,
                snippet(notes_fts, -1, '[', ']', '…', 18) AS match_snippet
             FROM notes_fts
             JOIN notes n ON n.rowid = notes_fts.rowid
             WHERE notes_fts MATCH ?1",
        );
        let mut params: Vec<SqlValue> = vec![SqlValue::Text(fts_expr)];
        append_scope_clauses(
            &mut sql,
            &mut params,
            query.workspace.as_deref(),
            query.notebook.as_deref(),
            query.recursive,
            query.status,
            None,
        );

        let limit = query.limit.unwrap_or(100).max(1) as i64;
        params.push(SqlValue::Integer(limit));
        sql.push_str(&format!(
            " ORDER BY rank ASC, n.pinned DESC, n.updated_at DESC LIMIT ?{}",
            params.len()
        ));

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |row| {
            let note = row_to_metadata(row, notes_dir)?;
            let rank: f64 = row.get(12)?;
            let match_snippet: String = row.get::<_, Option<String>>(13)?.unwrap_or_default();
            Ok(SearchHit {
                note,
                rank,
                match_snippet,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Build a nested notebook hierarchy with direct & recursive note/status counts.
    pub fn list_notebooks(
        &self,
        workspace: Option<&str>,
        extra_dirs: &[String],
    ) -> Result<NotebookNode, PendropError> {
        let mut sql = String::from(
            "SELECT notebook, status, COUNT(*) FROM notes WHERE 1=1",
        );
        let mut params: Vec<SqlValue> = Vec::new();
        let norm_ws = workspace.map(normalize_notebook_path).filter(|s| !s.is_empty());

        if let Some(ws) = &norm_ws {
            params.push(SqlValue::Text(ws.clone()));
            let idx1 = params.len();
            params.push(SqlValue::Text(format!("{ws}/%")));
            let idx2 = params.len();
            sql.push_str(&format!(" AND (notebook = ?{idx1} OR notebook LIKE ?{idx2})"));
        }
        sql.push_str(" GROUP BY notebook, status");

        let mut counts: BTreeMap<String, StatusBreakdown> = BTreeMap::new();
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |row| {
            let nb: String = row.get(0)?;
            let status_str: String = row.get(1)?;
            let count: i64 = row.get(2)?;
            Ok((nb, status_str, count.max(0) as usize))
        })?;

        for row in rows {
            let (nb, status_str, count) = row?;
            let status = status_str.parse::<Status>().unwrap_or(Status::None);
            counts
                .entry(normalize_notebook_path(&nb))
                .or_default()
                .record(status, count);
        }

        // Include empty directories discovered on disk (scoped to workspace if provided).
        for dir in extra_dirs {
            let norm = normalize_notebook_path(dir);
            if norm.is_empty() {
                continue;
            }
            if let Some(ws) = &norm_ws {
                let in_ws = norm == *ws || norm.starts_with(&format!("{ws}/"));
                if !in_ws {
                    continue;
                }
            }
            counts.entry(norm).or_default();
        }

        Ok(build_notebook_tree(&counts, norm_ws.as_deref()))
    }

    /// Look up the latest agent dispatch snapshot for `note_id`.
    pub fn get_agent_dispatch(
        &self,
        note_id: &str,
    ) -> Result<Option<AgentDispatchRecord>, PendropError> {
        self.conn
            .query_row(
                "SELECT note_id, last_path, last_content, last_content_hash, last_status, last_agent, last_run_at
                 FROM agent_dispatches WHERE note_id = ?1",
                [note_id],
                |row| {
                    let status_str: String = row.get(4)?;
                    Ok(AgentDispatchRecord {
                        note_id: row.get(0)?,
                        last_path: row.get(1)?,
                        last_content: row.get(2)?,
                        last_content_hash: row.get(3)?,
                        last_status: status_str.parse::<Status>().unwrap_or(Status::None),
                        last_agent: row.get(5)?,
                        last_run_at: row.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(PendropError::from)
    }

    /// Record or update the post-run snapshot for a dispatched note.
    pub fn upsert_agent_dispatch(&self, rec: &AgentDispatchRecord) -> Result<(), PendropError> {
        self.conn.execute(
            "INSERT INTO agent_dispatches (
                note_id, last_path, last_content, last_content_hash, last_status, last_agent, last_run_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(note_id) DO UPDATE SET
                last_path = excluded.last_path,
                last_content = excluded.last_content,
                last_content_hash = excluded.last_content_hash,
                last_status = excluded.last_status,
                last_agent = excluded.last_agent,
                last_run_at = excluded.last_run_at",
            params![
                rec.note_id,
                rec.last_path,
                rec.last_content,
                rec.last_content_hash,
                rec.last_status.as_str(),
                rec.last_agent,
                rec.last_run_at,
            ],
        )?;
        Ok(())
    }
}

fn append_scope_clauses(
    sql: &mut String,
    params: &mut Vec<SqlValue>,
    workspace: Option<&str>,
    notebook: Option<&str>,
    recursive: bool,
    status: Option<Status>,
    tag: Option<&str>,
) {
    if let Some(ws) = workspace.map(normalize_notebook_path).filter(|s| !s.is_empty()) {
        params.push(SqlValue::Text(ws.clone()));
        let idx1 = params.len();
        params.push(SqlValue::Text(format!("{ws}/%")));
        let idx2 = params.len();
        sql.push_str(&format!(" AND (n.notebook = ?{idx1} OR n.notebook LIKE ?{idx2})"));
    }

    if let Some(nb_raw) = notebook {
        let nb = normalize_notebook_path(nb_raw);
        if recursive {
            if !nb.is_empty() {
                params.push(SqlValue::Text(nb.clone()));
                let idx1 = params.len();
                params.push(SqlValue::Text(format!("{nb}/%")));
                let idx2 = params.len();
                sql.push_str(&format!(
                    " AND (n.notebook = ?{idx1} OR n.notebook LIKE ?{idx2})"
                ));
            }
        } else {
            params.push(SqlValue::Text(nb));
            let idx = params.len();
            sql.push_str(&format!(" AND n.notebook = ?{idx}"));
        }
    }

    if let Some(st) = status {
        params.push(SqlValue::Text(st.as_str().to_string()));
        let idx = params.len();
        sql.push_str(&format!(" AND n.status = ?{idx}"));
    }

    if let Some(t) = tag.map(str::trim).filter(|s| !s.is_empty()) {
        params.push(SqlValue::Text(t.to_string()));
        let idx = params.len();
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM note_tags nt WHERE nt.note_id = n.id AND nt.tag = ?{idx})"
        ));
    }
}

fn row_to_metadata(
    row: &rusqlite::Row<'_>,
    notes_dir: Option<&Path>,
) -> rusqlite::Result<NoteMetadata> {
    let rel_path: String = row.get(1)?;
    let status_str: String = row.get(4)?;
    let pinned_int: i64 = row.get(5)?;
    let tasks_done: i64 = row.get(6)?;
    let tasks_total: i64 = row.get(7)?;
    let tags_joined: Option<String> = row.get(11)?;

    let tags = tags_joined
        .map(|s| {
            s.split(TAG_SEP)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let abs_path = notes_dir.map(|root| root.join(&rel_path).to_string_lossy().into_owned());

    Ok(NoteMetadata {
        id: row.get(0)?,
        path: rel_path,
        abs_path,
        notebook: row.get(2)?,
        title: row.get(3)?,
        status: status_str.parse::<Status>().unwrap_or(Status::None),
        tags,
        pinned: pinned_int != 0,
        tasks_done: tasks_done.max(0) as u32,
        tasks_total: tasks_total.max(0) as u32,
        snippet: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

/// Normalize a relative note path using forward slashes without leading `./` or `/`.
pub fn normalize_rel_path(path: &str) -> String {
    path.replace('\\', "/")
        .trim()
        .trim_start_matches("./")
        .trim_start_matches('/')
        .to_string()
}

/// Normalize a notebook path (`""` for root, `"work/backend"` without leading/trailing slashes).
pub fn normalize_notebook_path(path: &str) -> String {
    let cleaned = normalize_rel_path(path)
        .trim_end_matches('/')
        .to_string();
    if cleaned == "." {
        String::new()
    } else {
        cleaned
    }
}

/// Convert a free-form user query into a safe FTS5 prefix expression unless `raw_fts` is enabled.
pub fn build_fts_query(raw: &str, raw_fts: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if raw_fts {
        return Some(trimmed.to_string());
    }

    let tokens: Vec<String> = trimmed
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
        .collect();

    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

#[derive(Default)]
struct TreeAccumulator {
    direct: StatusBreakdown,
    children: BTreeMap<String, TreeAccumulator>,
}

fn build_notebook_tree(
    counts: &BTreeMap<String, StatusBreakdown>,
    workspace: Option<&str>,
) -> NotebookNode {
    let mut root = TreeAccumulator::default();

    for (nb_path, breakdown) in counts {
        if nb_path.is_empty() {
            root.direct.merge(breakdown);
            continue;
        }
        let mut cursor = &mut root;
        for segment in nb_path.split('/').filter(|s| !s.is_empty()) {
            cursor = cursor.children.entry(segment.to_string()).or_default();
        }
        cursor.direct.merge(breakdown);
    }

    let root_node = materialize_node("root", "", &root);
    if let Some(ws) = workspace.filter(|s| !s.is_empty()) {
        if let Some(found) = find_subtree(&root_node, ws) {
            return found;
        }
        let name = ws.rsplit('/').next().unwrap_or(ws).to_string();
        return NotebookNode {
            name,
            path: ws.to_string(),
            note_count: 0,
            direct_count: 0,
            status_counts: StatusBreakdown::default(),
            direct_status_counts: StatusBreakdown::default(),
            children: Vec::new(),
        };
    }
    root_node
}

fn materialize_node(name: &str, path: &str, acc: &TreeAccumulator) -> NotebookNode {
    let mut children = Vec::with_capacity(acc.children.len());
    let mut recursive_breakdown = acc.direct.clone();

    for (child_name, child_acc) in &acc.children {
        let child_path = if path.is_empty() {
            child_name.clone()
        } else {
            format!("{path}/{child_name}")
        };
        let child_node = materialize_node(child_name, &child_path, child_acc);
        recursive_breakdown.merge(&child_node.status_counts);
        children.push(child_node);
    }

    NotebookNode {
        name: name.to_string(),
        path: path.to_string(),
        note_count: recursive_breakdown.total(),
        direct_count: acc.direct.total(),
        status_counts: recursive_breakdown,
        direct_status_counts: acc.direct.clone(),
        children,
    }
}

fn find_subtree(node: &NotebookNode, target_path: &str) -> Option<NotebookNode> {
    if node.path == target_path {
        return Some(node.clone());
    }
    for child in &node.children {
        if let Some(found) = find_subtree(child, target_path) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_note(
        id: &str,
        path: &str,
        notebook: &str,
        title: &str,
        status: Status,
        tags: &[&str],
        pinned: bool,
        body: &str,
        updated_at: &str,
    ) -> NoteUpsert {
        NoteUpsert {
            id: id.to_string(),
            path: path.to_string(),
            notebook: notebook.to_string(),
            title: title.to_string(),
            status,
            tags: tags.iter().map(|s| s.to_string()).collect(),
            pinned,
            tasks_total: 2,
            tasks_done: 1,
            snippet: body.chars().take(160).collect(),
            body: body.to_string(),
            mtime_ns: 1_700_000_000_000,
            size: body.len() as i64,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: updated_at.to_string(),
        }
    }

    #[test]
    fn fts5_ranks_title_above_body_and_handles_hyphens() {
        let mut db = Database::open_in_memory().unwrap();
        db.upsert_note(&sample_note(
            "01A",
            "work/backend/oauth.md",
            "work/backend",
            "Fix OAuth token refresh",
            Status::Active,
            &["rust", "auth"],
            false,
            "Handle expired JWT tokens with exponential backoff.",
            "2026-01-02T10:00:00Z",
        ))
        .unwrap();
        db.upsert_note(&sample_note(
            "01B",
            "personal/journal.md",
            "personal",
            "Daily Notes",
            Status::None,
            &["life"],
            false,
            "Read a blog post about oauth-refresh flows today.",
            "2026-01-03T10:00:00Z",
        ))
        .unwrap();

        // Title match should rank ahead of body-only match, and hyphenated query must not error.
        let hits = db
            .search_notes(
                &SearchQuery {
                    query: "oauth-refresh".to_string(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].note.id, "01A");
        assert!(!hits[0].match_snippet.is_empty());

        // Tag-only search also finds notes.
        let tag_hits = db
            .search_notes(
                &SearchQuery {
                    query: "rust".to_string(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(tag_hits.len(), 1);
        assert_eq!(tag_hits[0].note.id, "01A");
    }

    #[test]
    fn filters_exact_notebook_vs_workspace_and_builds_tree() {
        let mut db = Database::open_in_memory().unwrap();
        db.upsert_note(&sample_note(
            "01A",
            "work/overview.md",
            "work",
            "Work Overview",
            Status::Active,
            &["planning"],
            true,
            "Top-level work note.",
            "2026-01-01T10:00:00Z",
        ))
        .unwrap();
        db.upsert_note(&sample_note(
            "01B",
            "work/backend/api.md",
            "work/backend",
            "API Design",
            Status::OnHold,
            &["rust", "api"],
            false,
            "Endpoint specification.",
            "2026-01-04T10:00:00Z",
        ))
        .unwrap();
        db.upsert_note(&sample_note(
            "01C",
            "personal/books.md",
            "personal",
            "Reading List",
            Status::Completed,
            &["books"],
            false,
            "Finished reading.",
            "2026-01-05T10:00:00Z",
        ))
        .unwrap();

        // Exact notebook `"work"` returns only `work/overview.md`.
        let exact = db
            .list_notes(
                &ListFilter {
                    notebook: Some("work".to_string()),
                    recursive: false,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].id, "01A");

        // Workspace `"work"` returns both `work` and `work/backend`, pinned first.
        let ws = db
            .list_notes(
                &ListFilter {
                    workspace: Some("work".to_string()),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(ws.len(), 2);
        assert_eq!(ws[0].id, "01A");
        assert_eq!(ws[1].id, "01B");

        // Tag filter + nested notebook tree counts.
        let rust_notes = db
            .list_notes(
                &ListFilter {
                    tag: Some("rust".to_string()),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(rust_notes.len(), 1);
        assert_eq!(rust_notes[0].id, "01B");

        let tree = db.list_notebooks(None, &[]).unwrap();
        assert_eq!(tree.note_count, 3);
        let work_node = tree.children.iter().find(|n| n.path == "work").unwrap();
        assert_eq!(work_node.direct_count, 1);
        assert_eq!(work_node.note_count, 2);
        assert_eq!(work_node.status_counts.active, 1);
        assert_eq!(work_node.status_counts.on_hold, 1);
        assert_eq!(work_node.children[0].path, "work/backend");
    }

    #[test]
    fn updates_and_deletes_stay_synced_with_fts5() {
        let mut db = Database::open_in_memory().unwrap();
        db.upsert_note(&sample_note(
            "01A",
            "note.md",
            "",
            "Alpha",
            Status::Active,
            &["oldtag"],
            false,
            "original unicorn body",
            "2026-01-01T00:00:00Z",
        ))
        .unwrap();

        // Update body & tags.
        db.upsert_note(&sample_note(
            "01A",
            "note.md",
            "",
            "Beta",
            Status::Completed,
            &["newtag"],
            false,
            "updated phoenix body",
            "2026-01-02T00:00:00Z",
        ))
        .unwrap();

        let old_hits = db
            .search_notes(
                &SearchQuery {
                    query: "unicorn".to_string(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert!(old_hits.is_empty());

        let new_hits = db
            .search_notes(
                &SearchQuery {
                    query: "phoenix".to_string(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(new_hits.len(), 1);
        assert_eq!(new_hits[0].note.title, "Beta");

        db.delete_note_by_path("note.md").unwrap();
        let after_delete = db
            .search_notes(
                &SearchQuery {
                    query: "phoenix".to_string(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert!(after_delete.is_empty());
    }
}
