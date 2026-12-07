//! End-to-end smoke test of the shipped skeleton (no GUI, no Tauri).
//! Loads the real `data/` configs and `plugins/` from the project root
//! and runs dispatches: web suggestions, a plugin, local search, and
//! direct arithmetic.
//!
//! Run: cargo run -p local-launcher-core --example smoke

use local_launcher_core::config::load_json_or_default;
use local_launcher_core::dispatcher::{dispatch, DispatchContext};
use local_launcher_core::plugin::RowAction;
use local_launcher_core::search::{SearchService, WalkBackend};
use local_launcher_core::{Config, Keyword, PluginManager, Registry, SearchEngine};
use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf();
    let data_dir = root.join("data");
    let plugins_root = root.join("plugins");

    let mut config: Config = load_json_or_default(&data_dir.join("config.json"));
    let keywords: Vec<Keyword> = load_json_or_default(&data_dir.join("keywords.json"));
    let engines: Vec<SearchEngine> =
        load_json_or_default(&data_dir.join("search-engines.json"));
    println!("config: hotkey={} max_results={} default_search={}", config.hotkey, config.max_results, config.default_search);
    println!("keywords: {:?}", keywords.iter().map(|k| &k.trigger).collect::<Vec<_>>());
    println!("engines: {:?}", engines.iter().map(|e| &e.trigger).collect::<Vec<_>>());

    let mut plugins = PluginManager::new(plugins_root);
    let scan_errors = plugins.scan();
    assert!(scan_errors.is_empty(), "plugin scan errors: {scan_errors:?}");
    println!(
        "plugins: {:?}",
        plugins.manifests.iter().map(|m| (&m.id, m.enabled)).collect::<Vec<_>>()
    );

    let mut registry = Registry::new();
    for kw in &keywords {
        registry.register_keyword(kw.clone());
    }
    for m in plugins.enabled() {
        registry.register_plugin(m.clone());
    }
    assert!(registry.conflicts.is_empty(), "conflicts: {:?}", registry.conflicts);
    println!("registry triggers: {}", registry.len());

    // Walk backend over the project dir so local search works on Linux.
    let search = SearchService::new(
        None,
        None,
        Some(WalkBackend::new(vec![root.clone()])),
    );
    let enabled_engines: Vec<SearchEngine> =
        engines.iter().filter(|e| e.enabled).cloned().collect();
    let ctx = DispatchContext {
        config: &config,
        registry: &registry,
        plugins: &plugins,
        search: &search,
        web_engines: &enabled_engines,
        pinned: &[],
    };

    // 1. Default web search: "bd hello" is NOT a trigger; it shows the
    // suggestion rows (one per enabled engine, Google first).
    match dispatch(&ctx, "bd hello") {
        local_launcher_core::DispatchOutcome::Rows(rows) => {
            assert_eq!(rows.len(), enabled_engines.len(), "rows: {rows:?}");
            match &rows[0].action {
                RowAction::OpenUrl { url } => assert_eq!(
                    url,
                    "https://www.google.com/search?q=bd%20hello",
                    "first suggestion must be Google"
                ),
                other => panic!("first suggestion must open a URL, got: {other:?}"),
            }
            println!("bd hello -> {} suggestion rows, first: {:?}", rows.len(), rows[0].title);
        }
        other => panic!("bd hello should be suggestion rows, got: {other:?}"),
    }
    // 2. Keyword trigger: "tb test" -> one row opening Taobao search.
    match dispatch(&ctx, "tb test") {
        local_launcher_core::DispatchOutcome::Rows(rows) => {
            assert_eq!(rows.len(), 1);
            match &rows[0].action {
                RowAction::OpenUrl { url } => assert_eq!(url, "http://s.taobao.com/search?q=test"),
                other => panic!("tb row must open a URL, got: {other:?}"),
            }
            println!("tb test -> row: {:?}", rows[0].title);
        }
        other => panic!("tb test should be one row, got: {other:?}"),
    }
    // 3. Plugin: "calc 6+6" -> row with result 12.
    match dispatch(&ctx, "calc 6+6") {
        local_launcher_core::DispatchOutcome::Rows(rows) => {
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].title, "12");
            println!("calc 6+6 -> row: {:?}", rows[0]);
        }
        other => panic!("calc 6+6 should be rows, got: {other:?}"),
    }
    // 4. Plugin: "note add smoke" then "note list".
    match dispatch(&ctx, "note add smoke-test-note") {
        local_launcher_core::DispatchOutcome::Rows(rows) => {
            assert_eq!(rows[0].title, "已记下");
            println!("note add -> row: {:?}", rows[0]);
        }
        other => panic!("note add should be rows, got: {other:?}"),
    }
    match dispatch(&ctx, "note list") {
        local_launcher_core::DispatchOutcome::Rows(rows) => {
            assert!(rows.iter().any(|r| r.title == "smoke-test-note"));
            println!("note list -> {} rows", rows.len());
        }
        other => panic!("note list should be rows, got: {other:?}"),
    }
    // Clean up the note the smoke test wrote.
    match dispatch(&ctx, "note clear") {
        local_launcher_core::DispatchOutcome::Rows(_) => println!("note clear -> ok"),
        other => panic!("note clear should be rows, got: {other:?}"),
    }
    // 5. Local search: switch to local mode first; "Cargo" should find
    // Cargo.toml files under the project.
    config.default_search = "local".to_string();
    let ctx = DispatchContext {
        config: &config,
        registry: &registry,
        plugins: &plugins,
        search: &search,
        web_engines: &enabled_engines,
        pinned: &[],
    };
    match dispatch(&ctx, "Cargo") {
        local_launcher_core::DispatchOutcome::Rows(rows) => {
            assert!(!rows.is_empty(), "expected local search hits for 'Cargo'");
            println!("local search 'Cargo' -> {} rows, first: {:?}", rows.len(), rows[0].title);
        }
        other => panic!("local search should be rows, got: {other:?}"),
    }
    // 6. Direct arithmetic: "6+6=" -> "6+6=12", "sqrt(16)=" -> "sqrt(16)=4".
    match dispatch(&ctx, "6+6=") {
        local_launcher_core::DispatchOutcome::Rows(rows) => {
            assert_eq!(rows[0].title, "6+6=12");
            println!("direct arithmetic '6+6=' -> {}", rows[0].title);
        }
        other => panic!("direct arithmetic should be rows, got: {other:?}"),
    }
    match dispatch(&ctx, "sqrt(16)=") {
        local_launcher_core::DispatchOutcome::Rows(rows) => {
            assert_eq!(rows[0].title, "sqrt(16)=4");
            println!("direct arithmetic 'sqrt(16)=' -> {}", rows[0].title);
        }
        other => panic!("direct arithmetic should be rows, got: {other:?}"),
    }
    println!("SMOKE OK");
}
