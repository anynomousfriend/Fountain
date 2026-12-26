use crate::agents::{ProjectConfig, build_agent_command, build_dispatch_prompt};
use pendrop_core::PendropConfig;
use pendrop_core::db::Database;
use pendrop_core::model::{ListFilter, NoteMetadata, PendropError, Status};
use pendrop_core::parser::{compute_line_diff, has_spec_content};
use pendrop_core::sync;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Result returned by `pendrop prepare-dispatch` for driving an interactive agent pane.
#[derive(Debug, Clone, Serialize)]
pub struct PreparedDispatch {
    pub dispatch: bool,
    pub mode: String,
    pub status: String,
    pub reactivated: bool,
    pub note_id: String,
    pub note_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abs_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Runtime options for `pendrop watch`.
#[derive(Debug, Clone)]
pub struct WatchOptions {
    pub project_dir: PathBuf,
    pub agent_override: Option<String>,
    pub agent_cmd_override: Option<String>,
    pub debounce_ms: Option<u64>,
    pub poll_ms: u64,
    pub once: bool,
    pub json_mode: bool,
}

/// Summary of a single `watch` polling cycle (used by `--once` and integration tests).
#[derive(Debug, Clone, Default)]
pub struct WatchCycleStats {
    pub dispatched: usize,
    pub skipped_drafts: usize,
    pub waiting_debounce: usize,
    pub failed: usize,
}

/// Path to the manual immediate-trigger marker file inside `.pendrop/`.
pub fn trigger_file_path(pendrop_cfg: &PendropConfig, project_dir: &Path) -> PathBuf {
    pendrop_cfg
        .notes_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| project_dir.join(".pendrop"))
        .join("trigger")
}

/// Run the note watcher and auto-dispatch loop until interrupted (or one pass if `opts.once`).
pub fn run_watch(pendrop_cfg: &PendropConfig, opts: &WatchOptions) -> Result<WatchCycleStats, PendropError> {
    let mut profile = resolve_watch_profile(opts)?;
    if let Some(ms) = opts.debounce_ms {
        profile.debounce_ms = ms;
    }

    let mut db = Database::open(&pendrop_cfg.db_path)?;
    sync::sync_vault(&pendrop_cfg.notes_dir, &mut db, false)?;

    let mut pending_since: HashMap<String, (String, Instant)> = HashMap::new();
    let trigger_path = trigger_file_path(pendrop_cfg, &opts.project_dir);

    if opts.once {
        let debounce = Duration::from_millis(opts.debounce_ms.unwrap_or(0));
        return run_watch_cycle(
            pendrop_cfg,
            &mut db,
            &opts.project_dir,
            &profile,
            &trigger_path,
            debounce,
            true,
            opts.json_mode,
            &mut pending_since,
        );
    }

    log_status(
        opts.json_mode,
        &format!(
            "[pendrop] watching {} (project={}, agent={}, debounce={}ms)",
            pendrop_cfg.notes_dir.display(),
            opts.project_dir.display(),
            profile.agent,
            profile.debounce_ms
        ),
    );

    if profile.agent == "none" {
        log_status(
            opts.json_mode,
            "[pendrop] agent auto-dispatch is disabled (notes-only mode). Press Ctrl+C or close Neovim to exit.",
        );
    }

    let poll_interval = Duration::from_millis(opts.poll_ms.max(100));
    loop {
        // Reload config if user changes selected agent while running.
        if opts.agent_override.is_none()
            && opts.agent_cmd_override.is_none()
            && let Ok(Some(reloaded)) = ProjectConfig::load(&opts.project_dir)
        {
            profile = reloaded;
            if let Some(ms) = opts.debounce_ms {
                profile.debounce_ms = ms;
            }
        }

        let debounce = Duration::from_millis(profile.debounce_ms);
        if let Err(err) = run_watch_cycle(
            pendrop_cfg,
            &mut db,
            &opts.project_dir,
            &profile,
            &trigger_path,
            debounce,
            false,
            opts.json_mode,
            &mut pending_since,
        ) {
            eprintln!("[pendrop] watch cycle warning: {err}");
        }

        std::thread::sleep(poll_interval);
    }
}

fn resolve_watch_profile(opts: &WatchOptions) -> Result<ProjectConfig, PendropError> {
    if let Some(agent) = &opts.agent_override {
        return ProjectConfig::from_agent_choice(agent, opts.agent_cmd_override.clone());
    }
    if let Some(cmd) = &opts.agent_cmd_override {
        return ProjectConfig::from_agent_choice("custom", Some(cmd.clone()));
    }
    if let Some(loaded) = ProjectConfig::load(&opts.project_dir)? {
        return Ok(loaded);
    }
    Err(PendropError::InvalidInput(format!(
        "no .pendrop/config.json found in {} (run `pendrop` or pass `--agent <name>`)",
        opts.project_dir.display()
    )))
}

#[allow(clippy::too_many_arguments)]
pub fn run_watch_cycle(
    pendrop_cfg: &PendropConfig,
    db: &mut Database,
    project_dir: &Path,
    profile: &ProjectConfig,
    trigger_path: &Path,
    debounce: Duration,
    force_immediate: bool,
    json_mode: bool,
    pending_since: &mut HashMap<String, (String, Instant)>,
) -> Result<WatchCycleStats, PendropError> {
    let mut stats = WatchCycleStats::default();
    let forced_targets = consume_trigger_targets(trigger_path);

    if profile.agent == "none" && forced_targets.is_empty() {
        return Ok(stats);
    }

    sync::sync_vault(&pendrop_cfg.notes_dir, db, false)?;

    let active_notes = db.list_notes(
        &ListFilter {
            status: Some(Status::Active),
            ..Default::default()
        },
        Some(&pendrop_cfg.notes_dir),
    )?;

    let active_ids: HashSet<String> = active_notes.iter().map(|n| n.id.clone()).collect();
    pending_since.retain(|id, _| active_ids.contains(id));

    let now = Instant::now();
    let mut ready_queue: Vec<(NoteMetadata, pendrop_core::NoteDocument, Option<String>)> = Vec::new();

    for meta in active_notes {
        let is_forced = is_note_forced(&meta, &forced_targets);
        let doc = match sync::read_note(pendrop_cfg, db, &meta.id) {
            Ok(d) => d,
            Err(_) => continue,
        };

        if !is_forced && !has_spec_content(&doc.metadata.title, &doc.body) {
            stats.skipped_drafts += 1;
            pending_since.remove(&meta.id);
            continue;
        }

        let (_, current_hash) = sync::canonical_note_snapshot(&doc);
        let prev_record = db.get_agent_dispatch(&meta.id)?;

        let needs_dispatch = if is_forced {
            true
        } else {
            match &prev_record {
                None => true,
                Some(prev) => prev.last_content_hash != current_hash || prev.last_status != Status::Active,
            }
        };

        if !needs_dispatch {
            pending_since.remove(&meta.id);
            continue;
        }

        if force_immediate || is_forced || debounce.is_zero() {
            pending_since.remove(&meta.id);
            ready_queue.push((meta, doc, prev_record.map(|p| p.last_content)));
            continue;
        }

        match pending_since.get_mut(&meta.id) {
            Some((seen_hash, first_seen)) => {
                if *seen_hash != current_hash {
                    *seen_hash = current_hash;
                    *first_seen = now;
                    stats.waiting_debounce += 1;
                } else if now.duration_since(*first_seen) >= debounce {
                    pending_since.remove(&meta.id);
                    ready_queue.push((meta, doc, prev_record.map(|p| p.last_content)));
                } else {
                    stats.waiting_debounce += 1;
                }
            }
            None => {
                log_status(
                    json_mode,
                    &format!(
                        "[pendrop] change detected in {} (waiting {}ms debounce)...",
                        meta.path,
                        debounce.as_millis()
                    ),
                );
                pending_since.insert(meta.id.clone(), (current_hash, now));
                stats.waiting_debounce += 1;
            }
        }
    }

    for (meta, doc, previous_content) in ready_queue {
        let (current_snapshot, _) = sync::canonical_note_snapshot(&doc);
        let prompt = build_dispatch_prompt(
            project_dir,
            &doc,
            previous_content.as_deref(),
            &current_snapshot,
        );

        let mode_label = if previous_content.is_some() {
            "feedback/update"
        } else {
            "new spec"
        };
        log_status(
            json_mode,
            &format!(
                "\n[pendrop] >>> shipping {} ({}) via `{}`",
                meta.path, mode_label, profile.agent
            ),
        );

        let started = Instant::now();
        let mut cmd = build_agent_command(profile, pendrop_cfg, project_dir, &doc, &prompt)?;
        let status = if json_mode {
            match cmd.output() {
                Ok(out) => {
                    if !out.stdout.is_empty() {
                        eprint!("{}", String::from_utf8_lossy(&out.stdout));
                    }
                    if !out.stderr.is_empty() {
                        eprint!("{}", String::from_utf8_lossy(&out.stderr));
                    }
                    Ok(out.status)
                }
                Err(e) => Err(e),
            }
        } else {
            cmd.status()
        };
        let elapsed = started.elapsed().as_secs_f32();

        match status {
            Ok(exit) if exit.success() => {
                log_status(
                    json_mode,
                    &format!("[pendrop] <<< finished {} in {:.1}s", meta.path, elapsed),
                );
                stats.dispatched += 1;
            }
            Ok(exit) => {
                eprintln!(
                    "[pendrop] <<< `{}` exited with status {} after {:.1}s (edit note or run :PenShip to retry)",
                    profile.agent, exit, elapsed
                );
                stats.failed += 1;
            }
            Err(err) => {
                eprintln!("[pendrop] <<< failed to spawn `{}`: {err}", profile.agent);
                stats.failed += 1;
            }
        }

        // Re-sync disk edits and snapshot the post-run note so the agent's context updates do not loop.
        if let Err(err) = sync::sync_vault(&pendrop_cfg.notes_dir, db, false) {
            eprintln!("[pendrop] post-run sync warning: {err}");
        }
        if let Err(err) = sync::record_agent_snapshot(pendrop_cfg, db, &meta.id, &profile.agent) {
            eprintln!("[pendrop] failed to snapshot {}: {err}", meta.path);
        }
    }

    Ok(stats)
}

fn log_status(json_mode: bool, msg: &str) {
    if json_mode {
        eprintln!("{msg}");
    } else {
        println!("{msg}");
    }
}

/// Sync, check whether `target` has new specs/feedback to send to an interactive pane,
/// write `.pendrop/last-diff.md` if applicable, and snapshot the new state.
pub fn prepare_interactive_dispatch(
    pendrop_cfg: &PendropConfig,
    target: &str,
    agent_name: &str,
    force: bool,
) -> Result<PreparedDispatch, PendropError> {
    let mut db = Database::open(&pendrop_cfg.db_path)?;
    sync::sync_vault(&pendrop_cfg.notes_dir, &mut db, false)?;

    let mut doc = sync::read_note(pendrop_cfg, &db, target)?;
    let (mut current_snapshot, mut current_hash) = sync::canonical_note_snapshot(&doc);
    let prev_record = db.get_agent_dispatch(&doc.metadata.id)?;

    // If the agent already processed this note (and marked it completed/on_hold),
    // editing it in Neovim and saving (:w) automatically reopens it for feedback execution.
    let mut reactivated = false;
    if !force
        && doc.metadata.status != Status::Active
        && doc.metadata.status != Status::Dropped
        && let Some(prev) = &prev_record
        && prev.last_content_hash != current_hash
        && has_spec_content(&doc.metadata.title, &doc.body)
    {
        sync::set_note_status(pendrop_cfg, &mut db, &doc.metadata.id, Status::Active)?;
        doc = sync::read_note(pendrop_cfg, &db, &doc.metadata.id)?;
        let refreshed = sync::canonical_note_snapshot(&doc);
        current_snapshot = refreshed.0;
        current_hash = refreshed.1;
        reactivated = true;
    }

    if !force && (doc.metadata.status != Status::Active || !has_spec_content(&doc.metadata.title, &doc.body)) {
        return Ok(PreparedDispatch {
            dispatch: false,
            mode: "skipped".to_string(),
            status: doc.metadata.status.to_string(),
            reactivated: false,
            note_id: doc.metadata.id,
            note_path: doc.metadata.path,
            abs_path: doc.metadata.abs_path,
            diff_path: None,
            message: None,
        });
    }

    let changed = match &prev_record {
        None => true,
        Some(prev) => prev.last_content_hash != current_hash || prev.last_status != Status::Active,
    };

    if !force && !changed {
        return Ok(PreparedDispatch {
            dispatch: false,
            mode: "unchanged".to_string(),
            status: doc.metadata.status.to_string(),
            reactivated: false,
            note_id: doc.metadata.id,
            note_path: doc.metadata.path,
            abs_path: doc.metadata.abs_path,
            diff_path: None,
            message: None,
        });
    }

    let mut diff_path: Option<String> = None;
    let mode = if let Some(prev) = &prev_record {
        let diff = compute_line_diff(&prev.last_content, &current_snapshot);
        if !diff.trim().is_empty()
            && let Some(pendrop_dir) = pendrop_cfg.notes_dir.parent()
        {
            let diff_file = pendrop_dir.join("last-diff.md");
            let header = format!(
                "# Feedback / Diff for `{}`\n\n```diff\n{}\n```\n",
                doc.metadata.path,
                diff.trim_end()
            );
            fs::write(&diff_file, header)?;
            diff_path = Some(diff_file.to_string_lossy().into_owned());
        }
        "feedback".to_string()
    } else {
        "spec".to_string()
    };

    sync::record_agent_snapshot(pendrop_cfg, &db, &doc.metadata.id, agent_name)?;

    let note_ref = if pendrop_cfg.notes_dir.ends_with(".pendrop/notes") {
        format!(".pendrop/notes/{}", doc.metadata.path)
    } else {
        doc.metadata
            .abs_path
            .clone()
            .unwrap_or_else(|| doc.metadata.path.clone())
    };
    let message = match &diff_path {
        Some(dp) => {
            let diff_ref = if pendrop_cfg.notes_dir.ends_with(".pendrop/notes") {
                ".pendrop/last-diff.md"
            } else {
                dp.as_str()
            };
            format!(
                "New feedback in {note_ref} (diff at {diff_ref}). Read both, apply the requested changes, and update the note's checkboxes, ## Agent Context, and status."
            )
        }
        None => format!(
            "Read and implement {note_ref}. When done, update the note's checkboxes, ## Agent Context, and status."
        ),
    };

    Ok(PreparedDispatch {
        dispatch: true,
        mode,
        status: doc.metadata.status.to_string(),
        reactivated,
        note_id: doc.metadata.id,
        note_path: doc.metadata.path,
        abs_path: doc.metadata.abs_path,
        diff_path,
        message: Some(message),
    })
}

fn consume_trigger_targets(trigger_path: &Path) -> Vec<String> {
    if !trigger_path.exists() {
        return Vec::new();
    }
    let raw = fs::read_to_string(trigger_path).unwrap_or_default();
    let _ = fs::remove_file(trigger_path);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return vec!["*".to_string()];
    }
    trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_note_forced(meta: &NoteMetadata, targets: &[String]) -> bool {
    targets.iter().any(|t| {
        t == "*"
            || t == &meta.id
            || t == &meta.path
            || meta.abs_path.as_deref() == Some(t.as_str())
    })
}
