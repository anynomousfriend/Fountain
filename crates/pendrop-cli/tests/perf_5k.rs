use pendrop_core::db::Database;
use pendrop_core::model::{ListFilter, SearchQuery};
use pendrop_core::sync::sync_vault;
use pendrop_core::PendropConfig;
use std::fs;
use std::process::Command;
use std::time::Instant;
use tempfile::TempDir;

#[test]
fn warm_commands_stay_under_20ms_on_5000_notes() {
    let tmp = TempDir::new().unwrap();
    let notes_dir = tmp.path().join("notes");
    let db_path = tmp.path().join("index.db");

    // Pre-populate 5,000 valid Markdown notes across 25 notebooks.
    for nb_idx in 0..25 {
        let nb_dir = notes_dir.join(format!("group-{:02}/sub-{:02}", nb_idx / 5, nb_idx));
        fs::create_dir_all(&nb_dir).unwrap();
        for note_idx in 0..200 {
            let global_idx = nb_idx * 200 + note_idx;
            let status = match global_idx % 4 {
                0 => "active",
                1 => "on_hold",
                2 => "completed",
                _ => "none",
            };
            let extra = if global_idx % 100 == 0 {
                "oauth token rotation "
            } else {
                ""
            };
            let content = format!(
                "---\n\
                 id: \"01PERF{global_idx:020}\"\n\
                 title: \"Performance Note {global_idx}\"\n\
                 status: \"{status}\"\n\
                 tags: [\"rust\", \"bench\"]\n\
                 pinned: false\n\
                 created_at: \"2026-01-01T00:00:00Z\"\n\
                 updated_at: \"2026-01-01T00:00:00Z\"\n\
                 ---\n\n\
                 # Note {global_idx}\n\n\
                 Benchmark content mentioning {extra}and sqlite fts5 indexing.\n\
                 - [x] Indexed\n- [ ] Verified\n"
            );
            fs::write(nb_dir.join(format!("note-{note_idx:03}.md")), content).unwrap();
        }
    }

    let cfg = PendropConfig::from_paths(&notes_dir, &db_path);
    let mut db = Database::open(&cfg.db_path).unwrap();
    let initial = sync_vault(&cfg.notes_dir, &mut db, false).unwrap();
    assert_eq!(initial.added, 5000);

    // Measure warm in-process incremental sync, search, and list individually.
    let t_sync = Instant::now();
    let warm = sync_vault(&cfg.notes_dir, &mut db, false).unwrap();
    let sync_ms = t_sync.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(warm.unchanged, 5000);

    let t_search = Instant::now();
    let hits = db
        .search_notes(
            &SearchQuery {
                query: "oauth rotation".into(),
                limit: Some(25),
                ..Default::default()
            },
            Some(&cfg.notes_dir),
        )
        .unwrap();
    let search_ms = t_search.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(hits.len(), 25);

    let t_list = Instant::now();
    let list = db
        .list_notes(
            &ListFilter {
                workspace: Some("group-00".into()),
                ..Default::default()
            },
            Some(&cfg.notes_dir),
        )
        .unwrap();
    let list_ms = t_list.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(list.len(), 1000);

    // Measure full CLI binary cold-process invocation (includes DB open + incremental sync + FTS5 search + JSON).
    let bin = env!("CARGO_BIN_EXE_pendrop");
    let start_cli = Instant::now();
    let out = Command::new(bin)
        .arg("--notes-dir")
        .arg(&notes_dir)
        .arg("--db-path")
        .arg(&db_path)
        .args(["search", "oauth rotation", "--limit", "25", "--json"])
        .output()
        .unwrap();
    let cli_ms = start_cli.elapsed().as_secs_f64() * 1000.0;
    assert!(out.status.success());

    eprintln!(
        "5,000-note perf: sync={sync_ms:.2}ms, search={search_ms:.2}ms, list_1k={list_ms:.2}ms, cli_search_total={cli_ms:.2}ms"
    );

    if cfg!(not(debug_assertions)) {
        assert!(
            cli_ms < 20.0,
            "CLI binary search on 5,000 notes exceeded 20ms: {cli_ms:.2}ms"
        );
    } else {
        assert!(
            cli_ms < 250.0,
            "debug CLI binary search unexpectedly slow: {cli_ms:.2}ms"
        );
    }
}
