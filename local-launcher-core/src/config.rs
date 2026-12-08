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
    /// Max number of results fetched from the backend, e.g. 30.
    #[serde(default = "default_max_results")]
    pub max_results: usize,
    /// Hide the window when it loses focus.
    #[serde(default = "default_true")]
    pub hide_on_blur: bool,
    /// Start with the OS (spec §6.2).
    #[serde(default = "default_true")]
    pub autostart: bool,
    /// Show a tray icon (spec §6.2).
    #[serde(default = "default_true")]
    pub show_tray: bool,
    /// Set once the user has explicitly chosen to turn the tray off.
    /// Startup migration uses this to tell a stale `show_tray:false`
    /// written by an old first-run default apart from a deliberate
    /// user choice.
    #[serde(default)]
    pub show_tray_explicit: bool,
    /// Default search mode when no trigger matches: "local" or "web".
    /// Tab switches the current mode and the value is remembered.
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
    /// Enable double-Ctrl to summon the search box (RegisterHotKey).
    #[serde(default = "default_true")]
    pub double_ctrl_enabled: bool,
    /// Max interval between the two Ctrl presses, in milliseconds.
    #[serde(default = "default_double_ctrl_interval_ms")]
    pub double_ctrl_interval_ms: u64,
    /// Quick-launch grid on empty input (spec §5.2/§6.1). The `ff`
    /// trigger works regardless; this switch only controls whether an
    /// empty query shows the pinned grid. Default off (spec §6.1).
    #[serde(default)]
    pub quick_launch_enabled: bool,
    /// Keyword that opens the settings entry row (spec §6.2).
    #[serde(default = "default_settings_keyword")]
    pub settings_keyword: String,
    /// Quick switch `@` -> chat/transfer mode (value only, not implemented).
    #[serde(default = "default_true")]
    pub quick_switch_at: bool,
    /// Quick switch Tab -> network/local search (spec §6.2).
    #[serde(default = "default_true")]
    pub quick_switch_tab: bool,
    /// Max number of result rows shown at once (spec §6.2).
    #[serde(default = "default_display_results")]
    pub display_results: usize,
    /// Web search suggestions on (spec §6.4).
    #[serde(default = "default_true")]
    pub search_suggestions: bool,
    /// Browser used for opening web results: "edge" or "default".
    #[serde(default = "default_browser")]
    pub browser: String,
    /// Local search matches case (spec §6.5, unchecked by default).
    #[serde(default)]
    pub case_sensitive: bool,
    /// Show the containing directory on local rows (spec §6.5).
    #[serde(default = "default_dir_display")]
    pub dir_display: String,
    /// Ctrl+Enter opens the highlighted item's containing folder.
    #[serde(default = "default_true")]
    pub ctrl_enter_opens_dir: bool,
    /// Left/right arrow keys navigate in/out of directories.
    #[serde(default = "default_true")]
    pub arrow_keys_navigate_dir: bool,
    /// Hold Ctrl to quickly preview local items (spec §6.5).
    #[serde(default = "default_true")]
    pub ctrl_preview: bool,
    /// Suffix filter, `*.ext` entries separated by `|` (spec §2.4).
    #[serde(default = "default_suffix_filter")]
    pub suffix_filter: String,
    /// Directory filter, one path per line (spec §2.4).
    #[serde(default = "default_dir_filter")]
    pub dir_filter: Vec<String>,
    /// Custom directory mappings (spec §6.5): keyword -> path.
    #[serde(default = "default_dir_mappings")]
    pub dir_mappings: Vec<DirMapping>,
    /// Feature switch: four-side frame (value only, not implemented).
    #[serde(default)]
    pub four_sides_enabled: bool,
    /// Feature switch: comprehensive navigation (value only).
    #[serde(default)]
    pub navigation_enabled: bool,
    /// Chat/transfer switch (value only, not implemented).
    #[serde(default = "default_true")]
    pub chat_enabled: bool,
    /// Chat single-chat theme: "black" | "white".
    #[serde(default = "default_theme_single")]
    pub chat_theme_single: String,
    /// Chat group-chat theme: "black" | "white".
    #[serde(default = "default_theme_group")]
    pub chat_theme_group: String,
    /// Enter sends chat messages (value only).
    #[serde(default = "default_true")]
    pub chat_enter_send: bool,
    /// Chat file receive directory (value only).
    #[serde(default = "default_chat_receive_dir")]
    pub chat_receive_dir: String,
    /// Send short videos as chat messages (value only, unchecked).
    #[serde(default)]
    pub chat_short_video_as_message: bool,
    /// Chat window animation (value only).
    #[serde(default = "default_true")]
    pub chat_window_animation: bool,
    /// Which monitor shows the search bar: "mouse" | "primary".
    #[serde(default = "default_monitor_mode")]
    pub monitor_mode: String,
}

fn default_double_ctrl_interval_ms() -> u64 {
    379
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
    "web".to_string()
}
fn default_settings_keyword() -> String {
    "ss".to_string()
}
fn default_display_results() -> usize {
    9
}
fn default_browser() -> String {
    "edge".to_string()
}
fn default_dir_display() -> String {
    "always".to_string()
}
fn default_theme_single() -> String {
    "black".to_string()
}
fn default_theme_group() -> String {
    "white".to_string()
}
fn default_chat_receive_dir() -> String {
    r"C:\Users\Detach\Desktop".to_string()
}
fn default_monitor_mode() -> String {
    "mouse".to_string()
}
pub(crate) fn default_suffix_filter() -> String {
    "*.lnk|*.sdf|*.tlg|*.tlg.1|*.tlg.2|*.tlg.3|*.dll".to_string()
}
pub(crate) fn default_dir_filter() -> Vec<String> {
    vec![
        r"C:\WINDOWS".to_string(),
        r"C:\ProgramData".to_string(),
        r"C:\$Recycle.Bin".to_string(),
        r"C:\Users\39537\AppData".to_string(),
    ]
}
fn default_dir_mappings() -> Vec<DirMapping> {
    (0..5).map(|_| DirMapping::default()).collect()
}

impl Default for Config {
    fn default() -> Self {
        Config {
            hotkey: default_hotkey(),
            max_results: default_max_results(),
            hide_on_blur: true,
            autostart: true,
            show_tray: true,
            show_tray_explicit: false,
            default_search: default_search_mode(),
            remember_last_query: false,
            everything_ipc: true,
            walk_fallback_enabled: false,
            walk_roots: vec![],
            double_ctrl_enabled: true,
            double_ctrl_interval_ms: default_double_ctrl_interval_ms(),
            quick_launch_enabled: false,
            settings_keyword: default_settings_keyword(),
            quick_switch_at: true,
            quick_switch_tab: true,
            display_results: default_display_results(),
            search_suggestions: true,
            browser: default_browser(),
            case_sensitive: false,
            dir_display: default_dir_display(),
            ctrl_enter_opens_dir: true,
            arrow_keys_navigate_dir: true,
            ctrl_preview: true,
            suffix_filter: default_suffix_filter(),
            dir_filter: default_dir_filter(),
            dir_mappings: default_dir_mappings(),
            four_sides_enabled: false,
            navigation_enabled: false,
            chat_enabled: true,
            chat_theme_single: default_theme_single(),
            chat_theme_group: default_theme_group(),
            chat_enter_send: true,
            chat_receive_dir: default_chat_receive_dir(),
            chat_short_video_as_message: false,
            chat_window_animation: true,
            monitor_mode: default_monitor_mode(),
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
    /// Built-in rows cannot be deleted from the advanced-search table.
    #[serde(default)]
    pub builtin: bool,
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

/// A custom directory mapping keyword (spec §6.5). Empty keyword = unused.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DirMapping {
    #[serde(default)]
    pub keyword: String,
    #[serde(default)]
    pub path: String,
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
        Ok(text) => {
            // Tolerate a UTF-8 BOM: some editors/tools write one and
            // serde_json rejects it, which used to move an otherwise
            // valid config aside as "corrupt".
            let text = text.trim_start_matches('\u{feff}');
            match serde_json::from_str::<T>(text) {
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
            }
        }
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
            builtin: false,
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
            builtin: false,
        };
        assert_eq!(k.resolve("a.txt"), "notepad.exe a.txt");
        assert_eq!(k.resolve(""), "notepad.exe");
    }

    #[test]
    fn url_encode_keeps_safe_chars() {
        assert_eq!(url_encode("abc-1_2.3~x"), "abc-1_2.3~x");
        assert_eq!(url_encode("a b"), "a%20b");
    }

    fn unique_test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("local-launcher-config-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_are_complete() {
        // W-CFG-01: every default field, exactly as shipped.
        let cfg = Config::default();
        assert_eq!(cfg.hotkey, "Ctrl+Ctrl");
        assert_eq!(cfg.max_results, 30);
        assert!(cfg.hide_on_blur);
        assert!(cfg.autostart);
        assert!(cfg.show_tray);
        assert_eq!(cfg.default_search, "web");
        assert!(!cfg.remember_last_query);
        assert!(cfg.everything_ipc);
        assert!(!cfg.walk_fallback_enabled);
        assert!(cfg.walk_roots.is_empty());
        assert!(cfg.double_ctrl_enabled);
        assert_eq!(cfg.double_ctrl_interval_ms, 379);
        assert_eq!(cfg.settings_keyword, "ss");
        assert!(cfg.quick_switch_at);
        assert!(cfg.quick_switch_tab);
        assert_eq!(cfg.display_results, 9);
        assert!(cfg.search_suggestions);
        assert_eq!(cfg.browser, "edge");
        assert!(!cfg.case_sensitive);
        assert_eq!(cfg.dir_display, "always");
        assert!(cfg.ctrl_enter_opens_dir);
        assert!(cfg.arrow_keys_navigate_dir);
        assert!(cfg.ctrl_preview);
        assert_eq!(
            cfg.suffix_filter,
            "*.lnk|*.sdf|*.tlg|*.tlg.1|*.tlg.2|*.tlg.3|*.dll"
        );
        assert_eq!(
            cfg.dir_filter,
            vec![
                r"C:\WINDOWS",
                r"C:\ProgramData",
                r"C:\$Recycle.Bin",
                r"C:\Users\39537\AppData"
            ]
        );
        assert_eq!(cfg.dir_mappings.len(), 5);
        assert!(!cfg.four_sides_enabled);
        assert!(!cfg.navigation_enabled);
        assert!(cfg.chat_enabled);
        assert_eq!(cfg.chat_theme_single, "black");
        assert_eq!(cfg.chat_theme_group, "white");
        assert!(cfg.chat_enter_send);
        assert_eq!(cfg.chat_receive_dir, r"C:\Users\Detach\Desktop");
        assert!(!cfg.chat_short_video_as_message);
        assert!(cfg.chat_window_animation);
        assert_eq!(cfg.monitor_mode, "mouse");
    }

    #[test]
    fn missing_file_returns_default_and_creates_nothing() {
        // W-CFG-03: a missing file is not an error and stays missing.
        let dir = unique_test_dir("missing");
        let path = dir.join("config.json");
        assert!(!path.exists());
        let cfg: Config = load_json_or_default(&path);
        assert_eq!(cfg.hotkey, "Ctrl+Ctrl");
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_is_backed_up_and_default_used() {
        // W-CFG-04: corrupt JSON is renamed aside, defaults are used.
        let dir = unique_test_dir("corrupt");
        let path = dir.join("config.json");
        std::fs::write(&path, "{not json").unwrap();
        let cfg: Config = load_json_or_default(&path);
        assert_eq!(cfg.hotkey, "Ctrl+Ctrl");
        assert!(!path.exists(), "corrupt file must be moved away");
        let backups: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("config.corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1, "expected one backup file, got {backups:?}");
        assert_eq!(
            std::fs::read_to_string(dir.join(&backups[0])).unwrap(),
            "{not json"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_file_returns_default() {
        // W-CFG-05: an empty file is corrupt JSON too, same path as W-CFG-04.
        let dir = unique_test_dir("empty");
        let path = dir.join("config.json");
        std::fs::write(&path, "").unwrap();
        let cfg: Config = load_json_or_default(&path);
        assert_eq!(cfg.hotkey, "Ctrl+Ctrl");
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn url_encode_extended() {
        // W-CFG-09: reserved and non-ASCII bytes are %XX, uppercase hex.
        assert_eq!(url_encode("&"), "%26");
        assert_eq!(url_encode("="), "%3D");
        assert_eq!(url_encode("?"), "%3F");
        assert_eq!(url_encode("#"), "%23");
        assert_eq!(url_encode("/"), "%2F");
        assert_eq!(url_encode("中"), "%E4%B8%AD");
        assert_eq!(url_encode("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn search_engine_url_for_trims_and_encodes() {
        // W-CFG-10: the query is trimmed, then percent-encoded into %s.
        let e = SearchEngine {
            trigger: "bd".into(),
            name: "search".into(),
            url_template: "https://example.test/?q=%s".into(),
            enabled: true,
        };
        assert_eq!(
            e.url_for("  hello world  "),
            "https://example.test/?q=hello%20world"
        );
    }

    #[test]
    fn save_json_roundtrip_creates_parent_dirs() {
        // W-CFG-11: saving creates missing parent dirs; load reads it back.
        let dir = unique_test_dir("save");
        let path = dir.join("nested").join("deep").join("config.json");
        let mut cfg = Config::default();
        cfg.max_results = 7;
        cfg.hotkey = "Ctrl+Space".to_string();
        save_json(&path, &cfg).unwrap();
        assert!(path.is_file());
        let back: Config = load_json_or_default(&path);
        assert_eq!(back.max_results, 7);
        assert_eq!(back.hotkey, "Ctrl+Space");
        let _ = std::fs::remove_dir_all(&dir);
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
        assert_eq!(cfg.double_ctrl_interval_ms, 379);
        assert_eq!(cfg.settings_keyword, "ss");
        assert_eq!(cfg.display_results, 9);
        assert!(cfg.search_suggestions);
        assert_eq!(cfg.browser, "edge");
        assert_eq!(cfg.dir_filter.len(), 4);
        assert_eq!(cfg.dir_mappings.len(), 5);
        assert!(cfg.chat_enabled);
    }

    #[test]
    fn utf8_bom_file_is_not_treated_as_corrupt() {
        // A UTF-8 BOM before the JSON braces is common when configs are
        // rewritten by editors or scripts. serde_json rejects the BOM,
        // so it must be stripped instead of moving a valid file aside.
        let dir = unique_test_dir("bom");
        let path = dir.join("config.json");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"hotkey":"Ctrl+Space","show_tray":false}"#);
        std::fs::write(&path, bytes).unwrap();
        let cfg: Config = load_json_or_default(&path);
        assert_eq!(cfg.hotkey, "Ctrl+Space");
        assert!(!cfg.show_tray);
        assert!(path.exists(), "BOM-prefixed file must not be moved away");
        let backups: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("config.corrupt-"))
            .collect();
        assert!(backups.is_empty(), "expected no backup, got {backups:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
