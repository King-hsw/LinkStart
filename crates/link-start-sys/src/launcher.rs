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
}
