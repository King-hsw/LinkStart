pub mod autostart;
pub mod clipboard;
pub mod file_search;
pub mod hotkey;
pub mod launcher;
pub mod platform;
pub mod plugin_host;
pub mod scanner;
pub mod storage;
pub mod window;

pub use clipboard::{Clipboard, ClipboardWatcher};
pub use file_search::{CompactFileIndex, FileIndexStatus, FileSearchEvent, FileSearchService};
pub use hotkey::{HotkeyManager, SystemEvent};
pub use launcher::AppLauncher;
pub use plugin_host::{ExternalPluginProvider, discover_plugins};
pub use scanner::{AppScanner, InstalledAppsProvider};
pub use storage::{
    AppConfig, FileSearchBackendMode, FileSearchConfig, Storage, ThemePreference,
};
#[cfg(target_os = "macos")]
pub use window::TopAnchoredWindow;
#[cfg(target_os = "windows")]
pub use window::{
    WindowDrag, begin_window_drag, hide_window, is_window_visible, show_window_no_activate,
    tune_launcher_window,
};
