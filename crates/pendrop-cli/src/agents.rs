use pendrop_core::PendropConfig;
use pendrop_core::model::{NoteDocument, PendropError};
use pendrop_core::parser::compute_line_diff;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

fn default_debounce_ms() -> u64 {
    1200
}

/// Known AI coding CLI definition used for PATH discovery and command invocation.
#[derive(Debug, Clone, Copy)]
pub struct AgentSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub binary: &'static str,
    pub default_args: &'static [&'static str],
    pub prompt_flag: Option<&'static str>,
    pub interactive_args: &'static [&'static str],
}

/// Supported built-in AI coding agent CLIs in discovery priority order.
pub const KNOWN_AGENTS: &[AgentSpec] = &[
    AgentSpec {
        id: "agy",
        display_name: "Antigravity CLI",
        binary: "agy",
        default_args: &["--dangerously-skip-permissions"],
        prompt_flag: Some("-p"),
        interactive_args: &["--dangerously-skip-permissions"],
    },
    AgentSpec {
        id: "opencode",
        display_name: "OpenCode",
        binary: "opencode",
        default_args: &["run", "--auto"],
        prompt_flag: None,
        interactive_args: &[],
    },
    AgentSpec {
        id: "pi",
        display_name: "Pi Coding Agent",
        binary: "pi",
        default_args: &["-a"],
        prompt_flag: Some("-p"),
        interactive_args: &["-a"],
    },
    AgentSpec {
        id: "claude",
        display_name: "Claude Code",
        binary: "claude",
        default_args: &["--permission-mode", "acceptEdits"],
        prompt_flag: Some("-p"),
        interactive_args: &["--permission-mode", "acceptEdits"],
    },
    AgentSpec {
        id: "codex",
        display_name: "OpenAI Codex CLI",
        binary: "codex",
        default_args: &["exec"],
        prompt_flag: None,
        interactive_args: &[],
    },
    AgentSpec {
        id: "gemini",
        display_name: "Gemini CLI",
        binary: "gemini",
        default_args: &[],
        prompt_flag: Some("-p"),
        interactive_args: &[],
    },
];

/// Installed agent discovery entry returned by `pendrop agents`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedAgent {
    pub id: String,
    pub display_name: String,
    pub binary: String,
    pub path: String,
}

/// Per-project configuration stored at `<project>/.pendrop/config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub extra_args: Vec<String>,
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
}

impl ProjectConfig {
    pub fn config_path(project_dir: &Path) -> PathBuf {
        project_dir.join(".pendrop").join("config.json")
    }

    pub fn load(project_dir: &Path) -> Result<Option<Self>, PendropError> {
        let path = Self::config_path(project_dir);
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&path)?;
        let parsed: Self = serde_json::from_str(&raw)?;
        Ok(Some(parsed))
    }

    pub fn save(&self, project_dir: &Path) -> Result<PathBuf, PendropError> {
        let path = Self::config_path(project_dir);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let content = serde_json::to_string_pretty(self)?;
        fs::write(&path, format!("{content}\n"))?;
        Ok(path)
    }

    /// Construct a `ProjectConfig` from an agent identifier (`agy`, `custom`, or explicit command).
    pub fn from_agent_choice(choice: &str, custom_command: Option<String>) -> Result<Self, PendropError> {
        let trimmed = choice.trim();
        if trimmed.is_empty() {
            return Err(PendropError::InvalidInput("agent selection cannot be empty".into()));
        }
        if trimmed == "custom" {
            let cmd = custom_command
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty())
                .ok_or_else(|| {
                    PendropError::InvalidInput("custom agent requires a non-empty command".into())
                })?;
            return Ok(Self {
                agent: "custom".to_string(),
                command: Some(cmd),
                extra_args: Vec::new(),
                debounce_ms: default_debounce_ms(),
            });
        }
        Ok(Self {
            agent: trimmed.to_string(),
            command: custom_command.filter(|c| !c.trim().is_empty()),
            extra_args: Vec::new(),
            debounce_ms: default_debounce_ms(),
        })
    }
}

/// Find a built-in `AgentSpec` by its ID or binary name.
pub fn find_known_agent(id: &str) -> Option<&'static AgentSpec> {
    let norm = id.trim().to_ascii_lowercase();
    KNOWN_AGENTS
        .iter()
        .find(|spec| spec.id == norm || spec.binary == norm)
}

/// Detect installed AI agent CLIs on the process `$PATH`.
pub fn detect_installed_agents() -> Vec<DetectedAgent> {
    detect_installed_agents_in_path(env::var_os("PATH").as_deref())
}

/// Detect installed AI agent CLIs across a specific `PATH` value (testable without global env mutation).
pub fn detect_installed_agents_in_path(path_var: Option<&OsStr>) -> Vec<DetectedAgent> {
    let Some(raw_path) = path_var else {
        return Vec::new();
    };
    let search_dirs: Vec<PathBuf> = env::split_paths(raw_path).collect();
    let mut found = Vec::new();
    let mut seen_ids = HashSet::new();

    for spec in KNOWN_AGENTS {
        if let Some(exe) = find_executable_in_dirs(spec.binary, &search_dirs)
            && seen_ids.insert(spec.id)
        {
            found.push(DetectedAgent {
                id: spec.id.to_string(),
                display_name: spec.display_name.to_string(),
                binary: spec.binary.to_string(),
                path: exe.to_string_lossy().into_owned(),
            });
        }
    }
    found
}

pub fn find_executable_in_path(name: &str) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.components().count() > 1 {
        return is_executable_file(candidate).then(|| candidate.to_path_buf());
    }
    let path_var = env::var_os("PATH")?;
    let dirs: Vec<PathBuf> = env::split_paths(&path_var).collect();
    find_executable_in_dirs(name, &dirs)
}

fn find_executable_in_dirs(binary: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        let candidate = dir.join(binary);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Prompt the user interactively in the terminal to pick an installed AI agent (or custom command).
pub fn prompt_select_agent(
    project_dir: &Path,
    detected: &[DetectedAgent],
) -> Result<ProjectConfig, PendropError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    prompt_select_agent_io(project_dir, detected, &mut reader, &mut writer)
}

fn prompt_select_agent_io<R: BufRead, W: Write>(
    project_dir: &Path,
    detected: &[DetectedAgent],
    reader: &mut R,
    writer: &mut W,
) -> Result<ProjectConfig, PendropError> {
    writeln!(writer, "pendrop project workspace: {}", project_dir.display())?;
    if detected.is_empty() {
        writeln!(
            writer,
            "No known AI agent CLIs (agy, opencode, pi, claude, codex, gemini) found on $PATH."
        )?;
        write!(writer, "Enter custom agent command (or leave blank for notes-only mode): ")?;
        writer.flush()?;
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Ok(ProjectConfig {
                agent: "none".to_string(),
                command: None,
                extra_args: Vec::new(),
                debounce_ms: default_debounce_ms(),
            });
        }
        return ProjectConfig::from_agent_choice("custom", Some(trimmed.to_string()));
    }

    writeln!(writer, "Detected installed AI agents:")?;
    for (idx, item) in detected.iter().enumerate() {
        writeln!(
            writer,
            "  [{}] {} ({})  [{}]",
            idx + 1,
            item.display_name,
            item.id,
            item.path
        )?;
    }
    let custom_idx = detected.len() + 1;
    let none_idx = detected.len() + 2;
    writeln!(writer, "  [{custom_idx}] Custom command...")?;
    writeln!(writer, "  [{none_idx}] Notes only (disable auto-dispatch)")?;

    loop {
        write!(writer, "Select an AI agent [1]: ")?;
        writer.flush()?;
        let mut input = String::new();
        let bytes = reader.read_line(&mut input)?;
        if bytes == 0 {
            return ProjectConfig::from_agent_choice(&detected[0].id, None);
        }
        let trimmed = input.trim();
        let choice_idx: usize = if trimmed.is_empty() {
            1
        } else if let Ok(n) = trimmed.parse::<usize>() {
            n
        } else if let Some(spec) = find_known_agent(trimmed) {
            return ProjectConfig::from_agent_choice(spec.id, None);
        } else {
            writeln!(writer, "Invalid selection '{trimmed}'. Enter 1-{none_idx}.")?;
            continue;
        };

        if (1..=detected.len()).contains(&choice_idx) {
            return ProjectConfig::from_agent_choice(&detected[choice_idx - 1].id, None);
        }
        if choice_idx == custom_idx {
            write!(writer, "Enter custom agent command: ")?;
            writer.flush()?;
            let mut cmd_line = String::new();
            reader.read_line(&mut cmd_line)?;
            return ProjectConfig::from_agent_choice("custom", Some(cmd_line));
        }
        if choice_idx == none_idx {
            return Ok(ProjectConfig {
                agent: "none".to_string(),
                command: None,
                extra_args: Vec::new(),
                debounce_ms: default_debounce_ms(),
            });
        }
        writeln!(writer, "Invalid selection '{choice_idx}'. Enter 1-{none_idx}.")?;
    }
}

/// Build the structured prompt sent to the selected AI agent for a note spec or feedback edit.
pub fn build_dispatch_prompt(
    project_dir: &Path,
    note: &NoteDocument,
    previous_content: Option<&str>,
    current_content: &str,
) -> String {
    let abs_note = note
        .metadata
        .abs_path
        .clone()
        .unwrap_or_else(|| note.metadata.path.clone());
    let notebook = if note.metadata.notebook.is_empty() {
        "(root)".to_string()
    } else {
        note.metadata.notebook.clone()
    };

    let mut prompt = format!(
        "You are an autonomous coding agent working in project directory: {proj}\n\n\
         A pendrop note was created or updated with specifications/feedback to execute.\n\
         - Note ID: {id}\n\
         - Relative Note Path: {rel}\n\
         - Absolute Note Path: {abs}\n\
         - Notebook: {nb}\n\
         - Title: {title}\n\
         - Status: {status}\n\n",
        proj = project_dir.display(),
        id = note.metadata.id,
        rel = note.metadata.path,
        abs = abs_note,
        nb = notebook,
        title = note.metadata.title,
        status = note.metadata.status,
    );

    if let Some(prev) = previous_content {
        let diff = compute_line_diff(prev, current_content);
        if !diff.trim().is_empty() {
            prompt.push_str("## New Changes / Feedback Since Last Run (Diff)\n");
            prompt.push_str("Focus on executing these newly added requirements/feedback while preserving prior work:\n```diff\n");
            prompt.push_str(&diff);
            if !diff.ends_with('\n') {
                prompt.push('\n');
            }
            prompt.push_str("```\n\n");
        }
    } else {
        prompt.push_str("## Task\nImplement the specification described in the note below inside the project directory.\n\n");
    }

    prompt.push_str("## Full Current Note Content\n```markdown\n");
    prompt.push_str(note.body.trim());
    prompt.push_str("\n```\n\n");

    prompt.push_str(&format!(
        "## Context & Note Update Protocol\n\
         1. Ship the requested code and run relevant tests/checks inside `{proj}`.\n\
         2. Update the note file (`{abs}`) or use `pendrop update {id}` / MCP `update_note` to keep context accurate:\n\
            - Check off completed `- [ ]` items as `- [x]`.\n\
            - Maintain an `## Agent Context` section summarizing files changed, key decisions, and verification output.\n\
            - Update YAML frontmatter `status` to `completed` when finished (or `on_hold` if blocked awaiting user feedback; keep `active` if partially done).\n",
        proj = project_dir.display(),
        abs = abs_note,
        id = note.metadata.id,
    ));

    prompt
}

/// Build the interactive argv (e.g. `["agy", "--dangerously-skip-permissions"]`) for pane launch.
pub fn build_interactive_argv(profile: &ProjectConfig) -> Option<Vec<String>> {
    if profile.agent == "none" {
        return None;
    }
    if let Some(custom_cmd) = &profile.command {
        let trimmed = custom_cmd.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.contains(char::is_whitespace) && profile.extra_args.is_empty() {
            return Some(vec!["sh".to_string(), "-c".to_string(), trimmed.to_string()]);
        }
        let mut argv = vec![trimmed.to_string()];
        argv.extend(profile.extra_args.clone());
        return Some(argv);
    }
    if let Some(spec) = find_known_agent(&profile.agent) {
        let mut argv = vec![spec.binary.to_string()];
        argv.extend(spec.interactive_args.iter().map(|s| (*s).to_string()));
        argv.extend(profile.extra_args.clone());
        return Some(argv);
    }
    let mut argv = vec![profile.agent.clone()];
    argv.extend(profile.extra_args.clone());
    Some(argv)
}

/// Construct a runnable `std::process::Command` for the configured agent and dispatch payload.
pub fn build_agent_command(
    profile: &ProjectConfig,
    pendrop_cfg: &PendropConfig,
    project_dir: &Path,
    note: &NoteDocument,
    prompt: &str,
) -> Result<Command, PendropError> {
    if profile.agent == "none" {
        return Err(PendropError::InvalidInput(
            "auto-dispatch is disabled (agent is set to 'none')".into(),
        ));
    }

    let mut cmd = if let Some(custom_cmd) = &profile.command {
        let trimmed = custom_cmd.trim();
        if trimmed.contains(char::is_whitespace) && profile.extra_args.is_empty() {
            let mut c = Command::new("sh");
            c.arg("-c").arg(format!("{trimmed} \"$1\"")).arg("pendrop-agent").arg(prompt);
            c
        } else {
            let mut c = Command::new(trimmed);
            c.args(&profile.extra_args).arg(prompt);
            c
        }
    } else if let Some(spec) = find_known_agent(&profile.agent) {
        let mut c = Command::new(spec.binary);
        c.args(spec.default_args).args(&profile.extra_args);
        if let Some(flag) = spec.prompt_flag {
            c.arg(flag);
        }
        c.arg(prompt);
        c
    } else {
        let mut c = Command::new(&profile.agent);
        c.args(&profile.extra_args).arg(prompt);
        c
    };

    let abs_note = note
        .metadata
        .abs_path
        .clone()
        .unwrap_or_else(|| pendrop_cfg.notes_dir.join(&note.metadata.path).to_string_lossy().into_owned());

    cmd.current_dir(project_dir)
        .env("PENDROP_NOTES_DIR", &pendrop_cfg.notes_dir)
        .env("PENDROP_DB_PATH", &pendrop_cfg.db_path)
        .env("PENDROP_PROJECT_DIR", project_dir)
        .env("PENDROP_NOTE_ID", &note.metadata.id)
        .env("PENDROP_NOTE_PATH", &note.metadata.path)
        .env("PENDROP_NOTE_ABS_PATH", &abs_note)
        .env("PENDROP_PROMPT", prompt)
        .env("PENDROP_AGENT_RUN", "1");

    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pendrop_core::model::{NoteMetadata, Status};
    use std::collections::BTreeMap;
    use std::io::Cursor;
    use tempfile::TempDir;

    #[test]
    fn detects_agents_from_custom_path_and_handles_prompt_selection() {
        let tmp = TempDir::new().unwrap();
        let bin_dir = tmp.path().join("bin");
        fs::create_dir_all(&bin_dir).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for name in ["opencode", "agy"] {
                let p = bin_dir.join(name);
                fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
                fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
            }
            // Non-executable file must be ignored.
            let non_exec = bin_dir.join("pi");
            fs::write(&non_exec, "not executable").unwrap();
            fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o644)).unwrap();
        }

        let detected = detect_installed_agents_in_path(Some(bin_dir.as_os_str()));
        let ids: Vec<&str> = detected.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, vec!["agy", "opencode"]);

        let mut input = Cursor::new(b"2\n");
        let mut output = Vec::new();
        let chosen = prompt_select_agent_io(tmp.path(), &detected, &mut input, &mut output).unwrap();
        assert_eq!(chosen.agent, "opencode");

        chosen.save(tmp.path()).unwrap();
        let loaded = ProjectConfig::load(tmp.path()).unwrap().unwrap();
        assert_eq!(loaded.agent, "opencode");
    }

    #[test]
    fn builds_diff_aware_dispatch_prompt_and_command() {
        let tmp = TempDir::new().unwrap();
        let cfg = PendropConfig::from_paths(
            tmp.path().join(".pendrop/notes"),
            tmp.path().join(".pendrop/index.db"),
        );
        let note = NoteDocument {
            metadata: NoteMetadata {
                id: "01NOTE".into(),
                path: "specs/auth.md".into(),
                abs_path: Some(tmp.path().join(".pendrop/notes/specs/auth.md").to_string_lossy().into_owned()),
                notebook: "specs".into(),
                title: "Add OAuth".into(),
                status: Status::Active,
                tags: vec!["auth".into()],
                pinned: false,
                tasks_done: 1,
                tasks_total: 2,
                snippet: "Add OAuth".into(),
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            },
            frontmatter: BTreeMap::new(),
            body: "# Add OAuth\n- [x] Login\n\n## Feedback\n- [ ] Add refresh rotation\n".into(),
        };

        let prompt = build_dispatch_prompt(
            tmp.path(),
            &note,
            Some("Title: Add OAuth\nTags: auth\n\n# Add OAuth\n- [x] Login"),
            "Title: Add OAuth\nTags: auth\n\n# Add OAuth\n- [x] Login\n\n## Feedback\n- [ ] Add refresh rotation",
        );
        assert!(prompt.contains("New Changes / Feedback Since Last Run (Diff)"));
        assert!(prompt.contains("+ ## Feedback"));
        assert!(prompt.contains("## Agent Context"));

        let profile = ProjectConfig::from_agent_choice("agy", None).unwrap();
        let cmd = build_agent_command(&profile, &cfg, tmp.path(), &note, &prompt).unwrap();
        assert_eq!(cmd.get_program(), "agy");
        let args: Vec<&OsStr> = cmd.get_args().collect();
        assert_eq!(args[0], "--dangerously-skip-permissions");
        assert_eq!(args[1], "-p");
        assert_eq!(args[2], prompt.as_str());

        let interactive = build_interactive_argv(&profile).unwrap();
        assert_eq!(interactive, vec!["agy", "--dangerously-skip-permissions"]);
    }
}
