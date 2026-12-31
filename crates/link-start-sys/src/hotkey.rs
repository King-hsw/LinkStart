use anyhow::{Context, Result};
use async_channel::Receiver;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::{Arc, Mutex};

/// 由系统层向上层 UI 发送的无框架耦合事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemEvent {
    ToggleWindow,
}

/// 全局快捷键管理器（支持运行时热更新、录制期暂停/恢复与冲突回滚）。
///
/// 平台注意事项（来自 `global-hotkey`）：
/// - macOS：必须在运行主事件循环的主线程上创建与修改 `HotkeyManager`。
/// - Windows：必须在运行 Win32 事件循环的线程上创建与修改。
/// - 结构体需保持存活（不要立即 drop），否则系统快捷键会被注销。
pub struct HotkeyManager {
    manager: GlobalHotKeyManager,
    current_hotkey: Option<HotKey>,
    is_paused: bool,
    active_id: Arc<Mutex<Option<u32>>>,
}

impl HotkeyManager {
    /// 默认全局呼出快捷键：
    /// - macOS：`Option + Space`（避开系统 Spotlight 默认的 `Cmd + Space`）
    /// - Windows / Linux：`Ctrl + Space`（Windows 上 `Alt + Space` 被系统保留给窗口菜单）
    pub fn default_hotkey() -> HotKey {
        #[cfg(target_os = "macos")]
        let hotkey = HotKey::new(Some(Modifiers::ALT), Code::Space);
        #[cfg(not(target_os = "macos"))]
        let hotkey = HotKey::new(Some(Modifiers::CONTROL), Code::Space);
        hotkey
    }

    /// 默认快捷键的规范配置字符串（如 macOS `"Option+Space"`，Windows/Linux `"Ctrl+Space"`）。
    pub fn default_spec() -> String {
        Self::format_spec(Self::default_hotkey())
    }

    /// 默认快捷键的界面展示文本（如 macOS `"⌥Space"`，Windows/Linux `"Ctrl+Space"`）。
    pub fn default_display_label() -> String {
        Self::display_label(Self::default_hotkey())
    }

    /// 供界面一键选择的常用快捷键预设：`(规范配置字符串, 说明文案)`。
    pub fn preset_specs() -> &'static [(&'static str, &'static str)] {
        #[cfg(target_os = "macos")]
        {
            &[
                ("Option+Space", "默认 · 避开 Spotlight"),
                ("Cmd+Space", "Raycast 风格（需关 Spotlight）"),
                ("Ctrl+Space", "通用组合"),
                ("Option+Shift+Space", "低冲突组合"),
                ("Cmd+Shift+Space", "低冲突组合"),
            ]
        }
        #[cfg(not(target_os = "macos"))]
        {
            &[
                ("Ctrl+Space", "默认组合"),
                ("Alt+Shift+Space", "低冲突组合"),
                ("Ctrl+Shift+Space", "低冲突组合"),
                ("Ctrl+Alt+Space", "安全组合"),
            ]
        }
    }

    /// 启动全局快捷键管理器并尝试注册初始快捷键。
    ///
    /// 即使初始快捷键因冲突注册失败，也会返回可用的 `HotkeyManager` 实例及告警文案，
    /// 方便用户在界面中直接更换为其他无冲突的组合键，无需重启应用。
    pub fn start(
        custom_hotkey: Option<HotKey>,
    ) -> Result<(Self, Receiver<SystemEvent>, Option<String>)> {
        let manager = GlobalHotKeyManager::new().context("初始化全局快捷键管理器失败")?;
        let target = custom_hotkey.unwrap_or_else(Self::default_hotkey);

        let active_id: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));
        let (tx, rx) = async_channel::unbounded();

        let listener_active_id = Arc::clone(&active_id);
        std::thread::Builder::new()
            .name("link-start-hotkey-listener".to_string())
            .spawn(move || {
                let receiver = GlobalHotKeyEvent::receiver();
                while let Ok(event) = receiver.recv() {
                    if event.state != HotKeyState::Pressed {
                        continue;
                    }
                    let expected = listener_active_id.lock().ok().and_then(|g| *g);
                    if expected == Some(event.id) && tx.send_blocking(SystemEvent::ToggleWindow).is_err() {
                        break;
                    }
                }
            })
            .context("启动快捷键监听线程失败")?;

        let mut this = Self {
            manager,
            current_hotkey: None,
            is_paused: false,
            active_id,
        };

        let init_warning = match this.set_hotkey(target) {
            Ok(()) => None,
            Err(err) => Some(err.to_string()),
        };

        Ok((this, rx, init_warning))
    }

    /// 注册全局快捷键并返回异步事件接收端（注册失败时返回 `Err`）。
    pub fn new(custom_hotkey: Option<HotKey>) -> Result<(Self, Receiver<SystemEvent>)> {
        let (manager, rx, warning) = Self::start(custom_hotkey)?;
        if let Some(msg) = warning {
            anyhow::bail!("{msg}");
        }
        Ok((manager, rx))
    }

    pub fn current_hotkey(&self) -> Option<HotKey> {
        self.current_hotkey
    }

    pub fn current_spec(&self) -> Option<String> {
        self.current_hotkey.map(Self::format_spec)
    }

    pub fn current_display_label(&self) -> String {
        self.current_hotkey
            .map(Self::display_label)
            .unwrap_or_else(|| "未设置".to_string())
    }

    /// 录制快捷键前临时注销当前全局热键，防止系统提前拦截原组合键事件。
    pub fn pause(&mut self) {
        if self.is_paused {
            return;
        }
        if let Some(hk) = self.current_hotkey {
            let _ = self.manager.unregister(hk);
        }
        self.is_paused = true;
        self.set_active_id(None);
    }

    /// 取消录制时恢复先前已设置的全局快捷键。
    pub fn resume(&mut self) -> Result<()> {
        if !self.is_paused {
            return Ok(());
        }
        self.is_paused = false;
        if let Some(hk) = self.current_hotkey {
            if let Err(err) = self.manager.register(hk) {
                self.current_hotkey = None;
                self.set_active_id(None);
                return Err(err).with_context(|| {
                    format!("恢复原快捷键 {} 失败", Self::display_label(hk))
                });
            }
            self.set_active_id(Some(hk.id()));
        }
        Ok(())
    }

    /// 动态更换全局快捷键；若新快捷键注册失败则自动保留/回滚原快捷键。
    pub fn set_hotkey(&mut self, new_hotkey: HotKey) -> Result<()> {
        let prev = self.current_hotkey;
        if prev == Some(new_hotkey) && !self.is_paused {
            return Ok(());
        }

        if !self.is_paused {
            if let Some(old) = prev {
                let _ = self.manager.unregister(old);
            }
            self.set_active_id(None);
        }

        match self.manager.register(new_hotkey) {
            Ok(()) => {
                self.current_hotkey = Some(new_hotkey);
                self.is_paused = false;
                self.set_active_id(Some(new_hotkey.id()));
                Ok(())
            }
            Err(_) => {
                if !self.is_paused {
                    if let Some(old) = prev {
                        if self.manager.register(old).is_ok() {
                            self.current_hotkey = Some(old);
                            self.set_active_id(Some(old.id()));
                        } else {
                            self.current_hotkey = None;
                            self.set_active_id(None);
                        }
                    }
                }
                anyhow::bail!(
                    "注册快捷键 {} 失败（可能已被系统或其他应用占用）",
                    Self::display_label(new_hotkey)
                )
            }
        }
    }

    /// 按配置字符串更换全局快捷键，成功时返回生效的 `HotKey`。
    pub fn set_hotkey_spec(&mut self, spec: &str) -> Result<HotKey> {
        let hotkey = Self::parse_hotkey(spec)
            .with_context(|| format!("无法解析快捷键配置: {spec}"))?;
        self.set_hotkey(hotkey)?;
        Ok(hotkey)
    }

    /// 恢复为平台默认全局快捷键。
    pub fn reset_to_default(&mut self) -> Result<HotKey> {
        let default = Self::default_hotkey();
        self.set_hotkey(default)?;
        Ok(default)
    }

    fn set_active_id(&self, id: Option<u32>) {
        if let Ok(mut guard) = self.active_id.lock() {
            *guard = id;
        }
    }

    /// 解析配置中的快捷键字符串（如 `"Option+Space"`、`"Cmd+Space"`、`"Ctrl+Shift+K"`）。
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
                    if key_code.is_some() {
                        return None;
                    }
                    key_code = parse_key_code(other);
                }
            }
        }

        let code = key_code?;
        let modifiers = if mods.is_empty() { None } else { Some(mods) };
        Some(HotKey::new(modifiers, code))
    }

    /// 将界面录制到的按键事件转换为规范配置字符串。
    ///
    /// - 自动还原 US 键盘在 Shift 下的符号（如 `!` -> `Shift+1`）
    /// - 要求至少包含 `Cmd` / `Option(Alt)` / `Ctrl` 之一（单独使用 `F1`–`F12` 除外），
    ///   避免误绑普通输入字符。
    pub fn spec_from_keystroke(
        cmd: bool,
        alt: bool,
        ctrl: bool,
        mut shift: bool,
        raw_key: &str,
    ) -> std::result::Result<String, &'static str> {
        let normalized_key = match raw_key {
            "!" => {
                shift = true;
                "1"
            }
            "@" => {
                shift = true;
                "2"
            }
            "#" => {
                shift = true;
                "3"
            }
            "$" => {
                shift = true;
                "4"
            }
            "%" => {
                shift = true;
                "5"
            }
            "^" => {
                shift = true;
                "6"
            }
            "&" => {
                shift = true;
                "7"
            }
            "*" => {
                shift = true;
                "8"
            }
            "(" => {
                shift = true;
                "9"
            }
            ")" => {
                shift = true;
                "0"
            }
            "~" => {
                shift = true;
                "`"
            }
            "_" => {
                shift = true;
                "-"
            }
            "+" => {
                shift = true;
                "="
            }
            "{" => {
                shift = true;
                "["
            }
            "}" => {
                shift = true;
                "]"
            }
            "|" => {
                shift = true;
                "\\"
            }
            ":" => {
                shift = true;
                ";"
            }
            "\"" => {
                shift = true;
                "'"
            }
            "<" => {
                shift = true;
                ","
            }
            ">" => {
                shift = true;
                "."
            }
            "?" => {
                shift = true;
                "/"
            }
            other => other,
        };

        let Some(code) = parse_key_code(&normalized_key.to_lowercase()) else {
            return Err("不支持将该按键设为全局快捷键，请换用空格、字母、数字或 F1–F12");
        };

        let has_primary_mod = cmd || alt || ctrl;
        if !has_primary_mod && !is_function_key(code) {
            #[cfg(target_os = "macos")]
            return Err("请至少搭配 ⌘ Command / ⌥ Option / ⌃ Control 之一（或使用 F1–F12）");
            #[cfg(not(target_os = "macos"))]
            return Err("请至少搭配 Ctrl / Alt / Super 之一（或使用 F1–F12）");
        }

        let mut mods = Modifiers::empty();
        if cmd {
            mods |= Modifiers::SUPER;
        }
        if ctrl {
            mods |= Modifiers::CONTROL;
        }
        if alt {
            mods |= Modifiers::ALT;
        }
        if shift {
            mods |= Modifiers::SHIFT;
        }

        let hotkey = HotKey::new(if mods.is_empty() { None } else { Some(mods) }, code);
        Ok(Self::format_spec(hotkey))
    }

    /// 格式化为可写回 `config.json` 且可稳定反解析的规范字符串。
    pub fn format_spec(hotkey: HotKey) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if hotkey.mods.contains(Modifiers::SUPER) {
            #[cfg(target_os = "macos")]
            parts.push("Cmd");
            #[cfg(not(target_os = "macos"))]
            parts.push("Super");
        }
        if hotkey.mods.contains(Modifiers::CONTROL) {
            parts.push("Ctrl");
        }
        if hotkey.mods.contains(Modifiers::ALT) {
            #[cfg(target_os = "macos")]
            parts.push("Option");
            #[cfg(not(target_os = "macos"))]
            parts.push("Alt");
        }
        if hotkey.mods.contains(Modifiers::SHIFT) {
            parts.push("Shift");
        }
        parts.push(code_to_spec_token(hotkey.key));
        parts.join("+")
    }

    /// 格式化为简洁友好的界面展示文本（macOS 使用 `⌘⌥⌃⇧` 符号，其他平台使用 `Ctrl+Alt+...`）。
    pub fn display_label(hotkey: HotKey) -> String {
        #[cfg(target_os = "macos")]
        {
            let mut out = String::new();
            if hotkey.mods.contains(Modifiers::CONTROL) {
                out.push('⌃');
            }
            if hotkey.mods.contains(Modifiers::ALT) {
                out.push('⌥');
            }
            if hotkey.mods.contains(Modifiers::SHIFT) {
                out.push('⇧');
            }
            if hotkey.mods.contains(Modifiers::SUPER) {
                out.push('⌘');
            }
            out.push_str(code_to_display_token(hotkey.key));
            out
        }
        #[cfg(not(target_os = "macos"))]
        {
            let mut parts: Vec<&str> = Vec::new();
            if hotkey.mods.contains(Modifiers::CONTROL) {
                parts.push("Ctrl");
            }
            if hotkey.mods.contains(Modifiers::ALT) {
                parts.push("Alt");
            }
            if hotkey.mods.contains(Modifiers::SHIFT) {
                parts.push("Shift");
            }
            if hotkey.mods.contains(Modifiers::SUPER) {
                parts.push("Super");
            }
            parts.push(code_to_display_token(hotkey.key));
            parts.join("+")
        }
    }

    /// 将配置字符串直接转为界面展示文本（无法解析时原样返回）。
    pub fn display_label_for_spec(spec: &str) -> String {
        Self::parse_hotkey(spec)
            .map(Self::display_label)
            .unwrap_or_else(|| spec.to_string())
    }
}

fn is_function_key(code: Code) -> bool {
    matches!(
        code,
        Code::F1
            | Code::F2
            | Code::F3
            | Code::F4
            | Code::F5
            | Code::F6
            | Code::F7
            | Code::F8
            | Code::F9
            | Code::F10
            | Code::F11
            | Code::F12
    )
}

fn parse_key_code(token: &str) -> Option<Code> {
    match token {
        "space" => Some(Code::Space),
        "tab" => Some(Code::Tab),
        "enter" | "return" => Some(Code::Enter),
        "backspace" => Some(Code::Backspace),
        "delete" => Some(Code::Delete),
        "home" => Some(Code::Home),
        "end" => Some(Code::End),
        "pageup" => Some(Code::PageUp),
        "pagedown" => Some(Code::PageDown),
        "up" | "arrowup" => Some(Code::ArrowUp),
        "down" | "arrowdown" => Some(Code::ArrowDown),
        "left" | "arrowleft" => Some(Code::ArrowLeft),
        "right" | "arrowright" => Some(Code::ArrowRight),
        "`" | "backquote" => Some(Code::Backquote),
        "-" | "minus" => Some(Code::Minus),
        "=" | "equal" => Some(Code::Equal),
        "[" | "bracketleft" => Some(Code::BracketLeft),
        "]" | "bracketright" => Some(Code::BracketRight),
        "\\" | "backslash" => Some(Code::Backslash),
        ";" | "semicolon" => Some(Code::Semicolon),
        "'" | "quote" => Some(Code::Quote),
        "," | "comma" => Some(Code::Comma),
        "." | "period" => Some(Code::Period),
        "/" | "slash" => Some(Code::Slash),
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

fn code_to_spec_token(code: Code) -> &'static str {
    match code {
        Code::Space => "Space",
        Code::Tab => "Tab",
        Code::Enter => "Enter",
        Code::Backspace => "Backspace",
        Code::Delete => "Delete",
        Code::Home => "Home",
        Code::End => "End",
        Code::PageUp => "PageUp",
        Code::PageDown => "PageDown",
        Code::ArrowUp => "Up",
        Code::ArrowDown => "Down",
        Code::ArrowLeft => "Left",
        Code::ArrowRight => "Right",
        Code::Backquote => "`",
        Code::Minus => "-",
        Code::Equal => "=",
        Code::BracketLeft => "[",
        Code::BracketRight => "]",
        Code::Backslash => "\\",
        Code::Semicolon => ";",
        Code::Quote => "'",
        Code::Comma => ",",
        Code::Period => ".",
        Code::Slash => "/",
        Code::KeyA => "A",
        Code::KeyB => "B",
        Code::KeyC => "C",
        Code::KeyD => "D",
        Code::KeyE => "E",
        Code::KeyF => "F",
        Code::KeyG => "G",
        Code::KeyH => "H",
        Code::KeyI => "I",
        Code::KeyJ => "J",
        Code::KeyK => "K",
        Code::KeyL => "L",
        Code::KeyM => "M",
        Code::KeyN => "N",
        Code::KeyO => "O",
        Code::KeyP => "P",
        Code::KeyQ => "Q",
        Code::KeyR => "R",
        Code::KeyS => "S",
        Code::KeyT => "T",
        Code::KeyU => "U",
        Code::KeyV => "V",
        Code::KeyW => "W",
        Code::KeyX => "X",
        Code::KeyY => "Y",
        Code::KeyZ => "Z",
        Code::Digit0 => "0",
        Code::Digit1 => "1",
        Code::Digit2 => "2",
        Code::Digit3 => "3",
        Code::Digit4 => "4",
        Code::Digit5 => "5",
        Code::Digit6 => "6",
        Code::Digit7 => "7",
        Code::Digit8 => "8",
        Code::Digit9 => "9",
        Code::F1 => "F1",
        Code::F2 => "F2",
        Code::F3 => "F3",
        Code::F4 => "F4",
        Code::F5 => "F5",
        Code::F6 => "F6",
        Code::F7 => "F7",
        Code::F8 => "F8",
        Code::F9 => "F9",
        Code::F10 => "F10",
        Code::F11 => "F11",
        Code::F12 => "F12",
        _ => "Unknown",
    }
}

fn code_to_display_token(code: Code) -> &'static str {
    match code {
        Code::ArrowUp => "↑",
        Code::ArrowDown => "↓",
        Code::ArrowLeft => "←",
        Code::ArrowRight => "→",
        other => code_to_spec_token(other),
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

        let hk3 = HotkeyManager::parse_hotkey("Ctrl + `").expect("valid backquote");
        assert_eq!(hk3, HotKey::new(Some(Modifiers::CONTROL), Code::Backquote));

        assert!(HotkeyManager::parse_hotkey("InvalidKey").is_none());
        assert!(HotkeyManager::parse_hotkey("Cmd+A+B").is_none());
    }

    #[test]
    fn formats_and_roundtrips_specs() {
        for &(spec, _) in HotkeyManager::preset_specs() {
            let parsed = HotkeyManager::parse_hotkey(spec).expect("preset must parse");
            let formatted = HotkeyManager::format_spec(parsed);
            let reparsed = HotkeyManager::parse_hotkey(&formatted).expect("formatted must parse");
            assert_eq!(parsed, reparsed);
        }
    }

    #[test]
    fn converts_keystroke_to_spec() {
        let spec = HotkeyManager::spec_from_keystroke(true, false, false, false, "space")
            .expect("Cmd+Space should be valid");
        assert_eq!(
            HotkeyManager::parse_hotkey(&spec),
            Some(HotKey::new(Some(Modifiers::SUPER), Code::Space))
        );

        // Shift+1 产生的 `!` 在搭配 Cmd 时应还原为 Cmd+Shift+1
        let shifted = HotkeyManager::spec_from_keystroke(true, false, false, false, "!")
            .expect("Cmd+Shift+1 should be valid");
        assert_eq!(
            HotkeyManager::parse_hotkey(&shifted),
            Some(HotKey::new(
                Some(Modifiers::SUPER | Modifiers::SHIFT),
                Code::Digit1
            ))
        );

        // 裸字母不允许设为全局快捷键
        assert!(HotkeyManager::spec_from_keystroke(false, false, false, false, "a").is_err());
        assert!(HotkeyManager::spec_from_keystroke(false, false, false, true, "a").is_err());

        // 单独 F1–F12 允许
        let f8 = HotkeyManager::spec_from_keystroke(false, false, false, false, "f8")
            .expect("F8 should be valid");
        assert_eq!(HotkeyManager::parse_hotkey(&f8), Some(HotKey::new(None, Code::F8)));
    }
}
