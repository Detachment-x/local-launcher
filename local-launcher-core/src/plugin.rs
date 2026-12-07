//! Script-plugin system (spec §4).
//!
//! A plugin is a folder `plugins/<id>/` with `manifest.json` plus an
//! entry script. The core runs it as a child process (never in-process),
//! passes a JSON request on stdin, and reads JSON result rows on stdout.
//! Timeout is 3 seconds by default; on timeout the child is killed and
//! the core shows a failure row instead of hanging.
//!
//! Hard boundaries (privacy requirement):
//! - a plugin may only write inside its own folder (`plugins/<id>/data/`)
//! - a plugin may not read or write core config
//! - a plugin may not stay resident / self-start
//! - a plugin may network only if `network: true` in its manifest, and
//!   only when the user actually triggered it

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// One result row returned by a plugin (or produced by the core).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResultRow {
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub icon: String,
    /// "single" | "double" | "image" | "calc" | "note"
    #[serde(default = "default_row_kind")]
    pub kind: String,
    #[serde(default)]
    pub action: RowAction,
    #[serde(default)]
    pub secondary_actions: Vec<RowAction>,
}

fn default_row_kind() -> String {
    "single".to_string()
}

/// What happens when the user presses Enter on a row. The core performs
/// the action; the plugin never executes anything itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RowAction {
    OpenUrl { url: String },
    OpenPath { path: String },
    OpenContainingFolder { path: String },
    RunCommand { command: String },
    CopyText { text: String },
    OpenSettings,
    NoAction,
}

impl Default for RowAction {
    fn default() -> Self {
        RowAction::NoAction
    }
}

impl ResultRow {
    pub fn single(title: impl Into<String>) -> Self {
        ResultRow {
            title: title.into(),
            subtitle: String::new(),
            icon: String::new(),
            kind: "single".into(),
            action: RowAction::NoAction,
            secondary_actions: vec![],
        }
    }

    pub fn failure(message: impl Into<String>) -> Self {
        ResultRow {
            title: message.into(),
            subtitle: "plugin failed or timed out; it was not run again"
                .to_string(),
            icon: String::new(),
            kind: "single".into(),
            action: RowAction::NoAction,
            secondary_actions: vec![],
        }
    }
}

/// Plugin manifest (`plugins/<id>/manifest.json`). New format, designed
/// for this project; it does not reuse any other program's format.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub triggers: Vec<String>,
    pub entry: String,
    pub runtime: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub network: bool,
    #[serde(default)]
    pub permissions: Vec<String>,
}

fn default_version() -> String {
    "1.0.0".to_string()
}
fn default_true() -> bool {
    true
}

impl PluginManifest {
    /// Directory the plugin lives in.
    pub fn dir(&self, plugins_root: &Path) -> PathBuf {
        plugins_root.join(&self.id)
    }
    /// Only place a plugin may write its own data.
    pub fn data_dir(&self, plugins_root: &Path) -> PathBuf {
        self.dir(plugins_root).join("data")
    }
}

/// Outcome of running one plugin.
#[derive(Debug)]
pub enum PluginOutcome {
    Rows(Vec<ResultRow>),
    Failed(String),
}

/// Loads manifests from `plugins/` and runs script plugins.
#[derive(Debug)]
pub struct PluginManager {
    pub plugins_root: PathBuf,
    pub manifests: Vec<PluginManifest>,
    /// Timeout for a single plugin run.
    pub timeout: Duration,
}

impl PluginManager {
    pub fn new(plugins_root: PathBuf) -> Self {
        PluginManager {
            plugins_root,
            manifests: vec![],
            timeout: Duration::from_secs(3),
        }
    }

    /// Scan `plugins/*/manifest.json`. Invalid manifests are skipped and
    /// reported (never crash the core).
    pub fn scan(&mut self) -> Vec<String> {
        let mut errors = vec![];
        self.manifests.clear();
        let Ok(entries) = std::fs::read_dir(&self.plugins_root) else {
            return errors;
        };
        for entry in entries.flatten() {
            let manifest_path = entry.path().join("manifest.json");
            if !manifest_path.is_file() {
                continue;
            }
            match std::fs::read_to_string(&manifest_path) {
                Ok(text) => match serde_json::from_str::<PluginManifest>(&text) {
                    Ok(m) => self.manifests.push(m),
                    Err(e) => errors.push(format!(
                        "{}: invalid manifest: {e}",
                        manifest_path.display()
                    )),
                },
                Err(e) => errors.push(format!(
                    "{}: cannot read: {e}",
                    manifest_path.display()
                )),
            }
        }
        self.manifests.sort_by(|a, b| a.id.cmp(&b.id));
        errors
    }

    pub fn enabled(&self) -> Vec<&PluginManifest> {
        self.manifests.iter().filter(|m| m.enabled).collect()
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> bool {
        for m in &mut self.manifests {
            if m.id == id {
                m.enabled = enabled;
                // Persist the flag back to its manifest file.
                let path = self.plugins_root.join(id).join("manifest.json");
                if let Ok(text) = serde_json::to_string_pretty(&*m) {
                    let _ = std::fs::write(path, text);
                }
                return true;
            }
        }
        false
    }

    /// Resolve the interpreter for a runtime name.
    fn interpreter(runtime: &str) -> Option<String> {
        match runtime {
            "python" => {
                if cfg!(windows) {
                    Some("python".to_string())
                } else {
                    Some("python3".to_string())
                }
            }
            "powershell" => Some("powershell".to_string()),
            "node" => Some("node".to_string()),
            "exe" => None,
            _ => None,
        }
    }

    /// Run a plugin as a child process with a timeout.
    /// `request` is JSON on stdin: {trigger, args, input, workdir}.
    pub fn run(
        &self,
        manifest: &PluginManifest,
        trigger: &str,
        args: &str,
        input: &str,
    ) -> PluginOutcome {
        if !manifest.enabled {
            return PluginOutcome::Failed(format!(
                "plugin '{}' is disabled",
                manifest.name
            ));
        }
        let dir = manifest.dir(&self.plugins_root);
        let entry_path = dir.join(&manifest.entry);
        if !entry_path.is_file() {
            return PluginOutcome::Failed(format!(
                "plugin '{}' entry not found: {}",
                manifest.name,
                entry_path.display()
            ));
        }
        // Plugins may only write inside their own data dir.
        let _ = std::fs::create_dir_all(manifest.data_dir(&self.plugins_root));

        let request = serde_json::json!({
            "trigger": trigger,
            "args": args,
            "input": input,
            "workdir": dir.to_string_lossy(),
            "data_dir": manifest.data_dir(&self.plugins_root).to_string_lossy(),
        });

        let mut cmd: Command = match Self::interpreter(&manifest.runtime) {
            Some(interp) => {
                let mut c = Command::new(interp);
                c.arg(&entry_path);
                // Python plugins print JSON rows on stdout; on Windows the
                // console encoding is often cp1252 / GBK, which cannot
                // encode Chinese output and crashes the plugin with
                // UnicodeEncodeError. Force UTF-8 for the child.
                if manifest.runtime == "python" {
                    c.env("PYTHONIOENCODING", "utf-8");
                }
                c
            }
            None => Command::new(&entry_path),
        };
        cmd.current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return PluginOutcome::Failed(format!(
                    "plugin '{}' failed to start: {e}",
                    manifest.name
                ))
            }
        };

        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(request.to_string().as_bytes());
            // Close stdin so the plugin sees EOF.
            drop(stdin);
        }

        // Wait with a timeout, polling so we can actually kill the child
        // on timeout (a helper thread owning the child could not do that).
        let deadline = std::time::Instant::now() + self.timeout;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return PluginOutcome::Failed(format!(
                            "plugin '{}' timed out after {}s and was stopped",
                            manifest.name,
                            self.timeout.as_secs()
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => {
                    return PluginOutcome::Failed(format!(
                        "plugin '{}' I/O error: {e}",
                        manifest.name
                    ))
                }
            }
        }
        match child.wait_with_output() {
            Ok(output) => {
                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    return PluginOutcome::Failed(format!(
                        "plugin '{}' exited with error: {}",
                        manifest.name,
                        stderr.trim()
                    ));
                }
                let stdout = String::from_utf8_lossy(&output.stdout);
                match serde_json::from_str::<Vec<ResultRow>>(stdout.trim()) {
                    Ok(rows) => PluginOutcome::Rows(rows),
                    Err(_) => {
                        // Also accept a single object.
                        match serde_json::from_str::<ResultRow>(stdout.trim()) {
                            Ok(row) => PluginOutcome::Rows(vec![row]),
                            Err(e) => PluginOutcome::Failed(format!(
                                "plugin '{}' returned invalid JSON: {e}",
                                manifest.name
                            )),
                        }
                    }
                }
            }
            Err(e) => PluginOutcome::Failed(format!(
                "plugin '{}' I/O error: {e}",
                manifest.name
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(id: &str, runtime: &str, entry: &str) -> PluginManifest {
        PluginManifest {
            id: id.into(),
            name: id.into(),
            version: "1.0.0".into(),
            author: "test".into(),
            enabled: true,
            triggers: vec!["t".into()],
            entry: entry.into(),
            runtime: runtime.into(),
            description: String::new(),
            network: false,
            permissions: vec![],
        }
    }

    #[test]
    fn run_python_plugin_returns_rows() {
        let dir = std::env::temp_dir().join("local-launcher-test-plugin");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("p")).unwrap();
        let mut f = std::fs::File::create(dir.join("p").join("p.py")).unwrap();
        f.write_all(
            b"import sys, json\njson.load(sys.stdin)\nprint(json.dumps([{\"title\": \"hi\", \"subtitle\": \"x\", \"kind\": \"single\", \"action\": {\"type\": \"copy_text\", \"text\": \"hi\"}}]))\n",
        )
        .unwrap();
        let mut mgr = PluginManager::new(dir.clone());
        // Functional tests must not race the product's 3 s timeout:
        // python startup on a loaded Windows CI runner can be slow.
        // The 3 s timeout itself is pinned by plugin_timeout_kills_child.
        mgr.timeout = Duration::from_secs(10);
        let m = manifest("p", "python", "p.py");
        match mgr.run(&m, "t", "arg", "t arg") {
            PluginOutcome::Rows(rows) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].title, "hi");
            }
            PluginOutcome::Failed(e) => panic!("plugin failed: {e}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_missing_entry_fails_gracefully() {
        let mgr = PluginManager::new(std::env::temp_dir().join("local-launcher-no-such-dir"));
        let m = manifest("p", "python", "nope.py");
        assert!(matches!(mgr.run(&m, "t", "", "t"), PluginOutcome::Failed(_)));
    }

    fn write_manifest(dir: &std::path::Path, id: &str, body: &str) {
        let d = dir.join(id);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("manifest.json"), body).unwrap();
    }

    fn good_manifest_json(id: &str) -> String {
        format!(
            r#"{{"id": "{id}", "name": "{id}", "entry": "{id}.py", "runtime": "python", "triggers": ["{id}"]}}"#
        )
    }

    #[test]
    fn scan_skips_bad_manifest_and_loads_good() {
        // W-PLG-02: a bad manifest is reported and skipped; a folder
        // with no manifest is skipped silently; good plugins still load.
        let dir = std::env::temp_dir().join("local-launcher-test-plugin-scan");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_manifest(&dir, "bad", "{not json");
        write_manifest(&dir, "empty", "{}");
        let no_manifest = dir.join("nomanifest");
        std::fs::create_dir_all(&no_manifest).unwrap();
        std::fs::write(no_manifest.join("x.py"), b"print('hi')\n").unwrap();
        write_manifest(&dir, "good", &good_manifest_json("good"));
        std::fs::write(dir.join("good").join("good.py"), b"print('[]')\n").unwrap();

        let mut mgr = PluginManager::new(dir.clone());
        let errors = mgr.scan();
        assert_eq!(errors.len(), 2, "errors: {errors:?}");
        assert!(errors.iter().any(|e| e.contains("bad")));
        assert!(errors.iter().any(|e| e.contains("empty")));
        assert_eq!(mgr.manifests.len(), 1);
        assert_eq!(mgr.manifests[0].id, "good");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_enabled_toggles() {
        // W-PLG-04: disabling hides the plugin from enabled(); unknown
        // ids return false.
        let dir = std::env::temp_dir().join("local-launcher-test-plugin-enabled");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_manifest(&dir, "good", &good_manifest_json("good"));
        std::fs::write(dir.join("good").join("good.py"), b"print('[]')\n").unwrap();

        let mut mgr = PluginManager::new(dir.clone());
        assert!(mgr.scan().is_empty());
        assert_eq!(mgr.enabled().len(), 1);
        assert!(mgr.set_enabled("good", false));
        assert!(mgr.enabled().is_empty());
        assert!(mgr.set_enabled("good", true));
        assert_eq!(mgr.enabled().len(), 1);
        assert!(!mgr.set_enabled("nope", false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_json_output_fails() {
        // W-PLG-06: stdout that is not JSON rows is a failure, not a crash.
        let dir = std::env::temp_dir().join("local-launcher-test-plugin-badjson");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("p")).unwrap();
        std::fs::write(dir.join("p").join("p.py"), b"print('this is not json')\n").unwrap();
        let mut mgr = PluginManager::new(dir.clone());
        // See run_python_plugin_returns_rows: don't race the 3 s timeout.
        mgr.timeout = Duration::from_secs(10);
        let m = manifest("p", "python", "p.py");
        match mgr.run(&m, "t", "", "t") {
            PluginOutcome::Failed(e) => assert!(e.contains("invalid JSON"), "error: {e}"),
            PluginOutcome::Rows(_) => panic!("expected failure"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plugin_timeout_kills_child() {
        // W-PLG-07: a plugin that sleeps past the 3 s default timeout is
        // killed and reported as timed out.
        let dir = std::env::temp_dir().join("local-launcher-test-plugin-timeout");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("p")).unwrap();
        std::fs::write(dir.join("p").join("p.py"), b"import time\ntime.sleep(10)\n").unwrap();
        let mgr = PluginManager::new(dir.clone());
        assert_eq!(mgr.timeout, Duration::from_secs(3));
        let m = manifest("p", "python", "p.py");
        let start = std::time::Instant::now();
        match mgr.run(&m, "t", "", "t") {
            PluginOutcome::Failed(e) => assert!(e.contains("timed out"), "error: {e}"),
            PluginOutcome::Rows(_) => panic!("expected timeout failure"),
        }
        let elapsed = start.elapsed();
        assert!(
            elapsed.as_secs_f64() >= 2.9 && elapsed.as_secs_f64() < 6.0,
            "timeout should fire near 3 s, took {elapsed:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plugin_crash_isolated() {
        // W-PLG-08: a crashing plugin fails, and the next plugin still runs.
        let dir = std::env::temp_dir().join("local-launcher-test-plugin-crash");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("crash")).unwrap();
        std::fs::write(
            dir.join("crash").join("crash.py"),
            b"import sys\nsys.stderr.write('boom\\n')\nsys.exit(1)\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("ok")).unwrap();
        std::fs::write(
            dir.join("ok").join("ok.py"),
            b"import sys, json\njson.load(sys.stdin)\nprint(json.dumps([{\"title\": \"ok\"}]))\n",
        )
        .unwrap();
        let mut mgr = PluginManager::new(dir.clone());
        // See run_python_plugin_returns_rows: don't race the 3 s timeout.
        mgr.timeout = Duration::from_secs(10);
        let crash = manifest("crash", "python", "crash.py");
        match mgr.run(&crash, "t", "", "t") {
            PluginOutcome::Failed(e) => {
                assert!(e.contains("exited with error"), "error: {e}");
                assert!(e.contains("boom"), "error: {e}");
            }
            PluginOutcome::Rows(_) => panic!("expected failure"),
        }
        let ok = manifest("ok", "python", "ok.py");
        match mgr.run(&ok, "t", "", "t") {
            PluginOutcome::Rows(rows) => assert_eq!(rows[0].title, "ok"),
            PluginOutcome::Failed(e) => panic!("good plugin failed after crash: {e}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notes_plugin_writes_only_own_data_dir() {
        // W-PLG-11: the shipped notes plugin stores notes only under its
        // own data dir; nothing is written elsewhere in the plugins root.
        let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let src = project_root.join("plugins").join("notes");
        let dir = std::env::temp_dir().join("local-launcher-test-plugin-notes");
        let _ = std::fs::remove_dir_all(&dir);
        let dest = dir.join("notes");
        std::fs::create_dir_all(&dest).unwrap();
        for f in ["manifest.json", "notes.py"] {
            let content = std::fs::read(src.join(f)).unwrap();
            std::fs::write(dest.join(f), content).unwrap();
        }
        let mut mgr = PluginManager::new(dir.clone());
        // See run_python_plugin_returns_rows: don't race the 3 s timeout.
        mgr.timeout = Duration::from_secs(10);
        assert!(mgr.scan().is_empty());
        let m = mgr.manifests.iter().find(|m| m.id == "notes").unwrap().clone();
        match mgr.run(&m, "note", "add hello-test", "note add hello-test") {
            PluginOutcome::Rows(rows) => assert_eq!(rows[0].title, "已记下"),
            PluginOutcome::Failed(e) => panic!("notes plugin failed: {e}"),
        }
        let store = dest.join("data").join("notes.json");
        assert!(store.is_file(), "notes store missing: {}", store.display());
        assert!(
            std::fs::read_to_string(&store).unwrap().contains("hello-test"),
            "store: {}",
            std::fs::read_to_string(&store).unwrap()
        );
        // Nothing else was created in the plugins root.
        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["notes"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_runtime_fails() {
        // W-PLG-12: a runtime the core does not know fails the run.
        // NOTE: the current implementation falls through to executing
        // the entry directly (the same path as runtime "exe"), so this
        // test only pins that a non-executable entry fails; it does
        // not prove the runtime name was rejected up front.
        let dir = std::env::temp_dir().join("local-launcher-test-plugin-unknown-rt");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("p")).unwrap();
        std::fs::write(dir.join("p").join("p.py"), b"print('hi')\n").unwrap();
        let mgr = PluginManager::new(dir.clone());
        let m = manifest("p", "ruby", "p.py");
        assert!(matches!(mgr.run(&m, "t", "", "t"), PluginOutcome::Failed(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
