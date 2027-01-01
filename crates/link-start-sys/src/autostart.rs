//! 开机（登录）自启动注册：登录系统后以 [`BACKGROUND_ARG`] 静默拉起进程并常驻后台。
//!
//! 各平台落地方式：
//! - Windows：写入 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`（仅当前用户，无需管理员权限）
//! - macOS：写入 `~/Library/LaunchAgents/com.linkstart.launcher.plist`（`RunAtLoad`）
//! - Linux：写入 `~/.config/autostart/link-start.desktop`（XDG Autostart）

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// 静默启动参数：只注册全局快捷键与后台服务（剪贴板监听、文件索引），不主动弹出窗口。
pub const BACKGROUND_ARG: &str = "--background";

/// Windows 注册表 `Run` 项下的值名。
#[cfg(target_os = "windows")]
const WINDOWS_RUN_VALUE_NAME: &str = "LinkStart";

/// macOS LaunchAgent 的 Label（同时作为 plist 文件名）。
#[cfg(target_os = "macos")]
const MACOS_LAUNCH_AGENT_LABEL: &str = "com.linkstart.launcher";

/// 剥离 Windows `std::fs::canonicalize` 产出的 `\\?\` 扩展路径前缀：
/// - `\\?\UNC\server\share\...` -> `\\server\share\...`
/// - `\\?\C:\...` -> `C:\...`
///
/// 普通路径或非 UTF-8 路径原样返回，避免写入注册表 `Run` 项后系统无法正确识别路径或图标。
pub fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    let Some(raw) = path.to_str() else {
        return path.to_path_buf();
    };
    if let Some(unc) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\unc\"))
    {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        return PathBuf::from(stripped);
    }
    path.to_path_buf()
}

/// 当前可执行文件的规范化绝对路径（用于写入自启动项）。
pub fn current_exe_path() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("无法定位当前可执行文件路径")?;
    let resolved = std::fs::canonicalize(&exe).unwrap_or(exe);
    #[cfg(target_os = "windows")]
    let resolved = strip_windows_verbatim_prefix(&resolved);
    Ok(resolved)
}

/// 生成 Windows `Run` 项的命令行：`"<exe>" --background`。
pub fn windows_run_command(exe: &Path) -> String {
    let cleaned = strip_windows_verbatim_prefix(exe);
    format!("\"{}\" {}", cleaned.display(), BACKGROUND_ARG)
}

/// 按配置同步系统自启动项：`enabled = true` 写入/更新为当前可执行文件，`false` 移除。
pub fn set_enabled(enabled: bool) -> Result<()> {
    if enabled {
        enable()
    } else {
        disable()
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
        RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };

    const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn open_run_key(access: u32) -> Result<HKEY> {
        let subkey = to_wide(RUN_SUBKEY);
        let mut key: HKEY = std::ptr::null_mut();
        let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, access, &mut key) };
        if status != ERROR_SUCCESS {
            anyhow::bail!("打开注册表自启动项失败（错误码 {status}）");
        }
        Ok(key)
    }

    pub(super) fn enable() -> Result<()> {
        let exe = current_exe_path()?;
        let command = windows_run_command(&exe);
        let key = open_run_key(KEY_SET_VALUE)?;
        let value_name = to_wide(WINDOWS_RUN_VALUE_NAME);
        let value_utf16 = to_wide(&command);
        // REG_SZ 按字节长度写入，包含结尾 NUL；命令内容本身为 UTF-16 码元序列。
        let bytes =
            unsafe { std::slice::from_raw_parts(value_utf16.as_ptr().cast::<u8>(), value_utf16.len() * 2) };
        let status = unsafe {
            RegSetValueExW(
                key,
                value_name.as_ptr(),
                0,
                REG_SZ,
                bytes.as_ptr(),
                bytes.len() as u32,
            )
        };
        unsafe { RegCloseKey(key) };
        if status != ERROR_SUCCESS {
            anyhow::bail!("写入注册表自启动项失败（错误码 {status}）");
        }
        Ok(())
    }

    pub(super) fn disable() -> Result<()> {
        let key = open_run_key(KEY_SET_VALUE)?;
        let value_name = to_wide(WINDOWS_RUN_VALUE_NAME);
        let status = unsafe { RegDeleteValueW(key, value_name.as_ptr()) };
        unsafe { RegCloseKey(key) };
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            anyhow::bail!("删除注册表自启动项失败（错误码 {status}）");
        }
        Ok(())
    }

    pub(super) fn is_enabled() -> Result<bool> {
        let key = open_run_key(KEY_QUERY_VALUE)?;
        let value_name = to_wide(WINDOWS_RUN_VALUE_NAME);
        let mut data_len: u32 = 0;
        let status = unsafe {
            RegQueryValueExW(key, value_name.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), &mut data_len)
        };
        unsafe { RegCloseKey(key) };
        Ok(status == ERROR_SUCCESS)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;

    fn plist_path() -> Result<PathBuf> {
        let home = dirs::home_dir().context("无法定位用户主目录")?;
        Ok(home
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{MACOS_LAUNCH_AGENT_LABEL}.plist")))
    }

    fn xml_escape(raw: &str) -> String {
        raw.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }

    fn plist_content(exe: &Path) -> String {
        format!(
            concat!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
                "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" ",
                "\"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
                "<plist version=\"1.0\">\n",
                "<dict>\n",
                "  <key>Label</key>\n",
                "  <string>{label}</string>\n",
                "  <key>ProgramArguments</key>\n",
                "  <array>\n",
                "    <string>{exe}</string>\n",
                "    <string>{arg}</string>\n",
                "  </array>\n",
                "  <key>RunAtLoad</key>\n",
                "  <true/>\n",
                "  <key>ProcessType</key>\n",
                "  <string>Interactive</string>\n",
                "</dict>\n",
                "</plist>\n"
            ),
            label = MACOS_LAUNCH_AGENT_LABEL,
            exe = xml_escape(&exe.to_string_lossy()),
            arg = BACKGROUND_ARG,
        )
    }

    pub(super) fn enable() -> Result<()> {
        let exe = current_exe_path()?;
        let path = plist_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("创建 LaunchAgents 目录失败: {}", parent.display()))?;
        }
        std::fs::write(&path, plist_content(&exe))
            .with_context(|| format!("写入 LaunchAgent 失败: {}", path.display()))?;
        Ok(())
    }

    pub(super) fn disable() -> Result<()> {
        let path = plist_path()?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err).with_context(|| format!("移除 LaunchAgent 失败: {}", path.display())),
        }
    }

    pub(super) fn is_enabled() -> Result<bool> {
        Ok(plist_path()?.exists())
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;

    fn desktop_entry_path() -> Result<PathBuf> {
        let config_dir = dirs::config_dir().context("无法定位用户配置目录")?;
        Ok(config_dir.join("autostart").join("link-start.desktop"))
    }

    /// 按 Desktop Entry 规范转义 `Exec` 中的可执行文件路径（带引号）。
    fn desktop_exec_quote(path: &Path) -> String {
        let raw = path.to_string_lossy();
        let escaped = raw
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('`', "\\`")
            .replace('$', "\\$")
            .replace('%', "%%");
        format!("\"{escaped}\"")
    }

    fn desktop_entry_content(exe: &Path) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nName=Link Start\nComment=Raycast 风格效率启动器（后台常驻）\nIcon=link-start\nExec={} {}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
            desktop_exec_quote(exe),
            BACKGROUND_ARG
        )
    }

    pub(super) fn enable() -> Result<()> {
        let exe = current_exe_path()?;
        let path = desktop_entry_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("创建 autostart 目录失败: {}", parent.display()))?;
        }
        std::fs::write(&path, desktop_entry_content(&exe))
            .with_context(|| format!("写入 XDG 自启动项失败: {}", path.display()))?;
        Ok(())
    }

    pub(super) fn disable() -> Result<()> {
        let path = desktop_entry_path()?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err).with_context(|| format!("移除 XDG 自启动项失败: {}", path.display())),
        }
    }

    pub(super) fn is_enabled() -> Result<bool> {
        Ok(desktop_entry_path()?.exists())
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
mod imp {
    use super::*;

    pub(super) fn enable() -> Result<()> {
        anyhow::bail!("当前操作系统暂不支持开机自启动")
    }

    pub(super) fn disable() -> Result<()> {
        Ok(())
    }

    pub(super) fn is_enabled() -> Result<bool> {
        Ok(false)
    }
}

/// 注册开机自启动（以当前可执行文件 + `--background` 静默启动）。
pub fn enable() -> Result<()> {
    imp::enable()
}

/// 移除开机自启动项（幂等：未注册时也返回成功）。
pub fn disable() -> Result<()> {
    imp::disable()
}

/// 查询当前系统是否已存在自启动项。
pub fn is_enabled() -> Result<bool> {
    imp::is_enabled()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_command_quotes_exe_and_appends_background_flag() {
        let exe = Path::new(r"C:\Program Files\Link Start\link-start.exe");
        assert_eq!(
            windows_run_command(exe),
            r#""C:\Program Files\Link Start\link-start.exe" --background"#
        );
    }

    #[test]
    fn strips_windows_verbatim_and_unc_prefixes() {
        let verbatim_drive = Path::new(r"\\?\C:\Program Files\Link Start\link-start.exe");
        assert_eq!(
            strip_windows_verbatim_prefix(verbatim_drive),
            PathBuf::from(r"C:\Program Files\Link Start\link-start.exe")
        );
        assert_eq!(
            windows_run_command(verbatim_drive),
            r#""C:\Program Files\Link Start\link-start.exe" --background"#
        );

        let verbatim_unc = Path::new(r"\\?\UNC\fileserver\apps\link-start.exe");
        assert_eq!(
            strip_windows_verbatim_prefix(verbatim_unc),
            PathBuf::from(r"\\fileserver\apps\link-start.exe")
        );
        assert_eq!(
            windows_run_command(verbatim_unc),
            r#""\\fileserver\apps\link-start.exe" --background"#
        );

        let verbatim_unc_lower = Path::new(r"\\?\unc\fileserver\apps\link-start.exe");
        assert_eq!(
            strip_windows_verbatim_prefix(verbatim_unc_lower),
            PathBuf::from(r"\\fileserver\apps\link-start.exe")
        );

        let unix_path = Path::new("/Applications/LinkStart.app/Contents/MacOS/link-start");
        assert_eq!(strip_windows_verbatim_prefix(unix_path), unix_path);
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "会真实修改当前用户注册表 Run 项，仅手动验证时运行"]
    fn windows_enable_disable_roundtrip() {
        let previous = is_enabled().unwrap_or(false);
        enable().expect("enable autostart");
        assert!(is_enabled().expect("query autostart"));
        disable().expect("disable autostart");
        assert!(!is_enabled().expect("query autostart"));
        if previous {
            enable().expect("restore autostart");
        }
    }
}
