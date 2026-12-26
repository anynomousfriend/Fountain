use crate::config::{PendropConfig, sha256_hex, short_sha256};
use crate::db::{CachedFileState, Database, NoteUpsert, normalize_notebook_path, normalize_rel_path};
use crate::model::{
    AgentDispatchRecord, NoteDocument, NoteFrontmatter, NoteMetadata, NotebookNode, PendropError,
    Status, SyncReport, SyncWarning,
};
use crate::parser::{
    self, FrontmatterPatch, FrontmatterState, ParsedNote, append_body_section,
    mapping_to_json_map, normalize_tags, patch_frontmatter_in_place, patch_note_in_place,
    render_new_note,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::{DirEntry, WalkDir};

/// Input payload for creating a new Markdown note.
#[derive(Debug, Clone)]
pub struct CreateNoteInput {
    pub title: String,
    pub body: String,
    pub notebook: Option<String>,
    pub status: Status,
    pub tags: Vec<String>,
    pub pinned: bool,
}

/// Pin mutation mode for [`set_note_pinned`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinMode {
    Pin,
    Unpin,
    Toggle,
}

/// Result returned by [`init_vault`].
#[derive(Debug, Clone, Serialize)]
pub struct InitReport {
    pub notes_dir: String,
    pub db_path: String,
    pub created_welcome_note: bool,
    pub sync: SyncReport,
}

/// Result returned by [`delete_note`].
#[derive(Debug, Clone, Serialize)]
pub struct DeleteReport {
    pub id: String,
    pub path: String,
    pub trashed_to: Option<String>,
    pub hard_deleted: bool,
}

/// Input payload for updating an existing note's content or metadata.
#[derive(Debug, Clone, Default)]
pub struct UpdateNoteInput {
    pub body: Option<String>,
    pub append_section: Option<String>,
    pub status: Option<Status>,
    pub tags: Option<Vec<String>>,
}

/// Initialize the notes directory, optional welcome note, and SQLite index idempotently.
pub fn init_vault(config: &PendropConfig) -> Result<InitReport, PendropError> {
    init_vault_with_mode(config, false)
}

/// Initialize a project-local `.pendrop/` vault with `specs/` & `feedback/` notebooks
/// and an informational `welcome.md` (`status: none` so it does not auto-dispatch).
pub fn init_project_vault(config: &PendropConfig) -> Result<InitReport, PendropError> {
    init_vault_with_mode(config, true)
}

fn init_vault_with_mode(config: &PendropConfig, project_mode: bool) -> Result<InitReport, PendropError> {
    fs::create_dir_all(&config.notes_dir)?;
    if project_mode {
        fs::create_dir_all(config.notes_dir.join("specs"))?;
        fs::create_dir_all(config.notes_dir.join("feedback"))?;
        if let Some(pendrop_dir) = config.notes_dir.parent() {
            let gitignore = pendrop_dir.join(".gitignore");
            if !gitignore.exists() {
                write_atomic(
                    &gitignore,
                    b"index.db\nindex.db-shm\nindex.db-wal\nboot.lua\nlast-diff.md\ntrigger\nruns/\n",
                )?;
            }
        }
    }
    let mut created_welcome = false;

    let has_any_markdown = WalkDir::new(&config.notes_dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !is_hidden_entry(e))
        .filter_map(Result::ok)
        .any(|e| e.file_type().is_file() && is_markdown_path(e.path()));

    if !has_any_markdown {
        let now = now_rfc3339();
        let welcome_fm = NoteFrontmatter {
            id: ulid::Ulid::generate().to_string(),
            title: "Welcome to pendrop".to_string(),
            status: if project_mode { Status::None } else { Status::Active },
            tags: vec!["welcome".to_string(), "guide".to_string()],
            pinned: true,
            created_at: now.clone(),
            updated_at: now,
        };
        let welcome_body = if project_mode {
            concat!(
                "# Welcome to pendrop\n\n",
                "Write specs or feedback notes inside `specs/` or `feedback/`.\n\n",
                "- Any note with `status: active` and content below its heading triggers your selected AI agent on `:w`.\n",
                "- Edit the same note to append feedback; only the diff since the last run is highlighted to the agent.\n",
                "- Agents can update the note's checkboxes and `## Agent Context` without re-triggering a loop.\n",
            )
        } else {
            concat!(
                "# Welcome to pendrop\n\n",
                "Your Markdown notes live here as plain `.md` files with YAML frontmatter.\n\n",
                "## Quick Checklist\n",
                "- [x] Initialize vault and SQLite FTS5 index\n",
                "- [ ] Press `<CR>` on a note or run `:PenSearch` to jump anywhere\n",
                "- [ ] Organize notes inside nested folders (notebooks)\n",
            )
        };
        let content = render_new_note(&welcome_fm, welcome_body)?;
        write_atomic(&config.notes_dir.join("welcome.md"), content.as_bytes())?;
        created_welcome = true;
    }

    let mut db = Database::open(&config.db_path)?;
    let sync = sync_vault(&config.notes_dir, &mut db, false)?;

    Ok(InitReport {
        notes_dir: config.notes_dir.to_string_lossy().into_owned(),
        db_path: config.db_path.to_string_lossy().into_owned(),
        created_welcome_note: created_welcome,
        sync,
    })
}

/// Perform incremental (or full) directory reconciliation against SQLite.
pub fn sync_vault(
    notes_dir: &Path,
    db: &mut Database,
    full: bool,
) -> Result<SyncReport, PendropError> {
    if !notes_dir.exists() {
        fs::create_dir_all(notes_dir)?;
    }

    let mut cached: HashMap<String, CachedFileState> = db.load_cached_states()?;
    let scanned = scan_markdown_files(notes_dir)?;
    let mut report = SyncReport::default();
    let mut to_process: Vec<(String, PathBuf, FileStamp, bool)> = Vec::new();

    for (rel_str, abs_path, stamp) in scanned {
        match cached.remove(&rel_str) {
            Some(prev) => {
                if !full && prev.mtime_ns == stamp.mtime_ns && prev.size == stamp.size {
                    report.unchanged += 1;
                } else {
                    to_process.push((rel_str, abs_path, stamp, true));
                }
            }
            None => {
                to_process.push((rel_str, abs_path, stamp, false));
            }
        }
    }

    // Any path still remaining in `cached` no longer exists on disk.
    let removed_paths: Vec<String> = cached.into_keys().collect();
    if to_process.is_empty() && removed_paths.is_empty() {
        return Ok(report);
    }

    // Deterministic order for duplicate-ID resolution when files are added or modified.
    to_process.sort_by(|a, b| a.0.cmp(&b.0));

    let mut seen_ids: HashMap<String, String> = if to_process.is_empty() {
        HashMap::new()
    } else {
        let mut ids = db.load_all_ids()?;
        let removed_set: HashSet<&str> = removed_paths.iter().map(String::as_str).collect();
        let processing_set: HashSet<&str> = to_process.iter().map(|t| t.0.as_str()).collect();
        ids.retain(|_, path| {
            !removed_set.contains(path.as_str()) && !processing_set.contains(path.as_str())
        });
        ids
    };

    let mut pending_upserts: Vec<NoteUpsert> = Vec::with_capacity(to_process.len());

    for (rel_str, abs_path, mut stamp, is_existing) in to_process {
        let raw = fs::read_to_string(&abs_path)?;
        let mut parsed = parser::parse_note(&raw, &rel_str);
        let notebook = parent_notebook(&rel_str);

        let note_id: String;
        let created_at: String;
        let updated_at: String;

        match &parsed.state {
            FrontmatterState::Malformed(err) => {
                note_id = format!("malformed:{}", short_sha256(rel_str.as_bytes()));
                let fallback_ts = stamp.modified_rfc3339.clone();
                created_at = fallback_ts.clone();
                updated_at = fallback_ts;
                report.warnings.push(SyncWarning {
                    path: rel_str.clone(),
                    message: format!("malformed YAML frontmatter (left untouched): {err}"),
                });
            }
            FrontmatterState::Missing | FrontmatterState::Partial => {
                let was_missing = matches!(parsed.state, FrontmatterState::Missing);
                let file_ts = stamp.modified_rfc3339.clone();
                let mut candidate_id = parsed
                    .id
                    .clone()
                    .unwrap_or_else(|| ulid::Ulid::generate().to_string());
                if seen_ids.contains_key(&candidate_id) {
                    candidate_id = ulid::Ulid::generate().to_string();
                    report.ids_deduplicated += 1;
                    report.warnings.push(SyncWarning {
                        path: rel_str.clone(),
                        message: "duplicate note ID detected; assigned new ULID".to_string(),
                    });
                }

                let patch = FrontmatterPatch {
                    id: Some(candidate_id),
                    title: Some(parsed.title.clone()),
                    status: Some(parsed.status),
                    tags: Some(parsed.tags.clone()),
                    pinned: Some(parsed.pinned),
                    created_at: Some(parsed.created_at.clone().unwrap_or_else(|| file_ts.clone())),
                    updated_at: Some(parsed.updated_at.clone().unwrap_or(file_ts)),
                };

                let (rendered, fm) = patch_frontmatter_in_place(&raw, &rel_str, &patch)?;
                write_atomic(&abs_path, rendered.as_bytes())?;
                stamp = stamp_from_fs(&fs::metadata(&abs_path)?);
                parsed = parser::parse_note(&rendered, &rel_str);

                if was_missing {
                    report.frontmatter_injected += 1;
                } else {
                    report.frontmatter_backfilled += 1;
                }

                note_id = fm.id;
                created_at = fm.created_at;
                updated_at = fm.updated_at;
            }
            FrontmatterState::Valid => {
                let mut current_id = parsed.id.clone().unwrap();
                created_at = parsed.created_at.clone().unwrap();
                updated_at = parsed.updated_at.clone().unwrap();

                if let Some(existing_owner) = seen_ids.get(&current_id) {
                    let new_id = ulid::Ulid::generate().to_string();
                    let patch = FrontmatterPatch {
                        id: Some(new_id),
                        updated_at: Some(updated_at.clone()),
                        ..Default::default()
                    };
                    let (rendered, fm) = patch_frontmatter_in_place(&raw, &rel_str, &patch)?;
                    write_atomic(&abs_path, rendered.as_bytes())?;
                    stamp = stamp_from_fs(&fs::metadata(&abs_path)?);
                    parsed = parser::parse_note(&rendered, &rel_str);
                    current_id = fm.id;
                    report.ids_deduplicated += 1;
                    report.warnings.push(SyncWarning {
                        path: rel_str.clone(),
                        message: format!(
                            "duplicate ID also used by '{existing_owner}'; assigned new ULID"
                        ),
                    });
                }
                note_id = current_id;
            }
        }

        seen_ids.insert(note_id.clone(), rel_str.clone());
        let (mtime_ns, size) = (stamp.mtime_ns, stamp.size);

        pending_upserts.push(upsert_from_parsed(
            note_id,
            rel_str,
            notebook,
            parsed,
            mtime_ns,
            size,
            created_at,
            updated_at,
        ));

        if is_existing {
            report.updated += 1;
        } else {
            report.added += 1;
        }
    }

    if !pending_upserts.is_empty() || !removed_paths.is_empty() {
        let tx = db.transaction()?;
        for path in &removed_paths {
            report.deleted += Database::delete_note_by_path_tx(&tx, path)?;
        }
        for note in &pending_upserts {
            Database::upsert_note_tx(&tx, note)?;
        }
        tx.commit()?;
    }

    Ok(report)
}

type ScannedEntry = (String, PathBuf, FileStamp);

fn scan_markdown_files(notes_dir: &Path) -> Result<Vec<ScannedEntry>, PendropError> {
    let mut results = Vec::new();
    let mut dir_queue: Vec<(String, PathBuf)> = Vec::new();

    collect_single_dir(notes_dir, "", &mut results, &mut dir_queue)?;

    if dir_queue.is_empty() {
        return Ok(results);
    }

    if dir_queue.len() == 1 {
        let (rel_dir, abs_dir) = dir_queue.pop().unwrap();
        collect_dir_recursive(&abs_dir, &rel_dir, &mut results)?;
        return Ok(results);
    }

    let workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4)
        .min(dir_queue.len());

    let queue = Mutex::new(dir_queue);
    let worker_results = std::thread::scope(|s| -> Result<Vec<Vec<ScannedEntry>>, PendropError> {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(s.spawn(|| -> Result<Vec<ScannedEntry>, PendropError> {
                let mut local = Vec::new();
                loop {
                    let next = {
                        let mut guard = queue.lock().unwrap();
                        guard.pop()
                    };
                    let Some((rel_dir, abs_dir)) = next else {
                        break;
                    };
                    collect_dir_recursive(&abs_dir, &rel_dir, &mut local)?;
                }
                Ok(local)
            }));
        }
        let mut collected = Vec::with_capacity(workers);
        for handle in handles {
            collected.push(handle.join().map_err(|_| {
                PendropError::Io(std::io::Error::other("directory scan worker panicked"))
            })??);
        }
        Ok(collected)
    })?;

    for mut chunk in worker_results {
        results.append(&mut chunk);
    }
    Ok(results)
}

fn collect_single_dir(
    abs_dir: &Path,
    rel_prefix: &str,
    out: &mut Vec<ScannedEntry>,
    subdirs: &mut Vec<(String, PathBuf)>,
) -> Result<(), PendropError> {
    for entry_res in fs::read_dir(abs_dir)? {
        let entry = entry_res?;
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let rel_path = if rel_prefix.is_empty() {
            name.to_string()
        } else {
            format!("{rel_prefix}/{name}")
        };
        if file_type.is_dir() {
            subdirs.push((rel_path, entry.path()));
        } else if file_type.is_file() && is_markdown_name(name) {
            let meta = entry.metadata()?;
            out.push((rel_path, entry.path(), stamp_from_fs(&meta)));
        }
    }
    Ok(())
}

fn collect_dir_recursive(
    abs_dir: &Path,
    rel_prefix: &str,
    out: &mut Vec<ScannedEntry>,
) -> Result<(), PendropError> {
    let mut stack = vec![(rel_prefix.to_string(), abs_dir.to_path_buf())];
    while let Some((prefix, dir)) = stack.pop() {
        collect_single_dir(&dir, &prefix, out, &mut stack)?;
    }
    Ok(())
}

fn is_markdown_name(name: &str) -> bool {
    name.len() > 3 && name[name.len() - 3..].eq_ignore_ascii_case(".md")
}

/// Discover all non-hidden notebook subdirectories inside `notes_dir`.
pub fn discover_notebook_dirs(notes_dir: &Path) -> Result<Vec<String>, PendropError> {
    if !notes_dir.exists() {
        return Ok(Vec::new());
    }
    let mut dirs = Vec::new();
    for entry_res in WalkDir::new(notes_dir)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| !is_hidden_entry(e))
    {
        let entry = entry_res.map_err(walkdir_to_io)?;
        if entry.depth() > 0 && entry.file_type().is_dir() {
            let rel = entry
                .path()
                .strip_prefix(notes_dir)
                .map_err(|e| PendropError::InvalidPath(entry.path().display().to_string(), e.to_string()))?;
            let norm = normalize_notebook_path(&rel.to_string_lossy());
            if !norm.is_empty() {
                dirs.push(norm);
            }
        }
    }
    Ok(dirs)
}

/// Return nested notebook hierarchy incorporating any empty subdirectories on disk.
pub fn list_notebooks_with_dirs(
    config: &PendropConfig,
    db: &Database,
    workspace: Option<&str>,
) -> Result<NotebookNode, PendropError> {
    let dirs = discover_notebook_dirs(&config.notes_dir)?;
    db.list_notebooks(workspace, &dirs)
}

/// Create a new Markdown note on disk, index it in SQLite, and return its metadata.
pub fn create_note(
    config: &PendropConfig,
    db: &mut Database,
    input: CreateNoteInput,
) -> Result<NoteMetadata, PendropError> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err(PendropError::InvalidInput("note title cannot be empty".into()));
    }

    let notebook = match input.notebook {
        Some(nb) => sanitize_notebook_subpath(&nb)?,
        None => String::new(),
    };

    let target_dir = if notebook.is_empty() {
        config.notes_dir.clone()
    } else {
        config.notes_dir.join(&notebook)
    };
    fs::create_dir_all(&target_dir)?;

    let id = ulid::Ulid::generate().to_string();
    let slug = slugify_title(title, &id);
    let abs_path = allocate_unique_note_path(&target_dir, &slug);
    let rel = abs_path
        .strip_prefix(&config.notes_dir)
        .map_err(|e| PendropError::InvalidPath(abs_path.display().to_string(), e.to_string()))?;
    let rel_str = normalize_rel_path(&rel.to_string_lossy());

    let now = now_rfc3339();
    let tags = normalize_tags(input.tags);
    let fm = NoteFrontmatter {
        id: id.clone(),
        title: title.to_string(),
        status: input.status,
        tags: tags.clone(),
        pinned: input.pinned,
        created_at: now.clone(),
        updated_at: now.clone(),
    };

    let rendered = render_new_note(&fm, &input.body)?;
    write_atomic(&abs_path, rendered.as_bytes())?;

    let meta = fs::metadata(&abs_path)?;
    let (mtime_ns, size) = stat_signature(&meta);
    let parsed = parser::parse_note(&rendered, &rel_str);
    let upsert = upsert_from_parsed(
        id,
        rel_str.clone(),
        notebook,
        parsed,
        mtime_ns,
        size,
        now.clone(),
        now,
    );
    db.upsert_note(&upsert)?;

    db.resolve_note(&rel_str, Some(&config.notes_dir))
}

/// Read full note content and parsed frontmatter from disk.
pub fn read_note(
    config: &PendropConfig,
    db: &Database,
    id_or_path: &str,
) -> Result<NoteDocument, PendropError> {
    let meta = db.resolve_note(id_or_path, Some(&config.notes_dir))?;
    let abs_path = config.notes_dir.join(&meta.path);
    let raw = fs::read_to_string(&abs_path)?;
    let parsed = parser::parse_note(&raw, &meta.path);

    let fallback = NoteFrontmatter {
        id: meta.id.clone(),
        title: meta.title.clone(),
        status: meta.status,
        tags: meta.tags.clone(),
        pinned: meta.pinned,
        created_at: meta.created_at.clone(),
        updated_at: meta.updated_at.clone(),
    };
    let frontmatter = mapping_to_json_map(parsed.mapping.as_ref(), &fallback)?;

    Ok(NoteDocument {
        metadata: meta,
        frontmatter,
        body: parsed.body,
    })
}

/// Update a note's status in-place without altering body content.
pub fn set_note_status(
    config: &PendropConfig,
    db: &mut Database,
    id_or_path: &str,
    status: Status,
) -> Result<NoteMetadata, PendropError> {
    mutate_note_frontmatter(config, db, id_or_path, |_, now| FrontmatterPatch {
        status: Some(status),
        updated_at: Some(now),
        ..Default::default()
    })
}

/// Pin, unpin, or toggle a note's pinned state in-place.
pub fn set_note_pinned(
    config: &PendropConfig,
    db: &mut Database,
    id_or_path: &str,
    mode: PinMode,
) -> Result<NoteMetadata, PendropError> {
    mutate_note_frontmatter(config, db, id_or_path, |meta, now| {
        let next_pinned = match mode {
            PinMode::Pin => true,
            PinMode::Unpin => false,
            PinMode::Toggle => !meta.pinned,
        };
        FrontmatterPatch {
            pinned: Some(next_pinned),
            updated_at: Some(now),
            ..Default::default()
        }
    })
}

/// Update a note's body, appended context section, status, or tags in-place.
pub fn update_note(
    config: &PendropConfig,
    db: &mut Database,
    id_or_path: &str,
    input: UpdateNoteInput,
) -> Result<NoteDocument, PendropError> {
    let meta = db.resolve_note(id_or_path, Some(&config.notes_dir))?;
    let abs_path = config.notes_dir.join(&meta.path);
    let raw = fs::read_to_string(&abs_path)?;
    let parsed_prev = parser::parse_note(&raw, &meta.path);

    let next_body = if let Some(body) = input.body {
        Some(body)
    } else if let Some(section) = input.append_section {
        Some(append_body_section(&parsed_prev.body, &section))
    } else {
        None
    };

    let patch = FrontmatterPatch {
        status: input.status,
        tags: input.tags.map(normalize_tags),
        updated_at: Some(now_rfc3339()),
        ..Default::default()
    };

    let (rendered, fm) = patch_note_in_place(&raw, &meta.path, &patch, next_body.as_deref())?;
    write_atomic(&abs_path, rendered.as_bytes())?;

    let stat = fs::metadata(&abs_path)?;
    let (mtime_ns, size) = stat_signature(&stat);
    let parsed = parser::parse_note(&rendered, &meta.path);

    let upsert = upsert_from_parsed(
        fm.id,
        meta.path.clone(),
        meta.notebook,
        parsed,
        mtime_ns,
        size,
        fm.created_at,
        fm.updated_at,
    );
    db.upsert_note(&upsert)?;

    read_note(config, db, &meta.path)
}

/// Build canonical snapshot text and SHA-256 hex digest for dispatch change detection.
pub fn canonical_note_snapshot(doc: &NoteDocument) -> (String, String) {
    let snapshot = format!(
        "Title: {}\nTags: {}\n\n{}",
        doc.metadata.title.trim(),
        doc.metadata.tags.join(", "),
        doc.body.trim_end()
    );
    let hash = sha256_hex(snapshot.as_bytes());
    (snapshot, hash)
}

/// Snapshot a note's post-agent state in `agent_dispatches` so agent edits do not self-trigger.
pub fn record_agent_snapshot(
    config: &PendropConfig,
    db: &Database,
    id_or_path: &str,
    agent_name: &str,
) -> Result<AgentDispatchRecord, PendropError> {
    let doc = read_note(config, db, id_or_path)?;
    let (last_content, last_content_hash) = canonical_note_snapshot(&doc);
    let record = AgentDispatchRecord {
        note_id: doc.metadata.id,
        last_path: doc.metadata.path,
        last_content,
        last_content_hash,
        last_status: doc.metadata.status,
        last_agent: agent_name.to_string(),
        last_run_at: now_rfc3339(),
    };
    db.upsert_agent_dispatch(&record)?;
    Ok(record)
}

fn mutate_note_frontmatter<F>(
    config: &PendropConfig,
    db: &mut Database,
    id_or_path: &str,
    build_patch: F,
) -> Result<NoteMetadata, PendropError>
where
    F: FnOnce(&NoteMetadata, String) -> FrontmatterPatch,
{
    let meta = db.resolve_note(id_or_path, Some(&config.notes_dir))?;
    let abs_path = config.notes_dir.join(&meta.path);
    let raw = fs::read_to_string(&abs_path)?;
    let now = now_rfc3339();
    let patch = build_patch(&meta, now);

    let (rendered, fm) = patch_frontmatter_in_place(&raw, &meta.path, &patch)?;
    write_atomic(&abs_path, rendered.as_bytes())?;

    let stat = fs::metadata(&abs_path)?;
    let (mtime_ns, size) = stat_signature(&stat);
    let parsed = parser::parse_note(&rendered, &meta.path);

    let upsert = upsert_from_parsed(
        fm.id.clone(),
        meta.path.clone(),
        meta.notebook.clone(),
        parsed,
        mtime_ns,
        size,
        fm.created_at,
        fm.updated_at,
    );
    db.upsert_note(&upsert)?;

    db.resolve_note(&meta.path, Some(&config.notes_dir))
}

/// Delete a note permanently (`hard = true`) or move it safely into `<notes_dir>/.trash/`.
pub fn delete_note(
    config: &PendropConfig,
    db: &mut Database,
    id_or_path: &str,
    hard: bool,
) -> Result<DeleteReport, PendropError> {
    let meta = db.resolve_note(id_or_path, Some(&config.notes_dir))?;
    let abs_path = config.notes_dir.join(&meta.path);

    let trashed_to = if hard {
        if abs_path.exists() {
            fs::remove_file(&abs_path)?;
        }
        None
    } else {
        let trash_root = config.notes_dir.join(".trash");
        let target = allocate_trash_destination(&trash_root.join(&meta.path));
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        if abs_path.exists() {
            if fs::rename(&abs_path, &target).is_err() {
                fs::copy(&abs_path, &target)?;
                fs::remove_file(&abs_path)?;
            }
        }
        let rel_trash = target
            .strip_prefix(&config.notes_dir)
            .map(|p| normalize_rel_path(&p.to_string_lossy()))
            .unwrap_or_else(|_| target.to_string_lossy().into_owned());
        Some(rel_trash)
    };

    db.delete_note_by_path(&meta.path)?;

    Ok(DeleteReport {
        id: meta.id,
        path: meta.path,
        trashed_to,
        hard_deleted: hard,
    })
}

#[allow(clippy::too_many_arguments)]
fn upsert_from_parsed(
    id: String,
    rel_path: String,
    notebook: String,
    parsed: ParsedNote,
    mtime_ns: i64,
    size: i64,
    created_at: String,
    updated_at: String,
) -> NoteUpsert {
    NoteUpsert {
        id,
        path: rel_path,
        notebook,
        title: parsed.title,
        status: parsed.status,
        tags: parsed.tags,
        pinned: parsed.pinned,
        tasks_total: parsed.tasks_total,
        tasks_done: parsed.tasks_done,
        snippet: parsed.snippet,
        body: parsed.body,
        mtime_ns,
        size,
        created_at,
        updated_at,
    }
}

/// Sanitize a notebook subpath, rejecting `..` or absolute traversal attempts.
pub fn sanitize_notebook_subpath(raw: &str) -> Result<String, PendropError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Ok(String::new());
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(PendropError::InvalidPath(
            raw.to_string(),
            "notebook path must be relative to the notes root".into(),
        ));
    }
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.starts_with('.') {
                    return Err(PendropError::InvalidPath(
                        raw.to_string(),
                        "notebook segments cannot start with '.'".into(),
                    ));
                }
                parts.push(s.into_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(PendropError::InvalidPath(
                    raw.to_string(),
                    "path traversal is not allowed in notebook path".into(),
                ));
            }
        }
    }
    Ok(parts.join("/"))
}

fn slugify_title(title: &str, id: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;

    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_' || ch == '/') && !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 80 {
            break;
        }
    }

    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        let short = id.chars().take(8).collect::<String>().to_ascii_lowercase();
        format!("note-{short}")
    } else {
        trimmed
    }
}

fn allocate_unique_note_path(dir: &Path, slug: &str) -> PathBuf {
    let first = dir.join(format!("{slug}.md"));
    if !first.exists() {
        return first;
    }
    for idx in 2..10_000 {
        let candidate = dir.join(format!("{slug}-{idx}.md"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{slug}-{}.md", ulid::Ulid::generate()))
}

fn allocate_trash_destination(desired: &Path) -> PathBuf {
    if !desired.exists() {
        return desired.to_path_buf();
    }
    let parent = desired.parent().unwrap_or_else(|| Path::new(""));
    let stem = desired
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("note");
    let ext = desired
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("md");
    for idx in 2..10_000 {
        let candidate = parent.join(format!("{stem}-{idx}.{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}-{}.{ext}", ulid::Ulid::generate()))
}

fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), PendropError> {
    let parent = target.parent().ok_or_else(|| {
        PendropError::InvalidPath(target.display().to_string(), "missing parent directory".into())
    })?;
    fs::create_dir_all(parent)?;
    let tmp_name = format!(".pendrop-tmp-{}.md", ulid::Ulid::generate());
    let tmp_path = parent.join(tmp_name);
    {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp_path, target)?;
    Ok(())
}

fn is_hidden_entry(entry: &DirEntry) -> bool {
    entry.depth() > 0
        && entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with('.'))
}

fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

fn parent_notebook(rel_path: &str) -> String {
    match rel_path.rsplit_once('/') {
        Some((parent, _)) => normalize_notebook_path(parent),
        None => String::new(),
    }
}

#[derive(Debug, Clone)]
struct FileStamp {
    mtime_ns: i64,
    size: i64,
    modified_rfc3339: String,
}

fn stamp_from_parts(modified: Option<SystemTime>, len: u64) -> FileStamp {
    let mtime_ns = modified
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0);
    let size = len.min(i64::MAX as u64) as i64;
    let modified_rfc3339 = modified
        .map(|t| {
            let dt: DateTime<Utc> = t.into();
            dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        })
        .unwrap_or_else(now_rfc3339);
    FileStamp {
        mtime_ns,
        size,
        modified_rfc3339,
    }
}

fn stamp_from_fs(meta: &Metadata) -> FileStamp {
    stamp_from_parts(meta.modified().ok(), meta.len())
}

fn stat_signature(meta: &Metadata) -> (i64, i64) {
    let stamp = stamp_from_fs(meta);
    (stamp.mtime_ns, stamp.size)
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn walkdir_to_io(err: walkdir::Error) -> PendropError {
    let msg = err.to_string();
    match err.into_io_error() {
        Some(io) => PendropError::Io(io),
        None => PendropError::Io(std::io::Error::other(msg)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ListFilter, SearchQuery};
    use tempfile::TempDir;

    fn test_config(dir: &TempDir) -> PendropConfig {
        PendropConfig::from_paths(dir.path().join("notes"), dir.path().join("index.db"))
    }

    #[test]
    fn sync_injects_frontmatter_deduplicates_ids_and_cleans_deletes() {
        let tmp = TempDir::new().unwrap();
        let cfg = test_config(&tmp);
        fs::create_dir_all(cfg.notes_dir.join("work")).unwrap();
        fs::create_dir_all(cfg.notes_dir.join(".git")).unwrap();

        // Hidden .git markdown must be ignored.
        fs::write(cfg.notes_dir.join(".git/ignored.md"), "# Secret").unwrap();
        // Dropped plain markdown without frontmatter gets injected.
        fs::write(
            cfg.notes_dir.join("work/dropped.md"),
            "# Dropped Heading\n\n- [ ] Do thing\n",
        )
        .unwrap();
        // Malformed YAML stays untouched on disk and emits warning.
        let broken = "---\ntitle: [broken\n---\n# Still Indexed\n";
        fs::write(cfg.notes_dir.join("broken.md"), broken).unwrap();

        let mut db = Database::open(&cfg.db_path).unwrap();
        let report1 = sync_vault(&cfg.notes_dir, &mut db, false).unwrap();
        assert_eq!(report1.added, 2);
        assert_eq!(report1.frontmatter_injected, 1);
        assert_eq!(report1.warnings.len(), 1);
        assert_eq!(fs::read_to_string(cfg.notes_dir.join("broken.md")).unwrap(), broken);

        // Dropped file now has valid frontmatter on disk.
        let injected = fs::read_to_string(cfg.notes_dir.join("work/dropped.md")).unwrap();
        assert!(injected.starts_with("---\nid:"));
        assert!(injected.contains("# Dropped Heading"));

        // Second sync should see 0 changes (unchanged = 2).
        let report2 = sync_vault(&cfg.notes_dir, &mut db, false).unwrap();
        assert_eq!(report2.unchanged, 2);
        assert_eq!(report2.added, 0);

        // Copying the file creates a duplicate ULID; sync must re-mint the copy's ID.
        fs::copy(
            cfg.notes_dir.join("work/dropped.md"),
            cfg.notes_dir.join("work/dropped-copy.md"),
        )
        .unwrap();
        let report3 = sync_vault(&cfg.notes_dir, &mut db, false).unwrap();
        assert_eq!(report3.ids_deduplicated, 1);
        let notes = db.list_notes(&ListFilter::default(), None).unwrap();
        assert_eq!(notes.len(), 3);

        // Deleting from disk removes from SQLite and FTS5.
        fs::remove_file(cfg.notes_dir.join("work/dropped-copy.md")).unwrap();
        let report4 = sync_vault(&cfg.notes_dir, &mut db, false).unwrap();
        assert_eq!(report4.deleted, 1);
        let hits = db
            .search_notes(
                &SearchQuery {
                    query: "Dropped".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn creates_updates_pins_and_trashes_notes() {
        let tmp = TempDir::new().unwrap();
        let cfg = test_config(&tmp);
        let init = init_vault(&cfg).unwrap();
        assert!(init.created_welcome_note);

        let mut db = Database::open(&cfg.db_path).unwrap();
        let created = create_note(
            &cfg,
            &mut db,
            CreateNoteInput {
                title: "Fix OAuth Refresh".into(),
                body: "# Notes\n- [ ] Step 1\n".into(),
                notebook: Some("work/backend".into()),
                status: Status::Active,
                tags: vec!["rust".into(), "auth".into()],
                pinned: false,
            },
        )
        .unwrap();
        assert_eq!(created.path, "work/backend/fix-oauth-refresh.md");

        let updated = set_note_status(&cfg, &mut db, &created.id, Status::Completed).unwrap();
        assert_eq!(updated.status, Status::Completed);
        let pinned = set_note_pinned(&cfg, &mut db, &created.path, PinMode::Toggle).unwrap();
        assert!(pinned.pinned);

        let deleted = delete_note(&cfg, &mut db, &created.id, false).unwrap();
        assert!(!deleted.hard_deleted);
        assert!(cfg.notes_dir.join(deleted.trashed_to.unwrap()).exists());
        assert!(!cfg.notes_dir.join(&created.path).exists());
    }

    #[test]
    fn updates_note_context_and_records_agent_snapshot() {
        let tmp = TempDir::new().unwrap();
        let cfg = PendropConfig::from_paths(
            tmp.path().join(".pendrop/notes"),
            tmp.path().join(".pendrop/index.db"),
        );
        let init = init_project_vault(&cfg).unwrap();
        assert!(init.created_welcome_note);
        assert!(cfg.notes_dir.join("specs").is_dir());
        assert!(cfg.notes_dir.join("feedback").is_dir());
        assert!(tmp.path().join(".pendrop/.gitignore").is_file());

        let mut db = Database::open(&cfg.db_path).unwrap();
        let welcome = read_note(&cfg, &db, "welcome.md").unwrap();
        assert_eq!(welcome.metadata.status, Status::None);

        let created = create_note(
            &cfg,
            &mut db,
            CreateNoteInput {
                title: "Build Auth".into(),
                body: "# Build Auth\n- [ ] Add login endpoint\n".into(),
                notebook: Some("specs".into()),
                status: Status::Active,
                tags: vec!["api".into()],
                pinned: false,
            },
        )
        .unwrap();

        let updated = update_note(
            &cfg,
            &mut db,
            &created.id,
            UpdateNoteInput {
                append_section: Some("## Agent Context\nImplemented `POST /login`.".into()),
                status: Some(Status::Completed),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.metadata.status, Status::Completed);
        assert!(updated.body.contains("- [ ] Add login endpoint"));
        assert!(updated.body.contains("## Agent Context"));

        let snap = record_agent_snapshot(&cfg, &db, &created.id, "opencode").unwrap();
        let loaded = db.get_agent_dispatch(&created.id).unwrap().unwrap();
        assert_eq!(loaded, snap);
    }
}
