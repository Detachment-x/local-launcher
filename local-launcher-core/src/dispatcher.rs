//! Input parsing + dispatch (spec §3.1).
//!
//! Pipeline: trim → split "trigger + args" on the first space → look
//! the trigger up in the registry → keyword action / plugin run →
//! otherwise default search (local via the search service, or web via
//! the default search engine — opening the URL in the user's browser,
//! which is the only networking the core ever initiates, and only on
//! an explicit user action).

use crate::config::{Config, KeywordKind};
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
    /// Default web search engine URL template (with %s), if configured.
    pub default_web_search: Option<String>,
}

pub fn dispatch(ctx: &DispatchContext<'_>, input: &str) -> DispatchOutcome {
    let parsed = parse_input(input);
    if parsed.raw.is_empty() {
        return DispatchOutcome::Rows(vec![]);
    }

    // 1. Trigger word match (keyword or plugin).
    if let Some(trigger) = &parsed.trigger {
        if let Some(target) = ctx.registry.lookup(trigger) {
            return match target {
                TriggerTarget::Keyword(kw) => {
                    let resolved = kw.resolve(&parsed.args);
                    let action = match kw.kind {
                        KeywordKind::Url => RowAction::OpenUrl { url: resolved },
                        KeywordKind::Program | KeywordKind::Command => {
                            RowAction::RunCommand { command: resolved }
                        }
                        KeywordKind::Text => RowAction::CopyText { text: resolved },
                    };
                    DispatchOutcome::Action(action)
                }
                TriggerTarget::Plugin(manifest) => {
                    let name = manifest.name.clone();
                    match ctx.plugins.run(manifest, trigger, &parsed.args, &parsed.raw) {
                        PluginOutcome::Rows(rows) => DispatchOutcome::Rows(rows),
                        PluginOutcome::Failed(msg) => DispatchOutcome::Rows(vec![
                            ResultRow::failure(format!("{name}: {msg}")),
                        ]),
                    }
                }
            };
        }
    }

    // 2. Direct arithmetic: input ending in `=` whose prefix is a valid
    // expression, e.g. `6+6=`. A bare `6+6` (no `=`) is NOT arithmetic,
    // so it can still match a local file search. Invalid expressions
    // fall through to the default search instead of erroring.
    if let Some(expr) = parsed.raw.strip_suffix('=') {
        let expr = expr.trim();
        if !expr.is_empty() && expr.len() <= 200 {
            if let Ok(value) = crate::calc::eval(expr) {
                let text = crate::calc::format_result(value);
                return DispatchOutcome::Rows(vec![ResultRow {
                    title: text.clone(),
                    subtitle: expr.to_string(),
                    icon: String::new(),
                    kind: "calc".to_string(),
                    action: RowAction::CopyText { text },
                    secondary_actions: vec![],
                }]);
            }
        }
    }

    // 3. Default search: local first, web if configured as default.
    if ctx.config.default_search == "web" {
        if let Some(template) = &ctx.default_web_search {
            let url = template.replace("%s", &crate::config::url_encode(&parsed.raw));
            return DispatchOutcome::Action(RowAction::OpenUrl { url });
        }
    }

    match ctx.search.query(&parsed.raw, ctx.config.max_results) {
        Ok(hits) => {
            let rows = hits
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
                .collect();
            DispatchOutcome::Rows(rows)
        }
        Err(e) => DispatchOutcome::Rows(vec![ResultRow {
            title: "本地搜索暂不可用".to_string(),
            subtitle: e.to_string(),
            icon: String::new(),
            kind: "single".to_string(),
            action: RowAction::NoAction,
            secondary_actions: vec![],
        }]),
    }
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
            default_web_search: None,
        };
        match dispatch(&ctx, "bd hello") {
            DispatchOutcome::Action(RowAction::OpenUrl { url }) => {
                assert_eq!(url, "https://example.test/search?q=hello")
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
            default_web_search: None,
        };
        match dispatch(&ctx, "6+6=") {
            DispatchOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].title, "12");
                assert_eq!(rows[0].kind, "calc");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        match dispatch(&ctx, "sqrt(16)=") {
            DispatchOutcome::Rows(rows) => assert_eq!(rows[0].title, "4"),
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
            default_web_search: None,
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
            default_web_search: None,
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
        });
        registry.register_keyword(Keyword {
            trigger: "say".into(),
            name: "say".into(),
            kind: KeywordKind::Text,
            target: "hello".into(),
            browser: None,
            enabled: true,
        });
        let plugins = PluginManager::new(std::env::temp_dir().join("local-launcher-none"));
        let search = SearchService::new(None, None, None);
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            default_web_search: None,
        };
        match dispatch(&ctx, "run a.txt") {
            DispatchOutcome::Action(RowAction::RunCommand { command }) => {
                assert_eq!(command, "notepad.exe a.txt")
            }
            other => panic!("expected RunCommand, got: {other:?}"),
        }
        match dispatch(&ctx, "say hi") {
            DispatchOutcome::Action(RowAction::CopyText { text }) => {
                assert_eq!(text, "hello hi")
            }
            other => panic!("expected CopyText, got: {other:?}"),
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
            default_web_search: None,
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
            default_web_search: None,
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
    fn default_web_search_opens_url() {
        // W-DSP-13: default_search=web with an engine opens the URL.
        let (mut config, registry, plugins, search) = ctx_fixture();
        config.default_search = "web".to_string();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            default_web_search: Some("https://example.test/?q=%s".into()),
        };
        match dispatch(&ctx, "somefile") {
            DispatchOutcome::Action(RowAction::OpenUrl { url }) => {
                assert_eq!(url, "https://example.test/?q=somefile")
            }
            other => panic!("expected OpenUrl, got: {other:?}"),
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
            default_web_search: None,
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
            default_web_search: None,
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
            default_web_search: None,
        };
        match dispatch(&ctx, "hit") {
            DispatchOutcome::Rows(rows) => assert_eq!(rows.len(), 5),
            other => panic!("expected rows, got: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_input_degrades_to_guidance_row() {
        let (config, registry, plugins, search) = ctx_fixture();
        let ctx = DispatchContext {
            config: &config,
            registry: &registry,
            plugins: &plugins,
            search: &search,
            default_web_search: None,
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
