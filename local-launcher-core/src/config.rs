//! Configuration: brand-new JSON format stored under `data/` next to the
//! program (portable). Never reuse the original program's `config.hc`
//! format. All config is local; nothing is synced or uploaded.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Top-level settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Hotkey that summons the search box, e.g. "Ctrl+Ctrl".
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    /// Max number of results shown, e.g. 30.
    #[serde(default = "default_max_results")]
    pub max_results: usize,
    /// Hide the window when it loses focus.
    #[serde(default = "default_true")]
    pub hide_on_blur: bool,
    /// Start with the OS. Default off (clean principle).
    #[serde(default)]
    pub autostart: bool,
    /// Show a tray icon. Default off.
    #[serde(default)]
    pub show_tray: bool,
    /// Default search mode when no trigger matches: "local" or "web".
    #[serde(default = "default_search_mode")]
    pub default_search: String,
    /// Remember the last search text across invocations.
    #[serde(default)]
    pub remember_last_query: bool,
    /// Prefer the user's own running Everything via local IPC
    /// (window messages, localhost only). Default on.
    #[serde(default = "default_true")]
    pub everything_ipc: bool,
    /// Enable the self-built walk index as a fallback backend.
    /// Default off; the user must opt in (spec §5.4).
    #[serde(default)]
    pub walk_fallback_enabled: bool,
    /// Roots for the walk fallback (empty = the user's home directory).
    #[serde(default)]
    pub walk_roots: Vec<String>,
    /// Enable double-Ctrl to summon the search box (Windows hook).
    #[serde(default = "default_true")]
    pub double_ctrl_enabled: bool,
    /// Max interval between the two Ctrl presses, in milliseconds.
    #[serde(default = "default_double_ctrl_interval_ms")]
    pub double_ctrl_interval_ms: u64,
}

fn default_double_ctrl_interval_ms() -> u64 {
    500
}

fn default_hotkey() -> String {
    "Ctrl+Ctrl".to_string()
}
fn default_max_results() -> usize {
    30
}
fn default_true() -> bool {
    true
}
fn default_search_mode() -> String {
    "local".to_string()
}

impl Default for Config {
    fn default() -> Self {
        Config {
            hotkey: default_hotkey(),
            max_results: default_max_results(),
            hide_on_blur: true,
            autostart: false,
            show_tray: false,
            default_search: default_search_mode(),
            remember_last_query: false,
            everything_ipc: true,
            walk_fallback_enabled: false,
            walk_roots: vec![],
            double_ctrl_enabled: true,
            double_ctrl_interval_ms: default_double_ctrl_interval_ms(),
        }
    }
}

/// A keyword: a user-configured trigger (pure data, no code).
/// `target` may contain `%s`, replaced by the argument text; if there is
/// no `%s`, the argument is appended at the end; with no argument the
/// target is used as-is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keyword {
    pub trigger: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: KeywordKind,
    pub target: String,
    #[serde(default)]
    pub browser: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeywordKind {
    Url,
    Program,
    Command,
    Text,
}

impl Keyword {
    /// Build the concrete action for `args` (text after the trigger).
    /// Returns (action description, resolved target).
    pub fn resolve(&self, args: &str) -> String {
        let args = args.trim();
        if self.target.contains("%s") {
            self.target.replace("%s", args)
        } else if args.is_empty() {
            self.target.clone()
        } else {
            format!("{} {}", self.target, args)
        }
    }
}

/// A search engine entry (also keyword-style, kept separate for UI).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchEngine {
    pub trigger: String,
    pub name: String,
    pub url_template: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl SearchEngine {
    pub fn url_for(&self, query: &str) -> String {
        self.url_template
            .replace("%s", &url_encode(query.trim()))
    }
}

/// Minimal percent-encoding for a query string (no external crates).
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Locate the portable data directory: `<exe_dir>/data`.
pub fn data_dir(exe_dir: &Path) -> PathBuf {
    exe_dir.join("data")
}

/// Load JSON from a file, returning `T::default()`-style fallback on error.
/// A corrupt file is backed up to `<name>.corrupt-<unix_ts>` and the
/// default is used, so a bad config never bricks startup.
pub fn load_json_or_default<T>(path: &Path) -> T
where
    T: Default + for<'de> Deserialize<'de>,
{
    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<T>(&text) {
            Ok(v) => v,
            Err(_) => {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup = path.with_extension(format!("corrupt-{stamp}"));
                let _ = fs::rename(path, backup);
                T::default()
            }
        },
        Err(_) => T::default(),
    }
}

pub fn save_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyword_resolve_replaces_placeholder() {
        let k = Keyword {
            trigger: "bd".into(),
            name: "search".into(),
            kind: KeywordKind::Url,
            target: "https://example.test/search?q=%s".into(),
            browser: None,
            enabled: true,
        };
        assert_eq!(
            k.resolve("hello world"),
            "https://example.test/search?q=hello world"
        );
        assert_eq!(k.resolve(""), "https://example.test/search?q=");
    }

    #[test]
    fn keyword_resolve_appends_when_no_placeholder() {
        let k = Keyword {
            trigger: "run".into(),
            name: "run".into(),
            kind: KeywordKind::Program,
            target: "notepad.exe".into(),
            browser: None,
            enabled: true,
        };
        assert_eq!(k.resolve("a.txt"), "notepad.exe a.txt");
        assert_eq!(k.resolve(""), "notepad.exe");
    }

    #[test]
    fn url_encode_keeps_safe_chars() {
        assert_eq!(url_encode("abc-1_2.3~x"), "abc-1_2.3~x");
        assert_eq!(url_encode("a b"), "a%20b");
    }

    #[test]
    fn new_fields_default_safely_on_old_config_files() {
        // Old data/config.json files lack the new fields; they must
        // deserialize with safe defaults instead of failing to load.
        let cfg: Config = serde_json::from_str(
            r#"{"hotkey":"Ctrl+Space","max_results":30}"#,
        )
        .unwrap();
        assert!(cfg.everything_ipc);
        assert!(!cfg.walk_fallback_enabled);
        assert!(cfg.walk_roots.is_empty());
        assert!(cfg.double_ctrl_enabled);
        assert_eq!(cfg.double_ctrl_interval_ms, 500);
    }
}
