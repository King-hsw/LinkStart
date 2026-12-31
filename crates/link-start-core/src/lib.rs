pub mod clipboard_history;
pub mod engine;
pub mod file_query;
pub mod frecency;
pub mod model;
pub mod pinyin;
pub mod plugin;
pub mod provider;
pub mod providers;

pub use clipboard_history::{ClipboardEntry, ClipboardHistory};
pub use engine::SearchEngine;
pub use file_query::{FileQuery, FileQueryMode, FileTypeFilter};
pub use frecency::{UsageRecord, UsageTracker};
pub use model::{Action, IconSource, InternalAction, SearchItem};
pub use pinyin::{build_pinyin_keywords, enrich_item_keywords};
pub use plugin::{PluginManifest, PluginMode, PluginRequest, PluginResponse};
pub use provider::CommandProvider;
pub use providers::{
    BuiltinCommandsProvider, CalculatorProvider, ClipboardHistoryProvider, CustomCommand,
    CustomCommandsProvider, DetectedUrl, DevToolsProvider, SearchTemplate, WebSearchProvider,
    detect_url, sanitize_url_for_open,
};
