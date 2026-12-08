// Tauri shell for the local launcher (v1 skeleton).
//
// The shell is intentionally thin: all behaviour lives in `local-launcher-core`
// (parsing, dispatch, search backends, plugin runner). This file only
// wires the window, the global hotkey, the tray icon, and the commands
// the frontend calls. No networking, no telemetry, no accounts.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use local_launcher_core::{
    dispatch, Config, EverythingIpcBackend, Keyword, PinnedItem, PluginManager, Registry,
    ResultRow, RowAction, SearchEngine, SearchService, BackendStatus,
};
use local_launcher_core::{load_pinned, save_pinned};
use local_launcher_core::config::{load_json_or_default, save_json};
use local_launcher_core::dispatcher::DispatchContext;
use local_launcher_core::search::{EverythingCliBackend, WalkBackend};

#[cfg(windows)]
mod double_ctrl;
#[cfg(windows)]
mod single_instance;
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
    pinned: Vec<PinnedItem>,
}

impl AppCore {
    fn load(data_dir: PathBuf, plugins_root: PathBuf) -> Self {
        let mut config: Config =
            load_json_or_default(&data_dir.join("config.json"));
        migrate_config(&mut config);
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
        let pinned = load_pinned(&data_dir.join("pinned.json"));

        AppCore {
            data_dir,
            config,
            keywords,
            engines,
            registry,
            plugins,
            search,
            pinned,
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
            .with_filters(config.case_sensitive, &config.suffix_filter, &config.dir_filter)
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
        pinned: &core.pinned,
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
        let h = height.clamp(80, 720);
        w.set_size(tauri::LogicalSize::new(800, h))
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
fn add_pinned(name: String, path: String, state: State<'_, CoreState>) -> Result<(), String> {
    let mut core = state.0.lock().unwrap();
    let name = name.trim().to_string();
    let path = path.trim().to_string();
    if name.is_empty() || path.is_empty() {
        return Err("名称和路径不能为空".to_string());
    }
    // Duplicate names are pointless in a grid.
    if core.pinned.iter().any(|p| p.name == name) {
        return Err("已有同名钉选项目".to_string());
    }
    core.pinned.push(PinnedItem { name, path });
    persist_pinned(&core)?;
    Ok(())
}

#[tauri::command]
fn remove_pinned(name: String, state: State<'_, CoreState>) -> Result<(), String> {
    let mut core = state.0.lock().unwrap();
    let before = core.pinned.len();
    core.pinned.retain(|p| p.name != name);
    if core.pinned.len() == before {
        return Err("没有这个钉选项目".to_string());
    }
    persist_pinned(&core)?;
    Ok(())
}

fn persist_pinned(core: &AppCore) -> Result<(), String> {
    save_pinned(&core.data_dir.join("pinned.json"), &core.pinned)
}

#[tauri::command]
fn eval_calc(expr: String) -> Result<String, String> {
    let value = local_launcher_core::eval_arithmetic(&expr)?;
    Ok(local_launcher_core::format_arithmetic_result(value))
}

/// Position the search bar: horizontally centered, upper area of the
/// configured monitor (mouse screen by default, spec §6.2). Called
/// before every show so a resized window does not drift.
pub(crate) fn place_search_bar(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let mode = app
            .try_state::<CoreState>()
            .map(|s| s.0.lock().unwrap().config.monitor_mode.clone())
            .unwrap_or_else(|| "mouse".to_string());
        if mode == "primary" {
            position_on_primary(&w);
        } else {
            position_on_cursor_monitor(&w);
        }
    }
}

fn position_on_primary(w: &tauri::WebviewWindow) {
    if let Ok(Some(monitor)) = w.primary_monitor() {
        let scale = monitor.scale_factor();
        let size = monitor.size();
        let logical_w = size.width as f64 / scale;
        let x = ((logical_w - 800.0) / 2.0).max(0.0);
        let _ = w.set_position(tauri::LogicalPosition::new(x, 200.0));
    }
}

fn position_on_cursor_monitor(w: &tauri::WebviewWindow) {
    let Ok(cursor) = w.cursor_position() else {
        position_on_primary(w);
        return;
    };
    let Ok(monitors) = w.available_monitors() else {
        position_on_primary(w);
        return;
    };
    let target = monitors.into_iter().find(|m| {
        let pos = m.position();
        let size = m.size();
        let left = pos.x as f64;
        let top = pos.y as f64;
        let right = left + size.width as f64;
        let bottom = top + size.height as f64;
        cursor.x >= left && cursor.x < right && cursor.y >= top && cursor.y < bottom
    });
    let Some(m) = target else {
        position_on_primary(w);
        return;
    };
    let scale = m.scale_factor();
    let left = m.position().x as f64;
    let top = m.position().y as f64;
    let width = m.size().width as f64;
    let x = left + ((width - 800.0 * scale) / 2.0).max(0.0);
    let y = top + 200.0 * scale;
    let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
}

#[tauri::command]
fn perform_action(
    action: RowAction,
    app: AppHandle,
    state: State<'_, CoreState>,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    match action {
        RowAction::OpenUrl { url } => {
            let browser = state.0.lock().unwrap().config.browser.clone();
            open_url_with_browser(&app, &url, &browser)
        }
        RowAction::OpenPath { path } => app
            .opener()
            .open_path(path, None::<&str>)
            .map_err(|e| e.to_string()),
        RowAction::OpenContainingFolder { path } => {
            #[cfg(windows)]
            {
                // Spec §2.6: Ctrl+Enter opens the folder and selects the file.
                std::process::Command::new("explorer.exe")
                    .arg(format!("/select,{path}"))
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            #[cfg(not(windows))]
            {
                let folder = PathBuf::from(&path)
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or(path);
                app.opener()
                    .open_path(folder, None::<&str>)
                    .map_err(|e| e.to_string())
            }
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

/// Open a URL with the configured browser (spec §6.4/§3.6). When Edge
/// is selected it is launched explicitly; otherwise the OS default is used.
fn open_url_with_browser(app: &AppHandle, url: &str, browser: &str) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    if browser.eq_ignore_ascii_case("edge") {
        #[cfg(windows)]
        {
            let candidates = [
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            ];
            for c in candidates {
                if std::path::Path::new(c).is_file() {
                    return std::process::Command::new(c)
                        .arg(url)
                        .spawn()
                        .map(|_| ())
                        .map_err(|e| e.to_string());
                }
            }
            if let Some(local) = std::env::var_os("LOCALAPPDATA")
                .map(|p| PathBuf::from(p).join(r"Microsoft\Edge\Application\msedge.exe"))
            {
                if local.is_file() {
                    return std::process::Command::new(local)
                        .arg(url)
                        .spawn()
                        .map(|_| ())
                        .map_err(|e| e.to_string());
                }
            }
            return std::process::Command::new("msedge.exe")
                .arg(url)
                .spawn()
                .map(|_| ())
                .map_err(|e| e.to_string());
        }
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
struct StateView {
    config: Config,
    keywords: Vec<Keyword>,
    engines: Vec<SearchEngine>,
    plugins: Vec<local_launcher_core::PluginManifest>,
    pinned: Vec<PinnedItem>,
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
        pinned: core.pinned.clone(),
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
    let mut config = config;
    // If the user saves with the tray off, remember it as a deliberate
    // choice so the startup migration never silently re-enables it.
    if !config.show_tray && !config.show_tray_explicit {
        config.show_tray_explicit = true;
    }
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
fn set_keywords(keywords: Vec<Keyword>, state: State<'_, CoreState>) -> Result<(), String> {
    let mut core = state.0.lock().unwrap();
    core.keywords = keywords;
    save_json(&core.data_dir.join("keywords.json"), &core.keywords)
        .map_err(|e| e.to_string())?;
    core.rebuild_registry();
    Ok(())
}

#[tauri::command]
fn reset_config(state: State<'_, CoreState>) -> Result<(), String> {
    let mut core = state.0.lock().unwrap();
    core.config = Config::default();
    save_json(&core.data_dir.join("config.json"), &core.config)
        .map_err(|e| e.to_string())?;
    core.rebuild_search();
    if let Err(e) = autostart::set_autostart(core.config.autostart) {
        eprintln!("autostart: {e}");
    }
    Ok(())
}

#[tauri::command]
fn reset_window_position(app: AppHandle) -> Result<(), String> {
    place_search_bar(&app);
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
        let mut config = config;
        if !config.show_tray && !config.show_tray_explicit {
            config.show_tray_explicit = true;
        }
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
/// NOT parsed here: it is handled by the RegisterHotKey/WM_HOTKEY
/// double-press detector in `double_ctrl.rs` (Windows), which
/// parse_hotkey() cannot express.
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
    ("data/pinned.json", include_bytes!("../../data/pinned.json")),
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

/// Startup migration for stale config files written by older builds.
///
/// v1.0.0 wrote `show_tray:false` on first run even though both the
/// shipped `data/config.json` and the code default are true, and
/// `ensure_first_run` never overwrites an existing file, so the stale
/// value stuck and the tray never appeared. Restore the default unless
/// the user explicitly turned the tray off (`show_tray_explicit`, set
/// by `set_config`/`import_config`). The migrated value is persisted by
/// the unconditional `save_json` in `AppCore::load` right after this.
fn migrate_config(config: &mut Config) {
    if !config.show_tray && !config.show_tray_explicit {
        config.show_tray = true;
    }
}

pub fn run() {
    // Single instance (Windows): the first process owns a named mutex.
    // Any later process signals the first one to show its search bar and
    // exits before creating a window, so the launcher never runs twice
    // in one session.
    #[cfg(windows)]
    {
        if !single_instance::try_acquire() {
            single_instance::signal_existing();
            std::process::exit(0);
        }
    }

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
    } else if !hotkey_text.trim().eq_ignore_ascii_case("ctrl+ctrl") {
        // Ctrl+Ctrl is handled by the dedicated double-press hotkey
        // path below, not by this single-combination parser.
        eprintln!("hotkey '{hotkey_text}' could not be parsed; summon via tray icon");
    }

    builder
        .manage(CoreState(Mutex::new(core)))
        .invoke_handler(tauri::generate_handler![
            query,
            perform_action,
            get_state,
            set_config,
            set_keywords,
            reset_config,
            reset_window_position,
            set_plugin_enabled,
            export_config,
            import_config,
            hide_window,
            show_window,
            set_window_height,
            set_default_search,
            eval_calc,
            add_pinned,
            remove_pinned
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
            // a RegisterHotKey/WM_HOTKEY thread handles it; the global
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
            // Watch for a second launch: it signals this instance and
            // exits, and this listener summons the search bar.
            #[cfg(windows)]
            single_instance::spawn_show_listener(app.handle().clone());
            // Tray icon (spec §6.8): seven items. The four feature entries
            // are placeholders until those features exist; Settings,
            // Restart and Quit are functional.
            let show_tray = app
                .try_state::<CoreState>()
                .map(|s| s.0.lock().unwrap().config.show_tray)
                .unwrap_or(false);
            if show_tray {
                use tauri::menu::{MenuBuilder, MenuItemBuilder};
                use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
                let skin_center = MenuItemBuilder::with_id("skin-center", "皮肤中心").build(app)?;
                let skin_maker = MenuItemBuilder::with_id("skin-maker", "皮肤制作工具").build(app)?;
                let help = MenuItemBuilder::with_id("help", "使用帮助").build(app)?;
                let official_group = MenuItemBuilder::with_id("official-group", "官方群").build(app)?;
                let settings = MenuItemBuilder::with_id("settings", "设置").build(app)?;
                let restart = MenuItemBuilder::with_id("restart", "重新启动").build(app)?;
                let quit = MenuItemBuilder::with_id("quit", "退出").build(app)?;
                let menu = MenuBuilder::new(app)
                    .items(&[
                        &skin_center,
                        &skin_maker,
                        &help,
                        &official_group,
                        &settings,
                        &restart,
                        &quit,
                    ])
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
                        "settings" => {
                            place_search_bar(app);
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.show();
                                let _ = w.set_focus();
                                let _ = w.emit("open-settings", ());
                            }
                        }
                        "restart" => {
                            if let Ok(exe) = std::env::current_exe() {
                                let _ = std::process::Command::new(exe).spawn();
                            }
                            app.exit(0);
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
            }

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
        // by the RegisterHotKey double-press detector instead).
        assert!(parse_hotkey("Ctrl+Space").is_some());
        assert!(parse_hotkey("Alt+X").is_some());
        assert!(parse_hotkey("Shift+Tab").is_some());
        assert!(parse_hotkey("Ctrl+F5").is_some());
        assert!(parse_hotkey("ctrl+space").is_some());
        assert!(parse_hotkey("Ctrl+Ctrl").is_none());
    }

    #[test]
    fn migrate_config_restores_stale_tray_default_only_when_not_explicit() {
        let mut stale = Config::default();
        stale.show_tray = false;
        stale.show_tray_explicit = false;
        migrate_config(&mut stale);
        assert!(
            stale.show_tray,
            "stale default should be migrated back to true"
        );

        let mut explicit_off = Config::default();
        explicit_off.show_tray = false;
        explicit_off.show_tray_explicit = true;
        migrate_config(&mut explicit_off);
        assert!(!explicit_off.show_tray, "explicit user choice must be kept");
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
