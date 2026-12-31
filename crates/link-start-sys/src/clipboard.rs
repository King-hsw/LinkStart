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

    fn read_text_outcome() -> ClipboardReadOutcome {
        #[cfg(target_os = "windows")]
        {
            windows_impl::read_text_outcome()
        }
        #[cfg(not(target_os = "windows"))]
        {
            match Self::read_text() {
                Some(text) => ClipboardReadOutcome::Text(text),
                None => ClipboardReadOutcome::NotText,
            }
        }
    }
}

/// 单次剪贴板读取结果，用于区分「确认为非文本/空」与「瞬时被占用无法读取」。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ClipboardReadOutcome {
    /// 成功读取到非空文本
    Text(String),
    /// 剪贴板访问成功，但当前为空或不含文本格式（如图片/文件）
    NotText,
    /// 剪贴板暂时被其他进程占用而未能打开，调用方不应推进序列号
    #[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
    Unavailable,
}

/// 剪贴板轮询状态机：保证 Windows 序列号仅在读取成功或确认非文本后推进，
/// 避免 `OpenClipboard` 瞬时竞争失败导致该次复制永久漏记。
struct ClipboardPollState {
    last_seq: Option<u32>,
    last_seen: Option<String>,
}

impl ClipboardPollState {
    fn new(last_seq: Option<u32>, last_seen: Option<String>) -> Self {
        Self {
            last_seq,
            last_seen,
        }
    }

    fn poll<F>(&mut self, seq: Option<u32>, read_outcome: F) -> Option<String>
    where
        F: FnOnce() -> ClipboardReadOutcome,
    {
        // Windows 下先比对序列号：剪贴板未变化时直接跳过，零开销。
        // 其他平台序列号恒为 `None`，退化为定期读取行为。
        if seq.is_some() && seq == self.last_seq {
            return None;
        }
        match read_outcome() {
            ClipboardReadOutcome::Text(text) => {
                // 使用读取前观测到的 `seq` 推进水位：若读取期间又发生了更新的复制，
                // 下一轮仍会因新序列号 != last_seq 而再次读取，不会漏掉连续复制。
                self.last_seq = seq;
                if !text.trim().is_empty() && self.last_seen.as_deref() != Some(text.as_str()) {
                    self.last_seen = Some(text.clone());
                    return Some(text);
                }
                None
            }
            ClipboardReadOutcome::NotText => {
                self.last_seq = seq;
                None
            }
            ClipboardReadOutcome::Unavailable => {
                // 剪贴板被其他进程瞬时占用，保留原 last_seq，下一轮自动重试。
                None
            }
        }
    }
}

/// 从有界 UTF-16 切片中读取至首个 NUL（或切片末尾）并解码为非空字符串。
/// 防止异常剪贴板内存块缺少 NUL 终止符时越界扫描。
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn decode_utf16_bounded(units: &[u16]) -> Option<String> {
    let len = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    if len == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&units[..len]))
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
                let mut state = ClipboardPollState::new(
                    Clipboard::clipboard_sequence(),
                    Clipboard::read_text(),
                );
                loop {
                    std::thread::sleep(interval);
                    if tx.is_closed() {
                        break;
                    }
                    let seq = Clipboard::clipboard_sequence();
                    if let Some(text) = state.poll(seq, Clipboard::read_text_outcome) {
                        if tx.send_blocking(text).is_err() {
                            break;
                        }
                    }
                }
            });

        rx
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::{ClipboardReadOutcome, decode_utf16_bounded};
    use anyhow::{Result, bail};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };

    /// CF_UNICODETEXT 的标准格式 ID（windows-sys 0.59 中该常量位于 Ole 模块且为 u16，
    /// 剪贴板 API 实际接收 u32，这里直接按 Win32 文档定义）。
    const CF_UNICODETEXT: u32 = 13;

    /// Windows 剪贴板全局互斥，另一进程刚写入尚未 CloseClipboard 时短暂重试即可避开瞬时竞争。
    const OPEN_CLIPBOARD_RETRIES: usize = 5;
    const OPEN_CLIPBOARD_RETRY_DELAY: Duration = Duration::from_millis(10);

    unsafe fn open_clipboard_with_retry() -> bool {
        for attempt in 0..OPEN_CLIPBOARD_RETRIES {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                return true;
            }
            if attempt + 1 < OPEN_CLIPBOARD_RETRIES {
                std::thread::sleep(OPEN_CLIPBOARD_RETRY_DELAY);
            }
        }
        false
    }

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
            if !open_clipboard_with_retry() {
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
        match read_text_outcome() {
            ClipboardReadOutcome::Text(text) => Some(text),
            ClipboardReadOutcome::NotText | ClipboardReadOutcome::Unavailable => None,
        }
    }

    pub(super) fn read_text_outcome() -> ClipboardReadOutcome {
        unsafe {
            if !open_clipboard_with_retry() {
                return ClipboardReadOutcome::Unavailable;
            }
            let result = (|| -> ClipboardReadOutcome {
                if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
                    return ClipboardReadOutcome::NotText;
                }
                let handle: HGLOBAL = GetClipboardData(CF_UNICODETEXT);
                if handle.is_null() {
                    return ClipboardReadOutcome::NotText;
                }
                let byte_size = GlobalSize(handle);
                let max_units = byte_size / std::mem::size_of::<u16>();
                if max_units == 0 {
                    return ClipboardReadOutcome::NotText;
                }
                let src = GlobalLock(handle) as *const u16;
                if src.is_null() {
                    return ClipboardReadOutcome::NotText;
                }
                // 内存由剪贴板持有，按 GlobalSize 上界构造切片并在 CloseClipboard 前完成拷贝
                let units = std::slice::from_raw_parts(src, max_units);
                let decoded = decode_utf16_bounded(units);
                GlobalUnlock(handle);
                match decoded {
                    Some(text) => ClipboardReadOutcome::Text(text),
                    None => ClipboardReadOutcome::NotText,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_utf16_bounded_stops_at_nul_or_slice_end() {
        let with_nul: Vec<u16> = "你好 LinkStart"
            .encode_utf16()
            .chain([0, 'X' as u16, 'Y' as u16])
            .collect();
        assert_eq!(
            decode_utf16_bounded(&with_nul).as_deref(),
            Some("你好 LinkStart")
        );

        // 缺少 NUL 终止符时在切片上界安全截断，不会越界
        let without_nul: Vec<u16> = "no-nul-buffer".encode_utf16().collect();
        assert_eq!(
            decode_utf16_bounded(&without_nul).as_deref(),
            Some("no-nul-buffer")
        );

        // 空切片与仅含 NUL 的缓冲区均返回 None
        assert_eq!(decode_utf16_bounded(&[]), None);
        assert_eq!(decode_utf16_bounded(&[0, 'a' as u16]), None);
    }

    #[test]
    fn poll_state_retries_after_unavailable_and_advances_on_text_or_non_text() {
        let mut state = ClipboardPollState::new(Some(10), Some("initial".into()));

        // 序列号未变时完全跳过读取
        let mut called = false;
        assert_eq!(
            state.poll(Some(10), || {
                called = true;
                ClipboardReadOutcome::Text("should-not-read".into())
            }),
            None
        );
        assert!(!called);

        // 剪贴板刚写入但被占用（Unavailable）：不推进 last_seq
        assert_eq!(
            state.poll(Some(11), || ClipboardReadOutcome::Unavailable),
            None
        );
        assert_eq!(state.last_seq, Some(10));

        // 下一轮序列号仍为 11，但锁已释放：必须成功补读，不能漏记
        assert_eq!(
            state.poll(Some(11), || ClipboardReadOutcome::Text("copied".into())).as_deref(),
            Some("copied")
        );
        assert_eq!(state.last_seq, Some(11));

        // 复制了图片/非文本内容（seq=12）：确认 NotText 后推进序列号，后续不再重复读取
        assert_eq!(
            state.poll(Some(12), || ClipboardReadOutcome::NotText),
            None
        );
        assert_eq!(state.last_seq, Some(12));
        let mut called_after_non_text = false;
        assert_eq!(
            state.poll(Some(12), || {
                called_after_non_text = true;
                ClipboardReadOutcome::NotText
            }),
            None
        );
        assert!(!called_after_non_text);

        // 纯空白文本不推送但推进序列号
        assert_eq!(
            state.poll(Some(13), || ClipboardReadOutcome::Text("   \n".into())),
            None
        );
        assert_eq!(state.last_seq, Some(13));
    }

    /// 冒烟测试：copy -> read 回环，验证 Win32 实现真实可用。
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "会真实覆盖当前系统剪贴板且可能受并发占用影响，仅手动验证时运行"]
    fn copy_read_roundtrip() {
        let text = "LinkStart 剪贴板冒烟测试 round-trip";
        Clipboard::copy_text(text).expect("copy_text 应成功");
        assert_eq!(Clipboard::read_text().as_deref(), Some(text));
        // Windows 下序列号必须可用
        assert!(Clipboard::clipboard_sequence().is_some());
    }
}
