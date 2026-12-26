use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use tempfile::TempDir;

struct McpClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl McpClient {
    fn spawn(notes_dir: &std::path::Path, db_path: &std::path::Path, extra_args: &[&str]) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pendrop"));
        cmd.arg("--notes-dir")
            .arg(notes_dir)
            .arg("--db-path")
            .arg(db_path)
            .arg("mcp")
            .args(extra_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().expect("failed to spawn pendrop mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn send_notification(&mut self, msg: &Value) {
        let line = serde_json::to_string(msg).unwrap();
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn call(&mut self, msg: &Value) -> Value {
        self.send_notification(msg);
        let mut resp_line = String::new();
        let n = self.stdout.read_line(&mut resp_line).unwrap();
        assert!(n > 0, "unexpected EOF from pendrop mcp stdout");
        serde_json::from_str(&resp_line).expect("response must be valid JSON-RPC")
    }

    fn close(mut self) {
        drop(self.stdin);
        let status = self.child.wait().unwrap();
        assert!(status.success(), "pendrop mcp exited with {status}");
    }
}

#[test]
fn mcp_stdio_end_to_end_protocol_and_all_five_tools() {
    let tmp = TempDir::new().unwrap();
    let notes_dir = tmp.path().join("notes");
    let db_path = tmp.path().join("index.db");

    let mut client = McpClient::spawn(&notes_dir, &db_path, &[]);

    // 1. initialize
    let init = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "test-harness", "version": "0.1.0" }
        }
    }));
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(init["result"]["serverInfo"]["name"], "pendrop");

    // notifications/initialized must not produce a response line.
    client.send_notification(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));

    // 2. tools/list
    let listed = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list"
    }));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        vec![
            "search_notes",
            "read_note",
            "create_note",
            "update_note_status",
            "list_notebooks",
            "list_notes",
            "update_note",
        ]
    );

    // 3. create_note
    let created_resp = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "create_note",
            "arguments": {
                "title": "MCP Architecture Decision",
                "body": "# Summary\nUse stdio JSON-RPC for local agents.\n- [ ] Verify schema\n",
                "notebook": "work/agents",
                "status": "active",
                "tags": ["mcp", "rust"]
            }
        }
    }));
    assert_eq!(created_resp["result"]["isError"], false);
    let created: Value =
        serde_json::from_str(created_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    let note_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["path"], "work/agents/mcp-architecture-decision.md");

    // 4. search_notes
    let search_resp = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "search_notes",
            "arguments": { "query": "JSON-RPC", "status": "active", "limit": 10 }
        }
    }));
    let hits: Value =
        serde_json::from_str(search_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["id"], note_id);

    // 5. read_note
    let read_resp = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "name": "read_note",
            "arguments": { "id_or_path": note_id }
        }
    }));
    let doc: Value =
        serde_json::from_str(read_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(doc["frontmatter"]["status"], "active");
    assert!(doc["body"].as_str().unwrap().contains("Use stdio JSON-RPC"));

    // 6. update_note_status
    let update_resp = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": {
            "name": "update_note_status",
            "arguments": {
                "id_or_path": "work/agents/mcp-architecture-decision.md",
                "status": "completed"
            }
        }
    }));
    let updated: Value =
        serde_json::from_str(update_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(updated["status"], "completed");

    // 7. list_notebooks
    let nb_resp = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": "list_notebooks",
            "arguments": {}
        }
    }));
    let tree: Value =
        serde_json::from_str(nb_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(tree["note_count"], 1);
    assert_eq!(tree["status_counts"]["completed"], 1);

    // 7b. list_notes
    let list_resp = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 70,
        "method": "tools/call",
        "params": {
            "name": "list_notes",
            "arguments": { "notebook": "work", "recursive": true, "status": "completed" }
        }
    }));
    assert_eq!(list_resp["result"]["isError"], false);
    let listed_notes: Value =
        serde_json::from_str(list_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(listed_notes.as_array().unwrap().len(), 1);
    assert_eq!(listed_notes[0]["id"], note_id);

    // 7c. update_note (append context section + flip status back to active)
    let ctx_resp = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 71,
        "method": "tools/call",
        "params": {
            "name": "update_note",
            "arguments": {
                "id_or_path": note_id,
                "append_section": "## Agent Context\nVerified JSON-RPC schema.",
                "status": "active"
            }
        }
    }));
    assert_eq!(ctx_resp["result"]["isError"], false);
    let ctx_doc: Value =
        serde_json::from_str(ctx_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ctx_doc["status"], "active");
    assert!(ctx_doc["body"].as_str().unwrap().contains("## Agent Context"));
    assert!(ctx_doc["body"].as_str().unwrap().contains("Use stdio JSON-RPC"));

    // 8. Non-existent note produces isError=true tool response without crashing server.
    let missing_resp = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 8,
        "method": "tools/call",
        "params": {
            "name": "read_note",
            "arguments": { "id_or_path": "missing.md" }
        }
    }));
    assert_eq!(missing_resp["result"]["isError"], true);

    client.close();
}

#[test]
fn mcp_workspace_flag_isolates_tools() {
    let tmp = TempDir::new().unwrap();
    let notes_dir = tmp.path().join("notes");
    let db_path = tmp.path().join("index.db");

    // Pre-create one outside note and one inside note.
    let bin = env!("CARGO_BIN_EXE_pendrop");
    Command::new(bin)
        .args(["--notes-dir", notes_dir.to_str().unwrap(), "--db-path", db_path.to_str().unwrap(), "new", "Personal Secret", "--notebook", "personal"])
        .output()
        .unwrap();

    let mut client = McpClient::spawn(&notes_dir, &db_path, &["--workspace", "work"]);
    let _ = client.call(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }));

    let create_resp = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "create_note",
            "arguments": { "title": "Work Item", "body": "Inside workspace." }
        }
    }));
    let created: Value =
        serde_json::from_str(create_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(created["notebook"], "work");

    // Attempting to read outside workspace fails cleanly.
    let blocked = client.call(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "read_note",
            "arguments": { "id_or_path": "personal/personal-secret.md" }
        }
    }));
    assert_eq!(blocked["result"]["isError"], true);

    client.close();
}
