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
    use crate::search::SearchService;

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
