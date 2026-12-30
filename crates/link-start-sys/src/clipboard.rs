use anyhow::{Context, Result};
use async_channel::Receiver;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

/// 跨平台剪贴板读写工具（零重型图形库依赖）。
pub struct Clipboard;

impl Clipboard {
    pub fn copy_text(text: &str) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            pipe_to_command("pbcopy", &[], text)
        }
        #[cfg(target_os = "windows")]
        {
            pipe_to_command("clip", &[], text)
        }
        #[cfg(target_os = "linux")]
        {
            pipe_to_command("wl-copy", &[], text)
                .or_else(|_| pipe_to_command("xclip", &["-selection", "clipboard"], text))
                .or_else(|_| pipe_to_command("xsel", &["--clipboard", "--input"], text))
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = text;
            anyhow::bail!("当前操作系统暂不支持剪贴板写入")
        }
    }

    pub fn read_text() -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            read_from_command("pbpaste", &[])
        }
        #[cfg(target_os = "windows")]
        {
            read_from_command(
                "powershell",
                &["-NoProfile", "-Command", "Get-Clipboard -Raw"],
            )
        }
        #[cfg(target_os = "linux")]
        {
            read_from_command("wl-paste", &["--no-newline"])
                .or_else(|| read_from_command("xclip", &["-selection", "clipboard", "-o"]))
                .or_else(|| read_from_command("xsel", &["--clipboard", "--output"]))
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            None
        }
    }
}

/// 后台剪贴板变更监听器：仅当剪贴板文本发生变化时通过 `async-channel` 推送给上层 UI。
pub struct ClipboardWatcher;

impl ClipboardWatcher {
    pub fn start(poll_interval: Duration) -> Receiver<String> {
        let (tx, rx) = async_channel::unbounded();
        let interval = poll_interval.max(Duration::from_millis(300));

        let _ = std::thread::Builder::new()
            .name("link-start-clipboard-watcher".to_string())
            .spawn(move || {
                let mut last_seen = Clipboard::read_text();
                loop {
                    std::thread::sleep(interval);
                    if tx.is_closed() {
                        break;
                    }
                    let current = Clipboard::read_text();
                    if let Some(ref text) = current {
                        if !text.trim().is_empty() && current != last_seen {
                            last_seen = current.clone();
                            if tx.send_blocking(text.clone()).is_err() {
                                break;
                            }
                        }
                    }
                }
            });

        rx
    }
}

fn pipe_to_command(program: &str, args: &[&str], text: &str) -> Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("启动剪贴板命令失败: {program}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .with_context(|| format!("写入剪贴板数据失败: {program}"))?;
    }

    let status = child
        .wait()
        .with_context(|| format!("等待剪贴板命令退出失败: {program}"))?;
    if !status.success() {
        anyhow::bail!("剪贴板命令异常退出 ({program}): {status}");
    }
    Ok(())
}

fn read_from_command(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}
