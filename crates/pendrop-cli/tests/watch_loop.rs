use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn pendrop_bin() -> &'static str {
    env!("CARGO_BIN_EXE_pendrop")
}

fn select_live_agent() -> String {
    if let Ok(explicit) = std::env::var("PENDROP_TEST_AGENT")
        && !explicit.trim().is_empty()
    {
        return explicit.trim().to_string();
    }

    let out = Command::new(pendrop_bin())
        .args(["agents", "--json"])
        .output()
        .expect("failed to execute pendrop agents --json");
    assert!(
        out.status.success(),
        "pendrop agents --json failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let detected: Value = serde_json::from_slice(&out.stdout).unwrap();
    let arr = detected.as_array().expect("agents output must be JSON array");
    arr.first()
        .and_then(|v| v["id"].as_str())
        .map(str::to_string)
        .expect("no supported AI agent CLI (agy, opencode, pi, claude, codex, gemini) found on $PATH for live LLM test")
}

#[test]
fn agents_subcommand_detects_installed_binaries() {
    let tmp = TempDir::new().unwrap();
    let bin_dir = tmp.path().join("fake-bin");
    fs::create_dir_all(&bin_dir).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in ["opencode", "pi"] {
            let p = bin_dir.join(name);
            fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    let out = Command::new(pendrop_bin())
        .env("PATH", &bin_dir)
        .args(["agents", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let detected: Value = serde_json::from_slice(&out.stdout).unwrap();
    let ids: Vec<&str> = detected
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["opencode", "pi"]);
}

#[test]
#[ignore = "launches a real AI agent and may incur provider charges"]
fn watch_loop_ships_specs_prevents_self_loops_and_dispatches_feedback_with_live_llm() {
    let agent_id = select_live_agent();

    let tmp = TempDir::new().unwrap();
    let project_dir = tmp.path().join("live-app");
    let pendrop_dir = project_dir.join(".pendrop");
    let notes_dir = pendrop_dir.join("notes");
    let db_path = pendrop_dir.join("index.db");
    fs::create_dir_all(&notes_dir).unwrap();

    // 1. Draft note (`status: none`) and empty-body active note must NOT invoke the live LLM.
    run_ok(
        &notes_dir,
        &db_path,
        &[
            "new",
            "Draft Idea",
            "--notebook",
            "specs",
            "--status",
            "none",
            "--body",
            "# Draft Idea\nNot ready yet.\n",
        ],
    );
    run_ok(
        &notes_dir,
        &db_path,
        &[
            "new",
            "Empty Heading Only",
            "--notebook",
            "specs",
            "--status",
            "active",
            "--body",
            "# Empty Heading Only\n\n",
        ],
    );

    let pass0 = run_watch_once(&notes_dir, &db_path, &project_dir, &agent_id);
    assert_eq!(pass0["dispatched"], 0);
    assert_eq!(pass0["skipped_drafts"], 1);
    assert_eq!(pass0["failed"], 0);

    // 2. Create an active spec with real instructions -> live LLM ships file + updates note context.
    let spec = run_ok(
        &notes_dir,
        &db_path,
        &[
            "new",
            "Create Greeting File",
            "--notebook",
            "specs",
            "--status",
            "active",
            "--body",
            "# Create Greeting File\n\
             - [ ] Create `hello.txt` in the project root containing the exact line `hello from pendrop`.\n\
             - [ ] Update this note file directly (or via `pendrop update`) to check off the task (`- [x]`) and add an `## Agent Context` section explaining what you created. Keep frontmatter `status: \"active\"`.\n",
        ],
    );
    let spec_id = spec["id"].as_str().unwrap();
    let spec_abs = spec["abs_path"].as_str().unwrap();

    let pass1 = run_watch_once(&notes_dir, &db_path, &project_dir, &agent_id);
    assert_eq!(pass1["failed"], 0, "live agent `{agent_id}` failed during pass 1");
    assert_eq!(pass1["dispatched"], 1);

    let shipped_path = project_dir.join("hello.txt");
    assert!(
        shipped_path.is_file(),
        "live agent `{agent_id}` did not create {}",
        shipped_path.display()
    );
    let shipped_v1 = fs::read_to_string(&shipped_path).unwrap();
    assert!(
        shipped_v1.to_ascii_lowercase().contains("hello from pendrop"),
        "unexpected hello.txt after pass 1: {shipped_v1:?}"
    );

    // 3. Re-running watch immediately MUST NOT re-trigger from the live LLM's own note updates.
    let pass2 = run_watch_once(&notes_dir, &db_path, &project_dir, &agent_id);
    assert_eq!(pass2["dispatched"], 0, "agent self-edit must not re-trigger watch loop");
    assert_eq!(pass2["failed"], 0);

    // 4. Append user feedback to the same note and ensure status is active -> live LLM iterates on same note.
    let note_after_run1 = fs::read_to_string(spec_abs).unwrap();
    let updated_by_user = format!(
        "{}\n\n## Feedback\n\
         - [ ] Update `hello.txt` so it keeps `hello from pendrop` and adds a second line `feedback applied`.\n\
         - [ ] Update `## Agent Context` in this note and set frontmatter `status` to `completed`.\n",
        note_after_run1.trim_end()
    );
    fs::write(spec_abs, updated_by_user).unwrap();
    run_ok(&notes_dir, &db_path, &["set-status", spec_id, "active"]);

    let pass3 = run_watch_once(&notes_dir, &db_path, &project_dir, &agent_id);
    assert_eq!(pass3["failed"], 0, "live agent `{agent_id}` failed during pass 3");
    assert_eq!(pass3["dispatched"], 1);

    let shipped_v2 = fs::read_to_string(&shipped_path).unwrap();
    assert!(
        shipped_v2.to_ascii_lowercase().contains("hello from pendrop")
            && shipped_v2.to_ascii_lowercase().contains("feedback applied"),
        "unexpected hello.txt after feedback pass 3: {shipped_v2:?}"
    );
}

fn run_ok(notes_dir: &Path, db_path: &Path, args: &[&str]) -> Value {
    let out = Command::new(pendrop_bin())
        .arg("--notes-dir")
        .arg(notes_dir)
        .arg("--db-path")
        .arg(db_path)
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "pendrop {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn run_watch_once(notes_dir: &Path, db_path: &Path, project_dir: &Path, agent_id: &str) -> Value {
    let out = Command::new(pendrop_bin())
        .arg("--notes-dir")
        .arg(notes_dir)
        .arg("--db-path")
        .arg(db_path)
        .arg("--json")
        .arg("--agent")
        .arg(agent_id)
        .args(["watch", "--once", "--project-dir"])
        .arg(project_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "pendrop watch --once failed: stderr={}\nstdout={}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
