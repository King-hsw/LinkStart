use anyhow::Result;
use async_channel::Receiver;
#[cfg(not(target_os = "windows"))]
use anyhow::Context;
#[cfg(not(target_os = "windows"))]
use std::io::Write;
#[cfg(not(target_os = "windows"))]
use std::process::{Command, Stdio};
use std::time::Duration;

/// 跨平台剪贴板读写工具（零重型图形库依赖）。
pub struct Clipboard;

impl Clipboard {
    pub fn copy_text(text: &str) -> Result<()> {
        #[cfg(target_os = "windows")]
        {
            windows_impl::copy_text(text)
        }
        #[cfg(target_os = "macos")]
        {
            pipe_to_command("pbcopy", &[], text)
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
        #[cfg(target_os = "windows")]
        {
            windows_impl::read_text()
        }
        #[cfg(target_os = "macos")]
        {
            read_from_command("pbpaste", &[])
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

    /// 剪贴板序列号：内容（或格式）发生变化时递增。
    /// 仅 Windows 提供（`GetClipboardSequenceNumber`），其他平台返回 `None`。
    /// 轮询监听器用它实现「无变化零开销」判断，避免高频读取剪贴板数据。
    pub fn clipboard_sequence() -> Option<u32> {
        #[cfg(target_os = "windows")]
        {
            Some(windows_impl::sequence_number())
        }
        #[cfg(not(target_os = "windows"))]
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
                let mut last_seq = Clipboard::clipboard_sequence();
                let mut last_seen = Clipboard::read_text();
                loop {
                    std::thread::sleep(interval);
                    if tx.is_closed() {
                        break;
                    }
                    // Windows 下先比对序列号：剪贴板未变化时直接跳过，零开销。
                    // 其他平台序列号恒为 `None`，退化为原有的定期读取行为。
                    let seq = Clipboard::clipboard_sequence();
                    if seq.is_some() && seq == last_seq {
                        continue;
                    }
                    last_seq = seq;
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

#[cfg(target_os = "windows")]
mod windows_impl {
    use anyhow::{bail, Result};
    use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    /// CF_UNICODETEXT 的标准格式 ID（windows-sys 0.59 中该常量位于 Ole 模块且为 u16，
    /// 剪贴板 API 实际接收 u32，这里直接按 Win32 文档定义）。
    const CF_UNICODETEXT: u32 = 13;

    /// 当前剪贴板序列号，内容变化时递增。
    pub fn sequence_number() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    /// 通过 Win32 API 直接写入 CF_UNICODETEXT，不再拉起 clip.exe 子进程。
    pub fn copy_text(text: &str) -> Result<()> {
        // UTF-16 编码，补上 NUL 终止符
        let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let byte_len = units.len() * std::mem::size_of::<u16>();

        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                bail!("打开剪贴板失败（可能被其他程序占用）");
            }
            let result = (|| -> Result<()> {
                let handle = GlobalAlloc(GMEM_MOVEABLE, byte_len);
                if handle.is_null() {
                    bail!("分配剪贴板内存失败");
                }
                let dst = GlobalLock(handle) as *mut u16;
                if dst.is_null() {
                    GlobalFree(handle);
                    bail!("锁定剪贴板内存失败");
                }
                std::ptr::copy_nonoverlapping(units.as_ptr(), dst, units.len());
                GlobalUnlock(handle);

                if EmptyClipboard() == 0 {
                    GlobalFree(handle);
                    bail!("清空剪贴板失败");
                }
                if SetClipboardData(CF_UNICODETEXT, handle).is_null() {
                    // SetClipboardData 失败时所有权未转移给系统，需自行释放
                    GlobalFree(handle);
                    bail!("写入剪贴板数据失败");
                }
                Ok(())
            })();
            CloseClipboard();
            result
        }
    }

    /// 通过 Win32 API 直接读取 CF_UNICODETEXT，不再拉起 powershell.exe 子进程。
    pub fn read_text() -> Option<String> {
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let result = (|| -> Option<String> {
                if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
                    return None;
                }
                let handle: HGLOBAL = GetClipboardData(CF_UNICODETEXT);
                if handle.is_null() {
                    return None;
                }
                let src = GlobalLock(handle) as *const u16;
                if src.is_null() {
                    return None;
                }
                // 内存由剪贴板持有，必须在 CloseClipboard 之前完成拷贝
                let mut len = 0usize;
                while *src.add(len) != 0 {
                    len += 1;
                }
                let text = String::from_utf16_lossy(std::slice::from_raw_parts(src, len));
                GlobalUnlock(handle);
                if text.is_empty() {
                    None
                } else {
                    Some(text)
                }
            })();
            CloseClipboard();
            result
        }
    }
}

#[cfg(not(target_os = "windows"))]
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

#[cfg(not(target_os = "windows"))]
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

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    /// 冒烟测试：copy -> read 回环，验证 Win32 实现真实可用。
    #[test]
    fn copy_read_roundtrip() {
        let text = "LinkStart 剪贴板冒烟测试 round-trip";
        Clipboard::copy_text(text).expect("copy_text 应成功");
        assert_eq!(Clipboard::read_text().as_deref(), Some(text));
        // Windows 下序列号必须可用
        assert!(Clipboard::clipboard_sequence().is_some());
    }
}
