use anyhow::Result;
use link_start_core::SearchItem;
use std::path::Path;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "linux")]
mod linux;

pub fn scan_applications() -> Vec<SearchItem> {
    #[cfg(target_os = "macos")]
    {
        macos::scan_applications()
    }
    #[cfg(target_os = "windows")]
    {
        windows::scan_applications()
    }
    #[cfg(target_os = "linux")]
    {
        linux::scan_applications()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Vec::new()
    }
}

pub fn launch_app(path: &Path, args: &[String]) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::launch_app(path, args)
    }
    #[cfg(target_os = "windows")]
    {
        windows::launch_app(path, args)
    }
    #[cfg(target_os = "linux")]
    {
        linux::launch_app(path, args)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (path, args);
        anyhow::bail!("当前操作系统暂不支持应用启动")
    }
}
