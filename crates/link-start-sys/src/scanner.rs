use link_start_core::{CommandProvider, SearchItem};

pub const APPS_PROVIDER_ID: &str = "builtin.apps";

/// 跨平台本机应用扫描器。
pub struct AppScanner;

impl AppScanner {
    /// 同步扫描本机已安装应用列表。
    pub fn scan_sync() -> Vec<SearchItem> {
        crate::platform::scan_applications()
    }

    /// 在后台线程扫描应用，并通过异步通道返回结果，不阻塞 UI 首屏拉起。
    pub fn scan_in_background() -> async_channel::Receiver<Vec<SearchItem>> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = std::thread::Builder::new()
            .name("link-start-app-scanner".to_string())
            .spawn(move || {
                let items = Self::scan_sync();
                let _ = tx.send_blocking(items);
            });
        rx
    }
}

/// 将本机应用列表封装为标准的 `CommandProvider`，直接接入 `link-start-core`。
pub struct InstalledAppsProvider;

impl CommandProvider for InstalledAppsProvider {
    fn id(&self) -> &str {
        APPS_PROVIDER_ID
    }

    fn items(&self) -> Vec<SearchItem> {
        AppScanner::scan_sync()
    }
}
