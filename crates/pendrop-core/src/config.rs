use crate::model::PendropError;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// Resolved filesystem paths for notes storage and SQLite cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendropConfig {
    pub notes_dir: PathBuf,
    pub db_path: PathBuf,
}

/// Environment snapshot used to resolve XDG and pendrop overrides deterministically.
#[derive(Debug, Clone, Default)]
pub struct EnvSnapshot {
    pub home: Option<PathBuf>,
    pub xdg_data_home: Option<PathBuf>,
    pub xdg_cache_home: Option<PathBuf>,
    pub pendrop_notes_dir: Option<PathBuf>,
    pub pendrop_db_path: Option<PathBuf>,
}

impl EnvSnapshot {
    /// Capture relevant environment variables from the current process.
    pub fn from_process() -> Self {
        Self {
            home: non_empty_path("HOME"),
            xdg_data_home: non_empty_path("XDG_DATA_HOME"),
            xdg_cache_home: non_empty_path("XDG_CACHE_HOME"),
            pendrop_notes_dir: non_empty_path("PENDROP_NOTES_DIR"),
            pendrop_db_path: non_empty_path("PENDROP_DB_PATH"),
        }
    }

    /// Construct from key-value pairs (primarily for deterministic unit testing).
    pub fn from_map(map: &HashMap<&str, &str>) -> Self {
        let get = |k: &str| {
            map.get(k)
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Self {
            home: get("HOME"),
            xdg_data_home: get("XDG_DATA_HOME"),
            xdg_cache_home: get("XDG_CACHE_HOME"),
            pendrop_notes_dir: get("PENDROP_NOTES_DIR"),
            pendrop_db_path: get("PENDROP_DB_PATH"),
        }
    }
}

fn non_empty_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

impl PendropConfig {
    /// Construct directly from explicit paths (ideal for isolated tests).
    pub fn from_paths(notes_dir: impl Into<PathBuf>, db_path: impl Into<PathBuf>) -> Self {
        Self {
            notes_dir: notes_dir.into(),
            db_path: db_path.into(),
        }
    }

    /// Resolve configuration from CLI overrides, environment variables, and XDG defaults.
    pub fn resolve(
        notes_dir_override: Option<PathBuf>,
        db_path_override: Option<PathBuf>,
    ) -> Result<Self, PendropError> {
        Self::resolve_with_env(notes_dir_override, db_path_override, &EnvSnapshot::from_process())
    }

    /// Resolve configuration against an explicit [`EnvSnapshot`].
    pub fn resolve_with_env(
        notes_dir_override: Option<PathBuf>,
        db_path_override: Option<PathBuf>,
        env: &EnvSnapshot,
    ) -> Result<Self, PendropError> {
        let default_notes_dir = resolve_default_notes_dir(env)?;
        let cache_base = resolve_cache_base(env)?;

        let notes_dir = notes_dir_override
            .or_else(|| env.pendrop_notes_dir.clone())
            .unwrap_or_else(|| default_notes_dir.clone());
        let notes_dir = normalize_lexical(&expand_tilde(&notes_dir, env.home.as_deref())?);

        let db_path = if let Some(explicit) = db_path_override.or_else(|| env.pendrop_db_path.clone()) {
            normalize_lexical(&expand_tilde(&explicit, env.home.as_deref())?)
        } else if paths_match(&notes_dir, &default_notes_dir) {
            cache_base.join("index.db")
        } else {
            // Isolate custom vaults so overriding `--notes-dir` never clobbers the default index.
            let canonical_or_lexical = std::fs::canonicalize(&notes_dir).unwrap_or_else(|_| notes_dir.clone());
            let hash = short_sha256(canonical_or_lexical.to_string_lossy().as_bytes());
            cache_base.join("vaults").join(format!("{hash}.db"))
        };

        Ok(Self { notes_dir, db_path })
    }
}

fn resolve_default_notes_dir(env: &EnvSnapshot) -> Result<PathBuf, PendropError> {
    let data_home = match &env.xdg_data_home {
        Some(dir) => expand_tilde(dir, env.home.as_deref())?,
        None => env
            .home
            .as_ref()
            .map(|h| h.join(".local").join("share"))
            .ok_or(PendropError::MissingHomeDir)?,
    };
    Ok(normalize_lexical(&data_home.join("pendrop").join("notes")))
}

fn resolve_cache_base(env: &EnvSnapshot) -> Result<PathBuf, PendropError> {
    let cache_home = match &env.xdg_cache_home {
        Some(dir) => expand_tilde(dir, env.home.as_deref())?,
        None => env
            .home
            .as_ref()
            .map(|h| h.join(".cache"))
            .ok_or(PendropError::MissingHomeDir)?,
    };
    Ok(normalize_lexical(&cache_home.join("pendrop")))
}

fn expand_tilde(path: &Path, home: Option<&Path>) -> Result<PathBuf, PendropError> {
    let s = path.to_string_lossy();
    if s == "~" {
        return home.map(Path::to_path_buf).ok_or(PendropError::MissingHomeDir);
    }
    if let Some(rest) = s.strip_prefix("~/") {
        let home_dir = home.ok_or(PendropError::MissingHomeDir)?;
        return Ok(home_dir.join(rest));
    }
    Ok(path.to_path_buf())
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(out.components().next_back(), Some(Component::RootDir | Component::Prefix(_))) {
                    out.pop();
                }
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

fn paths_match(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => normalize_lexical(a) == normalize_lexical(b),
    }
}

/// Compute full lowercase hex SHA-256 digest.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

/// Compute a 16-char lowercase hex SHA-256 prefix.
pub fn short_sha256(bytes: &[u8]) -> String {
    sha256_hex(bytes).chars().take(16).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_xdg_defaults() {
        let env = EnvSnapshot::from_map(&HashMap::from([
            ("HOME", "/home/alice"),
            ("XDG_DATA_HOME", "/data"),
            ("XDG_CACHE_HOME", "/cache"),
        ]));
        let cfg = PendropConfig::resolve_with_env(None, None, &env).unwrap();
        assert_eq!(cfg.notes_dir, PathBuf::from("/data/pendrop/notes"));
        assert_eq!(cfg.db_path, PathBuf::from("/cache/pendrop/index.db"));
    }

    #[test]
    fn falls_back_to_home_when_xdg_unset() {
        let env = EnvSnapshot::from_map(&HashMap::from([("HOME", "/home/alice")]));
        let cfg = PendropConfig::resolve_with_env(None, None, &env).unwrap();
        assert_eq!(cfg.notes_dir, PathBuf::from("/home/alice/.local/share/pendrop/notes"));
        assert_eq!(cfg.db_path, PathBuf::from("/home/alice/.cache/pendrop/index.db"));
    }

    #[test]
    fn isolates_db_for_custom_notes_dir() {
        let env = EnvSnapshot::from_map(&HashMap::from([
            ("HOME", "/home/alice"),
            ("PENDROP_NOTES_DIR", "/tmp/work-notes"),
        ]));
        let cfg = PendropConfig::resolve_with_env(None, None, &env).unwrap();
        assert_eq!(cfg.notes_dir, PathBuf::from("/tmp/work-notes"));
        assert!(cfg.db_path.starts_with("/home/alice/.cache/pendrop/vaults"));
        assert_ne!(cfg.db_path, PathBuf::from("/home/alice/.cache/pendrop/index.db"));
    }
}
