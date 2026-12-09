use crate::model::{NoteFrontmatter, PendropError, Status};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde_yaml_ng::{Mapping, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// Outcome of inspecting frontmatter in a Markdown file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrontmatterState {
    /// Frontmatter parsed and contained all required fields.
    Valid,
    /// No YAML frontmatter block was present in the file.
    Missing,
    /// Valid YAML mapping was present, but one or more required keys were missing.
    Partial,
    /// Opening/closing `---` delimiters were found, but YAML parsing failed.
    Malformed(String),
}

/// Extracted metadata, tasks, snippet, and raw body from a Markdown note.
#[derive(Debug, Clone)]
pub struct ParsedNote {
    pub state: FrontmatterState,
    pub mapping: Option<Mapping>,
    pub id: Option<String>,
    pub title: String,
    pub status: Status,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub tasks_total: u32,
    pub tasks_done: u32,
    pub snippet: String,
    pub body: String,
    pub line_ending: &'static str,
}

/// Optional mutations applied in-place to an existing note's frontmatter.
#[derive(Debug, Clone, Default)]
pub struct FrontmatterPatch {
    pub id: Option<String>,
    pub title: Option<String>,
    pub status: Option<Status>,
    pub tags: Option<Vec<String>>,
    pub pinned: Option<bool>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

enum SplitFrontmatter<'a> {
    None {
        body: &'a str,
        line_ending: &'static str,
    },
    Present {
        yaml: &'a str,
        body: &'a str,
        line_ending: &'static str,
    },
}

fn strip_bom(input: &str) -> &str {
    input.strip_prefix('\u{feff}').unwrap_or(input)
}

fn detect_line_ending(input: &str) -> &'static str {
    if input.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn split_frontmatter(raw: &str) -> SplitFrontmatter<'_> {
    let text = strip_bom(raw);
    let line_ending = detect_line_ending(text);

    let after_open = if let Some(rest) = text.strip_prefix("---\r\n") {
        rest
    } else if let Some(rest) = text.strip_prefix("---\n") {
        rest
    } else {
        return SplitFrontmatter::None {
            body: text,
            line_ending,
        };
    };

    // Scan lines after opening `---` for a closing `---` line.
    let mut offset = 0usize;
    for chunk in after_open.split_inclusive('\n') {
        let line_no_nl = chunk.trim_end_matches(&['\r', '\n'][..]);
        if line_no_nl.trim() == "---" {
            let yaml = &after_open[..offset];
            let body = &after_open[offset + chunk.len()..];
            return SplitFrontmatter::Present {
                yaml,
                body,
                line_ending,
            };
        }
        offset += chunk.len();
    }

    // Handle closing `---` at EOF without a trailing newline.
    if after_open[offset..].trim() == "---" {
        return SplitFrontmatter::Present {
            yaml: &after_open[..offset],
            body: "",
            line_ending,
        };
    }

    SplitFrontmatter::None {
        body: text,
        line_ending,
    }
}

/// Parse a Markdown document's frontmatter, GFM task counts, title, and snippet.
pub fn parse_note(raw: &str, rel_path: &str) -> ParsedNote {
    match split_frontmatter(raw) {
        SplitFrontmatter::None { body, line_ending } => {
            let analysis = analyze_markdown(body);
            let title = analysis
                .first_h1
                .unwrap_or_else(|| filename_fallback_title(rel_path));
            ParsedNote {
                state: FrontmatterState::Missing,
                mapping: None,
                id: None,
                title,
                status: Status::None,
                tags: Vec::new(),
                pinned: false,
                created_at: None,
                updated_at: None,
                tasks_total: analysis.tasks_total,
                tasks_done: analysis.tasks_done,
                snippet: analysis.snippet,
                body: body.to_string(),
                line_ending,
            }
        }
        SplitFrontmatter::Present {
            yaml,
            body,
            line_ending,
        } => {
            let analysis = analyze_markdown(body);
            let parsed_yaml: Result<Value, _> = if yaml.trim().is_empty() {
                Ok(Value::Mapping(Mapping::new()))
            } else {
                serde_yaml_ng::from_str(yaml)
            };

            match parsed_yaml {
                Ok(Value::Mapping(map)) => parse_mapping(map, body, line_ending, analysis, rel_path),
                Ok(_) => malformed_note(
                    "YAML frontmatter must be a mapping".to_string(),
                    body,
                    line_ending,
                    analysis,
                    rel_path,
                ),
                Err(err) => malformed_note(
                    err.to_string(),
                    body,
                    line_ending,
                    analysis,
                    rel_path,
                ),
            }
        }
    }
}

fn malformed_note(
    error: String,
    body: &str,
    line_ending: &'static str,
    analysis: MarkdownAnalysis,
    rel_path: &str,
) -> ParsedNote {
    let title = analysis
        .first_h1
        .unwrap_or_else(|| filename_fallback_title(rel_path));
    ParsedNote {
        state: FrontmatterState::Malformed(error),
        mapping: None,
        id: None,
        title,
        status: Status::None,
        tags: Vec::new(),
        pinned: false,
        created_at: None,
        updated_at: None,
        tasks_total: analysis.tasks_total,
        tasks_done: analysis.tasks_done,
        snippet: analysis.snippet,
        body: body.to_string(),
        line_ending,
    }
}

fn parse_mapping(
    map: Mapping,
    body: &str,
    line_ending: &'static str,
    analysis: MarkdownAnalysis,
    rel_path: &str,
) -> ParsedNote {
    let mut partial = false;

    let id = get_non_empty_str(&map, "id");
    if id.is_none() {
        partial = true;
    }

    let title = match get_non_empty_str(&map, "title") {
        Some(t) => t,
        None => {
            partial = true;
            analysis
                .first_h1
                .unwrap_or_else(|| filename_fallback_title(rel_path))
        }
    };

    let status = match map.get(Value::String("status".to_string())) {
        Some(Value::String(s)) => s.parse::<Status>().unwrap_or(Status::None),
        Some(Value::Null) | None => {
            partial = true;
            Status::None
        }
        Some(_) => {
            partial = true;
            Status::None
        }
    };

    let tags = match map.get(Value::String("tags".to_string())) {
        Some(Value::Sequence(seq)) => normalize_tags(
            seq.iter()
                .filter_map(|v| v.as_str().map(str::to_string)),
        ),
        Some(Value::String(single)) => normalize_tags(std::iter::once(single.clone())),
        Some(Value::Null) | None => {
            partial = true;
            Vec::new()
        }
        Some(_) => {
            partial = true;
            Vec::new()
        }
    };

    let pinned = match map.get(Value::String("pinned".to_string())) {
        Some(Value::Bool(b)) => *b,
        None | Some(Value::Null) => {
            partial = true;
            false
        }
        Some(_) => {
            partial = true;
            false
        }
    };

    let created_at = get_non_empty_str(&map, "created_at");
    if created_at.is_none() {
        partial = true;
    }

    let updated_at = get_non_empty_str(&map, "updated_at");
    if updated_at.is_none() {
        partial = true;
    }

    ParsedNote {
        state: if partial {
            FrontmatterState::Partial
        } else {
            FrontmatterState::Valid
        },
        mapping: Some(map),
        id,
        title,
        status,
        tags,
        pinned,
        created_at,
        updated_at,
        tasks_total: analysis.tasks_total,
        tasks_done: analysis.tasks_done,
        snippet: analysis.snippet,
        body: body.to_string(),
        line_ending,
    }
}

fn get_non_empty_str(map: &Mapping, key: &str) -> Option<String> {
    map.get(Value::String(key.to_string()))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Deduplicate and trim tags while preserving order.
pub fn normalize_tags<I: IntoIterator<Item = String>>(iter: I) -> Vec<String> {
    let mut out = Vec::new();
    for tag in iter {
        let trimmed = tag.trim().to_string();
        if !trimmed.is_empty() && !out.contains(&trimmed) {
            out.push(trimmed);
        }
    }
    out
}

fn filename_fallback_title(rel_path: &str) -> String {
    Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Untitled")
        .to_string()
}

struct MarkdownAnalysis {
    first_h1: Option<String>,
    tasks_total: u32,
    tasks_done: u32,
    snippet: String,
}

fn analyze_markdown(body: &str) -> MarkdownAnalysis {
    let opts = Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES;
    let parser = Parser::new_ext(body, opts);

    let mut first_h1: Option<String> = None;
    let mut in_h1 = false;
    let mut h1_buf = String::new();
    let mut tasks_total = 0u32;
    let mut tasks_done = 0u32;
    let mut snippet_buf = String::new();

    for event in parser {
        match event {
            Event::Start(Tag::Heading {
                level: HeadingLevel::H1,
                ..
            }) if first_h1.is_none() => {
                in_h1 = true;
                h1_buf.clear();
            }
            Event::End(TagEnd::Heading(HeadingLevel::H1)) if in_h1 => {
                in_h1 = false;
                let trimmed = h1_buf.trim().to_string();
                if !trimmed.is_empty() {
                    first_h1 = Some(trimmed);
                }
            }
            Event::TaskListMarker(checked) => {
                tasks_total += 1;
                if checked {
                    tasks_done += 1;
                }
            }
            Event::Text(text) | Event::Code(text) => {
                if in_h1 {
                    h1_buf.push_str(&text);
                }
                append_snippet_piece(&mut snippet_buf, &text);
            }
            Event::SoftBreak | Event::HardBreak | Event::End(_) => {
                if !snippet_buf.ends_with(' ') && !snippet_buf.is_empty() {
                    snippet_buf.push(' ');
                }
            }
            _ => {}
        }
    }

    let snippet = truncate_snippet(snippet_buf.trim(), 160);

    MarkdownAnalysis {
        first_h1,
        tasks_total,
        tasks_done,
        snippet,
    }
}

fn append_snippet_piece(buf: &mut String, piece: &str) {
    if buf.chars().count() >= 200 {
        return;
    }
    for word in piece.split_whitespace() {
        if !buf.is_empty() && !buf.ends_with(' ') {
            buf.push(' ');
        }
        buf.push_str(word);
        if buf.chars().count() >= 200 {
            break;
        }
    }
}

fn truncate_snippet(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let prefix: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", prefix.trim_end())
}

/// Build an ordered YAML mapping for frontmatter serialization.
pub fn build_frontmatter_mapping(
    existing: Option<&Mapping>,
    fields: &NoteFrontmatter,
) -> Mapping {
    let mut map = Mapping::new();
    map.insert(
        Value::String("id".into()),
        Value::String(fields.id.clone()),
    );
    map.insert(
        Value::String("title".into()),
        Value::String(fields.title.clone()),
    );
    map.insert(
        Value::String("status".into()),
        Value::String(fields.status.as_str().to_string()),
    );
    map.insert(
        Value::String("tags".into()),
        Value::Sequence(
            fields
                .tags
                .iter()
                .map(|t| Value::String(t.clone()))
                .collect(),
        ),
    );
    map.insert(
        Value::String("pinned".into()),
        Value::Bool(fields.pinned),
    );
    map.insert(
        Value::String("created_at".into()),
        Value::String(fields.created_at.clone()),
    );
    map.insert(
        Value::String("updated_at".into()),
        Value::String(fields.updated_at.clone()),
    );

    if let Some(prev) = existing {
        for (k, v) in prev {
            if !map.contains_key(k) {
                map.insert(k.clone(), v.clone());
            }
        }
    }
    map
}

/// Render a complete Markdown file with YAML frontmatter and preserved body.
pub fn render_document(
    mapping: &Mapping,
    body: &str,
    line_ending: &str,
) -> Result<String, PendropError> {
    let yaml_raw = serde_yaml_ng::to_string(mapping)?;
    let yaml_trimmed = yaml_raw.trim_start_matches("---\n").trim_end();
    let yaml_normalized = if line_ending == "\r\n" {
        yaml_trimmed.replace('\n', "\r\n")
    } else {
        yaml_trimmed.to_string()
    };

    let mut out = String::with_capacity(yaml_normalized.len() + body.len() + 16);
    out.push_str("---");
    out.push_str(line_ending);
    if !yaml_normalized.is_empty() {
        out.push_str(&yaml_normalized);
        out.push_str(line_ending);
    }
    out.push_str("---");
    out.push_str(line_ending);
    if !body.is_empty() {
        out.push_str(body);
    }
    Ok(out)
}

/// Render a newly created note with a clean blank line between frontmatter and body.
pub fn render_new_note(fields: &NoteFrontmatter, body: &str) -> Result<String, PendropError> {
    let mapping = build_frontmatter_mapping(None, fields);
    let normalized_body = if body.is_empty() {
        "\n".to_string()
    } else if body.starts_with('\n') {
        body.to_string()
    } else {
        format!("\n{body}")
    };
    render_document(&mapping, &normalized_body, "\n")
}

/// Update frontmatter fields in-place while preserving unknown YAML keys and exact body bytes.
pub fn patch_frontmatter_in_place(
    raw: &str,
    rel_path: &str,
    patch: &FrontmatterPatch,
) -> Result<(String, NoteFrontmatter), PendropError> {
    let parsed = parse_note(raw, rel_path);
    if let FrontmatterState::Malformed(err) = &parsed.state {
        return Err(PendropError::InvalidInput(format!(
            "cannot update malformed YAML frontmatter in '{rel_path}': {err}"
        )));
    }

    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let fields = NoteFrontmatter {
        id: patch
            .id
            .clone()
            .or(parsed.id)
            .unwrap_or_else(|| ulid::Ulid::generate().to_string()),
        title: patch.title.clone().unwrap_or(parsed.title),
        status: patch.status.unwrap_or(parsed.status),
        tags: patch.tags.clone().unwrap_or(parsed.tags),
        pinned: patch.pinned.unwrap_or(parsed.pinned),
        created_at: patch
            .created_at
            .clone()
            .or(parsed.created_at)
            .unwrap_or_else(|| now.clone()),
        updated_at: patch
            .updated_at
            .clone()
            .or(parsed.updated_at)
            .unwrap_or(now),
    };

    let mut mapping = parsed.mapping.unwrap_or_default();
    if mapping.is_empty() {
        mapping = build_frontmatter_mapping(None, &fields);
    } else {
        // Update keys in existing mapping to preserve original key order for untouched custom fields.
        apply_fields_to_mapping(&mut mapping, &fields);
    }

    let body = if matches!(parsed.state, FrontmatterState::Missing) && !parsed.body.is_empty() && !parsed.body.starts_with('\n') {
        format!("{}{}", parsed.line_ending, parsed.body)
    } else {
        parsed.body
    };

    let rendered = render_document(&mapping, &body, parsed.line_ending)?;
    Ok((rendered, fields))
}

fn apply_fields_to_mapping(mapping: &mut Mapping, fields: &NoteFrontmatter) {
    mapping.insert(
        Value::String("id".into()),
        Value::String(fields.id.clone()),
    );
    mapping.insert(
        Value::String("title".into()),
        Value::String(fields.title.clone()),
    );
    mapping.insert(
        Value::String("status".into()),
        Value::String(fields.status.as_str().to_string()),
    );
    mapping.insert(
        Value::String("tags".into()),
        Value::Sequence(
            fields
                .tags
                .iter()
                .map(|t| Value::String(t.clone()))
                .collect(),
        ),
    );
    mapping.insert(
        Value::String("pinned".into()),
        Value::Bool(fields.pinned),
    );
    mapping.insert(
        Value::String("created_at".into()),
        Value::String(fields.created_at.clone()),
    );
    mapping.insert(
        Value::String("updated_at".into()),
        Value::String(fields.updated_at.clone()),
    );
}

/// Convert a YAML mapping into a JSON map for structured MCP responses.
pub fn mapping_to_json_map(
    mapping: Option<&Mapping>,
    fallback: &NoteFrontmatter,
) -> Result<BTreeMap<String, serde_json::Value>, PendropError> {
    if let Some(m) = mapping {
        let json_val = serde_json::to_value(m)?;
        if let serde_json::Value::Object(obj) = json_val {
            return Ok(obj.into_iter().collect());
        }
    }
    let json_val = serde_json::to_value(fallback)?;
    if let serde_json::Value::Object(obj) = json_val {
        return Ok(obj.into_iter().collect());
    }
    Ok(BTreeMap::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_frontmatter_and_tasks() {
        let raw = r#"---
id: "01J9XTEST00000000000000001"
title: "Fix OAuth token refresh"
status: "active"
tags: ["rust", "auth"]
pinned: true
created_at: "2026-01-15T10:00:00Z"
updated_at: "2026-01-15T11:30:00Z"
custom_author: "subhankar"
---

# Context
- [x] Reproduce token expiry
- [ ] Add retry backoff
  * [X] Nested done check

```markdown
- [ ] Not a real task inside code fence
```
"#;
        let parsed = parse_note(raw, "work/auth.md");
        assert_eq!(parsed.state, FrontmatterState::Valid);
        assert_eq!(parsed.id.as_deref(), Some("01J9XTEST00000000000000001"));
        assert_eq!(parsed.title, "Fix OAuth token refresh");
        assert_eq!(parsed.status, Status::Active);
        assert_eq!(parsed.tags, vec!["rust", "auth"]);
        assert!(parsed.pinned);
        assert_eq!(parsed.tasks_total, 3);
        assert_eq!(parsed.tasks_done, 2);
        assert!(parsed.snippet.contains("Context"));
    }

    #[test]
    fn parses_missing_frontmatter_gracefully() {
        let raw = "# Dropped Note Title\n\n- [ ] Task one\n- [x] Task two\n";
        let parsed = parse_note(raw, "inbox/dropped.md");
        assert_eq!(parsed.state, FrontmatterState::Missing);
        assert_eq!(parsed.title, "Dropped Note Title");
        assert_eq!(parsed.status, Status::None);
        assert!(parsed.tags.is_empty());
        assert_eq!(parsed.tasks_total, 2);
        assert_eq!(parsed.tasks_done, 1);

        let fallback = parse_note("Plain text without heading", "notes/my-idea.md");
        assert_eq!(fallback.state, FrontmatterState::Missing);
        assert_eq!(fallback.title, "my-idea");
    }

    #[test]
    fn detects_malformed_yaml_without_panicking() {
        let raw = "---\ntitle: \"Unclosed\ntags: [broken\n---\n# Still Readable\nBody line.\n";
        let parsed = parse_note(raw, "broken.md");
        assert!(matches!(parsed.state, FrontmatterState::Malformed(_)));
        assert_eq!(parsed.title, "Still Readable");
        assert_eq!(parsed.status, Status::None);
        assert!(parsed.body.contains("Body line."));
    }

    #[test]
    fn patches_status_preserving_body_and_custom_keys() {
        let raw = "---\nid: \"01J9X1\"\ntitle: \"Keep Me\"\nstatus: \"active\"\ntags: [\"a\"]\npinned: false\ncreated_at: \"2026-01-01T00:00:00Z\"\nupdated_at: \"2026-01-01T00:00:00Z\"\ncustom_meta:\n  priority: 1\n---\n\nExact   spacing\n\n- [ ] Keep checkbox\n";
        let (updated, fm) = patch_frontmatter_in_place(
            raw,
            "keep.md",
            &FrontmatterPatch {
                status: Some(Status::Completed),
                updated_at: Some("2026-01-02T00:00:00Z".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(fm.status, Status::Completed);
        assert!(updated.contains("priority: 1"));
        assert!(updated.ends_with("\nExact   spacing\n\n- [ ] Keep checkbox\n"));
        let reparsed = parse_note(&updated, "keep.md");
        assert_eq!(reparsed.state, FrontmatterState::Valid);
        assert_eq!(reparsed.status, Status::Completed);
    }

    #[test]
    fn treats_unclosed_leading_thematic_break_as_missing_frontmatter() {
        let raw = "---\n\n# Heading After Horizontal Rule\nBody.\n";
        let parsed = parse_note(raw, "hr.md");
        assert_eq!(parsed.state, FrontmatterState::Missing);
        assert_eq!(parsed.title, "Heading After Horizontal Rule");
    }
}
