use anyhow::{Context, Result};
use async_channel::Receiver;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

/// 由系统层向上层 UI 发送的无框架耦合事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemEvent {
    ToggleWindow,
}

/// 全局快捷键管理器。
///
/// 平台注意事项（来自 `global-hotkey`）：
/// - macOS：必须在运行主事件循环的主线程上创建 `HotkeyManager`。
/// - Windows：必须在运行 Win32 事件循环的线程上创建。
/// - 结构体需保持存活（不要立即 drop），否则系统快捷键会被注销。
pub struct HotkeyManager {
    _manager: GlobalHotKeyManager,
    hotkey: HotKey,
}

impl HotkeyManager {
    /// 默认全局呼出快捷键：
    /// - macOS：`Option + Space`（`Modifiers::ALT`）
    /// - Windows / Linux：`Ctrl + Space`（Windows 上 `Alt + Space` 被系统保留给窗口菜单，
    ///   `RegisterHotKey` 会失败，无法作为全局热键）
    pub fn default_hotkey() -> HotKey {
        #[cfg(target_os = "macos")]
        let hotkey = HotKey::new(Some(Modifiers::ALT), Code::Space);
        #[cfg(not(target_os = "macos"))]
        let hotkey = HotKey::new(Some(Modifiers::CONTROL), Code::Space);
        hotkey
    }

    /// 解析用户配置中的快捷键字符串（例如 `"Alt+Space"`、`"Option+Space"`、`"Cmd+Shift+K"`）。
    pub fn parse_hotkey(spec: &str) -> Option<HotKey> {
        let mut mods = Modifiers::empty();
        let mut key_code: Option<Code> = None;

        for raw_part in spec.split('+') {
            let part = raw_part.trim();
            if part.is_empty() {
                continue;
            }
            match part.to_lowercase().as_str() {
                "alt" | "option" | "opt" => mods |= Modifiers::ALT,
                "ctrl" | "control" => mods |= Modifiers::CONTROL,
                "shift" => mods |= Modifiers::SHIFT,
                "cmd" | "command" | "super" | "meta" | "win" => mods |= Modifiers::SUPER,
                other => {
                    key_code = parse_key_code(other);
                }
            }
        }

        let code = key_code?;
        let modifiers = if mods.is_empty() { None } else { Some(mods) };
        Some(HotKey::new(modifiers, code))
    }

    /// 注册全局快捷键并返回异步事件接收端（供 GPUI `cx.spawn` 零轮询监听）。
    pub fn new(custom_hotkey: Option<HotKey>) -> Result<(Self, Receiver<SystemEvent>)> {
        let manager = GlobalHotKeyManager::new().context("初始化全局快捷键管理器失败")?;
        let hotkey = custom_hotkey.unwrap_or_else(Self::default_hotkey);
        manager
            .register(hotkey)
            .context("注册全局快捷键失败（可能与系统或其他应用快捷键冲突）")?;

        let hotkey_id = hotkey.id();
        let (tx, rx) = async_channel::unbounded();

        std::thread::Builder::new()
            .name("link-start-hotkey-listener".to_string())
            .spawn(move || {
                let receiver = GlobalHotKeyEvent::receiver();
                while let Ok(event) = receiver.recv() {
                    if event.id == hotkey_id && event.state == HotKeyState::Pressed {
                        if tx.send_blocking(SystemEvent::ToggleWindow).is_err() {
                            break;
                        }
                    }
                }
            })
            .context("启动快捷键监听线程失败")?;

        Ok((
            Self {
                _manager: manager,
                hotkey,
            },
            rx,
        ))
    }

    pub fn hotkey(&self) -> HotKey {
        self.hotkey
    }
}

fn parse_key_code(token: &str) -> Option<Code> {
    match token {
        "space" => Some(Code::Space),
        "a" => Some(Code::KeyA),
        "b" => Some(Code::KeyB),
        "c" => Some(Code::KeyC),
        "d" => Some(Code::KeyD),
        "e" => Some(Code::KeyE),
        "f" => Some(Code::KeyF),
        "g" => Some(Code::KeyG),
        "h" => Some(Code::KeyH),
        "i" => Some(Code::KeyI),
        "j" => Some(Code::KeyJ),
        "k" => Some(Code::KeyK),
        "l" => Some(Code::KeyL),
        "m" => Some(Code::KeyM),
        "n" => Some(Code::KeyN),
        "o" => Some(Code::KeyO),
        "p" => Some(Code::KeyP),
        "q" => Some(Code::KeyQ),
        "r" => Some(Code::KeyR),
        "s" => Some(Code::KeyS),
        "t" => Some(Code::KeyT),
        "u" => Some(Code::KeyU),
        "v" => Some(Code::KeyV),
        "w" => Some(Code::KeyW),
        "x" => Some(Code::KeyX),
        "y" => Some(Code::KeyY),
        "z" => Some(Code::KeyZ),
        "0" => Some(Code::Digit0),
        "1" => Some(Code::Digit1),
        "2" => Some(Code::Digit2),
        "3" => Some(Code::Digit3),
        "4" => Some(Code::Digit4),
        "5" => Some(Code::Digit5),
        "6" => Some(Code::Digit6),
        "7" => Some(Code::Digit7),
        "8" => Some(Code::Digit8),
        "9" => Some(Code::Digit9),
        "f1" => Some(Code::F1),
        "f2" => Some(Code::F2),
        "f3" => Some(Code::F3),
        "f4" => Some(Code::F4),
        "f5" => Some(Code::F5),
        "f6" => Some(Code::F6),
        "f7" => Some(Code::F7),
        "f8" => Some(Code::F8),
        "f9" => Some(Code::F9),
        "f10" => Some(Code::F10),
        "f11" => Some(Code::F11),
        "f12" => Some(Code::F12),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_custom_hotkey_strings() {
        let hk = HotkeyManager::parse_hotkey("Option+Space").expect("valid hotkey");
        assert_eq!(hk, HotKey::new(Some(Modifiers::ALT), Code::Space));

        let hk2 = HotkeyManager::parse_hotkey("Cmd + Shift + K").expect("valid hotkey");
        assert_eq!(
            hk2,
            HotKey::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::KeyK)
        );

        assert!(HotkeyManager::parse_hotkey("InvalidKey").is_none());
    }
}
