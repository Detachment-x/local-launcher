//! Trigger registry: keywords (from user config) and plugins (from
//! plugin manifests) live in ONE table and share ONE dispatch path.
//! A keyword is data; a plugin is code. Both are looked up by trigger
//! word, case-insensitively by default.

use crate::config::Keyword;
use crate::plugin::PluginManifest;
use std::collections::HashMap;

/// What a trigger word resolves to.
#[derive(Debug, Clone)]
pub enum TriggerTarget {
    Keyword(Keyword),
    Plugin(PluginManifest),
}

/// A duplicate-trigger conflict. The first registration wins; the
/// conflict is reported to the UI instead of being silently overwritten.
#[derive(Debug, Clone)]
pub struct RegistryConflict {
    pub trigger: String,
    pub first: String,
    pub second: String,
}

#[derive(Debug, Default)]
pub struct Registry {
    map: HashMap<String, TriggerTarget>,
    pub conflicts: Vec<RegistryConflict>,
}

impl Registry {
    pub fn new() -> Self {
        Registry::default()
    }

    fn key(trigger: &str) -> String {
        trigger.trim().to_lowercase()
    }

    /// Register a keyword. Returns false (and records a conflict) if the
    /// trigger is already taken.
    pub fn register_keyword(&mut self, kw: Keyword) -> bool {
        if !kw.enabled {
            return true;
        }
        let k = Self::key(&kw.trigger);
        if let Some(existing) = self.map.get(&k) {
            self.conflicts.push(RegistryConflict {
                trigger: k,
                first: describe(existing),
                second: format!("keyword '{}'", kw.name),
            });
            return false;
        }
        self.map.insert(k, TriggerTarget::Keyword(kw));
        true
    }

    /// Register a plugin manifest (all its triggers). Disabled plugins
    /// are skipped entirely: their code is never loaded.
    pub fn register_plugin(&mut self, manifest: PluginManifest) -> bool {
        if !manifest.enabled {
            return true;
        }
        let mut ok = true;
        for trigger in &manifest.triggers {
            let k = Self::key(trigger);
            if let Some(existing) = self.map.get(&k) {
                self.conflicts.push(RegistryConflict {
                    trigger: k,
                    first: describe(existing),
                    second: format!("plugin '{}'", manifest.name),
                });
                ok = false;
                continue;
            }
            self.map
                .insert(k, TriggerTarget::Plugin(manifest.clone()));
        }
        ok
    }

    pub fn lookup(&self, trigger: &str) -> Option<&TriggerTarget> {
        self.map.get(&Self::key(trigger))
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

fn describe(t: &TriggerTarget) -> String {
    match t {
        TriggerTarget::Keyword(k) => format!("keyword '{}'", k.name),
        TriggerTarget::Plugin(p) => format!("plugin '{}'", p.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::KeywordKind;

    fn kw(trigger: &str) -> Keyword {
        Keyword {
            trigger: trigger.into(),
            name: trigger.into(),
            kind: KeywordKind::Url,
            target: "https://example.test/?q=%s".into(),
            browser: None,
            enabled: true,
            builtin: false,
        }
    }

    #[test]
    fn lookup_is_case_insensitive() {
        let mut r = Registry::new();
        r.register_keyword(kw("bd"));
        assert!(matches!(r.lookup("BD"), Some(TriggerTarget::Keyword(_))));
        assert!(matches!(r.lookup("bd"), Some(TriggerTarget::Keyword(_))));
    }

    #[test]
    fn duplicate_trigger_is_reported_not_overwritten() {
        let mut r = Registry::new();
        r.register_keyword(kw("bd"));
        let second = r.register_keyword(kw("BD"));
        assert!(!second);
        assert_eq!(r.conflicts.len(), 1);
        assert_eq!(r.conflicts[0].trigger, "bd");
    }

    #[test]
    fn disabled_keyword_is_skipped() {
        let mut r = Registry::new();
        let mut k = kw("bd");
        k.enabled = false;
        r.register_keyword(k);
        assert!(r.lookup("bd").is_none());
    }

    fn plugin(trigger: &str, enabled: bool) -> PluginManifest {
        PluginManifest {
            id: trigger.into(),
            name: trigger.into(),
            version: "1.0.0".into(),
            author: "test".into(),
            enabled,
            triggers: vec![trigger.into()],
            entry: "p.py".into(),
            runtime: "python".into(),
            description: String::new(),
            network: false,
            permissions: vec![],
        }
    }

    #[test]
    fn register_plugin_lookup() {
        // W-REG-02: a registered plugin is found by its trigger.
        let mut r = Registry::new();
        assert!(r.register_plugin(plugin("calc", true)));
        assert!(matches!(r.lookup("calc"), Some(TriggerTarget::Plugin(_))));
        assert!(matches!(r.lookup("CALC"), Some(TriggerTarget::Plugin(_))));
    }

    #[test]
    fn keyword_plugin_conflict_first_wins() {
        // W-REG-03: keyword vs plugin on the same trigger.
        let mut r = Registry::new();
        assert!(r.register_keyword(kw("calc")));
        assert!(!r.register_plugin(plugin("calc", true)));
        assert_eq!(r.conflicts.len(), 1);
        assert_eq!(r.conflicts[0].trigger, "calc");
        assert!(matches!(r.lookup("calc"), Some(TriggerTarget::Keyword(_))));
        // And the other way round: plugin first, keyword second.
        let mut r2 = Registry::new();
        assert!(r2.register_plugin(plugin("calc", true)));
        assert!(!r2.register_keyword(kw("calc")));
        assert_eq!(r2.conflicts.len(), 1);
        assert!(matches!(r2.lookup("calc"), Some(TriggerTarget::Plugin(_))));
    }

    #[test]
    fn plugin_plugin_conflict_first_wins() {
        // W-REG-03: two plugins on the same trigger.
        let mut r = Registry::new();
        assert!(r.register_plugin(plugin("calc", true)));
        assert!(!r.register_plugin(plugin("calc", true)));
        assert_eq!(r.conflicts.len(), 1);
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn disabled_plugin_is_skipped() {
        // W-REG-04: a disabled plugin never registers its triggers.
        let mut r = Registry::new();
        assert!(r.register_plugin(plugin("calc", false)));
        assert!(r.lookup("calc").is_none());
        assert!(r.conflicts.is_empty());
        assert_eq!(r.len(), 0);
    }

    #[test]
    fn lookup_missing_returns_none() {
        // W-REG-05: unknown triggers (and the empty string) miss.
        let r = Registry::new();
        assert!(r.lookup("nope").is_none());
        assert!(r.lookup("").is_none());
    }
}
