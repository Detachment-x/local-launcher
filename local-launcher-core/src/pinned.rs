//! Quick-launch pins (spec §5.2): the `ff` grid shows the user's own
//! pinned apps/files/folders. Data lives in `data/pinned.json` (new
//! JSON format, never the original program's). Reading a pin only
//! stores its path — file contents are never read.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedItem {
    pub name: String,
    pub path: String,
}

/// Load pinned items, or the empty list when the file is missing or
/// unreadable. Corrupt files fall back to empty (a pin list can never
/// break the launcher; the user can re-add pins in the grid).
pub fn load_pinned(path: &Path) -> Vec<PinnedItem> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => vec![],
    }
}

/// Save pinned items (parent directory is created when missing).
pub fn save_pinned(path: &Path, items: &[PinnedItem]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = serde_json::to_string_pretty(items).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_roundtrip_and_defaults() {
        let dir = std::env::temp_dir().join("local-launcher-pinned-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("pinned.json");
        assert!(load_pinned(&file).is_empty());
        let items = vec![PinnedItem {
            name: "记事本".into(),
            path: r"C:\Windows\System32\notepad.exe".into(),
        }];
        save_pinned(&file, &items).unwrap();
        assert_eq!(load_pinned(&file).len(), 1);
        // Corrupt file degrades to empty, never panics.
        std::fs::write(&file, "{oops").unwrap();
        assert!(load_pinned(&file).is_empty());
    }
}
