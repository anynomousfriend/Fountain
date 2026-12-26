use pendrop_core::db::Database;
use pendrop_core::model::{ListFilter, PendropError, SearchQuery, Status};
use pendrop_core::sync::{
    self, CreateNoteInput, UpdateNoteInput, sanitize_notebook_subpath,
};
use pendrop_core::PendropConfig;
use serde_json::{Value, json};
use std::io::{self, BufRead, BufWriter, Write};

const SUPPORTED_PROTOCOLS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const DEFAULT_PROTOCOL: &str = "2024-11-05";

/// Run the line-delimited JSON-RPC 2.0 MCP server over stdin/stdout.
pub fn run_stdio(config: &PendropConfig, workspace: Option<String>) -> Result<(), PendropError> {
    let workspace = match workspace {
        Some(raw) => {
            let clean = sanitize_notebook_subpath(&raw)?;
            if clean.is_empty() { None } else { Some(clean) }
        }
        None => None,
    };

    let mut db = Database::open(&config.db_path)?;
    // Warm initial sync before serving requests.
    if let Err(err) = sync::sync_vault(&config.notes_dir, &mut db, false) {
        eprintln!("pendrop mcp initial sync warning: {err}");
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut line = String::new();

    loop {
        line.clear();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                write_json_line(
                    &mut writer,
                    &json_rpc_error(Value::Null, -32700, format!("parse error: {err}")),
                )?;
                continue;
            }
        };

        if let Some(resp) = handle_message(config, &mut db, workspace.as_deref(), req) {
            write_json_line(&mut writer, &resp)?;
        }
    }

    Ok(())
}

fn write_json_line<W: Write>(writer: &mut W, value: &Value) -> Result<(), PendropError> {
    let line = serde_json::to_string(value)?;
    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

fn handle_message(
    config: &PendropConfig,
    db: &mut Database,
    workspace: Option<&str>,
    msg: Value,
) -> Option<Value> {
    let id = msg.get("id").cloned();
    let is_notification = id.is_none() || id.as_ref().is_some_and(Value::is_null);

    if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return if is_notification {
            None
        } else {
            Some(json_rpc_error(
                id.unwrap_or(Value::Null),
                -32600,
                "invalid Request: jsonrpc must be \"2.0\"",
            ))
        };
    }

    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        return if is_notification {
            None
        } else {
            Some(json_rpc_error(
                id.unwrap_or(Value::Null),
                -32600,
                "invalid Request: missing method",
            ))
        };
    };

    // Notifications require no response.
    if method.starts_with("notifications/") || id.is_none() {
        return None;
    }
    let req_id = id.unwrap();
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    let result = match method {
        "initialize" => Ok(handle_initialize(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(handle_tools_list()),
        "tools/call" => handle_tools_call(config, db, workspace, &params),
        _ => Err((-32601, format!("method not found: {method}"))),
    };

    Some(match result {
        Ok(res) => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": res
        }),
        Err((code, message)) => json_rpc_error(req_id, code, message),
    })
}

fn handle_initialize(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PROTOCOL);
    let protocol_version = if SUPPORTED_PROTOCOLS.contains(&requested) {
        requested
    } else {
        DEFAULT_PROTOCOL
    };

    json!({
        "protocolVersion": protocol_version,
        "capabilities": {
            "tools": {
                "listChanged": false
            }
        },
        "serverInfo": {
            "name": "pendrop",
            "version": env!("CARGO_PKG_VERSION")
        }
    })
}

fn handle_tools_list() -> Value {
    let status_schema = json!({
        "type": "string",
        "enum": ["active", "on_hold", "completed", "dropped", "none"]
    });

    json!({
        "tools": [
            {
                "name": "search_notes",
                "description": "Search Markdown notes using SQLite FTS5 ranking, returning paths, statuses, tags, task counts, and match snippets.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Search terms" },
                        "notebook": { "type": "string", "description": "Optional notebook directory filter" },
                        "status": status_schema,
                        "limit": { "type": "integer", "minimum": 1, "description": "Max results to return" }
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }
            },
            {
                "name": "read_note",
                "description": "Read full Markdown content and parsed YAML frontmatter for a note by ULID, relative path, or unique filename.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "id_or_path": { "type": "string", "description": "Note ULID, relative path, or unique filename" }
                    },
                    "required": ["id_or_path"],
                    "additionalProperties": false
                }
            },
            {
                "name": "create_note",
                "description": "Create a new Markdown note with YAML frontmatter and immediately update the SQLite index.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Note title" },
                        "body": { "type": "string", "description": "Markdown body content" },
                        "notebook": { "type": "string", "description": "Optional target notebook path" },
                        "status": status_schema,
                        "tags": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional tags"
                        }
                    },
                    "required": ["title", "body"],
                    "additionalProperties": false
                }
            },
            {
                "name": "update_note_status",
                "description": "Update a note's frontmatter status in-place without modifying its Markdown body.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "id_or_path": { "type": "string", "description": "Note ULID, relative path, or unique filename" },
                        "status": {
                            "type": "string",
                            "enum": ["active", "on_hold", "completed", "dropped", "none"]
                        }
                    },
                    "required": ["id_or_path", "status"],
                    "additionalProperties": false
                }
            },
            {
                "name": "list_notebooks",
                "description": "Return the nested notebook hierarchy with direct and recursive note counts and status breakdowns.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "list_notes",
                "description": "List notes in a notebook or across the vault, filtered optionally by notebook, status, or tag.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "notebook": { "type": "string", "description": "Optional notebook path filter (empty string for root)" },
                        "recursive": { "type": "boolean", "description": "Include descendant sub-notebooks when filtering by notebook (default true)" },
                        "status": status_schema,
                        "tag": { "type": "string", "description": "Optional exact tag filter" }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "update_note",
                "description": "Update an existing note's body, append a context/progress section, or update status/tags in-place.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "id_or_path": { "type": "string", "description": "Note ULID, relative path, or unique filename" },
                        "body": { "type": "string", "description": "Replace full Markdown body content" },
                        "append_section": { "type": "string", "description": "Append a Markdown section (such as ## Agent Context) cleanly to the end of the body" },
                        "status": status_schema,
                        "tags": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional replacement tags list"
                        }
                    },
                    "required": ["id_or_path"],
                    "additionalProperties": false
                }
            }
        ]
    })
}

fn handle_tools_call(
    config: &PendropConfig,
    db: &mut Database,
    workspace: Option<&str>,
    params: &Value,
) -> Result<Value, (i64, String)> {
    let tool_name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| (-32602, "missing tool name".to_string()))?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err((-32602, "tool arguments must be an object".to_string()));
    }

    // Ensure disk edits made in Neovim or externally are fresh before every tool call.
    if let Err(err) = sync::sync_vault(&config.notes_dir, db, false) {
        return Ok(tool_error(format!("sync failed: {err}")));
    }

    let exec_result: Result<Value, PendropError> = match tool_name {
        "search_notes" => exec_search_notes(config, db, workspace, &args),
        "read_note" => exec_read_note(config, db, workspace, &args),
        "create_note" => exec_create_note(config, db, workspace, &args),
        "update_note" => exec_update_note(config, db, workspace, &args),
        "update_note_status" => exec_update_note_status(config, db, workspace, &args),
        "list_notebooks" => exec_list_notebooks(config, db, workspace),
        "list_notes" => exec_list_notes(config, db, workspace, &args),
        other => return Err((-32602, format!("unknown tool: {other}"))),
    };

    // Map invalid required parameters cleanly vs domain errors.
    match exec_result {
        Ok(payload) => Ok(tool_ok(&payload)),
        Err(PendropError::InvalidInput(msg)) if msg.starts_with("__param__:") => {
            Err((-32602, msg.trim_start_matches("__param__:").to_string()))
        }
        Err(err) => Ok(tool_error(err.to_string())),
    }
}

fn return_param_err_placeholder(msg: String) -> PendropError {
    PendropError::InvalidInput(format!("__param__:{msg}"))
}

fn required_str(args: &Value, key: &str) -> Result<String, PendropError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| return_param_err_placeholder(format!("missing required string '{key}'")))
}

fn optional_str(args: &Value, key: &str) -> Result<Option<String>, PendropError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(return_param_err_placeholder(format!(
            "parameter '{key}' must be a string"
        ))),
    }
}

fn exec_search_notes(
    config: &PendropConfig,
    db: &Database,
    workspace: Option<&str>,
    args: &Value,
) -> Result<Value, PendropError> {
    let query_str = required_str(args, "query")?;
    let notebook = match optional_str(args, "notebook")? {
        Some(nb) => Some(sanitize_notebook_subpath(&nb)?),
        None => None,
    };
    let status = match optional_str(args, "status")? {
        Some(st) => Some(st.parse::<Status>()?),
        None => None,
    };
    let limit = match args.get("limit") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v.as_u64().ok_or_else(|| {
                return_param_err_placeholder("parameter 'limit' must be a positive integer".into())
            })?;
            if n == 0 {
                return Err(return_param_err_placeholder(
                    "parameter 'limit' must be >= 1".into(),
                ));
            }
            Some(n as usize)
        }
    };

    let hits = db.search_notes(
        &SearchQuery {
            query: query_str,
            workspace: workspace.map(str::to_string),
            notebook,
            recursive: true,
            status,
            limit,
            raw_fts: false,
        },
        Some(&config.notes_dir),
    )?;
    Ok(serde_json::to_value(hits)?)
}

fn exec_read_note(
    config: &PendropConfig,
    db: &Database,
    workspace: Option<&str>,
    args: &Value,
) -> Result<Value, PendropError> {
    let id_or_path = required_str(args, "id_or_path")?;
    let doc = sync::read_note(config, db, &id_or_path)?;
    ensure_in_workspace(&doc.metadata.notebook, workspace)?;
    Ok(serde_json::to_value(doc)?)
}

fn exec_create_note(
    config: &PendropConfig,
    db: &mut Database,
    workspace: Option<&str>,
    args: &Value,
) -> Result<Value, PendropError> {
    let title = required_str(args, "title")?;
    let body = required_str(args, "body")?;
    let status = match optional_str(args, "status")? {
        Some(st) => st.parse::<Status>()?,
        None => Status::None,
    };
    let tags = optional_str_array(args, "tags")?.unwrap_or_default();

    let requested_nb = optional_str(args, "notebook")?
        .map(|s| sanitize_notebook_subpath(&s))
        .transpose()?;

    let effective_nb = match (workspace, requested_nb) {
        (Some(ws), None) => Some(ws.to_string()),
        (Some(ws), Some(nb)) => {
            if nb.is_empty() {
                Some(ws.to_string())
            } else if nb == ws || nb.starts_with(&format!("{ws}/")) {
                Some(nb)
            } else {
                Some(format!("{ws}/{nb}"))
            }
        }
        (None, nb) => nb,
    };

    let created = sync::create_note(
        config,
        db,
        CreateNoteInput {
            title,
            body,
            notebook: effective_nb,
            status,
            tags,
            pinned: false,
        },
    )?;
    if std::env::var_os("PENDROP_AGENT_RUN").is_some() {
        let _ = sync::record_agent_snapshot(config, db, &created.id, "mcp-agent");
    }
    Ok(serde_json::to_value(created)?)
}

fn optional_str_array(args: &Value, key: &str) -> Result<Option<Vec<String>>, PendropError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut parsed = Vec::with_capacity(items.len());
            for item in items {
                let s = item.as_str().ok_or_else(|| {
                    return_param_err_placeholder(format!("parameter '{key}' must contain strings"))
                })?;
                parsed.push(s.to_string());
            }
            Ok(Some(parsed))
        }
        Some(_) => Err(return_param_err_placeholder(format!(
            "parameter '{key}' must be an array of strings"
        ))),
    }
}

fn optional_bool(args: &Value, key: &str) -> Result<Option<bool>, PendropError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(return_param_err_placeholder(format!(
            "parameter '{key}' must be a boolean"
        ))),
    }
}

fn exec_update_note(
    config: &PendropConfig,
    db: &mut Database,
    workspace: Option<&str>,
    args: &Value,
) -> Result<Value, PendropError> {
    let id_or_path = required_str(args, "id_or_path")?;
    let body = optional_str(args, "body")?;
    let append_section = optional_str(args, "append_section")?;
    let status = match optional_str(args, "status")? {
        Some(st) => Some(st.parse::<Status>()?),
        None => None,
    };
    let tags = optional_str_array(args, "tags")?;

    if workspace.is_some() {
        let meta = db.resolve_note(&id_or_path, Some(&config.notes_dir))?;
        ensure_in_workspace(&meta.notebook, workspace)?;
    }

    let updated = sync::update_note(
        config,
        db,
        &id_or_path,
        UpdateNoteInput {
            body,
            append_section,
            status,
            tags,
        },
    )?;
    if std::env::var_os("PENDROP_AGENT_RUN").is_some() {
        let _ = sync::record_agent_snapshot(config, db, &updated.metadata.id, "mcp-agent");
    }
    Ok(serde_json::to_value(updated)?)
}

fn exec_update_note_status(
    config: &PendropConfig,
    db: &mut Database,
    workspace: Option<&str>,
    args: &Value,
) -> Result<Value, PendropError> {
    let id_or_path = required_str(args, "id_or_path")?;
    let status_str = required_str(args, "status")?;
    let status = status_str.parse::<Status>()?;

    if workspace.is_some() {
        let meta = db.resolve_note(&id_or_path, Some(&config.notes_dir))?;
        ensure_in_workspace(&meta.notebook, workspace)?;
    }

    let updated = sync::set_note_status(config, db, &id_or_path, status)?;
    if std::env::var_os("PENDROP_AGENT_RUN").is_some() {
        let _ = sync::record_agent_snapshot(config, db, &updated.id, "mcp-agent");
    }
    Ok(serde_json::to_value(updated)?)
}

fn exec_list_notebooks(
    config: &PendropConfig,
    db: &Database,
    workspace: Option<&str>,
) -> Result<Value, PendropError> {
    let tree = sync::list_notebooks_with_dirs(config, db, workspace)?;
    Ok(serde_json::to_value(tree)?)
}

fn exec_list_notes(
    config: &PendropConfig,
    db: &Database,
    workspace: Option<&str>,
    args: &Value,
) -> Result<Value, PendropError> {
    let notebook = match optional_str(args, "notebook")? {
        Some(nb) => Some(sanitize_notebook_subpath(&nb)?),
        None => None,
    };
    let recursive = optional_bool(args, "recursive")?.unwrap_or(true);
    let status = match optional_str(args, "status")? {
        Some(st) => Some(st.parse::<Status>()?),
        None => None,
    };
    let tag = optional_str(args, "tag")?;

    let notes = db.list_notes(
        &ListFilter {
            workspace: workspace.map(str::to_string),
            notebook,
            recursive,
            status,
            tag,
        },
        Some(&config.notes_dir),
    )?;
    Ok(serde_json::to_value(notes)?)
}

fn ensure_in_workspace(notebook: &str, workspace: Option<&str>) -> Result<(), PendropError> {
    if let Some(ws) = workspace {
        let inside = notebook == ws || notebook.starts_with(&format!("{ws}/"));
        if !inside {
            return Err(PendropError::InvalidPath(
                notebook.to_string(),
                format!("note is outside scoped workspace '{ws}'"),
            ));
        }
    }
    Ok(())
}

fn tool_ok(payload: &Value) -> Value {
    let text = serde_json::to_string_pretty(payload).unwrap_or_else(|_| payload.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    })
}

fn tool_error(message: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true
    })
}

fn json_rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}
