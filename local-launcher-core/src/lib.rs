//! Core library for the local launcher (v1 skeleton).
//!
//! - The core only does: input parsing, trigger dispatch, local search
//!   (via a backend), and script-plugin execution.
//! - All "mini programs" are plugins, not core code.
//! - The core never networks, never uploads, never reads file contents,
//!   never records keystrokes or clipboard. Networking happens only when
//!   the user explicitly triggers an action (e.g. opening a search URL in
//!   their browser, or a plugin they enabled and triggered).

pub mod calc;
pub mod config;
pub mod dispatcher;
pub mod pinned;
pub mod plugin;
pub mod registry;
pub mod search;

pub use calc::{eval as eval_arithmetic, format_result as format_arithmetic_result};
pub use config::{Config, DirMapping, Keyword, SearchEngine};
pub use dispatcher::{dispatch, DispatchOutcome, ParsedInput};
pub use pinned::{load_pinned, save_pinned, PinnedItem};
pub use plugin::{PluginManager, PluginManifest, PluginOutcome, ResultRow, RowAction};
pub use registry::{Registry, RegistryConflict, TriggerTarget};
pub use search::{
    BackendStatus, EverythingIpcBackend, FileHit, SearchBackend, SearchError, SearchService,
};
