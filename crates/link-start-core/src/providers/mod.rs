pub mod calculator;
pub mod clipboard;
pub mod custom_commands;
pub mod devtools;
pub mod system_commands;
pub mod web_search;

pub use calculator::CalculatorProvider;
pub use clipboard::ClipboardHistoryProvider;
pub use custom_commands::{CustomCommand, CustomCommandsProvider};
pub use devtools::DevToolsProvider;
pub use system_commands::BuiltinCommandsProvider;
pub use web_search::{
    DetectedUrl, SearchTemplate, WebSearchProvider, detect_url, sanitize_url_for_open,
};
