// Tauri shell for the local launcher (v1 skeleton).
//
// The shell is intentionally thin: all behaviour lives in `local-launcher-core`
// (parsing, dispatch, search backends, plugin runner). This file only
// wires the window, the global hotkey, the tray icon, and the commands
// the frontend calls. No networking, no telemetry, no accounts.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use local_launcher_core::{
    dispatch, Config, EverythingIpcBackend, Keyword, PluginManager, Registry, ResultRow,
    RowAction, SearchBackend, SearchEngine, SearchService, BackendStatus,
};
use local_launcher_core::config::{load_json_or_default, save_json};
use local_launcher_core::dispatcher::DispatchContext;
use local_launcher_core::search::{EverythingCliBackend, WalkBackend};

#[cfg(windows)]
mod double_ctrl;
mod autostart;
mod file_icon;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut, ShortcutState};

struct AppCore {
    data_dir: PathBuf,
    config: Config,
    keywords: Vec<Keyword>,
    engines: Vec<SearchEngine>,
    registry: Registry,
    plugins: PluginManager,
    search: SearchService,
}

impl AppCore {
    fn load(data_dir: PathBuf, plugins_root: PathBuf) -> Self {
        let config: Config =
            load_json_or_default(&data_dir.join("config.json"));
        let keywords: Vec<Keyword> =
            load_json_or_default(&data_dir.join("keywords.json"));
        let engines: Vec<SearchEngine> =
            load_json_or_default(&data_dir.join("search-engines.json"));
        // Persist defaults on first run so the user can see the format.
        let _ = save_json(&data_dir.join("config.json"), &config);
        let _ = save_json(&data_dir.join("keywords.json"), &keywords);
        let _ = save_json(&data_dir.join("search-engines.json"), &engines);

        let mut plugins = PluginManager::new(plugins_root.clone());
        let scan_errors = plugins.scan();
        for e in scan_errors {
            eprintln!("plugin scan: {e}");
        }
        // Apply enabled flags from data/plugins.json (id -> enabled).
        let flags: Vec<serde_json::Value> =
            load_json_or_default(&data_dir.join("plugins.json"));
        for f in flags {
            if let (Some(id), Some(en)) = (
                f.get("id").and_then(|v| v.as_str()),
                f.get("enabled").and_then(|v| v.as_bool()),
            ) {
                plugins.set_enabled(id, en);
            }
        }

        let mut registry = Registry::new();
        for kw in &keywords {
            registry.register_keyword(kw.clone());
        }
        for m in plugins.enabled() {
            registry.register_plugin(m.clone());
        }
        for c in &registry.conflicts {
            eprintln!(
                "trigger conflict: '{}' ({} vs {})",
                c.trigger, c.first, c.second
            );
        }

        let cli = EverythingCliBackend::discover().map(EverythingCliBackend::new);
        let search = Self::build_search(&config, cli);

        AppCore {
            data_dir,
            config,
            keywords,
            engines,
            registry,
            plugins,
            search,
        }
    }

    /// Build the search service from the current config:
    /// Everything IPC (if enabled) → es.exe CLI → walk fallback
    /// (only if the user enabled it in settings).
    fn build_search(config: &Config, cli: Option<EverythingCliBackend>) -> SearchService {
        let ipc = if config.everything_ipc {
            Some(EverythingIpcBackend::new())
        } else {
            None
        };
        let fallback = if config.walk_fallback_enabled {
            let roots: Vec<PathBuf> = if config.walk_roots.is_empty() {
                std::env::var_os("USERPROFILE")
                    .or_else(|| std::env::var_os("HOME"))
                    .map(PathBuf::from)
                    .into_iter()
                    .collect()
            } else {
                config.walk_roots.iter().map(PathBuf::from).collect()
            };
            Some(WalkBackend::new(roots))
        } else {
            None
        };
        SearchService::new(ipc, cli, fallback)
    }

    /// Rebuild the search service after a config change (e.g. the user
    /// toggled IPC or the walk fallback in settings).
    fn rebuild_search(&mut self) {
        let cli = EverythingCliBackend::discover().map(EverythingCliBackend::new);
        self.search = Self::build_search(&self.config, cli);
    }

    fn rebuild_registry(&mut self) {
        let mut registry = Registry::new();
        for kw in &self.keywords {
            registry.register_keyword(kw.clone());
        }
        for m in self.plugins.enabled() {
            registry.register_plugin(m.clone());
        }
        self.registry = registry;
    }
}

struct CoreState(Mutex<AppCore>);

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum QueryResponse {
    Rows { rows: Vec<ResultRow> },
    Action { action: RowAction },
}

#[tauri::command]
fn query(input: String, mode: String, state: State<'_, CoreState>) -> QueryResponse {
    let core = state.0.lock().unwrap();
    let mut config = core.config.clone();
    if mode == "web" || mode == "local" {
        config.default_search = mode;
    }
    let engines: Vec<SearchEngine> = core
        .engines
        .iter()
        .filter(|e| e.enabled)
        .cloned()
        .collect();
    let ctx = DispatchContext {
        config: &config,
        registry: &core.registry,
        plugins: &core.plugins,
        search: &core.search,
        web_engines: &engines,
    };
    let outcome = match dispatch(&ctx, &input) {
        local_launcher_core::DispatchOutcome::Rows(rows) => QueryResponse::Rows { rows },
        local_launcher_core::DispatchOutcome::Action(action) => QueryResponse::Action { action },
    };
    match outcome {
        QueryResponse::Rows { mut rows } => {
            fill_icons(&mut rows);
            QueryResponse::Rows { rows }
        }
        other => other,
    }
}

/// Attach system icons (data URLs) to local file/folder rows.
fn fill_icons(rows: &mut [ResultRow]) {
    #[cfg(windows)]
    {
        for row in rows.iter_mut() {
            if row.icon.is_empty()
                && (row.kind == "double" || row.kind == "single")
                && row.subtitle.contains('\\')
            {
                if let Some(icon) = file_icon::extract(&row.subtitle) {
                    row.icon = icon;
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = rows;
    }
}

#[tauri::command]
fn set_window_height(app: AppHandle, height: u32) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("main") {
        let h = height.clamp(180, 900);
        w.set_size(tauri::LogicalSize::new(900, h))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn set_default_search(mode: String, state: State<'_, CoreState>) -> Result<(), String> {
    if mode != "web" && mode != "local" {
        return Err("unknown mode".to_string());
    }
    let mut core = state.0.lock().unwrap();
    core.config.default_search = mode;
    save_json(&core.data_dir.join("config.json"), &core.config)
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn eval_calc(expr: String) -> Result<String, String> {
    let value = local_launcher_core::eval_arithmetic(&expr)?;
    Ok(local_launcher_core::format_arithmetic_result(value))
}

/// Debug helper (temporary): dump the raw local-search hits for a query
/// plus which backends are present, so a real-machine probe can see
/// exactly what the search service returns (name/path/is_dir per hit).
#[tauri::command]
fn debug_local_search(query: String, state: State<'_, CoreState>) -> Result<serde_json::Value, String> {
    let core = state.0.lock().unwrap();
    let ipc_present = core
        .search
        .ipc
        .as_ref()
        .map(|_| EverythingIpcBackend::detect())
        .unwrap_or(false);
    let cli_available = core
        .search
        .cli
        .as_ref()
        .map(|b| b.available())
        .unwrap_or(false);
    let walk_available = core
        .search
        .fallback
        .as_ref()
        .map(|b| b.available())
        .unwrap_or(false);
    let result = match core.search.query(&query, 30) {
        Ok(hits) => serde_json::json!({
            "ipc_present": ipc_present,
            "cli_available": cli_available,
            "walk_available": walk_available,
            "hits": hits,
            "error": null,
        }),
        Err(e) => serde_json::json!({
            "ipc_present": ipc_present,
            "cli_available": cli_available,
            "walk_available": walk_available,
            "hits": [],
            "error": e.to_string(),
        }),
    };
    // Persist the raw IPC reply hex for offline analysis (captured
    // during the query above).
    let hex = local_launcher_core::search::everything_ipc::last_reply_hex(4096);
    if !hex.is_empty() {
        let _ = std::fs::write(core.data_dir.join("ipc_reply_hex.txt"), &hex);
    }
    let mut result = result;
    result["ipc_raw_hex"] =
        serde_json::Value::String(local_launcher_core::search::everything_ipc::last_reply_hex(1200));
    Ok(result)
}

/// Position the search bar: horizontally centered, upper area of the
/// primary monitor (matches the observed floating-bar placement).
/// Call before every show so a resized window does not drift.
pub(crate) fn place_search_bar(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if let Ok(Some(monitor)) = w.primary_monitor() {
            let scale = monitor.scale_factor();
            let size = monitor.size();
            let logical_w = size.width as f64 / scale;
            let x = ((logical_w - 900.0) / 2.0).max(0.0);
            let _ = w.set_position(tauri::LogicalPosition::new(x, 200.0));
        }
    }
}

#[tauri::command]
fn perform_action(action: RowAction, app: AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    match action {
        RowAction::OpenUrl { url } => app
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|e| e.to_string()),
        RowAction::OpenPath { path } => app
            .opener()
            .open_path(path, None::<&str>)
            .map_err(|e| e.to_string()),
        RowAction::OpenContainingFolder { path } => {
            let folder = PathBuf::from(&path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or(path);
            app.opener()
                .open_path(folder, None::<&str>)
                .map_err(|e| e.to_string())
        }
        RowAction::RunCommand { command } => {
            // Run detached; the user explicitly triggered this command.
            #[cfg(windows)]
            let r = std::process::Command::new("cmd")
                .args(["/C", &command])
                .spawn();
            #[cfg(not(windows))]
            let r = std::process::Command::new("sh")
                .args(["-c", &command])
                .spawn();
            r.map(|_| ()).map_err(|e| e.to_string())
        }
        RowAction::CopyText { .. } => Ok(()), // handled in the frontend via clipboard API
        RowAction::OpenSettings => Ok(()), // handled in the frontend (opens settings view)
        RowAction::NoAction => Ok(()),
    }
}

#[derive(Debug, Serialize)]
struct StateView {
    config: Config,
    keywords: Vec<Keyword>,
    engines: Vec<SearchEngine>,
    plugins: Vec<local_launcher_core::PluginManifest>,
    backend_status: BackendStatus,
    conflicts: Vec<ConflictView>,
    data_dir: String,
    /// Whether autostart is actually registered (Windows Run key).
    autostart_registered: bool,
}

#[derive(Debug, Serialize)]
struct ConflictView {
    trigger: String,
    first: String,
    second: String,
}

#[tauri::command]
fn get_state(state: State<'_, CoreState>) -> StateView {
    let core = state.0.lock().unwrap();
    StateView {
        config: core.config.clone(),
        keywords: core.keywords.clone(),
        engines: core.engines.clone(),
        plugins: core.plugins.manifests.clone(),
        backend_status: core.search.status(),
        conflicts: core
            .registry
            .conflicts
            .iter()
            .map(|c| ConflictView {
                trigger: c.trigger.clone(),
                first: c.first.clone(),
                second: c.second.clone(),
            })
            .collect(),
        data_dir: core.data_dir.to_string_lossy().into_owned(),
        autostart_registered: autostart::autostart_enabled(),
    }
}

#[tauri::command]
fn set_config(config: Config, state: State<'_, CoreState>) -> Result<(), String> {
    let mut core = state.0.lock().unwrap();
    core.config = config.clone();
    save_json(&core.data_dir.join("config.json"), &config)
        .map_err(|e| e.to_string())?;
    // The walk-fallback / IPC switches change the search backends.
    core.rebuild_search();
    // Apply the autostart preference (Windows Run key; no-op elsewhere).
    // A registry failure must not block saving the settings.
    if let Err(e) = autostart::set_autostart(config.autostart) {
        eprintln!("autostart: {e}");
    }
    Ok(())
}

#[tauri::command]
fn set_plugin_enabled(id: String, enabled: bool, state: State<'_, CoreState>) -> Result<bool, String> {
    let mut core = state.0.lock().unwrap();
    let ok = core.plugins.set_enabled(&id, enabled);
    if ok {
        core.rebuild_registry();
        // Persist the flags file too.
        let flags: Vec<serde_json::Value> = core
            .plugins
            .manifests
            .iter()
            .map(|m| serde_json::json!({"id": m.id, "enabled": m.enabled}))
            .collect();
        let _ = save_json(&core.data_dir.join("plugins.json"), &flags);
    }
    Ok(ok)
}

#[derive(Debug, Deserialize)]
struct ConfigBundle {
    config: Option<Config>,
    keywords: Option<Vec<Keyword>>,
    engines: Option<Vec<SearchEngine>>,
}

#[tauri::command]
fn export_config(state: State<'_, CoreState>) -> Result<String, String> {
    let core = state.0.lock().unwrap();
    let bundle = serde_json::json!({
        "config": core.config,
        "keywords": core.keywords,
        "engines": core.engines,
        "plugins": core.plugins.manifests.iter().map(|m| serde_json::json!({"id": m.id, "enabled": m.enabled})).collect::<Vec<_>>(),
    });
    serde_json::to_string_pretty(&bundle).map_err(|e| e.to_string())
}

#[tauri::command]
fn import_config(bundle: String, state: State<'_, CoreState>) -> Result<(), String> {
    let parsed: ConfigBundle =
        serde_json::from_str(&bundle).map_err(|e| format!("invalid config file: {e}"))?;
    let mut core = state.0.lock().unwrap();
    if let Some(config) = parsed.config {
        core.config = config.clone();
        save_json(&core.data_dir.join("config.json"), &config)
            .map_err(|e| e.to_string())?;
    }
    if let Some(keywords) = parsed.keywords {
        core.keywords = keywords.clone();
        save_json(&core.data_dir.join("keywords.json"), &keywords)
            .map_err(|e| e.to_string())?;
    }
    if let Some(engines) = parsed.engines {
        core.engines = engines.clone();
        save_json(&core.data_dir.join("search-engines.json"), &engines)
            .map_err(|e| e.to_string())?;
    }
    core.rebuild_registry();
    core.rebuild_search();
    Ok(())
}

#[tauri::command]
fn hide_window(app: AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("main") {
        w.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn show_window(app: AppHandle) -> Result<(), String> {
    place_search_bar(&app);
    if let Some(w) = app.get_webview_window("main") {
        w.show().map_err(|e| e.to_string())?;
        w.set_focus().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Parse a hotkey string like "Ctrl+Space" / "Alt+W" into a global shortcut.
/// v1 supports a single key combination. "Ctrl+Ctrl" (double-Ctrl) is
/// NOT parsed here: it is handled by the low-level keyboard hook in
/// `double_ctrl.rs` (Windows), which parse_hotkey() cannot express.
fn parse_hotkey(s: &str) -> Option<Shortcut> {
    let parts: Vec<&str> = s.split('+').map(|p| p.trim()).collect();
    if parts.is_empty() {
        return None;
    }
    let mut mods = Modifiers::empty();
    let mut code: Option<Code> = None;
    for p in parts {
        match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "alt" => mods |= Modifiers::ALT,
            "shift" => mods |= Modifiers::SHIFT,
            "super" | "win" | "meta" => mods |= Modifiers::SUPER,
            "space" => code = Some(Code::Space),
            "enter" => code = Some(Code::Enter),
            "esc" | "escape" => code = Some(Code::Escape),
            "tab" => code = Some(Code::Tab),
            other => {
                if other.len() == 1 {
                    let c = other.chars().next().unwrap();
                    code = match c {
                        'a'..='z' => Some(match c {
                            'a' => Code::KeyA, 'b' => Code::KeyB, 'c' => Code::KeyC,
                            'd' => Code::KeyD, 'e' => Code::KeyE, 'f' => Code::KeyF,
                            'g' => Code::KeyG, 'h' => Code::KeyH, 'i' => Code::KeyI,
                            'j' => Code::KeyJ, 'k' => Code::KeyK, 'l' => Code::KeyL,
                            'm' => Code::KeyM, 'n' => Code::KeyN, 'o' => Code::KeyO,
                            'p' => Code::KeyP, 'q' => Code::KeyQ, 'r' => Code::KeyR,
                            's' => Code::KeyS, 't' => Code::KeyT, 'u' => Code::KeyU,
                            'v' => Code::KeyV, 'w' => Code::KeyW, 'x' => Code::KeyX,
                            'y' => Code::KeyY, 'z' => Code::KeyZ,
                            _ => return None,
                        }),
                        '0'..='9' => Some(match c {
                            '0' => Code::Digit0, '1' => Code::Digit1, '2' => Code::Digit2,
                            '3' => Code::Digit3, '4' => Code::Digit4, '5' => Code::Digit5,
                            '6' => Code::Digit6, '7' => Code::Digit7, '8' => Code::Digit8,
                            '9' => Code::Digit9,
                            _ => return None,
                        }),
                        _ => return None,
                    };
                } else if let Some(n) = other.strip_prefix('f') {
                    if let Ok(num) = n.parse::<u8>() {
                        code = match num {
                            1 => Some(Code::F1), 2 => Some(Code::F2),
                            3 => Some(Code::F3), 4 => Some(Code::F4),
                            5 => Some(Code::F5), 6 => Some(Code::F6),
                            7 => Some(Code::F7), 8 => Some(Code::F8),
                            9 => Some(Code::F9), 10 => Some(Code::F10),
                            11 => Some(Code::F11), 12 => Some(Code::F12),
                            _ => return None,
                        };
                    } else {
                        return None;
                    }
                } else {
                    return None;
                }
            }
        }
    }
    code.map(|c| Shortcut::new(Some(mods), c))
}

/// Writable per-user data root: %APPDATA%/local-launcher on Windows,
/// ~/.local/share/local-launcher elsewhere. The installed app cannot
/// write next to its own exe (Program Files), so first-run defaults
/// and all user edits live here, not in the install directory.
fn user_data_root() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("local-launcher");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("local-launcher");
    }
    PathBuf::from("local-launcher-data")
}

// First-run defaults, embedded in the binary. The installer bundle
// ships only the exe, so the installed app cannot find data/ and
// plugins/ next to it; it must create its own config, keywords and
// shipped plugins on first run. v1.0.0 did not do this: an installed
// app ran on code defaults only (just the `bd` trigger, no plugins,
// walk fallback off) and silently failed to save any config.
const EMBEDDED_FILES: &[(&str, &[u8])] = &[
    ("data/config.json", include_bytes!("../../data/config.json")),
    ("data/keywords.json", include_bytes!("../../data/keywords.json")),
    ("data/search-engines.json", include_bytes!("../../data/search-engines.json")),
    ("data/plugins.json", include_bytes!("../../data/plugins.json")),
    ("plugins/calc/manifest.json", include_bytes!("../../plugins/calc/manifest.json")),
    ("plugins/calc/calc.py", include_bytes!("../../plugins/calc/calc.py")),
    ("plugins/notes/manifest.json", include_bytes!("../../plugins/notes/manifest.json")),
    ("plugins/notes/notes.py", include_bytes!("../../plugins/notes/notes.py")),
];

/// Write embedded defaults for any missing file. Never overwrites
/// existing files. Returns true if anything was created (first run).
fn ensure_first_run(data_dir: &PathBuf, plugins_root: &PathBuf) -> bool {
    let root = data_dir
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let mut created = false;
    for (rel, bytes) in EMBEDDED_FILES {
        let path = root.join(rel);
        if path.is_file() {
            continue;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::write(&path, bytes).is_ok() {
            created = true;
        }
    }
    // Plugin working dirs.
    let _ = std::fs::create_dir_all(plugins_root.join("calc").join("data"));
    let _ = std::fs::create_dir_all(plugins_root.join("notes").join("data"));
    created
}

/// Find the portable data dir: prefer a `data/config.json` next to the
/// executable, then next to the current working directory (dev runs),
/// then next to it one level up.
fn resolve_data_dir() -> (PathBuf, PathBuf) {
    let mut candidates: Vec<PathBuf> = vec![];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("data"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("data"));
        if let Some(parent) = cwd.parent() {
            candidates.push(parent.join("data"));
        }
    }
    for c in &candidates {
        if c.join("config.json").is_file() {
            let plugins = c
                .parent()
                .map(|p| p.join("plugins"))
                .unwrap_or_else(|| PathBuf::from("plugins"));
            return (c.clone(), plugins);
        }
    }
    // No portable data dir found (installed app): use the per-user
    // data dir, which is writable. The old fallback returned
    // exe_dir/data, which is read-only under Program Files, so the
    // installed app could never save its config.
    let root = user_data_root();
    (root.join("data"), root.join("plugins"))
}

pub fn run() {
    let (data_dir, plugins_root) = resolve_data_dir();
    // Populate first-run defaults (embedded config/keywords/plugins)
    // before loading, so an installed app starts with the shipped
    // triggers and plugins instead of bare code defaults.
    let first_run = ensure_first_run(&data_dir, &plugins_root);
    let core = AppCore::load(data_dir, plugins_root);
    let hotkey_text = core.config.hotkey.clone();

    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init());

    // Global hotkey (single combination; see parse_hotkey note).
    if let Some(shortcut) = parse_hotkey(&hotkey_text) {
        builder = builder.plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_shortcut(shortcut)
                .expect("invalid hotkey")
                .with_handler(|app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = if w.is_visible().unwrap_or(false) {
                                w.hide()
                            } else {
                                let _ = w.show();
                                w.set_focus()
                            };
                        }
                    }
                })
                .build(),
        );
    } else {
        eprintln!("hotkey '{hotkey_text}' could not be parsed; summon via tray icon");
    }

    builder
        .manage(CoreState(Mutex::new(core)))
        .invoke_handler(tauri::generate_handler![
            query,
            perform_action,
            get_state,
            set_config,
            set_plugin_enabled,
            export_config,
            import_config,
            hide_window,
            show_window,
            set_window_height,
            set_default_search,
            eval_calc,
            debug_local_search
        ])
        .setup(move |app| {
            // First run after install: show the window once, so the
            // user sees the app actually launched. Normally the window
            // starts hidden and is summoned with double-Ctrl / tray,
            // which on v1.0.0 looked like nothing had installed at all
            // (the only visible thing was the stray console window).
            if first_run {
                if let Some(w) = app.get_webview_window("main") {
                    place_search_bar(app.handle());
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
            // Double-Ctrl summon: if the configured hotkey is Ctrl+Ctrl,
            // the low-level hook (Windows) handles it; the global
            // shortcut plugin above is skipped for that value because
            // parse_hotkey() cannot express a double press.
            #[cfg(windows)]
            {
                if let Some(s) = app.try_state::<CoreState>() {
                    let core = s.0.lock().unwrap();
                    if core.config.double_ctrl_enabled
                        && core.config.hotkey.trim().eq_ignore_ascii_case("ctrl+ctrl")
                    {
                        double_ctrl::spawn_double_ctrl(
                            app.handle().clone(),
                            core.config.double_ctrl_interval_ms,
                        );
                    }
                    if core.config.autostart {
                        if let Err(e) = autostart::set_autostart(true) {
                            eprintln!("autostart: {e}");
                        }
                    }
                }
            }
            // Tray icon (default window icon) with Show / Settings / Quit.
            use tauri::menu::{MenuBuilder, MenuItemBuilder};
            use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
            let show = MenuItemBuilder::with_id("show", "显示搜索框").build(app)?;
            let settings =
                MenuItemBuilder::with_id("settings", "设置").build(app)?;
            let quit = MenuItemBuilder::with_id("quit", "退出").build(app)?;
            let menu = MenuBuilder::new(app)
                .items(&[&show, &settings, &quit])
                .build()?;
            // Tray needs an explicit icon; use the bundled default icon.
            let icon = app
                .default_window_icon()
                .cloned()
                .expect("bundle icon missing");
            let _tray = TrayIconBuilder::new()
                .icon(icon)
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => {
                        place_search_bar(app);
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "settings" => {
                        place_search_bar(app);
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                            let _ = w.emit("open-settings", ());
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        place_search_bar(&app);
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                })
                .build(app)?;

            // Hide on blur (if configured).
            if let Some(window) = app.get_webview_window("main") {
                let app_handle = app.handle().clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::Focused(false) = event {
                        let hide = app_handle
                            .try_state::<CoreState>()
                            .map(|s| s.0.lock().unwrap().config.hide_on_blur)
                            .unwrap_or(false);
                        if hide {
                            if let Some(w) = app_handle.get_webview_window("main") {
                                let _ = w.hide();
                            }
                        }
                    }
                });
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hotkey_valid_combinations() {
        // W-TAU-09: single combinations parse; "Ctrl+Ctrl" cannot be
        // expressed as one shortcut and must return None (it is handled
        // by the double-Ctrl hook instead).
        assert!(parse_hotkey("Ctrl+Space").is_some());
        assert!(parse_hotkey("Alt+X").is_some());
        assert!(parse_hotkey("Shift+Tab").is_some());
        assert!(parse_hotkey("Ctrl+F5").is_some());
        assert!(parse_hotkey("ctrl+space").is_some());
        assert!(parse_hotkey("Ctrl+Ctrl").is_none());
    }

    #[test]
    fn parse_hotkey_invalid_returns_none() {
        // W-TAU-09: garbage input returns None instead of panicking.
        assert!(parse_hotkey("").is_none());
        assert!(parse_hotkey("Foo+Bar").is_none());
        assert!(parse_hotkey("Ctrl+").is_none());
        assert!(parse_hotkey("Ctrl+F13").is_none());
    }

    #[test]
    fn build_search_follows_config() {
        // Supports W-TAU-04 (the search-rebuild half): the search
        // service is rebuilt from the config, IPC off means no IPC
        // backend, walk on means a fallback exists.
        let mut config = Config::default();
        let svc = AppCore::build_search(&config, None);
        assert!(svc.ipc.is_some());
        assert!(svc.fallback.is_none());

        config.everything_ipc = false;
        let svc = AppCore::build_search(&config, None);
        assert!(svc.ipc.is_none());

        config.walk_fallback_enabled = true;
        config.walk_roots = vec!["C:\\work".to_string()];
        let svc = AppCore::build_search(&config, None);
        assert!(svc.fallback.is_some());

        // Empty walk roots fall back to the user home directory.
        config.walk_roots = vec![];
        let svc = AppCore::build_search(&config, None);
        assert!(svc.fallback.is_some());
    }
}
