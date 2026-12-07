//! Local search backends (spec §5).
//!
//! Priority (all local-only, no HTTP/ETP servers, no bundled Everything):
//! 1. Everything via local IPC (window messages, spec §5.2 option ②):
//!    `EVERYTHING_IPC_QUERY2W` to the running Everything instance.
//!    This is the primary path on Windows.
//! 2. Everything via the user's own `es.exe` command-line tool.
//! 3. Self-built index: a plain directory walk over configured roots
//!    (only when the user explicitly enables the fallback in settings).
//!
//! Everything IPC is implemented here with raw Win32 FFI (no extra
//! crate, no SDK DLL) following Everything's public IPC documentation
//! (`everything_ipc.h`): QUERY2 is 7 DWORDs (packed) + the UTF-16
//! search string; the reply is LIST2 (5 DWORDs) + items, with item
//! data laid out in request-flag bit order.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

/// One local file/folder hit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileHit {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub is_dir: bool,
}

#[derive(Debug, Clone)]
pub enum SearchError {
    BackendUnavailable(String),
    QueryFailed(String),
}

impl std::fmt::Display for SearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SearchError::BackendUnavailable(m) => write!(f, "backend unavailable: {m}"),
            SearchError::QueryFailed(m) => write!(f, "query failed: {m}"),
        }
    }
}

/// What the search UI should show about backend health.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BackendStatus {
    Ready { backend: String },
    /// No backend available: show this guidance row, not an error popup.
    Degraded { message: String },
}

/// Everything IPC wire format (QUERY2W / LIST2), platform-independent
/// so the encoding and reply parsing are unit-testable on any OS.
/// The Windows transport itself lives in `EverythingIpcBackend`.
pub mod everything_ipc {
    use super::FileHit;

    /// dwData for a QUERY2W (unicode) WM_COPYDATA message.
    pub const IPC_COPYDATA_QUERY2W: u32 = 18;
    /// Window class of Everything's taskbar-notification (IPC) window.
    pub const EVERYTHING_IPC_WNDCLASS: &str = "EVERYTHING_TASKBAR_NOTIFICATION";
    /// Fallback class: an Everything search window.
    pub const EVERYTHING_SEARCH_WNDCLASS: &str = "EVERYTHING";

    // Request flags (QUERY2, bit order = item-data layout order).
    pub const REQ_NAME: u32 = 0x0000_0001;
    pub const REQ_PATH: u32 = 0x0000_0002;
    pub const REQ_FULL_PATH_AND_NAME: u32 = 0x0000_0004;
    pub const REQ_EXTENSION: u32 = 0x0000_0008;
    pub const REQ_SIZE: u32 = 0x0000_0010;
    pub const REQ_DATE_CREATED: u32 = 0x0000_0020;
    pub const REQ_DATE_MODIFIED: u32 = 0x0000_0040;
    pub const REQ_DATE_ACCESSED: u32 = 0x0000_0080;
    pub const REQ_ATTRIBUTES: u32 = 0x0000_0100;
    pub const REQ_FILE_LIST_FILE_NAME: u32 = 0x0000_0200;
    pub const REQ_RUN_COUNT: u32 = 0x0000_0400;
    pub const REQ_DATE_RUN: u32 = 0x0000_0800;
    pub const REQ_DATE_RECENTLY_CHANGED: u32 = 0x0000_1000;
    pub const REQ_HIGHLIGHTED_NAME: u32 = 0x0000_2000;
    pub const REQ_HIGHLIGHTED_PATH: u32 = 0x0000_4000;
    pub const REQ_HIGHLIGHTED_FULL_PATH_AND_NAME: u32 = 0x0000_8000;

    /// Request flags this client asks for: name, path, size.
    pub const OUR_REQUEST_FLAGS: u32 = REQ_NAME | REQ_PATH | REQ_SIZE;

    pub const ITEM_FOLDER: u32 = 0x0000_0001;
    pub const ITEM_DRIVE: u32 = 0x0000_0002;

    /// QUERY2 struct: 7 DWORDs, `#pragma pack(1)`, followed by the
    /// UTF-16 search string (with terminating NUL).
    #[repr(C, packed(1))]
    #[derive(Debug, Clone, Copy)]
    pub struct IpcQuery2 {
        pub reply_hwnd: u32,
        pub reply_copydata_message: u32,
        pub search_flags: u32,
        pub offset: u32,
        pub max_results: u32,
        pub request_flags: u32,
        pub sort_type: u32,
    }

    /// Build the WM_COPYDATA payload for a QUERY2W query.
    /// `reply_hwnd` is our reply window; `reply_copydata_message` is 0,
    /// so the reply arrives as WM_COPYDATA with dwData == 0.
    pub fn build_query2_bytes(reply_hwnd: u32, query: &str, max_results: u32, match_case: bool) -> Vec<u8> {
        let mut buf = Vec::with_capacity(28 + query.len() * 2 + 2);
        for v in [
            reply_hwnd,
            0u32, // reply_copydata_message
            if match_case { 1u32 } else { 0u32 }, // search_flags: 0x1 = MATCHCASE
            0u32, // offset
            max_results,
            OUR_REQUEST_FLAGS,
            // sort_type 1 = NAME_ASCENDING: files and folders with the
            // same name sort adjacently, so an executable (Notepad.exe)
            // is fetched alongside the folders that share its name
            // instead of being buried behind every folder in the
            // database's default (creation) order.
            1u32,
        ] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        let mut units: Vec<u16> = query.encode_utf16().collect();
        units.push(0);
        for u in units {
            buf.extend_from_slice(&u.to_le_bytes());
        }
        buf
    }

    fn read_u32(data: &[u8], off: usize) -> Result<u32, String> {
        data.get(off..off + 4)
            .ok_or_else(|| "truncated IPC reply".to_string())
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(data: &[u8], off: usize) -> Result<u64, String> {
        data.get(off..off + 8)
            .ok_or_else(|| "truncated IPC reply".to_string())
            .map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    /// Read one IPC string at `*cursor`, advancing past it.
    /// Everything stores LIST2 strings length-prefixed; the length may
    /// count UTF-16 units or bytes, and may or may not include the
    /// terminating NUL (when excluded, the NUL follows as a separate
    /// 2-byte terminator). Both are accepted: the character-count form
    /// is tried first (this Everything build counts characters), then
    /// the byte-count form, then plain NUL-terminated UTF-16. A form
    /// is only accepted when the span holds no interior NUL, which
    /// rejects a misread length.
    fn read_ipc_string(data: &[u8], cursor: &mut usize) -> Result<String, String> {
        if *cursor + 2 > data.len() {
            return Err("truncated IPC string".to_string());
        }
        // Helper: decode a span of UTF-16 units, stripping a trailing
        // NUL when present, and report whether the NUL was included.
        // Returns None when the span holds an interior NUL.
        fn decode_span(span: &[u8]) -> Option<(String, bool)> {
            let mut units: Vec<u16> = span
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let had_nul = units.last() == Some(&0);
            if had_nul {
                units.pop();
            }
            if units.contains(&0) {
                return None;
            }
            Some((String::from_utf16_lossy(&units), had_nul))
        }
        if *cursor + 4 <= data.len() {
            let n = read_u32(data, *cursor)? as usize;
            // Character-count form first.
            if n >= 1 && n <= 16384 && *cursor + 4 + n * 2 <= data.len() {
                let span = &data[*cursor + 4..*cursor + 4 + n * 2];
                if let Some((text, had_nul)) = decode_span(span) {
                    *cursor += 4 + n * 2;
                    if !had_nul
                        && *cursor + 2 <= data.len()
                        && data[*cursor] == 0
                        && data[*cursor + 1] == 0
                    {
                        *cursor += 2;
                    }
                    return Ok(text);
                }
            }
            // Byte-count form.
            if n >= 2 && n % 2 == 0 && n <= 32768 && *cursor + 4 + n <= data.len() {
                let span = &data[*cursor + 4..*cursor + 4 + n];
                if let Some((text, had_nul)) = decode_span(span) {
                    *cursor += 4 + n;
                    if !had_nul
                        && *cursor + 2 <= data.len()
                        && data[*cursor] == 0
                        && data[*cursor + 1] == 0
                    {
                        *cursor += 2;
                    }
                    return Ok(text);
                }
            }
        }
        // NUL-terminated fallback.
        let mut units = Vec::new();
        let mut off = *cursor;
        loop {
            if off + 2 > data.len() {
                return Err("unterminated IPC string".to_string());
            }
            let u = u16::from_le_bytes([data[off], data[off + 1]]);
            off += 2;
            if u == 0 {
                break;
            }
            units.push(u);
        }
        *cursor = off;
        Ok(String::from_utf16_lossy(&units))
    }

    /// Parse a LIST2 reply buffer into file hits.
    /// Layout: 5 DWORDs (totitems, numitems, offset, request_flags,
    /// sort_type), then numitems × {flags, data_offset} (8 bytes each),
    /// then packed item data in request-flag bit order.
    pub fn parse_list2(data: &[u8]) -> Result<Vec<FileHit>, String> {
        if data.len() < 20 {
            return Err("IPC reply too short".to_string());
        }
        let numitems = read_u32(data, 4)? as usize;
        let request_flags = read_u32(data, 12)?;
        if numitems > 1_000_000 {
            return Err("IPC reply claims too many items".to_string());
        }
        let mut hits = Vec::new();
        for i in 0..numitems {
            let item_off = 20 + i * 8;
            if item_off + 8 > data.len() {
                return Err("truncated IPC item list".to_string());
            }
            let flags = read_u32(data, item_off)?;
            let data_offset = read_u32(data, item_off + 4)? as usize;
            let mut cursor = data_offset;
            let mut name = String::new();
            let mut path = String::new();
            let mut size: u64 = 0;
            // Walk the requested fields in bit order.
            for bit in 0..16u32 {
                let flag = 1u32 << bit;
                if request_flags & flag == 0 {
                    continue;
                }
                match flag {
                    REQ_NAME | REQ_PATH | REQ_FULL_PATH_AND_NAME | REQ_EXTENSION
                    | REQ_FILE_LIST_FILE_NAME | REQ_HIGHLIGHTED_NAME
                    | REQ_HIGHLIGHTED_PATH | REQ_HIGHLIGHTED_FULL_PATH_AND_NAME => {
                        let s = read_ipc_string(data, &mut cursor)?;
                        match flag {
                            REQ_NAME => name = s,
                            REQ_PATH => path = s,
                            REQ_FULL_PATH_AND_NAME => {
                                // Full path includes the name; split it.
                                if let Some(pos) = s.rfind('\\') {
                                    path = s[..pos].to_string();
                                    name = s[pos + 1..].to_string();
                                } else {
                                    name = s;
                                }
                            }
                            _ => {}
                        }
                    }
                    REQ_SIZE => {
                        size = read_u64(data, cursor)?;
                        cursor += 8;
                    }
                    REQ_DATE_CREATED | REQ_DATE_MODIFIED | REQ_DATE_ACCESSED
                    | REQ_DATE_RUN | REQ_DATE_RECENTLY_CHANGED => {
                        cursor += 8; // FILETIME, not needed for a hit
                    }
                    REQ_ATTRIBUTES | REQ_RUN_COUNT => {
                        cursor += 4;
                    }
                    _ => {}
                }
            }
            if name.is_empty() && path.is_empty() {
                continue;
            }
            let is_dir = flags & ITEM_FOLDER != 0;
            let full_path = if path.is_empty() {
                name.clone()
            } else if path.ends_with('\\') {
                format!("{path}{name}")
            } else {
                format!("{path}\\{name}")
            };
            hits.push(FileHit {
                name,
                path: full_path,
                size,
                is_dir,
            });
        }
        Ok(hits)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn push_str_len_prefixed(buf: &mut Vec<u8>, s: &str) {
            let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
            let byte_len = (units.len() * 2) as u32;
            buf.extend_from_slice(&byte_len.to_le_bytes());
            for u in units {
                buf.extend_from_slice(&u.to_le_bytes());
            }
        }

        fn make_list2() -> Vec<u8> {
            // One folder item: name "Docs", path "C:\\Users\\xu", size 0.
            // Item data starts after header (20) + 1 item entry (8) = 28.
            let mut buf = Vec::new();
            for v in [1u32, 1, 0, OUR_REQUEST_FLAGS, 0] {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            for v in [ITEM_FOLDER, 28u32] {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            push_str_len_prefixed(&mut buf, "Docs");
            push_str_len_prefixed(&mut buf, "C:\\Users\\xu");
            buf.extend_from_slice(&0u64.to_le_bytes());
            buf
        }

        #[test]
        fn query2_bytes_layout() {
            let b = build_query2_bytes(0x1234, "ab", 30, false);
            let bc = build_query2_bytes(0x1234, "ab", 30, true);
            assert_eq!(b.len(), 28 + 3 * 2);
            assert_eq!(u32::from_le_bytes(b[0..4].try_into().unwrap()), 0x1234);
            assert_eq!(u32::from_le_bytes(b[16..20].try_into().unwrap()), 30);
            assert_eq!(
                u32::from_le_bytes(b[20..24].try_into().unwrap()),
                OUR_REQUEST_FLAGS
            );
            assert_eq!(u16::from_le_bytes(b[28..30].try_into().unwrap()), b'a' as u16);
            assert_eq!(u32::from_le_bytes(b[8..12].try_into().unwrap()), 0);
            assert_eq!(u32::from_le_bytes(bc[8..12].try_into().unwrap()), 1);
        }

        #[test]
        fn parse_list2_length_prefixed() {
            let hits = parse_list2(&make_list2()).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].name, "Docs");
            assert_eq!(hits[0].path, "C:\\Users\\xu\\Docs");
            assert!(hits[0].is_dir);
        }

        #[test]
        fn parse_list2_char_count_length() {
            // The Everything build on the user's machine stores LIST2
            // strings as a DWORD CHARACTER count (excluding the NUL),
            // then the UTF-16 units, then a separate 2-byte NUL
            // terminator. A byte-count read of the same length would
            // truncate the name and misalign every field after it.
            let mut buf = Vec::new();
            for v in [1u32, 1, 0, OUR_REQUEST_FLAGS, 1] {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            for v in [0u32, 28u32] {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            for s in ["notepad.exe", "C:\\Windows"] {
                let units: Vec<u16> = s.encode_utf16().collect();
                buf.extend_from_slice(&(units.len() as u32).to_le_bytes());
                for u in units {
                    buf.extend_from_slice(&u.to_le_bytes());
                }
                buf.extend_from_slice(&0u16.to_le_bytes());
            }
            buf.extend_from_slice(&0xffffffffffffffffu64.to_le_bytes());
            let hits = parse_list2(&buf).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].name, "notepad.exe");
            assert_eq!(hits[0].path, "C:\\Windows\\notepad.exe");
            assert_eq!(hits[0].size, 0xffffffffffffffff);
            assert!(!hits[0].is_dir);
        }

        #[test]
        fn parse_list2_nul_terminated() {
            // Same item, but strings stored without a length prefix.
            let mut buf = Vec::new();
            for v in [1u32, 1, 0, OUR_REQUEST_FLAGS, 0] {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            for v in [0u32, 28u32] {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            for s in ["note.txt", "D:\\work"] {
                for u in s.encode_utf16().chain(std::iter::once(0)) {
                    buf.extend_from_slice(&u.to_le_bytes());
                }
            }
            buf.extend_from_slice(&1234u64.to_le_bytes());
            let hits = parse_list2(&buf).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].name, "note.txt");
            assert_eq!(hits[0].path, "D:\\work\\note.txt");
            assert_eq!(hits[0].size, 1234);
            assert!(!hits[0].is_dir);
        }

        #[test]
        fn parse_list2_rejects_garbage() {
            assert!(parse_list2(&[0u8; 10]).is_err());
            assert!(parse_list2(&[0u8; 20]).unwrap().is_empty());
        }

        #[test]
        fn parse_list2_empty_header_is_ok() {
            // W-SRCH-05: a valid header claiming zero items is an empty
            // result, not an error. (A zero-length buffer is still an
            // error: it has no header at all.)
            assert!(parse_list2(&[0u8; 20]).unwrap().is_empty());
            assert!(parse_list2(&[]).is_err());
            assert!(parse_list2(&[0u8; 19]).is_err());
        }
    }
}

/// A local search backend.
pub trait SearchBackend: Send + Sync {
    fn name(&self) -> &'static str;
    /// Cheap availability check (does not run a query).
    fn available(&self) -> bool;
    fn query(&self, query: &str, max: usize) -> Result<Vec<FileHit>, SearchError>;
}

/// Excluded directory prefixes (spec §2.4), case-insensitive.
/// The four rows come straight from the settings table; the fourth row
/// is the old user name kept verbatim, so it only filters that exact
/// path (spec §8.6).
pub fn excluded_dir_prefixes() -> Vec<String> {
    crate::config::default_dir_filter()
}

/// Parse the shipped suffix-filter string into its entries.
pub fn default_suffix_list() -> Vec<String> {
    crate::config::default_suffix_filter()
        .split('|')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn normalize_path_for_prefix(path: &str) -> String {
    path.to_lowercase().replace('/', "\\")
}

/// True if `path` is inside (or is) one of the excluded directories.
/// Only files sitting directly in `C:\Windows\System32` or
/// `C:\Windows\SysWOW64` are exempt: they are the real system
/// applications (notepad.exe, calc.exe, ...). Anything deeper under
/// `C:\Windows` — WinSxS, CatRoot, ... — stays excluded.
pub fn is_excluded_path(path: &str) -> bool {
    is_excluded_path_with(path, &excluded_dir_prefixes())
}

pub fn is_excluded_path_with(path: &str, dirs: &[String]) -> bool {
    let lower = normalize_path_for_prefix(path);
    for dir in ["c:\\windows\\system32", "c:\\windows\\syswow64"] {
        if lower == dir {
            return false;
        }
        if let Some(rest) = lower.strip_prefix(&format!("{dir}\\")) {
            if !rest.contains('\\') {
                return false;
            }
        }
    }
    dirs.iter().any(|prefix| {
        let p = prefix.trim().trim_end_matches('\\').to_lowercase();
        lower == p || lower.starts_with(&format!("{p}\\"))
    })
}

/// True if the file name has an excluded suffix (spec §2.4, case-insensitive):
/// .lnk / .sdf / .tlg / .tlg.1 / .tlg.2 / .tlg.3 / .dll, or any
/// extension starting with .tlg (e.g. .tlg.1, .tlg.bak).
pub fn is_excluded_suffix(name: &str) -> bool {
    is_excluded_suffix_with(name, &default_suffix_list())
}

pub fn is_excluded_suffix_with(name: &str, suffixes: &[String]) -> bool {
    let lower = name.to_lowercase();
    suffixes.iter().any(|raw| {
        let s = raw.trim().to_lowercase();
        if s.is_empty() {
            return false;
        }
        if let Some(ext) = s.strip_prefix("*.") {
            if ext == "tlg" {
                // The spec ships *.tlg plus its numbered variants; keep
                // the whole .tlg* family excluded (e.g. .tlg.bak).
                return lower.contains(".tlg");
            }
            lower.ends_with(ext)
        } else {
            lower.ends_with(&s)
        }
    })
}

/// Sort tier: 0 = executable, 1 = other file, 2 = directory.
/// Files outrank directories: a launcher's job is to launch an
/// application, and a folder that happens to share the app's name
/// (e.g. a JDK demo folder called "Notepad") must not outrank the
/// application file itself (e.g. the Store app's extensionless
/// "Notepad" binary).
fn hit_tier(h: &FileHit) -> u8 {
    if !h.is_dir {
        let lower = h.name.to_lowercase();
        if let Some(ext) = lower.rsplit_once('.').map(|(_, e)| e) {
            if matches!(ext, "exe" | "msi" | "bat" | "cmd" | "com") {
                return 0;
            }
        }
        // Also accept a trailing extension on the full path.
        let _ = lower;
        return 1;
    }
    2
}

fn sort_hits(hits: &mut Vec<FileHit>) {
    hits.sort_by(|a, b| {
        hit_tier(a)
            .cmp(&hit_tier(b))
            .then_with(|| a.name.len().cmp(&b.name.len()))
            .then_with(|| a.path.len().cmp(&b.path.len()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
    });
}

/// True when the results already lead with an executable whose file
/// stem (name without extension) exactly matches `query`
/// (case-insensitive). Used to decide whether the "<query>.exe"
/// boost query is needed.
fn has_exact_exe_match(hits: &[FileHit], query: &str) -> bool {
    let want = query.trim().to_lowercase();
    hits.first().map_or(false, |h| {
        if hit_tier(h) != 0 {
            return false;
        }
        let stem = h
            .name
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(&h.name)
            .to_lowercase();
        stem == want
    })
}

/// Unified post-filter + sort + truncate, applied by
/// `SearchService::query` to every backend's results.
pub fn filter_sort_truncate(hits: Vec<FileHit>, max: usize) -> Vec<FileHit> {
    filter_sort_truncate_with(hits, max, &default_suffix_list(), &excluded_dir_prefixes())
}

pub fn filter_sort_truncate_with(
    mut hits: Vec<FileHit>,
    max: usize,
    suffixes: &[String],
    dirs: &[String],
) -> Vec<FileHit> {
    hits.retain(|h| !is_excluded_suffix_with(&h.name, suffixes) && !is_excluded_path_with(&h.path, dirs));
    sort_hits(&mut hits);
    hits.truncate(max);
    hits
}

/// Everything via local IPC (window messages) to the user's own
/// running Everything instance. No DLL, no network, no HTTP/ETP.
#[derive(Debug, Clone, Copy)]
pub struct EverythingIpcBackend {
    /// How long to wait for Everything's reply.
    pub timeout: std::time::Duration,
    /// Case-sensitive matching (Everything search flag 0x1).
    pub match_case: bool,
}

impl Default for EverythingIpcBackend {
    fn default() -> Self {
        EverythingIpcBackend {
            timeout: std::time::Duration::from_secs(5),
            match_case: false,
        }
    }
}

impl EverythingIpcBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Cheap check: is Everything's IPC window present?
    /// (No query is sent.) On non-Windows, always false.
    pub fn detect() -> bool {
        #[cfg(windows)]
        {
            win32_ipc::everything_window_present()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

#[cfg(windows)]
mod win32_ipc {
    //! Raw Win32 FFI for the Everything IPC transport.
    //! Only compiled on Windows; the wire format lives in
    //! `everything_ipc` and is tested on any platform.
    use super::everything_ipc;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    pub const WM_COPYDATA: u32 = 0x004A;
    const PM_REMOVE: u32 = 0x0001;
    const HWND_MESSAGE: isize = -3;
    const MSGFLT_ALLOW: u32 = 1;

    type HWND = isize;
    type HINSTANCE = isize;

    #[repr(C)]
    struct CopyDataStruct {
        dw_data: usize,
        cb_data: u32,
        lp_data: *const u8,
    }

    #[repr(C)]
    struct Msg {
        hwnd: HWND,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt_x: i32,
        pt_y: i32,
        l_private: u32,
    }

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        wnd_proc: usize,
        cls_extra: i32,
        wnd_extra: i32,
        instance: HINSTANCE,
        icon: isize,
        cursor: isize,
        background: isize,
        menu_name: *const u16,
        class_name: *const u16,
        icon_sm: isize,
    }

    #[repr(C)]
    struct ChangeFilterStruct {
        cb_size: u32,
        ext_status: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> HWND;
        fn RegisterClassExW(cls: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: HWND,
            menu: isize,
            instance: HINSTANCE,
            param: *const core::ffi::c_void,
        ) -> HWND;
        fn DestroyWindow(hwnd: HWND) -> i32;
        fn DefWindowProcW(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn SendMessageW(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn PeekMessageW(msg: *mut Msg, hwnd: HWND, min: u32, max: u32, remove: u32) -> i32;
        fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
        fn ChangeWindowMessageFilterEx(
            hwnd: HWND,
            msg: u32,
            action: u32,
            filter: *mut ChangeFilterStruct,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Bytes of the most recent IPC reply, copied inside the window
    /// procedure (the COPYDATA buffer is only valid during handling).
    static REPLY: OnceLock<Mutex<Option<Vec<u8>>>> = OnceLock::new();

    unsafe extern "system" fn reply_wnd_proc(
        hwnd: HWND,
        msg: u32,
        _wparam: usize,
        lparam: isize,
    ) -> isize {
        if msg == WM_COPYDATA {
            let cds = &*(lparam as *const CopyDataStruct);
            if cds.dw_data == 0 {
                let bytes =
                    std::slice::from_raw_parts(cds.lp_data, cds.cb_data as usize).to_vec();
                if let Some(m) = REPLY.get() {
                    *m.lock().unwrap() = Some(bytes);
                }
            }
            return 1;
        }
        DefWindowProcW(hwnd, msg, _wparam, lparam)
    }

    /// Run one IPC query on this thread: create a message-only reply
    /// window, send QUERY2W, pump messages until the reply arrives or
    /// the deadline passes. Must be called from a dedicated thread (the
    /// caller spawns one per query).
    pub fn everything_window_present() -> bool {
        unsafe {
            let c1 = wide(everything_ipc::EVERYTHING_IPC_WNDCLASS);
            if FindWindowW(c1.as_ptr(), std::ptr::null()) != 0 {
                return true;
            }
            let c2 = wide(everything_ipc::EVERYTHING_SEARCH_WNDCLASS);
            FindWindowW(c2.as_ptr(), std::ptr::null()) != 0
        }
    }

    pub fn run_ipc_query(query: &str, max_results: u32, timeout: Duration, match_case: bool) -> Result<Vec<u8>, String> {
        let _ = REPLY.get_or_init(|| Mutex::new(None));
        if let Some(m) = REPLY.get() {
            *m.lock().unwrap() = None;
        }
        let class_name = wide("LocalLauncherEverythingReply");
        let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
        let cls = WndClassExW {
            cb_size: std::mem::size_of::<WndClassExW>() as u32,
            style: 0,
            wnd_proc: reply_wnd_proc as *const () as usize,
            cls_extra: 0,
            wnd_extra: 0,
            instance,
            icon: 0,
            cursor: 0,
            background: 0,
            menu_name: std::ptr::null(),
            class_name: class_name.as_ptr(),
            icon_sm: 0,
        };
        unsafe {
            // Ignore failure: the class may already be registered.
            RegisterClassExW(&cls);
            let reply_hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                0,
                instance,
                std::ptr::null(),
            );
            if reply_hwnd == 0 {
                return Err("无法创建 Everything IPC 回复窗口".to_string());
            }
            // Let WM_COPYDATA through UIPI if Everything runs elevated.
            let mut filter = ChangeFilterStruct {
                cb_size: std::mem::size_of::<ChangeFilterStruct>() as u32,
                ext_status: 0,
            };
            let _ = ChangeWindowMessageFilterEx(
                reply_hwnd,
                WM_COPYDATA,
                MSGFLT_ALLOW,
                &mut filter,
            );

            let everything_hwnd = {
                let c1 = wide(everything_ipc::EVERYTHING_IPC_WNDCLASS);
                let h = FindWindowW(c1.as_ptr(), std::ptr::null());
                if h != 0 {
                    h
                } else {
                    let c2 = wide(everything_ipc::EVERYTHING_SEARCH_WNDCLASS);
                    FindWindowW(c2.as_ptr(), std::ptr::null())
                }
            };
            if everything_hwnd == 0 {
                let _ = DestroyWindow(reply_hwnd);
                return Err("未检测到正在运行的 Everything".to_string());
            }

            let payload = everything_ipc::build_query2_bytes(
                reply_hwnd as u32,
                query,
                max_results,
                match_case,
            );
            let cds = CopyDataStruct {
                dw_data: everything_ipc::IPC_COPYDATA_QUERY2W as usize,
                cb_data: payload.len() as u32,
                lp_data: payload.as_ptr(),
            };
            // Synchronous: Everything's WM_COPYDATA reply is dispatched
            // to our window procedure while this call is in flight.
            let _accepted = SendMessageW(
                everything_hwnd,
                WM_COPYDATA,
                reply_hwnd as usize,
                &cds as *const CopyDataStruct as isize,
            );
            // Pump for up to `timeout` in case the reply was posted
            // asynchronously (normally it already arrived during the
            // SendMessage call above).
            let deadline = Instant::now() + timeout;
            let mut msg = Msg {
                hwnd: 0,
                message: 0,
                wparam: 0,
                lparam: 0,
                time: 0,
                pt_x: 0,
                pt_y: 0,
                l_private: 0,
            };
            loop {
                if let Some(m) = REPLY.get() {
                    if m.lock().unwrap().is_some() {
                        break;
                    }
                }
                if Instant::now() >= deadline {
                    break;
                }
                let has = PeekMessageW(&mut msg, 0, 0, 0, PM_REMOVE);
                if has != 0 {
                    if msg.message == 0x0012 {
                        // WM_QUIT: stop pumping.
                        break;
                    }
                    // Dispatch so our reply window procedure runs.
                    DefWindowProcW(msg.hwnd, msg.message, msg.wparam, msg.lparam);
                } else {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let _ = DestroyWindow(reply_hwnd);
            match REPLY.get().and_then(|m| m.lock().unwrap().take()) {
                Some(bytes) => Ok(bytes),
                None => Err("Everything IPC 查询超时，未收到回复".to_string()),
            }
        }
    }
}

impl SearchBackend for EverythingIpcBackend {
    fn name(&self) -> &'static str {
        "everything-ipc"
    }

    fn available(&self) -> bool {
        EverythingIpcBackend::detect()
    }

    fn query(&self, query: &str, max: usize) -> Result<Vec<FileHit>, SearchError> {
        if query.trim().is_empty() {
            return Ok(vec![]);
        }
        #[cfg(windows)]
        {
            // Serialize IPC queries: there is a single reply window.
            static IPC_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> =
                std::sync::OnceLock::new();
            let _guard = IPC_LOCK
                .get_or_init(|| std::sync::Mutex::new(()))
                .lock()
                .unwrap();
            let q = query.to_string();
            let timeout = self.timeout;
            let match_case = self.match_case;
            let (tx, rx) = std::sync::mpsc::channel::<Result<Vec<u8>, String>>();
            std::thread::spawn(move || {
                let res = win32_ipc::run_ipc_query(&q, max as u32, timeout, match_case);
                let _ = tx.send(res);
            });
            match rx.recv_timeout(timeout + std::time::Duration::from_secs(2)) {
                Ok(Ok(bytes)) => {
                    everything_ipc::parse_list2(&bytes)
                        .map_err(|e| SearchError::QueryFailed(format!("解析 Everything 回复失败: {e}")))
                }
                Ok(Err(e)) => {
                    if e.contains("未检测到") {
                        Err(SearchError::BackendUnavailable(e))
                    } else {
                        Err(SearchError::QueryFailed(e))
                    }
                }
                Err(_) => Err(SearchError::QueryFailed(
                    "Everything IPC 查询超时".to_string(),
                )),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = max;
            Err(SearchError::BackendUnavailable(
                "Everything IPC 仅支持 Windows".to_string(),
            ))
        }
    }
}

/// Everything via the user's own `es.exe` (Everything command-line tool).
/// `es.exe -n <max> <query>` prints one path per line.
#[derive(Debug, Clone)]
pub struct EverythingCliBackend {
    pub es_path: PathBuf,
}

impl EverythingCliBackend {
    pub fn new(es_path: PathBuf) -> Self {
        EverythingCliBackend { es_path }
    }

    /// Look for es.exe: explicit path, then PATH, then next to
    /// Everything.exe in its default install dir (Windows only).
    pub fn discover() -> Option<PathBuf> {
        for cand in ["es.exe", "es"] {
            if let Ok(paths) = std::env::var("PATH") {
                for dir in std::env::split_paths(&paths) {
                    let p = dir.join(cand);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
        #[cfg(windows)]
        {
            for base in [
                r"C:\Program Files\Everything\es.exe",
                r"C:\Program Files (x86)\Everything\es.exe",
            ] {
                let p = PathBuf::from(base);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        None
    }
}

impl SearchBackend for EverythingCliBackend {
    fn name(&self) -> &'static str {
        "everything-cli"
    }

    fn available(&self) -> bool {
        self.es_path.is_file()
    }

    fn query(&self, query: &str, max: usize) -> Result<Vec<FileHit>, SearchError> {
        if query.trim().is_empty() {
            return Ok(vec![]);
        }
        let out = Command::new(&self.es_path)
            .arg("-n")
            .arg(max.to_string())
            .arg(query)
            .output()
            .map_err(|e| SearchError::QueryFailed(format!("failed to run es.exe: {e}")))?;
        if !out.status.success() {
            return Err(SearchError::QueryFailed(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let hits = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|line| {
                let path = PathBuf::from(line);
                FileHit {
                    name: path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| line.to_string()),
                    path: line.to_string(),
                    size: 0,
                    is_dir: path.is_dir(),
                }
            })
            .collect();
        Ok(hits)
    }
}

/// Fallback: walk configured roots and match file names (substring,
/// case-insensitive). Only used when the user explicitly enables it.
/// Reads file *names* only, never file contents.
///
/// Indexed: the first query builds an in-memory index of the walk
/// roots once (name, full path, is_dir) and caches it; later queries
/// only substring-match against the index.
#[derive(Debug, Clone)]
pub struct WalkBackend {
    pub roots: Vec<PathBuf>,
    /// Case-sensitive matching for the walk fallback.
    pub match_case: bool,
    index: Arc<Mutex<Option<Vec<FileHit>>>>,
}

impl WalkBackend {
    pub fn new(roots: Vec<PathBuf>) -> Self {
        WalkBackend {
            roots,
            match_case: false,
            index: Arc::new(Mutex::new(None)),
        }
    }

    fn walk_index(dir: &PathBuf, out: &mut Vec<FileHit>) {
        if out.len() >= 200_000 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if out.len() >= 200_000 {
                return;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = path.is_dir();
            let path_str = path.to_string_lossy().into_owned();
            if is_dir {
                // Skip hidden/system noise to keep the walk fast. The
                // fallback walks the whole user profile when Everything
                // is absent, so also skip the heaviest well-known
                // trees (AppData alone can hold hundreds of thousands
                // of files and would stall every keystroke).
                let lower = name.to_lowercase();
                if name.starts_with('.')
                    || lower == "appdata"
                    || lower == "node_modules"
                    || lower == ".git"
                    || is_excluded_path(&path_str)
                {
                    continue;
                }
            } else if is_excluded_path(&path_str) {
                continue;
            }
            out.push(FileHit {
                name: name.clone(),
                path: path_str,
                size: entry.metadata().map(|m| m.len()).unwrap_or(0),
                is_dir,
            });
            if is_dir {
                Self::walk_index(&path, out);
            }
        }
    }

    fn build_index(roots: &[PathBuf]) -> Vec<FileHit> {
        let mut out = vec![];
        for root in roots {
            Self::walk_index(root, &mut out);
            if out.len() >= 200_000 {
                break;
            }
        }
        out
    }
}

impl SearchBackend for WalkBackend {
    fn name(&self) -> &'static str {
        "walk-fallback"
    }

    fn available(&self) -> bool {
        !self.roots.is_empty() && self.roots.iter().any(|r| r.is_dir())
    }

    fn query(&self, query: &str, max: usize) -> Result<Vec<FileHit>, SearchError> {
        if query.trim().is_empty() {
            return Ok(vec![]);
        }
        let needle = query.trim();
        let needle_lower = needle.to_lowercase();
        let mut guard = self.index.lock().unwrap();
        if guard.is_none() {
            let built = Self::build_index(&self.roots);
            *guard = Some(built);
        }
        let idx = guard.as_ref().unwrap();
        let mut out = vec![];
        for hit in idx {
            if out.len() >= max {
                break;
            }
            let matched = if self.match_case {
                hit.name.contains(needle)
            } else {
                hit.name.to_lowercase().contains(&needle_lower)
            };
            if matched {
                out.push(hit.clone());
            }
        }
        Ok(out)
    }
}

/// Tries backends in order — IPC, then es.exe CLI, then walk fallback —
/// and reports a degraded status with guidance when none is available
/// (never an error popup).
pub struct SearchService {
    pub ipc: Option<EverythingIpcBackend>,
    pub cli: Option<EverythingCliBackend>,
    pub fallback: Option<WalkBackend>,
    pub case_sensitive: bool,
    pub excluded_suffixes: Vec<String>,
    pub excluded_dirs: Vec<String>,
}

impl SearchService {
    pub fn new(
        ipc: Option<EverythingIpcBackend>,
        cli: Option<EverythingCliBackend>,
        fallback: Option<WalkBackend>,
    ) -> Self {
        SearchService {
            ipc,
            cli,
            fallback,
            case_sensitive: false,
            excluded_suffixes: default_suffix_list(),
            excluded_dirs: excluded_dir_prefixes(),
        }
    }

    /// Apply the local-search settings from config (spec §2.4 / §6.5).
    pub fn with_filters(
        mut self,
        case_sensitive: bool,
        suffix_filter: &str,
        dir_filter: &[String],
    ) -> Self {
        self.case_sensitive = case_sensitive;
        self.excluded_suffixes = suffix_filter
            .split('|')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        self.excluded_dirs = dir_filter.to_vec();
        self
    }

    pub fn status(&self) -> BackendStatus {
        if let Some(ipc) = &self.ipc {
            if ipc.available() {
                return BackendStatus::Ready {
                    backend: "everything-ipc".to_string(),
                };
            }
        }
        if let Some(cli) = &self.cli {
            if cli.available() {
                return BackendStatus::Ready {
                    backend: "everything-cli".to_string(),
                };
            }
        }
        if let Some(fb) = &self.fallback {
            if fb.available() {
                return BackendStatus::Ready {
                    backend: "walk-fallback".to_string(),
                };
            }
        }
        BackendStatus::Degraded {
            message: "未检测到正在运行的 Everything。请启动你自己的 \
                Everything（IPC 或 es.exe），或在设置里启用自建索引兜底。"
                .to_string(),
        }
    }

    pub fn query(&self, query: &str, max: usize) -> Result<Vec<FileHit>, SearchError> {
        if query.trim().is_empty() {
            return Ok(vec![]);
        }
        // Ask each backend for up to max*10 (capped at 100) so the
        // post-filter + sort still has enough candidates to fill `max`.
        // Everything can return hundreds of matches for a short query
        // (e.g. 299 for "notepad", mostly WinSxS folders); fetching
        // only max*2 would never reach the executable the user wants.
        let fetch_max = (max.saturating_mul(10)).min(100);
        // 1. IPC: a QueryFailed (timeout / parse failure) falls through
        // to the next backend instead of returning the error; a
        // BackendUnavailable (Everything not detected) is skipped too.
        let ipc = self.ipc.map(|mut b| {
            b.match_case = self.case_sensitive;
            b
        });
        if let Some(ipc) = ipc.as_ref() {
            if ipc.available() {
                match ipc.query(query, fetch_max) {
                    Ok(hits) => {
                        let mut merged = filter_sort_truncate_with(hits, max, &self.excluded_suffixes, &self.excluded_dirs);
                        // Executable boost: the primary query can be
                        // swamped by folders sharing the app's name
                        // (299 matches for "notepad"), so the real
                        // executable may not be in the fetched set.
                        // When the top hit is not an executable whose
                        // stem exactly matches the query, run one
                        // targeted query for "<query>.exe" and merge
                        // those executables in front.
                        if !has_exact_exe_match(&merged, query) {
                            let exe_q = format!("{query}.exe");
                            if let Ok(exe_hits) = ipc.query(&exe_q, 10) {
                                let mut exe = filter_sort_truncate_with(exe_hits, max, &self.excluded_suffixes, &self.excluded_dirs);
                                exe.retain(|h| hit_tier(h) == 0);
                                if !exe.is_empty() {
                                    exe.append(&mut merged);
                                    merged = filter_sort_truncate_with(exe, max, &self.excluded_suffixes, &self.excluded_dirs);
                                }
                            }
                        }
                        return Ok(merged);
                    }
                    Err(_) => {}
                }
            }
        }
        // 2. CLI: any failure falls through to the walk fallback.
        if let Some(cli) = &self.cli {
            if cli.available() {
                match cli.query(query, fetch_max) {
                    Ok(hits) => return Ok(filter_sort_truncate_with(hits, max, &self.excluded_suffixes, &self.excluded_dirs)),
                    Err(_) => {}
                }
            }
        }
        // 3. Walk fallback.
        let fallback = self.fallback.as_ref().map(|b| {
            let mut c = b.clone();
            c.match_case = self.case_sensitive;
            c
        });
        if let Some(fb) = fallback.as_ref() {
            if fb.available() {
                match fb.query(query, fetch_max) {
                    Ok(hits) => return Ok(filter_sort_truncate_with(hits, max, &self.excluded_suffixes, &self.excluded_dirs)),
                    Err(_) => {}
                }
            }
        }
        Err(SearchError::BackendUnavailable(
            "未检测到正在运行的 Everything。请启动你自己的 Everything，或在设置里启用自建索引兜底。"
                .to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write a fake `es` executable: a shell script on Unix, a batch
    /// file on Windows (both print the given lines, one path per line).
    /// This keeps the CLI-backend tests runnable on both platforms.
    fn write_fake_es(dir: &std::path::Path, stem: &str, lines: &[&str]) -> PathBuf {
        #[cfg(windows)]
        {
            let path = dir.join(format!("{stem}.bat"));
            let mut body = String::from("@echo off\r\n");
            for l in lines {
                // NOTE: `echo` with an empty argument prints "ECHO is off."
                // in cmd, not a blank line; `echo.` prints a truly blank line.
                if l.is_empty() {
                    body.push_str("echo.\r\n");
                } else {
                    body.push_str(&format!("echo {l}\r\n"));
                }
            }
            std::fs::write(&path, body).unwrap();
            path
        }
        #[cfg(not(windows))]
        {
            let path = dir.join(stem);
            let mut body = String::from("#!/bin/sh\n");
            for l in lines {
                body.push_str(&format!("echo {l}\n"));
            }
            std::fs::write(&path, body).unwrap();
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
            }
            path
        }
    }

    fn unique_test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("local-launcher-search-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn walk_backend_matches_by_name() {
        let dir = std::env::temp_dir().join("local-launcher-walk-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("hello-report.txt"), b"x").unwrap();
        std::fs::write(dir.join("other.log"), b"x").unwrap();
        std::fs::write(dir.join("sub").join("hello-notes.md"), b"x").unwrap();
        let b = WalkBackend::new(vec![dir.clone()]);
        let hits = b.query("hello", 10).unwrap();
        assert_eq!(hits.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn service_degraded_when_nothing_available() {
        let svc = SearchService::new(None, None, None);
        assert!(matches!(svc.status(), BackendStatus::Degraded { .. }));
        assert!(svc.query("x", 10).is_err());
    }

    #[test]
    fn service_falls_back_to_cli_when_ipc_unavailable() {
        // On Linux the IPC backend is never available, so the CLI
        // backend (fake es) must be used instead.
        let dir = unique_test_dir("es-fallback");
        let script = write_fake_es(&dir, "es", &["/tmp/a.txt"]);
        let svc = SearchService::new(
            Some(EverythingIpcBackend::new()),
            Some(EverythingCliBackend::new(script)),
            None,
        );
        let hits = svc.query("a", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "a.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_backend_parses_fake_es() {
        // A fake es.exe proves the parsing logic without needing a real
        // Everything install; blank lines are skipped.
        let dir = unique_test_dir("es-parse");
        let script = write_fake_es(&dir, "es", &["/tmp/a.txt", "", "/tmp/b.txt"]);
        let b = EverythingCliBackend::new(script);
        assert!(b.available());
        let hits = b.query("a", 10).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "a.txt");
        assert_eq!(hits[1].name, "b.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(not(windows))]
    fn ipc_detect_is_false_without_everything() {
        // W-SRCH-07 (non-Windows branch): without a running Everything
        // there is no IPC window, so detect() is false and never blocks.
        // The Windows branch needs a real Windows machine and is not
        // asserted here; on CI Windows runners Everything is not
        // installed either, so the same holds there in practice.
        assert!(!EverythingIpcBackend::detect());
        assert!(!EverythingIpcBackend::new().available());
    }

    #[test]
    fn cli_backend_missing_exe_fails() {
        // W-SRCH-11: a missing es.exe is unavailable, and a query
        // fails instead of panicking.
        let dir = unique_test_dir("es-missing");
        let b = EverythingCliBackend::new(dir.join("no-such-es"));
        assert!(!b.available());
        assert!(b.query("a", 10).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_backend_nonzero_exit_fails() {
        // W-SRCH-11: an es.exe that exits non-zero fails the query.
        let dir = unique_test_dir("es-exit1");
        let script = write_fake_es(&dir, "es-fail", &[]);
        // Replace the body with a failing command on each platform.
        #[cfg(windows)]
        std::fs::write(&script, "@echo off\r\nexit /b 1\r\n").unwrap();
        #[cfg(not(windows))]
        std::fs::write(&script, "#!/bin/sh\nexit 1\n").unwrap();
        let b = EverythingCliBackend::new(script);
        assert!(b.available());
        assert!(b.query("a", 10).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn degraded_status_message_names_both_exits() {
        // W-SRCH-15: with no backend, status() names both ways out:
        // start your own Everything, or enable the walk fallback.
        let svc = SearchService::new(None, None, None);
        match svc.status() {
            BackendStatus::Degraded { message } => {
                assert!(message.contains("启动你自己的"), "message: {message}");
                assert!(message.contains("自建索引兜底"), "message: {message}");
            }
            other => panic!("expected Degraded, got: {other:?}"),
        }
    }

    #[test]
    fn service_query_respects_max() {
        // W-SRCH-16: max caps the hits even when more files match.
        let dir = unique_test_dir("query-max");
        for i in 0..10 {
            std::fs::write(dir.join(format!("hit-{i:02}.txt")), b"x").unwrap();
        }
        let svc = SearchService::new(
            None,
            None,
            Some(WalkBackend::new(vec![dir.clone()])),
        );
        let hits = svc.query("hit", 5).unwrap();
        assert_eq!(hits.len(), 5);
        let hits = svc.query("hit", 30).unwrap();
        assert_eq!(hits.len(), 10);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn excluded_suffix_and_dir_rules() {
        // Spec §2.4: excluded suffixes (case-insensitive) and the
        // .tlg* extension family; excluded directory prefixes.
        for name in ["a.lnk", "a.LNK", "a.sdf", "a.tlg", "a.tlg.1", "a.tlg.2", "a.tlg.3", "a.dll", "a.DLL", "a.tlg.bak", "a.tlg9"] {
            assert!(is_excluded_suffix(name), "{name} should be excluded");
        }
        for name in ["a.txt", "a.exe", "a.tl", "notepad.exe"] {
            assert!(!is_excluded_suffix(name), "{name} should be kept");
        }
        // System32 / SysWOW64 are exempt from the C:\Windows
        // exclusion, but only for files sitting directly in them:
        // they hold the real system applications, while the junk
        // lives deeper (WinSxS, CatRoot, ...).
        // (A .dll there is still dropped, by suffix, not by path.)
        assert!(!is_excluded_path("C:\\WINDOWS\\System32\\notepad.exe"));
        assert!(!is_excluded_path("C:\\WINDOWS\\SysWOW64\\notepad.exe"));
        assert!(!is_excluded_path("c:\\windows\\System32\\x.dll"));
        assert!(is_excluded_path("C:\\WINDOWS\\System32\\CatRoot\\x.cat"));
        assert!(is_excluded_path("C:\\WINDOWS\\WinSxS\\x.dll"));
        assert!(is_excluded_path("C:\\ProgramData\\x.txt"));
        assert!(is_excluded_path("C:\\$Recycle.Bin\\x.txt"));
        assert!(!is_excluded_path("C:\\Users\\xu\\notes.txt"));
        assert!(!is_excluded_path("D:\\work\\a.txt"));
    }

    #[test]
    fn service_filters_excluded_suffixes() {
        // Post-filter applies to every backend's results (here: walk).
        let dir = unique_test_dir("filter-suffix");
        for f in ["keepq.txt", "badq.dll", "badq.lnk", "badq.tlg", "badq.tlg.1", "badq.sdf", "keepq.exe"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let svc = SearchService::new(None, None, Some(WalkBackend::new(vec![dir.clone()])));
        let hits = svc.query("q", 30).unwrap();
        let names: Vec<_> = hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, vec!["keepq.exe", "keepq.txt"], "hits: {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn service_sorts_exe_then_file_then_dir() {
        // Tier 0 executable, tier 1 other file, tier 2 directory;
        // within a tier, shorter name first. Files outrank
        // directories so an application file is not buried under a
        // folder that shares its name.
        let dir = unique_test_dir("sort-tiers");
        std::fs::write(dir.join("qqqqq.txt"), b"x").unwrap();
        std::fs::write(dir.join("qq.txt"), b"x").unwrap();
        std::fs::write(dir.join("q.exe"), b"x").unwrap();
        std::fs::create_dir_all(dir.join("qdir")).unwrap();
        let svc = SearchService::new(None, None, Some(WalkBackend::new(vec![dir.clone()])));
        let hits = svc.query("q", 30).unwrap();
        let names: Vec<_> = hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, vec!["q.exe", "qq.txt", "qqqqq.txt", "qdir"], "hits: {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exact_exe_match_detection() {
        let exe = FileHit {
            name: "Notepad.exe".to_string(),
            path: "C:\\Windows\\System32\\Notepad.exe".to_string(),
            size: 0,
            is_dir: false,
        };
        let dir = FileHit {
            name: "Notepad".to_string(),
            path: "A:\\demo\\Notepad".to_string(),
            size: 0,
            is_dir: true,
        };
        let other_exe = FileHit {
            name: "notepad++.exe".to_string(),
            path: "A:\\npp\\notepad++.exe".to_string(),
            size: 0,
            is_dir: false,
        };
        assert!(has_exact_exe_match(std::slice::from_ref(&exe), "notepad"));
        assert!(has_exact_exe_match(std::slice::from_ref(&exe), "Notepad"));
        assert!(!has_exact_exe_match(std::slice::from_ref(&dir), "notepad"));
        assert!(!has_exact_exe_match(std::slice::from_ref(&other_exe), "notepad"));
        assert!(!has_exact_exe_match(&[], "notepad"));
        assert!(!has_exact_exe_match(&[dir, exe], "notepad"));
    }

    #[test]
    fn cli_failure_falls_back_to_walk() {
        // IPC QueryFailed / CLI failure must not return an error:
        // the chain continues to the walk fallback.
        let dir = unique_test_dir("cli-fail-walk");
        let script = write_fake_es(&dir, "es-fail", &[]);
        #[cfg(windows)]
        std::fs::write(&script, "@echo off\r\nexit /b 1\r\n").unwrap();
        #[cfg(not(windows))]
        std::fs::write(&script, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::write(dir.join("walkhit.txt"), b"x").unwrap();
        let svc = SearchService::new(
            None,
            Some(EverythingCliBackend::new(script)),
            Some(WalkBackend::new(vec![dir.clone()])),
        );
        let hits = svc.query("walkhit", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "walkhit.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn walk_index_is_reused_across_queries() {
        // The walk index is built once: files created (or deleted)
        // after the first query are invisible to later queries.
        let dir = unique_test_dir("walk-index-reuse");
        std::fs::write(dir.join("first-hit.txt"), b"x").unwrap();
        let b = WalkBackend::new(vec![dir.clone()]);
        let hits = b.query("hit", 10).unwrap();
        assert_eq!(hits.len(), 1);
        std::fs::write(dir.join("second-hit.txt"), b"x").unwrap();
        let _ = std::fs::remove_file(dir.join("first-hit.txt"));
        let hits2 = b.query("hit", 10).unwrap();
        assert_eq!(hits2.len(), 1, "index must be reused, hits: {hits2:?}");
        assert_eq!(hits2[0].name, "first-hit.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
