use anyhow::{Context, Result};
use std::path::Path;
use std::process::{Command, Stdio};

/// 跨平台应用、文件与命令启动器：以非阻塞、分离进程的方式启动目标，
/// 避免 Link Start 退出或隐藏时误杀子进程。
pub struct AppLauncher;

impl AppLauncher {
    pub fn launch_app(path: &Path, args: &[String]) -> Result<()> {
        crate::platform::launch_app(path, args)
    }

    /// 使用系统默认应用打开任意本地文件或文件夹。
    pub fn open_path(path: &Path) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            Command::new("open")
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("打开路径失败: {}", path.display()))?;
            Ok(())
        }
        #[cfg(target_os = "windows")]
        {
            Command::new("cmd")
                .args(["/C", "start", ""])
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("打开路径失败: {}", path.display()))?;
            Ok(())
        }
        #[cfg(target_os = "linux")]
        {
            Command::new("xdg-open")
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("打开路径失败: {}", path.display()))?;
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = path;
            anyhow::bail!("当前操作系统暂不支持打开本地路径")
        }
    }

    /// 以分离进程方式执行外部命令（为系统快捷命令与未来插件动作预留）。
    pub fn run_command(program: &str, args: &[String]) -> Result<()> {
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("启动外部命令失败: {program}"))?;
        Ok(())
    }

    /// 在系统文件管理器中打开指定目录。
    pub fn open_directory(path: &Path) -> Result<()> {
        Self::open_path(path)
    }

    /// 在系统文件管理器（Finder / Explorer / 桌面文件管理器）中定位并高亮目标文件或目录。
    pub fn reveal_in_file_manager(path: &Path) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            Command::new("open")
                .arg("-R")
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("在访达中定位失败: {}", path.display()))?;
            Ok(())
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            let escaped = path.to_string_lossy().replace('"', "");
            Command::new("explorer")
                .raw_arg(format!("/select,\"{escaped}\""))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("在资源管理器中定位失败: {}", path.display()))?;
            Ok(())
        }
        #[cfg(target_os = "linux")]
        {
            // 优先通过 FreeDesktop FileManager1 DBus 接口高亮选中文件，失败时平滑回退到打开父目录
            let file_uri = format!("file://{}", path.to_string_lossy());
            let dbus_ok = Command::new("dbus-send")
                .args([
                    "--session",
                    "--dest=org.freedesktop.FileManager1",
                    "--type=method_call",
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1.ShowItems",
                    &format!("array:string:{file_uri}"),
                    "string:",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok();
            if dbus_ok {
                return Ok(());
            }

            let target = if path.is_dir() {
                path
            } else {
                path.parent().unwrap_or(path)
            };
            Self::open_path(target)
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = path;
            anyhow::bail!("当前操作系统暂不支持定位文件")
        }
    }
}
