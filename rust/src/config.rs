//! Paths read from config.ini, the same way rvconfig.py reads them.
use std::path::{Path, PathBuf};

pub struct Settings {
    pub cache: PathBuf,
    pub database: PathBuf,
    /// the config file that was read, or a note that there is none
    pub source: String,
}

const KEYS: [&str; 2] = ["cache", "database"];
/// looked for in the current folder when config.ini does not set `cache`
const DEFAULT_CACHE: &str = "RomVault3_3.Cache";
const DEFAULT_DATABASE: &str = "rvcache.db";

/// The folder holding this program: config.ini is looked for there.
pub fn here() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| dunce::canonicalize(p).ok())
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// Where the temporary database is built: the user's cache folder
/// (~/.cache, %LOCALAPPDATA% or ~/Library/Caches), the same place rvfind.py uses.
pub fn default_workdir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| home().join(".cache"))
        .join("rvfind")
}

/// Turn a config value into a path. Relative paths start at `base`.
pub fn to_path(value: &str, base: &Path) -> PathBuf {
    let v = value.trim().trim_matches(|c| c == '"' || c == '\'');
    let b = v.as_bytes();
    // D:\ROMVault -> /mnt/d/ROMVault under WSL (and other Unix systems)
    let v = if cfg!(not(windows))
        && b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b[2] == b'\\' || b[2] == b'/')
    {
        format!(
            "/mnt/{}/{}",
            (b[0] as char).to_ascii_lowercase(),
            v[3..].replace('\\', "/")
        )
    } else {
        v.to_string()
    };
    let p = if v == "~" {
        home()
    } else if let Some(rest) = v.strip_prefix("~/") {
        home().join(rest)
    } else {
        PathBuf::from(v)
    };
    if p.is_absolute() {
        p
    } else {
        base.join(p)
    }
}

type Section = (String, Vec<(String, String)>);

/// A small INI reader with configparser's rules: `#`/`;` comments, `=` or `:`,
/// lower-case keys, indented continuation lines, no duplicate sections or keys.
fn parse_ini(text: &str) -> Result<Vec<Section>, String> {
    let mut sections: Vec<Section> = Vec::new();
    let mut after_key = false;
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim_end();
        let stripped = line.trim_start();
        if stripped.is_empty() {
            after_key = false;
            continue;
        }
        if stripped.starts_with('#') || stripped.starts_with(';') {
            continue;
        }
        let indented = line.len() != stripped.len();
        if indented && after_key {
            if let Some((_, items)) = sections.last_mut() {
                if let Some((_, value)) = items.last_mut() {
                    value.push('\n');
                    value.push_str(stripped);
                    continue;
                }
            }
        }
        if stripped.starts_with('[') {
            if let Some(end) = stripped.rfind(']').filter(|&e| e > 1) {
                let name = stripped[1..end].to_string();
                if sections.iter().any(|s| s.0 == name) {
                    return Err(format!("line {}: section [{name}] appears twice", n + 1));
                }
                sections.push((name, Vec::new()));
                after_key = false;
                continue;
            }
        }
        let Some((_, items)) = sections.last_mut() else {
            return Err(format!("line {}: setting before any [section]", n + 1));
        };
        let Some(idx) = stripped.find(['=', ':']) else {
            return Err(format!(
                "line {}: expected 'name = value', found {stripped:?}",
                n + 1
            ));
        };
        let key = stripped[..idx].trim().to_lowercase();
        let value = stripped[idx + 1..].trim().to_string();
        if items.iter().any(|(k, _)| *k == key) {
            return Err(format!("line {}: setting '{key}' appears twice", n + 1));
        }
        items.push((key, value));
        after_key = true;
    }
    Ok(sections)
}

/// Read the given config file, or config.ini next to the program if there is one.
pub fn load(filename: Option<&str>) -> Result<Settings, String> {
    let here = here();
    let file = filename
        .map(PathBuf::from)
        .unwrap_or_else(|| here.join("config.ini"));
    let mut cache: Option<String> = None;
    let mut database = DEFAULT_DATABASE.to_string();
    let mut base = here;
    let mut source = "built-in defaults (no config.ini)".to_string();
    if file.exists() {
        let cannot = |e: &dyn std::fmt::Display| format!("Cannot read {}: {e}", file.display());
        let bytes = std::fs::read(&file).map_err(|e| cannot(&e))?;
        let text = String::from_utf8(bytes).map_err(|e| cannot(&e))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let sections = parse_ini(text).map_err(|e| cannot(&e))?;
        if sections.len() != 1 || sections[0].0 != "paths" {
            return Err(format!(
                "{} must have one section, [paths].",
                file.display()
            ));
        }
        let items = &sections[0].1;
        let mut unknown: Vec<&str> = items
            .iter()
            .map(|(k, _)| k.as_str())
            .filter(|k| !KEYS.contains(k))
            .collect();
        if !unknown.is_empty() {
            unknown.sort_unstable();
            return Err(format!(
                "{}: unknown setting(s) {}. Known: {}.",
                file.display(),
                unknown.join(", "),
                KEYS.join(", ")
            ));
        }
        for (k, v) in items {
            if v.trim().is_empty() {
                continue;
            }
            match k.as_str() {
                "cache" => cache = Some(v.clone()),
                _ => database = v.clone(),
            }
        }
        let resolved = dunce::canonicalize(&file).unwrap_or(file.clone());
        base = resolved
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        source = resolved.display().to_string();
    } else if filename.is_some() {
        return Err(format!("Config file not found: {}", file.display()));
    }
    Ok(Settings {
        cache: match cache {
            Some(c) => to_path(&c, &base),
            None => {
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                to_path(DEFAULT_CACHE, &cwd)
            }
        },
        database: to_path(&database, &base),
        source,
    })
}
