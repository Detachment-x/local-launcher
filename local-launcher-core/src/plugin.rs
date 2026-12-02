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
        let mgr = PluginManager::new(dir.clone());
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
}
