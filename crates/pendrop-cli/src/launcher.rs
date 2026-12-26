use crate::agents::{
    ProjectConfig, build_interactive_argv, detect_installed_agents, find_executable_in_path,
    prompt_select_agent,
};
use crate::watch::{WatchOptions, run_watch};
use pendrop_core::PendropConfig;
use pendrop_core::model::PendropError;
use pendrop_core::sync;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Options for bare `pendrop` / `pendrop open`.
#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    pub dir: Option<PathBuf>,
    pub agent: Option<String>,
    pub agent_cmd: Option<String>,
    pub reselect: bool,
    pub no_nvim: bool,
    pub clean_nvim: bool,
}

/// Launch the project-local pendrop workspace (`mkdir app && cd app && pendrop`).
pub fn run_open(
    notes_dir_override: Option<PathBuf>,
    db_path_override: Option<PathBuf>,
    opts: LaunchOptions,
) -> Result<(), PendropError> {
    let raw_project_dir = match &opts.dir {
        Some(dir) => dir.clone(),
        None => env::current_dir()?,
    };
    fs::create_dir_all(&raw_project_dir)?;
    let project_dir = fs::canonicalize(&raw_project_dir).unwrap_or(raw_project_dir);

    let pendrop_dir = project_dir.join(".pendrop");
    let notes_dir = notes_dir_override.unwrap_or_else(|| pendrop_dir.join("notes"));
    let db_path = db_path_override.unwrap_or_else(|| pendrop_dir.join("index.db"));
    let cfg = PendropConfig::from_paths(&notes_dir, &db_path);

    sync::init_project_vault(&cfg)?;

    let profile = resolve_or_select_agent(&project_dir, &opts)?;

    if opts.no_nvim {
        return run_headless_watch(&cfg, project_dir, profile);
    }

    let Some(nvim_bin) = find_executable_in_path("nvim") else {
        eprintln!(
            "Neovim (`nvim`) not found on $PATH; falling back to headless watcher mode (`--no-nvim`)."
        );
        return run_headless_watch(&cfg, project_dir, profile);
    };

    let plugin_root = discover_nvim_plugin_root();
    let self_exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("pendrop"));
    let boot_lua_path = pendrop_dir.join("boot.lua");
    write_boot_lua(
        &boot_lua_path,
        plugin_root.as_deref(),
        &self_exe,
        &cfg,
        &project_dir,
        &profile,
    )?;

    let mut cmd = Command::new(nvim_bin);
    if opts.clean_nvim {
        cmd.arg("-u").arg("NONE");
    }
    cmd.current_dir(&project_dir)
        .env("PENDROP_NOTES_DIR", &cfg.notes_dir)
        .env("PENDROP_DB_PATH", &cfg.db_path)
        .env("PENDROP_PROJECT_DIR", &project_dir)
        .arg("-c")
        .arg(format!("luafile {}", boot_lua_path.display()));

    let status = cmd.status()?;
    if !status.success() {
        return Err(PendropError::InvalidInput(format!(
            "nvim exited with status {status}"
        )));
    }
    Ok(())
}

fn run_headless_watch(
    cfg: &PendropConfig,
    project_dir: PathBuf,
    profile: ProjectConfig,
) -> Result<(), PendropError> {
    run_watch(
        cfg,
        &WatchOptions {
            project_dir,
            agent_override: Some(profile.agent),
            agent_cmd_override: profile.command,
            debounce_ms: Some(profile.debounce_ms),
            poll_ms: 350,
            once: false,
            json_mode: false,
        },
    )?;
    Ok(())
}

fn resolve_or_select_agent(
    project_dir: &Path,
    opts: &LaunchOptions,
) -> Result<ProjectConfig, PendropError> {
    if let Some(agent) = &opts.agent {
        let cfg = ProjectConfig::from_agent_choice(agent, opts.agent_cmd.clone())?;
        cfg.save(project_dir)?;
        return Ok(cfg);
    }
    if let Some(cmd) = &opts.agent_cmd {
        let cfg = ProjectConfig::from_agent_choice("custom", Some(cmd.clone()))?;
        cfg.save(project_dir)?;
        return Ok(cfg);
    }
    if !opts.reselect
        && let Some(existing) = ProjectConfig::load(project_dir)?
    {
        return Ok(existing);
    }

    let detected = detect_installed_agents();
    let chosen = prompt_select_agent(project_dir, &detected)?;
    chosen.save(project_dir)?;
    Ok(chosen)
}

/// Locate the directory containing `lua/pen/init.lua` so bare `pendrop` works from any folder.
pub fn discover_nvim_plugin_root() -> Option<PathBuf> {
    if let Some(env_dir) = env::var_os("PENDROP_NVIM_DIR").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(env_dir);
        if has_pen_lua(&p) {
            return Some(p);
        }
    }

    if let Ok(exe) = env::current_exe() {
        for ancestor in exe.ancestors() {
            if has_pen_lua(ancestor) {
                return Some(ancestor.to_path_buf());
            }
        }
    }

    if let Some(manifest_dir) = option_env!("CARGO_MANIFEST_DIR") {
        let repo_root = Path::new(manifest_dir).join("../..");
        if has_pen_lua(&repo_root) {
            return Some(fs::canonicalize(&repo_root).unwrap_or(repo_root));
        }
    }

    let home = env::var_os("HOME").map(PathBuf::from);
    let data_home = env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")));

    if let Some(base) = data_home {
        for candidate in [
            base.join("nvim/lazy/pen.nvim"),
            base.join("nvim/lazy/pendrop"),
            base.join("pendrop/pen.nvim"),
        ] {
            if has_pen_lua(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
}

fn has_pen_lua(dir: &Path) -> bool {
    dir.join("lua/pen/init.lua").is_file()
}

fn lua_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn write_boot_lua(
    boot_path: &Path,
    plugin_root: Option<&Path>,
    pendrop_bin: &Path,
    cfg: &PendropConfig,
    project_dir: &Path,
    profile: &ProjectConfig,
) -> Result<(), PendropError> {
    let mut lines = Vec::new();
    if let Some(root) = plugin_root {
        let root_str = lua_quote(&root.to_string_lossy());
        lines.push(format!(
            "if not pcall(require, 'pen') then\n  vim.opt.runtimepath:prepend({root_str})\n  vim.cmd('runtime plugin/pen.lua')\nend"
        ));
    }
    lines.push("if not vim.g.mapleader or vim.g.mapleader == '' then vim.g.mapleader = ' ' end".to_string());

    let notes_q = lua_quote(&cfg.notes_dir.to_string_lossy());
    let db_q = lua_quote(&cfg.db_path.to_string_lossy());
    let bin_q = lua_quote(&pendrop_bin.to_string_lossy());
    let proj_q = lua_quote(&project_dir.to_string_lossy());
    let agent_q = lua_quote(&profile.agent);
    let agent_enabled = if profile.agent == "none" { "false" } else { "true" };
    let cmd_lua = match build_interactive_argv(profile) {
        Some(argv) => serde_json::to_string(&argv).unwrap_or_else(|_| "nil".to_string()),
        None => "nil".to_string(),
    };
    let cmd_lua = if cmd_lua == "nil" {
        "nil".to_string()
    } else {
        // Convert JSON array `["agy","--dangerously-skip-permissions"]` -> Lua table `{"agy","--dangerously-skip-permissions"}`
        let trimmed = cmd_lua.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            format!("{{{}}}", &trimmed[1..trimmed.len() - 1])
        } else {
            "nil".to_string()
        }
    };

    lines.push(format!(
        "require('pen').setup({{\n  notes_dir = {notes_q},\n  db_path = {db_q},\n  binary = {bin_q},\n  project_dir = {proj_q},\n  agent = {{\n    enabled = {agent_enabled},\n    auto_open = {agent_enabled},\n    name = {agent_q},\n    cmd = {cmd_lua},\n  }},\n}})"
    ));
    lines.push("vim.schedule(function()\n  vim.cmd('Pen')\nend)".to_string());

    if let Some(parent) = boot_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(boot_path, format!("{}\n", lines.join("\n")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn discovers_plugin_root_and_generates_boot_lua() {
        let plugin_root = discover_nvim_plugin_root();
        assert!(plugin_root.is_some(), "must discover repo lua/pen/init.lua");

        let tmp = TempDir::new().unwrap();
        let cfg = PendropConfig::from_paths(
            tmp.path().join(".pendrop/notes"),
            tmp.path().join(".pendrop/index.db"),
        );
        let profile = ProjectConfig::from_agent_choice("opencode", None).unwrap();
        let boot_path = tmp.path().join(".pendrop/boot.lua");

        write_boot_lua(
            &boot_path,
            plugin_root.as_deref(),
            Path::new("/usr/local/bin/pendrop"),
            &cfg,
            tmp.path(),
            &profile,
        )
        .unwrap();

        let script = fs::read_to_string(&boot_path).unwrap();
        assert!(script.contains("require('pen').setup"));
        assert!(script.contains("auto_open = true"));
        assert!(script.contains("name = \"opencode\""));
        assert!(script.contains("vim.cmd('Pen')"));
    }
}
