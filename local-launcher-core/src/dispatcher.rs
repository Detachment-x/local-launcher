//! Input parsing + dispatch (spec §3.1).
//!
//! Pipeline: trim → split "trigger + args" on the first space → look
//! the trigger up in the registry → keyword action / plugin run →
//! otherwise default search (local via the search service, or web via
//! the default search engine — opening the URL in the user's browser,
//! which is the only networking the core ever initiates, and only on
//! an explicit user action).

use crate::config::{Config, KeywordKind, SearchEngine};
use crate::pinned::PinnedItem;
use crate::plugin::{PluginManager, PluginOutcome, ResultRow, RowAction};
use crate::registry::{Registry, TriggerTarget};
use crate::search::SearchService;

/// Parsed user input.
#[derive(Debug, Clone)]
pub struct ParsedInput {
    pub raw: String,
    /// First word, if any.
    pub trigger: Option<String>,
    /// Everything after the first space, verbatim.
    pub args: String,
}

pub fn parse_input(raw: &str) -> ParsedInput {
    let raw = raw.trim().to_string();
    match raw.split_once([' ', '\t']) {
        Some((t, rest)) if !t.is_empty() => ParsedInput {
            raw: raw.clone(),
            trigger: Some(t.to_string()),
            args: rest.trim_start().to_string(),
        },
        _ => ParsedInput {
            raw: raw.clone(),
            trigger: None,
            args: String::new(),
        },
    }
}

/// What dispatch produced, for the UI to render.
#[derive(Debug)]
pub enum DispatchOutcome {
    /// Rows to show in the result list.
    Rows(Vec<ResultRow>),
    /// A single action to perform immediately (e.g. open a URL).
    Action(RowAction),
}

/// The context dispatch needs. The Tauri layer builds this per query.
pub struct DispatchContext<'a> {
    pub config: &'a Config,
    pub registry: &'a Registry,
    pub plugins: &'a PluginManager,
    pub search: &'a SearchService,
    /// Enabled web search engines, in display order (file order).
    /// Used for the default web suggestions; empty falls back to local.
    pub web_engines: &'a [SearchEngine],
    /// Quick-launch pins shown by the `ff` grid (spec §5.2).
    pub pinned: &'a [PinnedItem],
}

/// Default search as rows (shared by the plain default path and by
/// the ss/hl/ip entry rows, which prepend an entry row to these rows).
/// Web mode: one row per enabled engine in `web_engines` order.
/// Empty engine list (or local mode): local search rows.
fn default_search_rows(ctx: &DispatchContext<'_>, raw: &str) -> Vec<ResultRow> {
    if ctx.config.default_search == "web" && ctx.config.search_suggestions {
        let rows: Vec<ResultRow> = ctx
            .web_engines
            .iter()
            .filter(|e| e.enabled)
            .map(|e| {
                let url = e.url_for(raw);
                ResultRow {
                    title: format!("{} {}", e.name, raw),
                    subtitle: url.clone(),
                    icon: String::new(),
                    kind: "single".to_string(),
                    action: RowAction::OpenUrl { url },
                    secondary_actions: vec![],
                }
            })
            .collect();
        if !rows.is_empty() {
            return rows;
        }
        // No engines configured: fall back to local search.
    }

    match ctx.search.query(raw, ctx.config.max_results) {
        Ok(hits) => hits
            .into_iter()
            .map(|h| {
                let mut row = ResultRow {
                    title: h.name,
                    subtitle: h.path.clone(),
                    icon: String::new(),
                    kind: "double".to_string(),
                    action: RowAction::OpenPath { path: h.path.clone() },
                    secondary_actions: vec![
                        RowAction::OpenContainingFolder { path: h.path.clone() },
                        RowAction::CopyText { text: h.path },
                    ],
                };
                if h.is_dir {
                    row.kind = "single".to_string();
                }
                row
            })
            .collect(),
        Err(e) => vec![ResultRow {
            title: "本地搜索暂不可用".to_string(),
            subtitle: e.to_string(),
            icon: String::new(),
            kind: "single".to_string(),
            action: RowAction::NoAction,
            secondary_actions: vec![],
        }],
    }
}

pub fn dispatch(ctx: &DispatchContext<'_>, input: &str) -> DispatchOutcome {
    let parsed = parse_input(input);
    if parsed.raw.is_empty() {
        // Quick launch switch on: an empty query shows the pinned grid
        // (spec §5.2; the switch itself defaults off, spec §6.1).
        if ctx.config.quick_launch_enabled {
            return DispatchOutcome::Rows(ff_grid_rows(ctx));
        }
        return DispatchOutcome::Rows(vec![]);
    }
    let raw_lower = parsed.raw.to_lowercase();
    // First word, whether or not it is followed by args: parse_input
    // only sets `trigger` when there is a space after the first word.
    let first_word = parsed
        .trigger
        .clone()
        .unwrap_or_else(|| parsed.raw.clone());

    // (a) xcx: list enabled plugins only. ff: shortcut grid placeholder.
    if raw_lower == "xcx" {
        let rows: Vec<ResultRow> = ctx
            .plugins
            .enabled()
            .iter()
            .map(|m| ResultRow {
                title: m.name.clone(),
                subtitle: format!("触发词：{}", m.triggers.join(",")),
                icon: String::new(),
                kind: "plugin-entry".to_string(),
                action: RowAction::NoAction,
                secondary_actions: vec![],
            })
            .collect();
        return DispatchOutcome::Rows(rows);
    }
    if raw_lower == "ff" {
        return DispatchOutcome::Rows(ff_grid_rows(ctx));
    }

    // (b) Keyword / plugin trigger. Keywords only fire in web mode;
    // in local mode they fall through to the default (local) search.
    // Plugins fire in both modes.
    if let Some(target) = ctx.registry.lookup(&first_word) {
        match target {
            TriggerTarget::Keyword(kw) => {
                if ctx.config.default_search == "web" {
                    let resolved = kw.resolve(&parsed.args);
                    let action = match kw.kind {
                        KeywordKind::Url => RowAction::OpenUrl {
                            url: resolved.clone(),
                        },
                        KeywordKind::Program | KeywordKind::Command => {
                            RowAction::RunCommand {
                                command: resolved.clone(),
                            }
                        }
                        KeywordKind::Text => RowAction::CopyText {
                            text: resolved.clone(),
                        },
                    };
                    let title = if parsed.args.is_empty() {
                        kw.name.clone()
                    } else {
                        format!("{} {}", kw.name, parsed.args)
                    };
                    return DispatchOutcome::Rows(vec![ResultRow {
                        title,
                        subtitle: resolved,
                        icon: String::new(),
                        kind: "single".to_string(),
                        action,
                        secondary_actions: vec![],
                    }]);
                }
                // Local mode: keyword does not trigger; fall through.
            }
            TriggerTarget::Plugin(manifest) => {
                let name = manifest.name.clone();
                return match ctx
                    .plugins
                    .run(manifest, &first_word, &parsed.args, &parsed.raw)
                {
                    PluginOutcome::Rows(rows) => DispatchOutcome::Rows(rows),
                    PluginOutcome::Failed(msg) => DispatchOutcome::Rows(vec![
                        ResultRow::failure(format!("{name}: {msg}")),
                    ]),
                };
            }
        }
    }


/// The `ff` quick-launch grid rows (spec §5.2): one row per pin plus
/// the trailing "添加" tile. The frontend renders these as a grid;
/// the bottom hint line (close switch + gear) is frontend furniture.
fn ff_grid_rows(ctx: &DispatchContext<'_>) -> Vec<ResultRow> {
    let mut rows: Vec<ResultRow> = ctx
        .pinned
        .iter()
        .map(|p| ResultRow {
            title: p.name.clone(),
            subtitle: p.path.clone(),
            icon: String::new(),
            kind: "grid-pin".to_string(),
            action: RowAction::OpenPath { path: p.path.clone() },
            secondary_actions: vec![RowAction::CopyText { text: p.path.clone() }],
        })
        .collect();
    rows.push(ResultRow {
        title: "添加".to_string(),
        subtitle: "添加钉选项目".to_string(),
        icon: String::new(),
        kind: "grid-add".to_string(),
        action: RowAction::NoAction,
        secondary_actions: vec![],
    });
    rows
}

    // Directory mapping (spec §2.6): `/` -> My Computer, `~` -> the
    // user's home directory. Exact matches only, both modes.
    if parsed.raw == "/" {
        return DispatchOutcome::Rows(vec![ResultRow {
            title: "我的电脑".to_string(),
            subtitle: "shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}".to_string(),
            icon: String::new(),
            kind: "single".to_string(),
            action: RowAction::RunCommand {
                command: "explorer.exe shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}".to_string(),
            },
            secondary_actions: vec![],
        }]);
    }
    if parsed.raw == "~" {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(|h| h.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !home.is_empty() {
            return DispatchOutcome::Rows(vec![ResultRow {
                title: "用户目录".to_string(),
                subtitle: home.clone(),
                icon: String::new(),
                kind: "single".to_string(),
                action: RowAction::OpenPath { path: home },
                secondary_actions: vec![],
            }]);
        }
    }

    // Custom directory mappings (spec §6.5): keyword -> path, exact
    // match in both modes. Empty keywords are unused rows.
    for m in &ctx.config.dir_mappings {
        let kw = m.keyword.trim();
        let path = m.path.trim();
        if kw.is_empty() || path.is_empty() {
            continue;
        }
        if kw.eq_ignore_ascii_case(parsed.raw.trim()) {
            return DispatchOutcome::Rows(vec![ResultRow {
                title: kw.to_string(),
                subtitle: path.to_string(),
                icon: String::new(),
                kind: "single".to_string(),
                action: RowAction::OpenPath { path: path.to_string() },
                secondary_actions: vec![RowAction::OpenContainingFolder { path: path.to_string() }],
            }]);
        }
    }

    // (c) Direct arithmetic: input ending in `=` whose prefix is a valid
    // expression, e.g. `6+6=`. A bare `6+6` (no `=`) is NOT arithmetic,
    // so it can still match a local file search. Invalid expressions
    // fall through to the default search instead of erroring.
    if let Some(expr) = parsed.raw.strip_suffix('=') {
        let expr = expr.trim();
        if !expr.is_empty() && expr.len() <= 200 {
            if let Ok(value) = crate::calc::eval(expr) {
                let text = crate::calc::format_result(value);
                return DispatchOutcome::Rows(vec![ResultRow {
                    title: format!("{expr}={text}"),
                    subtitle: expr.to_string(),
                    icon: String::new(),
                    kind: "calc".to_string(),
                    action: RowAction::CopyText { text },
                    secondary_actions: vec![],
                }]);
            }
        }
    }

    // (d) ss / hl / ip entry rows, in both modes, prepended to the
    // default search rows for the raw input.
    let settings_kw = ctx.config.settings_keyword.trim().to_lowercase();
    let entry: Option<ResultRow> = if first_word.to_lowercase() == settings_kw {
        Some(ResultRow {
            title: "设置".to_string(),
            subtitle: "打开设置".to_string(),
            icon: String::new(),
            kind: "single".to_string(),
            action: RowAction::OpenSettings,
            secondary_actions: vec![],
        })
    } else {
        match first_word.to_lowercase().as_str() {
            "hl" => Some(ResultRow {
                title: "汇率查询".to_string(),
                subtitle: "输入空格加内容查询".to_string(),
                icon: String::new(),
                kind: "single".to_string(),
                action: RowAction::NoAction,
                secondary_actions: vec![],
            }),
            "ip" => Some(ResultRow {
                title: "IP 查询".to_string(),
                subtitle: "输入空格加 IP 地址或域名查询".to_string(),
                icon: String::new(),
                kind: "single".to_string(),
                action: RowAction::NoAction,
                secondary_actions: vec![],
            }),
            _ => None,
        }
    };
    if let Some(entry) = entry {
        let mut rows = vec![entry];
        rows.extend(default_search_rows(ctx, &parsed.raw));
        return DispatchOutcome::Rows(rows);
    }

    // (e) Default search.
    DispatchOutcome::Rows(default_search_rows(ctx, &parsed.raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Keyword, KeywordKind};
    use crate::plugin::PluginManifest;
    use crate::search::{SearchService, WalkBackend};

    fn plugin_manifest(id: &str, trigger: &str, entry: &str) -> PluginManifest {
        PluginManifest {
            id: id.into(),
            name: id.into(),
            version: "1.0.0".into(),
            author: "test".into(),
            enabled: true,
            triggers: vec![trigger.into()],
            entry: entry.into(),
            runtime: "python".into(),
            description: String::new(),
            network: false,
            permissions: vec![],
        }
    }

    fn walk_dir(name: &str, files: &[&str], dirs: &[&str]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("local-launcher-dispatch-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for d in dirs {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in files {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        dir
    }

    fn ctx_fixture() -> (Config, Registry, PluginManager, SearchService) {
        let config = Config::default();
        let mut registry = Registry::new();
        registry.register_keyword(Keyword {
            trigger: "bd".into(),
            name: "search".into(),
            kind: KeywordKind::Url,
            target: "https://example.test/search?q=%s".into(),
            browser: None,
            enabled: true,
            builtin: false,
        });
        let plugins = PluginManager::new(std::env::temp_dir().join("local-launcher-none"));
        let search = SearchService::new(None, None, None);
        (config, registry, plugins, search)
    }

    #[test]
    fn parse_splits_on_first_space() {
        let p = parse_input("bd hello world");
        assert_eq!(p.trigger.as_deref(), Some("bd"));
        assert_eq!(p.args, "hello world");
        let p2 = parse_input("single");
        assert!(p2.trigger.is_none());
    }

    #[test]
    fn keyword_dispatch_opens_url() {
        let (config, registry, plugins, search) = ctx_fixture();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        // Web mode (Config::default is now web): a keyword returns a
        // single suggestion row, it does not act immediately.
        match dispatch(&ctx, "bd hello") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].title, "search hello");
                assert_eq!(rows[0].subtitle, "https://example.test/search?q=hello");
                assert!(matches!(rows[0].action, RowAction::OpenUrl { .. }));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        // Bare trigger alone: title is just the name.
        match dispatch(&ctx, "bd") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].title, "search");
                assert_eq!(rows[0].subtitle, "https://example.test/search?q=");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn direct_arithmetic_with_equals() {
        let (config, registry, plugins, search) = ctx_fixture();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "6+6=") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].title, "6+6=12");
                assert_eq!(rows[0].subtitle, "6+6");
                assert_eq!(rows[0].kind, "calc");
                assert!(matches!(rows[0].action, RowAction::CopyText { ref text } if text == "12"));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        match dispatch(&ctx, "sqrt(16)=") {
            DispatchOutcome::Rows(rows) => assert_eq!(rows[0].title, "sqrt(16)=4"),
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn bare_arithmetic_without_equals_falls_through_to_search() {
        let (config, registry, plugins, search) = ctx_fixture();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        // No `=`: must NOT be treated as arithmetic; with no backend
        // it degrades to the guidance row, not a calc row.
        match dispatch(&ctx, "6+6") {
            DispatchOutcome::Rows(rows) => {
                assert!(rows.iter().all(|r| r.kind != "calc"));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        // Invalid expression ending in `=` also falls through.
        match dispatch(&ctx, "abc=") {
            DispatchOutcome::Rows(rows) => {
                assert!(rows.iter().all(|r| r.kind != "calc"));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn parse_tab_separator() {
        // W-DSP-02: a tab separates trigger and args like a space.
        let p = parse_input("bd\thello");
        assert_eq!(p.trigger.as_deref(), Some("bd"));
        assert_eq!(p.args, "hello");
    }

    #[test]
    fn parse_trims_extra_spaces() {
        // W-DSP-04: leading/trailing space and runs of spaces collapse.
        let p = parse_input("  bd   hello  ");
        assert_eq!(p.trigger.as_deref(), Some("bd"));
        assert_eq!(p.args, "hello");
    }

    #[test]
    fn empty_input_returns_no_rows() {
        // W-DSP-05: empty / blank input produces no rows and no action.
        let (config, registry, plugins, search) = ctx_fixture();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        for input in ["", "   "] {
            match dispatch(&ctx, input) {
                DispatchOutcome::Rows(rows) => assert!(rows.is_empty()),
                other => panic!("empty input should give empty rows, got: {other:?}"),
            }
        }
    }

    #[test]
    fn keyword_three_action_kinds() {
        // W-DSP-07: Url / Program / Text keywords map to distinct actions.
        let config = Config::default();
        let mut registry = Registry::new();
        registry.register_keyword(Keyword {
            trigger: "run".into(),
            name: "run".into(),
            kind: KeywordKind::Program,
            target: "notepad.exe".into(),
            browser: None,
            enabled: true,
            builtin: false,
        });
        registry.register_keyword(Keyword {
            trigger: "say".into(),
            name: "say".into(),
            kind: KeywordKind::Text,
            target: "hello".into(),
            browser: None,
            enabled: true,
            builtin: false,
        });
        let plugins = PluginManager::new(std::env::temp_dir().join("local-launcher-none"));
        let search = SearchService::new(None, None, None);
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "run a.txt") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].title, "run a.txt");
                assert!(matches!(rows[0].action, RowAction::RunCommand { ref command } if command == "notepad.exe a.txt"));
            }
            other => panic!("expected RunCommand row, got: {other:?}"),
        }
        match dispatch(&ctx, "say hi") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].title, "say hi");
                assert!(matches!(rows[0].action, RowAction::CopyText { ref text } if text == "hello hi"));
            }
            other => panic!("expected CopyText row, got: {other:?}"),
        }
    }

    #[test]
    fn plugin_failure_becomes_row() {
        // W-DSP-08: a failing plugin becomes one failure row, not a panic.
        let config = Config::default();
        let mut registry = Registry::new();
        registry.register_plugin(plugin_manifest("bad", "bad", "nope.py"));
        let plugins = PluginManager::new(std::env::temp_dir().join("local-launcher-none"));
        let search = SearchService::new(None, None, None);
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "bad arg") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert!(rows[0].title.contains("bad:"), "title: {}", rows[0].title);
                assert!(rows[0].title.contains("entry not found"), "title: {}", rows[0].title);
            }
            other => panic!("expected failure rows, got: {other:?}"),
        }
    }

    #[test]
    fn overlong_arithmetic_falls_through() {
        // W-DSP-12: an expression over 200 chars ending in `=` is not
        // treated as arithmetic; it falls through to local search.
        let (config, registry, plugins, search) = ctx_fixture();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        let input = format!("{}1=", "1+".repeat(150));
        assert!(input.len() > 200);
        match dispatch(&ctx, &input) {
            DispatchOutcome::Rows(rows) => {
                assert!(rows.iter().all(|r| r.kind != "calc"));
            }
            other => panic!("expected rows, got: {other:?}"),
        }
    }

    #[test]
    fn default_web_search_returns_suggestion_rows() {
        // W-DSP-13: default_search=web with an engine opens the URL.
        let (mut config, registry, plugins, search) = ctx_fixture();
        config.default_search = "web".to_string();
        let engines = [SearchEngine {
            trigger: "ex".into(),
            name: "示例搜索".into(),
            url_template: "https://example.test/?q=%s".into(),
            enabled: true,
        }];
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &engines,
            pinned: &[],
        };
        match dispatch(&ctx, "somefile") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].title, "示例搜索 somefile");
                assert_eq!(rows[0].subtitle, "https://example.test/?q=somefile");
                assert!(matches!(rows[0].action, RowAction::OpenUrl { .. }));
            }
            other => panic!("expected suggestion rows, got: {other:?}"),
        }
    }

    #[test]
    fn default_web_without_engine_falls_back() {
        // W-DSP-14: default_search=web but no engine falls back to local
        // search (here: the degraded guidance row), never panics.
        let (mut config, registry, plugins, search) = ctx_fixture();
        config.default_search = "web".to_string();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "somefile") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert!(rows[0].title.contains("暂不可用"));
            }
            other => panic!("expected rows, got: {other:?}"),
        }
    }

    #[test]
    fn local_search_hit_becomes_rows() {
        // W-DSP-15: a file hit becomes an OpenPath row (kind "double")
        // with folder + copy secondary actions; a dir hit is "single".
        let dir = walk_dir("hits", &["hello-report.txt", "other.log"], &["hello-dir"]);
        let config = Config::default();
        let registry = Registry::new();
        let plugins = PluginManager::new(std::env::temp_dir().join("local-launcher-none"));
        let search = SearchService::new(None, None, Some(WalkBackend::new(vec![dir.clone()])));
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        let rows = match dispatch(&ctx, "hello") {
            DispatchOutcome::Rows(rows) => rows,
            other => panic!("expected rows, got: {other:?}"),
        };
        assert_eq!(rows.len(), 2, "rows: {rows:?}");
        let file = rows.iter().find(|r| r.title == "hello-report.txt").unwrap();
        assert_eq!(file.kind, "double");
        assert!(matches!(file.action, RowAction::OpenPath { .. }));
        assert_eq!(file.secondary_actions.len(), 2);
        assert!(matches!(
            file.secondary_actions[0],
            RowAction::OpenContainingFolder { .. }
        ));
        assert!(matches!(file.secondary_actions[1], RowAction::CopyText { .. }));
        let folder = rows.iter().find(|r| r.title == "hello-dir").unwrap();
        assert_eq!(folder.kind, "single");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn max_results_cap() {
        // W-DSP-17: max_results caps the rows even when more files match.
        let files: Vec<&str> = vec![
            "hit-00.txt", "hit-01.txt", "hit-02.txt", "hit-03.txt", "hit-04.txt",
            "hit-05.txt", "hit-06.txt", "hit-07.txt", "hit-08.txt", "hit-09.txt",
        ];
        let dir = walk_dir("cap", &files, &[]);
        let mut config = Config::default();
        config.max_results = 5;
        let registry = Registry::new();
        let plugins = PluginManager::new(std::env::temp_dir().join("local-launcher-none"));
        let search = SearchService::new(None, None, Some(WalkBackend::new(vec![dir.clone()])));
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "hit") {
            DispatchOutcome::Rows(rows) => assert_eq!(rows.len(), 5),
            other => panic!("expected rows, got: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keyword_does_not_trigger_in_local_mode() {
        // Spec §3.3 / §8.3: keywords only fire in web mode; in local
        // mode "bd hello" is a plain local search.
        let (mut config, registry, plugins, search) = ctx_fixture();
        config.default_search = "local".to_string();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "bd hello") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert!(rows[0].title.contains("暂不可用"), "rows: {rows:?}");
            }
            other => panic!("expected local rows, got: {other:?}"),
        }
    }

    #[test]
    fn web_engines_return_one_row_each_in_order() {
        let (mut config, registry, plugins, search) = ctx_fixture();
        config.default_search = "web".to_string();
        let engines = [
            SearchEngine { trigger: "google".into(), name: "谷歌搜索".into(), url_template: "https://www.google.com/search?q=%s".into(), enabled: true },
            SearchEngine { trigger: "bai".into(), name: "百度搜索".into(), url_template: "https://www.baidu.com/s?wd=%s".into(), enabled: true },
        ];
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &engines,
            pinned: &[],
        };
        match dispatch(&ctx, "hello world") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0].title, "谷歌搜索 hello world");
                assert_eq!(rows[0].subtitle, "https://www.google.com/search?q=hello%20world");
                assert_eq!(rows[1].title, "百度搜索 hello world");
                assert_eq!(rows[1].subtitle, "https://www.baidu.com/s?wd=hello%20world");
            }
            other => panic!("expected engine rows, got: {other:?}"),
        }
    }

    #[test]
    fn ss_entry_row_prepended_to_default_search() {
        let (config, registry, plugins, search) = ctx_fixture();
        let engines = [SearchEngine { trigger: "google".into(), name: "谷歌搜索".into(), url_template: "https://www.google.com/search?q=%s".into(), enabled: true }];
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &engines,
            pinned: &[],
        };
        match dispatch(&ctx, "ss") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0].title, "设置");
                assert_eq!(rows[0].subtitle, "打开设置");
                assert!(matches!(rows[0].action, RowAction::OpenSettings));
                assert_eq!(rows[1].title, "谷歌搜索 ss");
            }
            other => panic!("expected ss rows, got: {other:?}"),
        }
    }

    #[test]
    fn hl_and_ip_entry_rows() {
        let (config, registry, plugins, search) = ctx_fixture();
        let engines = [SearchEngine { trigger: "google".into(), name: "谷歌搜索".into(), url_template: "https://www.google.com/search?q=%s".into(), enabled: true }];
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &engines,
            pinned: &[],
        };
        match dispatch(&ctx, "hl 100") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows[0].title, "汇率查询");
                assert_eq!(rows[0].subtitle, "输入空格加内容查询");
                assert_eq!(rows[1].title, "谷歌搜索 hl 100");
            }
            other => panic!("expected hl rows, got: {other:?}"),
        }
        match dispatch(&ctx, "ip") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows[0].title, "IP 查询");
                assert_eq!(rows[0].subtitle, "输入空格加 IP 地址或域名查询");
                assert!(matches!(rows[0].action, RowAction::NoAction));
            }
            other => panic!("expected ip rows, got: {other:?}"),
        }
    }

    #[test]
    fn xcx_lists_only_enabled_plugins() {
        let (config, registry, _plugins, search) = ctx_fixture();
        let mut plugins = PluginManager::new(std::env::temp_dir().join("local-launcher-none"));
        plugins.manifests.push(plugin_manifest("calc", "calc", "calc.py"));
        let mut off = plugin_manifest("off", "off", "off.py");
        off.enabled = false;
        plugins.manifests.push(off);
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "xcx") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].title, "calc");
                assert_eq!(rows[0].subtitle, "触发词：calc");
                assert_eq!(rows[0].kind, "plugin-entry");
                assert!(matches!(rows[0].action, RowAction::NoAction));
            }
            other => panic!("expected plugin list rows, got: {other:?}"),
        }
    }

    #[test]
    fn ff_shows_pin_grid_with_add_tile() {
        // Spec §5.2: the `ff` grid is the user's own pins plus an add
        // tile; with no pins it still opens (only the add tile).
        let (config, registry, plugins, search) = ctx_fixture();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "ff") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].title, "添加");
                assert_eq!(rows[0].kind, "grid-add");
            }
            other => panic!("expected ff grid, got: {other:?}"),
        }
        let pins = [
            PinnedItem { name: "记事本".into(), path: r"C:\Windows\System32\notepad.exe".into() },
            PinnedItem { name: "计算器".into(), path: r"C:\Windows\System32\calc.exe".into() },
        ];
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &pins,
        };
        match dispatch(&ctx, "ff") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 3);
                assert_eq!(rows[0].kind, "grid-pin");
                assert_eq!(rows[0].title, "记事本");
                assert!(matches!(rows[0].action, RowAction::OpenPath { .. }));
                assert_eq!(rows[2].kind, "grid-add");
            }
            other => panic!("expected ff grid, got: {other:?}"),
        }
    }

    #[test]
    fn empty_input_shows_grid_only_when_quick_launch_enabled() {
        // Spec §6.1: the quick-launch switch is OFF by default, so an
        // empty query shows nothing; ON, it shows the pinned grid.
        let (config, registry, plugins, search) = ctx_fixture();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "") {
            DispatchOutcome::Rows(rows) => assert!(rows.is_empty()),
            other => panic!("expected empty rows, got: {other:?}"),
        }
        let mut on = config.clone();
        on.quick_launch_enabled = true;
        let ctx = DispatchContext {
            config: &on,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].kind, "grid-add");
            }
            other => panic!("expected ff grid, got: {other:?}"),
        }
    }

    #[test]
    fn directory_mapping_slash_and_tilde() {
        // Spec §2.6: `/` maps to My Computer, `~` to the home directory.
        let (config, registry, plugins, search) = ctx_fixture();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "/") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows[0].title, "我的电脑");
                assert!(matches!(rows[0].action, RowAction::RunCommand { .. }));
            }
            other => panic!("expected my-computer row, got: {other:?}"),
        }
        if std::env::var("USERPROFILE").is_err() && std::env::var("HOME").is_err() {
            return; // no home on this runner; `~` row is skipped
        }
        match dispatch(&ctx, "~") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows[0].title, "用户目录");
                assert!(matches!(rows[0].action, RowAction::OpenPath { .. }));
            }
            other => panic!("expected home row, got: {other:?}"),
        }
    }

    #[test]
    fn unknown_input_degrades_to_guidance_row() {
        let (config, registry, plugins, search) = ctx_fixture();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            web_engines: &[],
            pinned: &[],
        };
        match dispatch(&ctx, "somefile") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert!(rows[0].title.contains("暂不可用"));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }
}
