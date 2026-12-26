use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn pendrop_bin() -> &'static str {
    env!("CARGO_BIN_EXE_pendrop")
}

fn run_pendrop(notes_dir: &Path, db_path: &Path, args: &[&str]) -> std::process::Output {
    Command::new(pendrop_bin())
        .arg("--notes-dir")
        .arg(notes_dir)
        .arg("--db-path")
        .arg(db_path)
        .args(args)
        .output()
        .expect("failed to run pendrop binary")
}

fn run_pendrop_json(notes_dir: &Path, db_path: &Path, args: &[&str]) -> Value {
    let mut full_args = args.to_vec();
    full_args.push("--json");
    let out = run_pendrop(notes_dir, db_path, &full_args);
    assert!(
        out.status.success(),
        "pendrop {:?} failed: stderr={}",
        full_args,
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("stdout must be valid JSON")
}

#[test]
fn cli_end_to_end_lifecycle() {
    let tmp = TempDir::new().unwrap();
    let notes_dir = tmp.path().join("notes");
    let db_path = tmp.path().join("index.db");

    // 1. Idempotent init creates welcome note.
    let init1 = run_pendrop_json(&notes_dir, &db_path, &["init"]);
    assert_eq!(init1["created_welcome_note"], true);
    let init2 = run_pendrop_json(&notes_dir, &db_path, &["init"]);
    assert_eq!(init2["created_welcome_note"], false);

    // 2. Create notes across nested notebooks.
    let n1 = run_pendrop_json(
        &notes_dir,
        &db_path,
        &[
            "new",
            "Fix OAuth token refresh",
            "--notebook",
            "work/backend",
            "--status",
            "active",
            "--tags",
            "rust,auth",
            "--body",
            "# Details\n- [x] Reproduce expiry\n- [ ] Add retry backoff\n",
        ],
    );
    let abs_n1 = n1["abs_path"].as_str().unwrap();
    assert!(Path::new(abs_n1).exists());
    assert_eq!(n1["path"], "work/backend/fix-oauth-token-refresh.md");

    let n2 = run_pendrop_json(
        &notes_dir,
        &db_path,
        &[
            "new",
            "Work Roadmap",
            "--notebook",
            "work",
            "--status",
            "on_hold",
            "--tags",
            "planning",
        ],
    );
    assert_eq!(n2["path"], "work/work-roadmap.md");

    // 3. Exact notebook vs recursive workspace listing.
    let exact = run_pendrop_json(&notes_dir, &db_path, &["list", "--notebook", "work"]);
    assert_eq!(exact.as_array().unwrap().len(), 1);
    assert_eq!(exact[0]["id"], n2["id"]);

    let ws_list = run_pendrop_json(&notes_dir, &db_path, &["list", "--workspace", "work"]);
    assert_eq!(ws_list.as_array().unwrap().len(), 2);

    // 4. FTS5 search with hyphenated query & match snippet.
    let hits = run_pendrop_json(&notes_dir, &db_path, &["search", "oauth-refresh"]);
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["id"], n1["id"]);
    assert!(hits[0]["tasks_done"] == 1 && hits[0]["tasks_total"] == 2);

    // 5. Update status in-place without clobbering body, and toggle pin.
    let updated = run_pendrop_json(
        &notes_dir,
        &db_path,
        &["set-status", n1["id"].as_str().unwrap(), "completed"],
    );
    assert_eq!(updated["status"], "completed");
    let raw_after = fs::read_to_string(abs_n1).unwrap();
    assert!(raw_after.contains("- [x] Reproduce expiry"));
    assert!(raw_after.contains("- [ ] Add retry backoff"));

    let pinned = run_pendrop_json(&notes_dir, &db_path, &["pin", n2["path"].as_str().unwrap()]);
    assert_eq!(pinned["pinned"], true);

    // 6. Notebook tree breakdown.
    let tree = run_pendrop_json(&notes_dir, &db_path, &["notebooks"]);
    assert_eq!(tree["note_count"], 3);

    // 7. Delete file externally and verify sync removes it.
    fs::remove_file(abs_n1).unwrap();
    let sync_rep = run_pendrop_json(&notes_dir, &db_path, &["sync"]);
    assert_eq!(sync_rep["deleted"], 1);
    let hits_after = run_pendrop_json(&notes_dir, &db_path, &["search", "oauth"]);
    assert!(hits_after.as_array().unwrap().is_empty());

    // 8. Soft delete moves to .trash/ and removes from DB.
    let del_rep = run_pendrop_json(&notes_dir, &db_path, &["delete", n2["id"].as_str().unwrap()]);
    assert_eq!(del_rep["hard_deleted"], false);
    let trashed_rel = del_rep["trashed_to"].as_str().unwrap();
    assert!(notes_dir.join(trashed_rel).exists());
    let after_soft = run_pendrop_json(&notes_dir, &db_path, &["list", "--workspace", "work"]);
    assert!(after_soft.as_array().unwrap().is_empty());
}

#[test]
fn rejects_path_traversal_cleanly() {
    let tmp = TempDir::new().unwrap();
    let notes_dir = tmp.path().join("notes");
    let db_path = tmp.path().join("index.db");
    let out = run_pendrop(
        &notes_dir,
        &db_path,
        &["new", "Escape", "--notebook", "../../etc", "--json"],
    );
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("error"));
}

#[test]
fn prepare_dispatch_and_snapshot_track_feedback_diffs() {
    let tmp = TempDir::new().unwrap();
    let pendrop_dir = tmp.path().join(".pendrop");
    let notes_dir = pendrop_dir.join("notes");
    let db_path = pendrop_dir.join("index.db");

    let created = run_pendrop_json(
        &notes_dir,
        &db_path,
        &[
            "new",
            "API Spec",
            "--notebook",
            "specs",
            "--status",
            "active",
            "--body",
            "# API Spec\n- [ ] Build GET /health\n",
        ],
    );
    let abs = created["abs_path"].as_str().unwrap();

    // First dispatch produces initial spec message.
    let d1 = run_pendrop_json(&notes_dir, &db_path, &["prepare-dispatch", abs]);
    assert_eq!(d1["dispatch"], true);
    assert_eq!(d1["mode"], "spec");
    assert!(d1["message"].as_str().unwrap().contains("Read and implement"));

    // Unchanged save skips dispatch.
    let d2 = run_pendrop_json(&notes_dir, &db_path, &["prepare-dispatch", abs]);
    assert_eq!(d2["dispatch"], false);

    // Simulated external agent update (including marking completed) + snapshot must NOT generate user diff.
    let mut raw = fs::read_to_string(abs).unwrap();
    raw.push_str("\n## Agent Context\nImplemented /health.\n");
    fs::write(abs, &raw).unwrap();
    let _ = run_pendrop_json(&notes_dir, &db_path, &["set-status", abs, "completed"]);
    let snap = run_pendrop_json(&notes_dir, &db_path, &["snapshot", abs]);
    assert_eq!(snap["last_path"], "specs/api-spec.md");

    // Subsequent user feedback on the completed note auto-reactivates it and produces clean diff.
    let mut after_complete = fs::read_to_string(abs).unwrap();
    after_complete.push_str("\n## Feedback\nAdd metrics endpoint.\n");
    fs::write(abs, &after_complete).unwrap();
    let d3 = run_pendrop_json(&notes_dir, &db_path, &["prepare-dispatch", abs]);
    assert_eq!(d3["dispatch"], true);
    assert_eq!(d3["reactivated"], true);
    assert_eq!(d3["status"], "active");
    assert_eq!(d3["mode"], "feedback");
    let diff_md = fs::read_to_string(pendrop_dir.join("last-diff.md")).unwrap();
    assert!(diff_md.contains("+ ## Feedback"));
    assert!(diff_md.contains("+ Add metrics endpoint."));
    assert!(!diff_md.contains("+ ## Agent Context"));
}
