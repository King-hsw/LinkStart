use gpui_kit::component::{
    ActiveTheme, Icon, IconName, Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    MouseButton, ObjectFit, Render, RetainAllImageCache, Rgba, ScrollStrategy, SharedString,
    Subscription, UniformListScrollHandle, Window, WindowAppearance, div, img, px, rgba,
    transparent_black, uniform_list,
};
use link_start_core::{
    Action, BuiltinCommandsProvider, CalculatorProvider, ClipboardHistory,
    ClipboardHistoryProvider, CustomCommandsProvider, DevToolsProvider, FileQuery, IconSource,
    InternalAction, SearchEngine, SearchItem, WebSearchProvider, sanitize_url_for_open,
};
use link_start_sys::scanner::APPS_PROVIDER_ID;
use link_start_sys::{
    AppConfig, AppLauncher, AppScanner, Clipboard, ClipboardWatcher, FileIndexStatus,
    FileSearchEvent, FileSearchService, HotkeyManager, Storage, ThemePreference, discover_plugins,
};
use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

/// 自适应浅色 / 深色毛玻璃配色板。
/// macOS 上配合 `WindowBackgroundAppearance::Blurred` 使用半透明着色层，
/// Windows / Linux 上自动使用不透明底色，确保三端视觉清晰一致。
#[derive(Clone, Copy)]
pub(crate) struct UiPalette {
    pub(crate) surface: Rgba,
    pub(crate) footer_bg: Rgba,
    pub(crate) outer_border: Rgba,
    pub(crate) divider: Rgba,
    pub(crate) row_selected_bg: Rgba,
    pub(crate) row_selected_border: Rgba,
    pub(crate) text_primary: Rgba,
    pub(crate) text_secondary: Rgba,
    pub(crate) text_muted: Rgba,
    pub(crate) accent: Rgba,
    pub(crate) pill_bg: Rgba,
    pub(crate) pill_border: Rgba,
    pub(crate) pill_hover_bg: Rgba,
    pub(crate) pill_text: Rgba,
    pub(crate) badge_bg: Rgba,
    pub(crate) badge_icon: Rgba,
    pub(crate) card_bg: Rgba,
    pub(crate) card_active_bg: Rgba,
    pub(crate) card_border: Rgba,
    pub(crate) error_bg: Rgba,
    pub(crate) error_border: Rgba,
    pub(crate) error_text: Rgba,
}

impl UiPalette {
    fn for_mode(is_dark: bool) -> Self {
        let translucent = cfg!(target_os = "macos");
        if is_dark {
            Self {
                surface: if translucent {
                    rgba(0x161820c4)
                } else {
                    rgba(0x181a20ff)
                },
                footer_bg: if translucent {
                    rgba(0x101218b0)
                } else {
                    rgba(0x14161bff)
                },
                outer_border: rgba(0xffffff22),
                divider: rgba(0xffffff16),
                row_selected_bg: rgba(0x5c85ff2c),
                row_selected_border: rgba(0x5c85ffaa),
                text_primary: rgba(0xf3f5f9ff),
                text_secondary: rgba(0x9aa3b8ff),
                text_muted: rgba(0x7c8496ff),
                accent: rgba(0x7aa2ffff),
                pill_bg: rgba(0xffffff10),
                pill_border: rgba(0xffffff1c),
                pill_hover_bg: rgba(0x5c85ff26),
                pill_text: rgba(0xc8d1e6ff),
                badge_bg: rgba(0xffffff12),
                badge_icon: rgba(0x9fb4ffff),
                card_bg: rgba(0xffffff0a),
                card_active_bg: rgba(0x5c85ff2a),
                card_border: rgba(0xffffff18),
                error_bg: rgba(0xd9534f2b),
                error_border: rgba(0xd9534faa),
                error_text: rgba(0xffb4b4ff),
            }
        } else {
            Self {
                surface: if translucent {
                    rgba(0xf7f8fcd4)
                } else {
                    rgba(0xf7f8fcff)
                },
                footer_bg: if translucent {
                    rgba(0xeceff7b8)
                } else {
                    rgba(0xeeeff5ff)
                },
                outer_border: rgba(0x0000001a),
                divider: rgba(0x00000014),
                row_selected_bg: rgba(0x2f68f61e),
                row_selected_border: rgba(0x2f68f680),
                text_primary: rgba(0x16181fff),
                text_secondary: rgba(0x525a6bff),
                text_muted: rgba(0x747d8fff),
                accent: rgba(0x2f68f6ff),
                pill_bg: rgba(0x0000000c),
                pill_border: rgba(0x00000018),
                pill_hover_bg: rgba(0x2f68f618),
                pill_text: rgba(0x3a4252ff),
                badge_bg: rgba(0x2f68f614),
                badge_icon: rgba(0x2f68f6ff),
                card_bg: rgba(0xffffff99),
                card_active_bg: rgba(0x2f68f61c),
                card_border: rgba(0x00000016),
                error_bg: rgba(0xd9383a18),
                error_border: rgba(0xd9383a80),
                error_text: rgba(0xb42318ff),
            }
        }
    }
}

pub(crate) fn resolve_theme_mode(pref: ThemePreference, appearance: WindowAppearance) -> ThemeMode {
    match pref {
        ThemePreference::Light => ThemeMode::Light,
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::System => match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
        },
    }
}

fn apply_theme_mode(mode: ThemeMode, window: &mut Window, cx: &mut App) {
    Theme::change(mode, Some(window), cx);
    #[cfg(target_os = "macos")]
    {
        // 清除 gpui-component Root 默认绘制的不透明底色，让 macOS 原生毛玻璃模糊层透出来
        Theme::global_mut(cx).tokens.background = transparent_black().into();
    }
}

/// 设置面板分组标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsTab {
    #[default]
    General,
    FileSearch,
    Data,
}

/// 主窗口当前视图模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ViewMode {
    #[default]
    Search,
    Settings(SettingsTab),
    RecordingHotkey {
        return_to_settings: bool,
    },
}

/// Link Start 主启动器视图（极薄展示与键盘交互外壳，业务逻辑全部委托给 core/sys）。
pub struct LauncherView {
    pub(crate) focus_handle: FocusHandle,
    pub(crate) engine: SearchEngine,
    pub(crate) file_search: FileSearchService,
    pub(crate) file_index_status: FileIndexStatus,
    pub(crate) storage: Option<Storage>,
    pub(crate) config: AppConfig,
    pub(crate) hotkey_manager: Option<HotkeyManager>,
    pub(crate) clipboard_history: Arc<RwLock<ClipboardHistory>>,
    pub(crate) input_state: Entity<InputState>,
    pub(crate) exclude_dir_input: Entity<InputState>,
    query_seq: u64,
    sync_results: Vec<SearchItem>,
    async_file_results: Vec<SearchItem>,
    results: Vec<SearchItem>,
    selected_index: usize,
    is_scanning: bool,
    is_file_searching: bool,
    last_file_search_ms: Option<u64>,
    is_hidden: bool,
    pub(crate) view_mode: ViewMode,
    pub(crate) confirm_reset_config: bool,
    clipboard_watcher_started: bool,
    hotkey_error: Option<SharedString>,
    pub(crate) status_toast: Option<SharedString>,
    icon_cache: Entity<RetainAllImageCache>,
    scroll_handle: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl LauncherView {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        hotkey_manager: Option<HotkeyManager>,
        hotkey_warning: Option<String>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let input_state = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Link Start · 搜索应用、文件（f 词）、内容（g 词）、网址或算式")
        });
        let exclude_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入要排除的目录名（如 Movies），回车添加")
        });

        // 启动时默认聚焦顶部搜索框
        window.focus(&input_state.read(cx).focus_handle(cx), cx);

        let storage = Storage::default_location().ok();
        let config = storage
            .as_ref()
            .map(Storage::load_config)
            .unwrap_or_default();

        // 根据窗口实际系统外观与用户主题偏好同步 gpui-component 主题
        let initial_mode = resolve_theme_mode(config.theme, window.appearance());
        apply_theme_mode(initial_mode, window, cx);

        // 监听系统浅色 / 深色模式变化：当偏好为“跟随系统”时即时自动切换
        let appearance_sub = cx.observe_window_appearance(window, |this, window, cx| {
            if this.config.theme == ThemePreference::System {
                let mode = resolve_theme_mode(this.config.theme, window.appearance());
                apply_theme_mode(mode, window, cx);
                cx.notify();
            }
        });

        // 从 Dock / 任务栏直接重新激活窗口时同步可见状态（绝不在失焦时自动隐藏，避免 Windows 启动抖动）
        let activation_sub = cx.observe_window_activation(window, |this, window, _cx| {
            if window.is_window_active() {
                this.is_hidden = false;
            }
        });

        let clipboard_history = Arc::new(RwLock::new(
            storage
                .as_ref()
                .map(|st| st.load_clipboard_history(config.max_clipboard_entries))
                .unwrap_or_else(|| ClipboardHistory::new(config.max_clipboard_entries)),
        ));

        let mut engine = SearchEngine::new(config.max_results);
        if let Some(ref st) = storage {
            let _ = st.ensure_default_config();
            engine.set_usage_tracker(st.load_usage());
        }
        Self::register_providers_into(&mut engine, storage.as_ref(), &config, &clipboard_history);

        let (file_search, file_rx) = FileSearchService::start(
            &config,
            storage.as_ref().map(Storage::file_index_path),
        );
        let initial_file_status = if config.file_search.enabled {
            FileIndexStatus::Indexing
        } else {
            FileIndexStatus::Disabled
        };

        let input_sub = cx.subscribe_in(&input_state, window, |this, state, event, _window, cx| {
            // 注意：单行 InputState::enter 会调用 cx.propagate() 并排队发射 PressEnter，
            // 若在此处和 handle_key_down 同时响应回车，会导致同一按键执行两次（第二次会误打开重置后的首项）。
            // 因此 Enter 与 Cmd/Ctrl+Enter 统一由 handle_key_down 唯一处理。
            if matches!(event, InputEvent::Change) {
                this.status_toast = None;
                let query = state.read(cx).value().to_string();
                this.refresh_results(&query);
                cx.notify();
            }
        });

        let exclude_sub =
            cx.subscribe_in(&exclude_dir_input, window, |this, _state, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_exclude_dir_from_input(window, cx);
                }
            });

        // 零轮询监听后台 L1/L2 文件检索事件与索引状态变更
        cx.spawn(async move |this, cx| {
            while let Ok(event) = file_rx.recv().await {
                let _ = this.update(cx, |view, cx| match event {
                    FileSearchEvent::Status(status) => {
                        let became_ready = matches!(status, FileIndexStatus::Ready { .. })
                            && !matches!(view.file_index_status, FileIndexStatus::Ready { .. });
                        view.file_index_status = status;
                        if became_ready {
                            let query = view.input_state.read(cx).value().to_string();
                            if FileQuery::parse(&query, view.config.file_search.mix_without_prefix)
                                .is_some()
                            {
                                view.file_search.submit_query(view.query_seq, query);
                            }
                        }
                        cx.notify();
                    }
                    FileSearchEvent::Results {
                        seq,
                        items,
                        elapsed_ms,
                        ..
                    } => {
                        if seq != view.query_seq {
                            return;
                        }
                        view.async_file_results = items;
                        view.is_file_searching = false;
                        view.last_file_search_ms = Some(elapsed_ms);
                        view.merge_results();
                        cx.notify();
                    }
                });
            }
        })
        .detach();

        // 不使用窗口失焦自动隐藏：Windows 上 GPUI 的 WM_ACTIVATE 回调在启动阶段
        // 会出现 active 抖动，导致窗口刚拉起就被误隐藏。隐藏统一由 Esc / 全局热键 /
        // 内置命令通过 hide_window 显式控制。

        // 后台线程扫描本机应用，不阻塞首屏拉起
        let scan_rx = AppScanner::scan_in_background();
        cx.spawn(async move |this, cx| {
            if let Ok(apps) = scan_rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.engine.update_provider_items(APPS_PROVIDER_ID, apps);
                    view.is_scanning = false;
                    let query = view.input_state.read(cx).value().to_string();
                    view.refresh_results(&query);
                    cx.notify();
                });
            }
        })
        .detach();

        let mut view = Self {
            focus_handle,
            engine,
            file_search,
            file_index_status: initial_file_status,
            storage,
            config,
            hotkey_manager,
            clipboard_history,
            input_state,
            exclude_dir_input,
            query_seq: 0,
            sync_results: Vec::new(),
            async_file_results: Vec::new(),
            results: Vec::new(),
            selected_index: 0,
            is_scanning: true,
            is_file_searching: false,
            last_file_search_ms: None,
            is_hidden: false,
            view_mode: ViewMode::Search,
            confirm_reset_config: false,
            clipboard_watcher_started: false,
            hotkey_error: None,
            status_toast: hotkey_warning.map(SharedString::from),
            icon_cache: RetainAllImageCache::new(cx),
            scroll_handle: UniformListScrollHandle::new(),
            _subscriptions: vec![input_sub, exclude_sub, appearance_sub, activation_sub],
        };

        if view.config.clipboard_history_enabled {
            view.ensure_clipboard_watcher_started(cx);
        }

        view
    }

    /// 懒启动后台剪贴板监听（支持在设置界面动态开启/暂停而无需重启应用）。
    pub(crate) fn ensure_clipboard_watcher_started(&mut self, cx: &mut Context<Self>) {
        if self.clipboard_watcher_started {
            return;
        }
        self.clipboard_watcher_started = true;
        let clip_rx = ClipboardWatcher::start(Duration::from_millis(800));
        cx.spawn(async move |this, cx| {
            while let Ok(text) = clip_rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    if !view.config.clipboard_history_enabled {
                        return;
                    }
                    let changed = view
                        .clipboard_history
                        .write()
                        .map(|mut guard| guard.push(text))
                        .unwrap_or(false);
                    if changed {
                        view.persist_clipboard_history();
                        let query = view.input_state.read(cx).value().to_string();
                        if !query.trim().is_empty() {
                            view.refresh_results(&query);
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn re_register_all_providers(&mut self) {
        self.engine.retain_static_providers(&[APPS_PROVIDER_ID]);
        Self::register_providers_into(
            &mut self.engine,
            self.storage.as_ref(),
            &self.config,
            &self.clipboard_history,
        );
    }

    pub(crate) fn apply_current_theme(&self, window: &mut Window, cx: &mut App) {
        let resolved = resolve_theme_mode(self.config.theme, window.appearance());
        apply_theme_mode(resolved, window, cx);
    }

    fn register_providers_into(
        engine: &mut SearchEngine,
        storage: Option<&Storage>,
        config: &AppConfig,
        clipboard_history: &Arc<RwLock<ClipboardHistory>>,
    ) {
        if let Some(st) = storage {
            for plugin in discover_plugins(&st.plugins_dir()) {
                engine.register_provider(Arc::new(plugin));
            }
        }
        engine.register_provider(Arc::new(BuiltinCommandsProvider));
        engine.register_provider(Arc::new(CalculatorProvider));
        engine.register_provider(Arc::new(DevToolsProvider));
        engine.register_provider(Arc::new(ClipboardHistoryProvider::new(
            clipboard_history.clone(),
        )));
        if !config.custom_commands.is_empty() {
            engine.register_provider(Arc::new(CustomCommandsProvider::new(
                config.custom_commands.clone(),
            )));
        }
        engine.register_provider(Arc::new(WebSearchProvider::new(
            config.search_templates.clone(),
        )));
    }

    /// 供全局快捷键调用：
    /// - macOS：隐藏或被其他应用遮挡（非 key window）时直接激活并拉回前台，已处于前台时隐藏；
    /// - Windows/Linux：按显式 `is_hidden` 状态切换，避免 Windows 上 WM_ACTIVATE 抖动。
    pub fn toggle_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.view_mode, ViewMode::RecordingHotkey { .. }) {
            return;
        }

        #[cfg(target_os = "macos")]
        let should_show = self.is_hidden || !window.is_window_active();
        #[cfg(not(target_os = "macos"))]
        let should_show = self.is_hidden;

        if should_show {
            self.is_hidden = false;
            self.reset_and_focus(window, cx);
            // macOS 上 cx.hide() 隐藏了整个 NSApplication，必须先调用 cx.activate(true)
            // 把应用拉回前台，再通过 window.activate_window() 置顶并聚焦窗口。
            cx.activate(true);
            window.activate_window();
            cx.notify();
        } else {
            self.hide_window(window, cx);
        }
    }

    /// 重置搜索输入、选中首项并重新聚焦输入框。
    pub fn reset_and_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.status_toast = None;
        self.input_state
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.refresh_results("");
        window.focus(&self.input_state.read(cx).focus_handle(cx), cx);
    }

    fn hide_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.view_mode, ViewMode::RecordingHotkey { .. }) {
            self.cancel_hotkey_recorder(window, cx);
        }
        self.view_mode = ViewMode::Search;
        self.confirm_reset_config = false;
        self.is_hidden = true;
        self.status_toast = None;
        self.input_state
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.refresh_results("");

        // macOS 上仅调用 cx.hide()（NSApplication::hide）即可隐藏并归还焦点给前一个应用，
        // 若再调用 window.minimize_window() 会把窗口最小化进 Dock，导致热键无法正常唤起；
        // Windows 上 cx.hide() 是空实现，需调用 window.minimize_window() 真正隐藏。
        #[cfg(target_os = "macos")]
        {
            cx.hide();
        }
        #[cfg(not(target_os = "macos"))]
        {
            cx.hide();
            window.minimize_window();
        }
    }

    fn cycle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.config.theme = self.config.theme.next();
        let resolved = resolve_theme_mode(self.config.theme, window.appearance());
        apply_theme_mode(resolved, window, cx);
        let save_err = self.persist_config().err();

        let status = match self.config.theme {
            ThemePreference::System => {
                let current_name = if resolved.is_dark() { "深色" } else { "浅色" };
                format!("外观主题：跟随系统（当前{current_name}）")
            }
            other => format!("外观主题：{}", other.display_name()),
        };

        self.status_toast = Some(match save_err {
            Some(err) => format!("{status}，但写入配置失败: {err}").into(),
            None => status.into(),
        });
        cx.notify();
    }

    pub(crate) fn current_hotkey_label(&self) -> String {
        if let Some(ref hm) = self.hotkey_manager {
            return hm.current_display_label();
        }
        if let Some(ref spec) = self.config.hotkey {
            return HotkeyManager::display_label_for_spec(spec);
        }
        HotkeyManager::default_display_label()
    }

    fn current_hotkey_spec(&self) -> Option<String> {
        self.hotkey_manager
            .as_ref()
            .and_then(HotkeyManager::current_spec)
    }

    fn open_hotkey_recorder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_hotkey_recorder_inner(false, window, cx);
    }

    pub(crate) fn open_hotkey_recorder_from_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_hotkey_recorder_inner(true, window, cx);
    }

    fn open_hotkey_recorder_inner(
        &mut self,
        return_to_settings: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.view_mode, ViewMode::RecordingHotkey { .. }) {
            return;
        }
        if let Some(ref mut hm) = self.hotkey_manager {
            hm.pause();
        }
        self.view_mode = ViewMode::RecordingHotkey { return_to_settings };
        self.hotkey_error = None;
        self.status_toast = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn cancel_hotkey_recorder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let return_to_settings = matches!(
            self.view_mode,
            ViewMode::RecordingHotkey {
                return_to_settings: true
            }
        );
        self.view_mode = if return_to_settings {
            ViewMode::Settings(SettingsTab::General)
        } else {
            ViewMode::Search
        };
        self.hotkey_error = None;
        if let Some(ref mut hm) = self.hotkey_manager {
            if let Err(err) = hm.resume() {
                self.status_toast = Some(err.to_string().into());
            }
        }
        if return_to_settings {
            window.focus(&self.focus_handle, cx);
        } else {
            window.focus(&self.input_state.read(cx).focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn apply_hotkey_spec(
        &mut self,
        spec: &str,
        save_as_default: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ref mut hm) = self.hotkey_manager else {
            let msg: SharedString = "当前系统未启用全局快捷键管理器，无法注册".into();
            self.hotkey_error = Some(msg.clone());
            if !matches!(self.view_mode, ViewMode::RecordingHotkey { .. }) {
                self.status_toast = Some(msg);
            }
            cx.notify();
            return;
        };

        let return_to_settings = matches!(
            self.view_mode,
            ViewMode::RecordingHotkey {
                return_to_settings: true
            } | ViewMode::Settings(_)
        );

        match hm.set_hotkey_spec(spec) {
            Ok(hk) => {
                let label = HotkeyManager::display_label(hk);
                self.config.hotkey = if save_as_default {
                    None
                } else {
                    Some(HotkeyManager::format_spec(hk))
                };
                let save_err = self.persist_config().err();
                self.view_mode = if return_to_settings {
                    ViewMode::Settings(SettingsTab::General)
                } else {
                    ViewMode::Search
                };
                self.hotkey_error = None;
                self.status_toast = Some(match save_err {
                    Some(err) => {
                        format!("快捷键已切换为 {label}，但写入配置失败: {err}").into()
                    }
                    None => format!("全局呼出快捷键已更换为 {label}").into(),
                });
                if return_to_settings {
                    window.focus(&self.focus_handle, cx);
                } else {
                    window.focus(&self.input_state.read(cx).focus_handle(cx), cx);
                }
                cx.notify();
            }
            Err(err) => {
                let msg: SharedString = err.to_string().into();
                self.hotkey_error = Some(msg.clone());
                if !matches!(self.view_mode, ViewMode::RecordingHotkey { .. }) {
                    self.status_toast = Some(msg);
                }
                window.focus(&self.focus_handle, cx);
                cx.notify();
            }
        }
    }

    pub(crate) fn reset_hotkey_to_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default_spec = HotkeyManager::default_spec();
        self.apply_hotkey_spec(&default_spec, true, window, cx);
    }

    fn handle_hotkey_recording_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = &event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();

        // 单独按 Esc 取消录制并恢复原快捷键
        if key == "escape" && !m.platform && !m.alt && !m.control && !m.shift {
            self.cancel_hotkey_recorder(window, cx);
            return;
        }

        match HotkeyManager::spec_from_keystroke(m.platform, m.alt, m.control, m.shift, key) {
            Ok(spec) => {
                self.apply_hotkey_spec(&spec, false, window, cx);
            }
            Err(msg) => {
                self.hotkey_error = Some(msg.into());
                cx.notify();
            }
        }
    }

    pub(crate) fn persist_config(&self) -> anyhow::Result<()> {
        if let Some(ref st) = self.storage {
            st.save_config(&self.config)?;
        }
        Ok(())
    }

    pub(crate) fn refresh_results(&mut self, query: &str) {
        self.query_seq = self.query_seq.wrapping_add(1);
        self.sync_results = self.engine.search(query, Some(self.config.max_results));

        let parsed_file = if self.config.file_search.enabled {
            FileQuery::parse(query, self.config.file_search.mix_without_prefix)
        } else {
            None
        };

        if let Some(parsed) = parsed_file {
            if parsed.explicit_prefix {
                // 显式 `f ` / `g ` 查询立即清掉上一次的过期文件列表，避免视觉闪烁
                self.async_file_results.clear();
                self.is_file_searching = true;
            }
            self.last_file_search_ms = None;
            self.file_search
                .submit_query(self.query_seq, query.to_string());
        } else {
            self.async_file_results.clear();
            self.is_file_searching = false;
            self.last_file_search_ms = None;
            self.file_search.cancel_pending();
        }

        self.merge_results();
    }

    /// 合并同步快路径结果与后台 L1/L2 文件结果（附带 Frecency 常用加权与去重）。
    fn merge_results(&mut self) {
        let mut merged = Vec::with_capacity(self.sync_results.len() + self.async_file_results.len());
        let mut seen_ids = HashSet::with_capacity(self.sync_results.len() + self.async_file_results.len());

        for item in &self.sync_results {
            if seen_ids.insert(item.id.clone()) {
                merged.push(item.clone());
            }
        }

        let usage = self.engine.usage_tracker();
        for item in &self.async_file_results {
            if seen_ids.insert(item.id.clone()) {
                let mut boosted = item.clone();
                boosted.score += usage.bonus(&boosted.id);
                merged.push(boosted);
            }
        }

        merged.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.title.len().cmp(&b.title.len()))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        merged.truncate(self.config.max_results);

        self.results = merged;
        self.selected_index = 0;
        if !self.results.is_empty() {
            self.scroll_handle
                .scroll_to_item(0, ScrollStrategy::Nearest);
        }
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.results.is_empty() {
            return;
        }
        let len = self.results.len() as isize;
        let next = (self.selected_index as isize + delta).rem_euclid(len) as usize;
        self.selected_index = next;
        self.scroll_handle
            .scroll_to_item(self.selected_index, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn persist_usage(&self) {
        if let Some(ref st) = self.storage {
            if let Err(err) = st.save_usage(self.engine.usage_tracker()) {
                tracing::warn!("保存 Frecency 使用记录失败: {err:#}");
            }
        }
    }

    pub(crate) fn persist_clipboard_history(&self) {
        if let Some(ref st) = self.storage {
            if let Ok(guard) = self.clipboard_history.read() {
                if let Err(err) = st.save_clipboard_history(&guard) {
                    tracing::warn!("保存剪贴板历史失败: {err:#}");
                }
            }
        }
    }

    pub(crate) fn trigger_rescan_apps_background(&mut self, cx: &mut Context<Self>) {
        self.is_scanning = true;
        self.status_toast = Some("正在重新扫描本机应用…".into());
        let scan_rx = AppScanner::scan_in_background();
        cx.spawn(async move |this, cx| {
            if let Ok(apps) = scan_rx.recv().await {
                let count = apps.len();
                let _ = this.update(cx, |view, cx| {
                    view.engine.update_provider_items(APPS_PROVIDER_ID, apps);
                    view.is_scanning = false;
                    view.status_toast = Some(format!("已刷新 {count} 个本机应用").into());
                    let query = view.input_state.read(cx).value().to_string();
                    view.refresh_results(&query);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn reload_config_and_plugins(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ref st) = self.storage {
            self.config = st.load_config();
        }
        self.apply_current_theme(window, cx);

        let mut hotkey_err: Option<String> = None;
        if let Some(ref mut hm) = self.hotkey_manager {
            let target = self
                .config
                .hotkey
                .as_deref()
                .and_then(HotkeyManager::parse_hotkey)
                .unwrap_or_else(HotkeyManager::default_hotkey);
            if let Err(err) = hm.set_hotkey(target) {
                hotkey_err = Some(err.to_string());
            }
        }
        if let Ok(mut guard) = self.clipboard_history.write() {
            guard.set_max_entries(self.config.max_clipboard_entries);
        }
        if self.config.clipboard_history_enabled {
            self.ensure_clipboard_watcher_started(cx);
        }
        self.re_register_all_providers();
        self.file_search.reload_config(&self.config);
        self.status_toast = Some(match hotkey_err {
            Some(err) => format!("配置已重载，但快捷键未生效: {err}").into(),
            None => "已热重载配置、主题、快捷键、文件索引与外部插件".into(),
        });
        let query = self.input_state.read(cx).value().to_string();
        self.refresh_results(&query);
        cx.notify();
    }

    fn launch_index(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.results.get(idx).cloned() else {
            return;
        };

        let mut should_hide = true;

        match &item.action {
            Action::LaunchApp { path, args } => {
                if let Err(err) = AppLauncher::launch_app(path, args) {
                    tracing::error!("启动应用失败 ({}): {err:#}", item.title);
                    self.status_toast = Some(format!("启动失败: {}", item.title).into());
                    should_hide = false;
                } else {
                    self.engine.record_launch(&item.id);
                    self.persist_usage();
                }
            }
            Action::OpenPath(path) => {
                if let Err(err) = AppLauncher::open_path(path) {
                    tracing::error!("打开路径失败 ({}): {err:#}", path.display());
                    self.status_toast = Some(format!("打开失败: {}", item.title).into());
                    should_hide = false;
                } else {
                    self.engine.record_launch(&item.id);
                    self.persist_usage();
                }
            }
            Action::RevealInFileManager(path) => {
                if let Err(err) = AppLauncher::reveal_in_file_manager(path) {
                    tracing::error!("定位路径失败 ({}): {err:#}", path.display());
                    self.status_toast = Some(format!("定位失败: {}", item.title).into());
                    should_hide = false;
                } else {
                    self.engine.record_launch(&item.id);
                    self.persist_usage();
                }
            }
            Action::OpenUrl(url) => {
                let safe_url = sanitize_url_for_open(url);
                cx.open_url(&safe_url);
                self.engine.record_launch(&item.id);
                self.persist_usage();
            }
            Action::CopyToClipboard(text) => match Clipboard::copy_text(text) {
                Ok(()) => {
                    self.status_toast = Some(format!("已复制: {text}").into());
                }
                Err(err) => {
                    tracing::error!("复制剪贴板失败: {err:#}");
                    self.status_toast = Some("复制剪贴板失败".into());
                    should_hide = false;
                }
            },
            Action::RunCommand { program, args } => {
                if let Err(err) = AppLauncher::run_command(program, args) {
                    tracing::error!("执行命令失败 ({program}): {err:#}");
                    self.status_toast = Some(format!("命令执行失败: {program}").into());
                    should_hide = false;
                } else {
                    self.engine.record_launch(&item.id);
                    self.persist_usage();
                }
            }
            Action::Internal(internal) => match internal {
                InternalAction::RescanApps => {
                    self.trigger_rescan_apps_background(cx);
                    should_hide = false;
                }
                InternalAction::RebuildFileIndex => {
                    if self.config.file_search.enabled {
                        self.file_index_status = FileIndexStatus::Indexing;
                        self.file_search.rebuild_index();
                        self.status_toast = Some("正在后台重建本地文件索引…".into());
                    } else {
                        self.status_toast = Some("本地文件索引已在配置中禁用".into());
                    }
                    should_hide = false;
                }
                InternalAction::ReloadConfig => {
                    self.reload_config_and_plugins(window, cx);
                    should_hide = false;
                }
                InternalAction::OpenSettings => {
                    self.open_settings(SettingsTab::General, window, cx);
                    return;
                }
                InternalAction::ConfigureHotkey => {
                    self.open_hotkey_recorder(window, cx);
                    return;
                }
                InternalAction::CycleTheme => {
                    self.cycle_theme(window, cx);
                    return;
                }
                InternalAction::OpenDataDir => {
                    if let Some(ref st) = self.storage {
                        let _ = st.ensure_dirs();
                        if let Err(err) = AppLauncher::open_directory(st.data_dir()) {
                            tracing::error!("打开配置目录失败: {err:#}");
                            self.status_toast = Some("打开配置目录失败".into());
                            should_hide = false;
                        }
                    } else {
                        self.status_toast = Some("无法定位配置目录".into());
                        should_hide = false;
                    }
                }
                InternalAction::ClearClipboardHistory => {
                    if let Ok(mut guard) = self.clipboard_history.write() {
                        guard.clear();
                    }
                    self.persist_clipboard_history();
                    self.status_toast = Some("已清空剪贴板历史".into());
                    let query = self.input_state.read(cx).value().to_string();
                    self.refresh_results(&query);
                    should_hide = false;
                }
                InternalAction::QuitApp => {
                    cx.quit();
                    return;
                }
            },
            Action::Noop => {
                should_hide = false;
            }
        }

        if should_hide {
            self.hide_window(window, cx);
        } else {
            cx.notify();
        }
    }

    fn launch_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.launch_index(self.selected_index, window, cx);
    }

    /// 执行当前选中项的副动作（`Cmd/Ctrl + Enter`：在文件管理器中定位高亮文件/应用）。
    fn launch_secondary_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.results.get(self.selected_index).cloned() else {
            return;
        };

        let target_action = item.secondary_action.clone().or_else(|| {
            Self::extract_item_path(&item).map(Action::RevealInFileManager)
        });

        match target_action {
            Some(Action::RevealInFileManager(path)) => {
                if let Err(err) = AppLauncher::reveal_in_file_manager(&path) {
                    tracing::error!("定位路径失败 ({}): {err:#}", path.display());
                    self.status_toast = Some(format!("定位失败: {}", item.title).into());
                    cx.notify();
                } else {
                    self.engine.record_launch(&item.id);
                    self.persist_usage();
                    self.hide_window(window, cx);
                }
            }
            Some(Action::OpenUrl(url)) => {
                let safe_url = sanitize_url_for_open(&url);
                cx.open_url(&safe_url);
                self.engine.record_launch(&item.id);
                self.persist_usage();
                self.hide_window(window, cx);
            }
            Some(Action::CopyToClipboard(text)) => {
                match Clipboard::copy_text(&text) {
                    Ok(()) => self.status_toast = Some(format!("已复制: {text}").into()),
                    Err(err) => {
                        tracing::error!("复制剪贴板失败: {err:#}");
                        self.status_toast = Some("复制剪贴板失败".into());
                    }
                }
                cx.notify();
            }
            _ => self.launch_selected(window, cx),
        }
    }

    /// 复制当前选中文件/应用的完整本地路径（`Cmd/Ctrl + Shift + C`）。
    fn copy_selected_path(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = self.results.get(self.selected_index) else {
            return false;
        };
        let Some(path) = Self::extract_item_path(item) else {
            return false;
        };
        let path_str = path.to_string_lossy().into_owned();
        match Clipboard::copy_text(&path_str) {
            Ok(()) => {
                self.status_toast = Some(format!("已复制路径: {path_str}").into());
            }
            Err(err) => {
                tracing::error!("复制路径失败: {err:#}");
                self.status_toast = Some("复制路径失败".into());
            }
        }
        cx.notify();
        true
    }

    fn extract_item_path(item: &SearchItem) -> Option<PathBuf> {
        match &item.action {
            Action::OpenPath(p) | Action::RevealInFileManager(p) => Some(p.clone()),
            Action::LaunchApp { path, .. } => Some(path.clone()),
            _ => match &item.secondary_action {
                Some(Action::OpenPath(p) | Action::RevealInFileManager(p)) => Some(p.clone()),
                _ => None,
            },
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let ctrl = event.keystroke.modifiers.control;
        let cmd = event.keystroke.modifiers.platform;
        let shift = event.keystroke.modifiers.shift;

        match self.view_mode {
            ViewMode::RecordingHotkey { .. } => {
                self.handle_hotkey_recording_key_down(event, window, cx);
                cx.stop_propagation();
                return;
            }
            ViewMode::Settings(_) => {
                if (cmd || ctrl) && !shift && key == "," {
                    self.close_settings(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if key == "escape" && !cmd && !ctrl && !shift {
                    let exclude_val = self.exclude_dir_input.read(cx).value().to_string();
                    if !exclude_val.is_empty() {
                        self.exclude_dir_input
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        cx.notify();
                    } else {
                        self.close_settings(window, cx);
                    }
                    cx.stop_propagation();
                }
                return;
            }
            ViewMode::Search => {}
        }

        // Cmd/Ctrl + ,：打开偏好设置面板
        if (cmd || ctrl) && !shift && key == "," {
            self.open_settings(SettingsTab::General, window, cx);
            cx.stop_propagation();
            return;
        }

        // Cmd/Ctrl + Shift + C：复制当前选中文件或应用的完整本地路径
        if (cmd || ctrl) && shift && key.eq_ignore_ascii_case("c") {
            if self.copy_selected_path(cx) {
                cx.stop_propagation();
                return;
            }
        }

        // Cmd/Ctrl + Enter：在系统文件管理器中定位当前选中文件或应用
        if (cmd || ctrl) && !shift && key == "enter" {
            if !event.is_held {
                self.launch_secondary_selected(window, cx);
            }
            cx.stop_propagation();
            return;
        }

        // 支持 Cmd/Ctrl + 1..9 快捷直达前 9 条结果
        if (cmd || ctrl) && key.len() == 1 {
            if let Some(digit) = key.chars().next().and_then(|c| c.to_digit(10)) {
                if (1..=9).contains(&digit) {
                    let target_idx = (digit - 1) as usize;
                    if target_idx < self.results.len() {
                        if !event.is_held {
                            self.launch_index(target_idx, window, cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                }
            }
        }

        match (key, ctrl) {
            ("down", false) | ("n", true) => {
                self.move_selection(1, cx);
                cx.stop_propagation();
            }
            ("up", false) | ("p", true) => {
                self.move_selection(-1, cx);
                cx.stop_propagation();
            }
            ("enter", false) => {
                if !event.is_held {
                    self.launch_selected(window, cx);
                }
                cx.stop_propagation();
            }
            ("escape", false) => {
                let current = self.input_state.read(cx).value().to_string();
                if current.is_empty() {
                    self.hide_window(window, cx);
                } else {
                    self.reset_and_focus(window, cx);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn render_hotkey_recorder(&self, palette: UiPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let current_label = self.current_hotkey_label();
        let current_spec = self.current_hotkey_spec();
        let default_label = HotkeyManager::default_display_label();

        let preset_chips = HotkeyManager::preset_specs()
            .iter()
            .enumerate()
            .map(|(idx, &(spec, desc))| {
                let label = HotkeyManager::display_label_for_spec(spec);
                let is_active = current_spec
                    .as_deref()
                    .and_then(HotkeyManager::parse_hotkey)
                    == HotkeyManager::parse_hotkey(spec);
                let spec_owned = spec.to_string();
                let is_default = HotkeyManager::parse_hotkey(spec)
                    == Some(HotkeyManager::default_hotkey());

                div()
                    .id(("hotkey-preset", idx))
                    .px_3()
                    .py_2()
                    .rounded(px(8.))
                    .bg(if is_active {
                        palette.card_active_bg
                    } else {
                        palette.card_bg
                    })
                    .border_1()
                    .border_color(if is_active {
                        palette.accent
                    } else {
                        palette.card_border
                    })
                    .cursor_pointer()
                    .hover(move |s| s.bg(palette.pill_hover_bg).border_color(palette.accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.apply_hotkey_spec(&spec_owned, is_default, window, cx);
                    }))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child(label),
                            )
                            .when(is_active, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(palette.accent)
                                        .child("当前"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(desc),
                    )
            })
            .collect::<Vec<_>>();

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                }),
            )
            // 实时按键录制框
            .child(
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .rounded(px(10.))
                    .bg(palette.card_bg)
                    .border_1()
                    .border_color(palette.accent)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("正在监听键盘 · 请直接按下新的组合键"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(format!(
                                "当前快捷键：{current_label} · 至少包含一个修饰键（或 F1–F12），按下即刻生效"
                            )),
                    ),
            )
            // 冲突或非法按键提示
            .when_some(self.hotkey_error.clone(), |el, err| {
                el.child(
                    div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded(px(8.))
                        .bg(palette.error_bg)
                        .border_1()
                        .border_color(palette.error_border)
                        .text_xs()
                        .text_color(palette.error_text)
                        .child(err),
                )
            })
            // 一键常用预设
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_secondary)
                            .child("常用预设（点击直接切换）："),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(preset_chips),
                    ),
            )
            // 底部操作按钮
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt_1()
                    .child(
                        div()
                            .id("hotkey-reset-default")
                            .px_3()
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(palette.pill_bg)
                            .border_1()
                            .border_color(palette.pill_border)
                            .text_xs()
                            .text_color(palette.text_primary)
                            .cursor_pointer()
                            .hover(move |s| {
                                s.bg(palette.pill_hover_bg).border_color(palette.accent)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_hotkey_to_default(window, cx);
                            }))
                            .child(format!("恢复默认 ({default_label})")),
                    )
                    .child(
                        div()
                            .id("hotkey-cancel")
                            .px_3()
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(palette.pill_bg)
                            .border_1()
                            .border_color(palette.pill_border)
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .cursor_pointer()
                            .hover(move |s| {
                                s.bg(palette.pill_hover_bg).text_color(palette.text_primary)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_hotkey_recorder(window, cx);
                            }))
                            .child("取消 (Esc)"),
                    ),
            )
    }

    fn render_fallback_badge(icon_name: IconName, palette: UiPalette) -> AnyElement {
        div()
            .w(px(28.))
            .h(px(28.))
            .rounded(px(6.))
            .bg(palette.badge_bg)
            .flex()
            .items_center()
            .justify_center()
            .text_color(palette.badge_icon)
            .child(Icon::new(icon_name))
            .into_any_element()
    }

    fn render_item_icon(&self, item: &SearchItem, palette: UiPalette) -> AnyElement {
        match &item.icon {
            IconSource::FilePath(path) if is_gpui_supported_image(path) => img(path.clone())
                .w(px(28.))
                .h(px(28.))
                .rounded(px(6.))
                .object_fit(ObjectFit::Contain)
                .image_cache(&self.icon_cache)
                .with_loading(move || Self::render_fallback_badge(IconName::SquareTerminal, palette))
                .with_fallback(move || {
                    Self::render_fallback_badge(IconName::SquareTerminal, palette)
                })
                .into_any_element(),
            IconSource::Builtin(name) if name == "globe" => {
                Self::render_fallback_badge(IconName::Globe, palette)
            }
            IconSource::Builtin(name) if name == "calculator" => {
                Self::render_fallback_badge(IconName::Copy, palette)
            }
            IconSource::Builtin(name) if name == "settings" => {
                Self::render_fallback_badge(IconName::Settings, palette)
            }
            IconSource::Builtin(name) if name == "folder" => {
                Self::render_fallback_badge(IconName::Folder, palette)
            }
            IconSource::Builtin(name) if name == "file" => {
                Self::render_fallback_badge(IconName::File, palette)
            }
            IconSource::FilePath(_) | IconSource::Rgba { .. } | IconSource::Builtin(_) => {
                Self::render_fallback_badge(IconName::SquareTerminal, palette)
            }
            IconSource::None => Self::render_fallback_badge(IconName::Search, palette),
        }
    }

    fn render_row(
        &self,
        idx: usize,
        item: &SearchItem,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_selected = idx == self.selected_index;
        let bg = if is_selected {
            palette.row_selected_bg
        } else {
            transparent_black().into()
        };
        let border = if is_selected {
            palette.row_selected_border
        } else {
            transparent_black().into()
        };

        let subtitle: SharedString = item.subtitle.clone().unwrap_or_default().into();
        let title: SharedString = item.title.clone().into();
        let icon_element = self.render_item_icon(item, palette);

        let kind_label: SharedString = if let Some(ref badge) = item.badge {
            badge.clone().into()
        } else {
            match &item.action {
                Action::LaunchApp { .. } => "应用",
                Action::OpenPath(_) => match &item.icon {
                    IconSource::Builtin(name) if name == "folder" => "目录",
                    _ => "文件",
                },
                Action::RevealInFileManager(_) => "定位",
                Action::OpenUrl(_) => "网页",
                Action::CopyToClipboard(_) => "复制",
                Action::RunCommand { .. } => "命令",
                Action::Internal(_) => "系统",
                Action::Noop => "信息",
            }
            .into()
        };
        let shortcut_hint: Option<SharedString> = if idx < 9 {
            Some(format!("⌘{}", idx + 1).into())
        } else {
            None
        };

        div()
            .id(("result-row", idx))
            .h(px(48.))
            .w_full()
            .px_3()
            .rounded(px(8.))
            .bg(bg)
            .border_1()
            .border_color(border)
            .flex()
            .items_center()
            .gap_3()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.launch_index(idx, window, cx);
            }))
            .child(icon_element)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .truncate()
                            .child(title),
                    )
                    .when(!subtitle.is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .truncate()
                                .child(subtitle),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .px_2()
                            .py(px(2.))
                            .rounded(px(5.))
                            .bg(palette.pill_bg)
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(kind_label),
                    )
                    .when_some(shortcut_hint, |el, hint| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child(hint),
                        )
                    }),
            )
    }
}

impl Focusable for LauncherView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for LauncherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_dark = resolve_theme_mode(self.config.theme, window.appearance()).is_dark();
        let palette = UiPalette::for_mode(is_dark);

        let count = self.results.len();
        let selected_item = self.results.get(self.selected_index);
        let selected_has_path = selected_item
            .and_then(Self::extract_item_path)
            .is_some();
        let selected_is_url = selected_item
            .is_some_and(|item| matches!(item.action, Action::OpenUrl(_)));
        let selected_secondary_is_url = selected_item
            .is_some_and(|item| matches!(item.secondary_action, Some(Action::OpenUrl(_))));

        let status_left: SharedString = match self.view_mode {
            ViewMode::RecordingHotkey { .. } => "录制模式 · 已临时暂停原全局快捷键".into(),
            ViewMode::Settings(_) => {
                if let Some(ref toast) = self.status_toast {
                    toast.clone()
                } else {
                    "偏好设置 · 所有改动自动写入 config.json 并实时生效".into()
                }
            }
            ViewMode::Search => {
                if let Some(ref toast) = self.status_toast {
                    toast.clone()
                } else if self.is_file_searching {
                    "正在检索本地文件…".into()
                } else if self.is_scanning {
                    "正在后台索引本机应用…".into()
                } else {
                    let mut parts = vec![format!("共 {count} 项结果")];
                    if let Some(ms) = self.last_file_search_ms {
                        parts.push(format!("{ms}ms"));
                    }
                    match self.file_index_status {
                        FileIndexStatus::Ready { count: idx_count } if idx_count > 0 => {
                            parts.push(format!("文件索引 {}", format_compact_count(idx_count)));
                        }
                        FileIndexStatus::LoadingSnapshot => parts.push("正在加载文件快照…".into()),
                        FileIndexStatus::Indexing => parts.push("正在后台构建文件索引…".into()),
                        _ => {}
                    }
                    parts.join(" · ").into()
                }
            }
        };

        let footer_hints: &'static str = match self.view_mode {
            ViewMode::RecordingHotkey { .. } => "按下组合键保存 · Esc 取消",
            ViewMode::Settings(_) => {
                if cfg!(target_os = "macos") {
                    "修改自动保存 · ⌘, 或 Esc 返回搜索"
                } else {
                    "修改自动保存 · Ctrl+, 或 Esc 返回搜索"
                }
            }
            ViewMode::Search => {
                if selected_is_url {
                    if cfg!(target_os = "macos") {
                        "↵ 默认浏览器打开 · ⌘↵ 复制链接 · ⌘, 设置 · Esc 隐藏"
                    } else {
                        "↵ 默认浏览器打开 · Ctrl+↵ 复制链接 · Ctrl+, 设置 · Esc 隐藏"
                    }
                } else if selected_secondary_is_url {
                    if cfg!(target_os = "macos") {
                        "↵ 复制 · ⌘↵ 默认浏览器打开 · ⌘, 设置 · Esc 隐藏"
                    } else {
                        "↵ 复制 · Ctrl+↵ 默认浏览器打开 · Ctrl+, 设置 · Esc 隐藏"
                    }
                } else if selected_has_path {
                    if cfg!(target_os = "macos") {
                        "↵ 打开 · ⌘↵ 定位访达 · ⇧⌘C 复制路径 · ⌘, 设置"
                    } else {
                        "↵ 打开 · Ctrl+↵ 定位目录 · Ctrl+Shift+C 复制路径 · Ctrl+, 设置"
                    }
                } else if cfg!(target_os = "macos") {
                    "↵ 执行 · ⌘1-9 直达 · ↑↓ 选择 · ⌘, 设置 · Esc 隐藏"
                } else {
                    "↵ 执行 · Ctrl+1-9 直达 · ↑↓ 选择 · Ctrl+, 设置 · Esc 隐藏"
                }
            }
        };

        let header_el: AnyElement = match self.view_mode {
            ViewMode::RecordingHotkey { return_to_settings } => div()
                .w_full()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(palette.divider)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_color(palette.accent)
                                .child(Icon::new(IconName::Settings)),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("设置全局呼出快捷键"),
                        ),
                )
                .child(
                    div()
                        .id("hotkey-header-back")
                        .px_2()
                        .py(px(4.))
                        .rounded(px(6.))
                        .bg(palette.pill_bg)
                        .border_1()
                        .border_color(palette.pill_border)
                        .text_xs()
                        .text_color(palette.pill_text)
                        .cursor_pointer()
                        .hover(move |s| s.bg(palette.pill_hover_bg).text_color(palette.text_primary))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.cancel_hotkey_recorder(window, cx);
                        }))
                        .child(if return_to_settings { "返回设置" } else { "返回" }),
                )
                .into_any_element(),
            ViewMode::Settings(tab) => self.render_settings_header(tab, palette, cx),
            ViewMode::Search => div()
                .w_full()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(palette.divider)
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_color(palette.accent)
                        .child(Icon::new(IconName::Search)),
                )
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(&self.input_state).appearance(false)),
                )
                .child(
                    div()
                        .id("open-settings-button")
                        .px_2()
                        .py(px(4.))
                        .rounded(px(6.))
                        .bg(palette.pill_bg)
                        .border_1()
                        .border_color(palette.pill_border)
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(palette.pill_text)
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(palette.pill_hover_bg)
                                .border_color(palette.accent)
                                .text_color(palette.text_primary)
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings(SettingsTab::General, window, cx);
                        }))
                        .child(Icon::new(IconName::Settings))
                        .child("设置"),
                )
                .into_any_element(),
        };

        let body_el: AnyElement = match self.view_mode {
            ViewMode::RecordingHotkey { .. } => {
                self.render_hotkey_recorder(palette, cx).into_any_element()
            }
            ViewMode::Settings(tab) => self.render_settings_body(tab, palette, cx),
            ViewMode::Search => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .px_2()
                .py_2()
                .child(if count == 0 {
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(palette.text_muted)
                        .child(if self.is_file_searching {
                            "正在检索文件…"
                        } else if self.is_scanning {
                            "正在扫描本机应用…"
                        } else {
                            "未找到匹配的应用、文件或命令"
                        })
                        .into_any_element()
                } else {
                    uniform_list(
                        "link-start-results",
                        count,
                        cx.processor(
                            move |this, range: Range<usize>, _window: &mut Window, cx| {
                                range
                                    .filter_map(|idx| {
                                        let item = this.results.get(idx)?.clone();
                                        Some(this.render_row(idx, &item, palette, cx))
                                    })
                                    .collect()
                            },
                        ),
                    )
                    .size_full()
                    .track_scroll(&self.scroll_handle)
                    .into_any_element()
                })
                .into_any_element(),
        };

        div()
            .id("link-start-root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.surface)
            .text_color(cx.theme().foreground)
            .border_1()
            .border_color(palette.outer_border)
            .rounded(px(12.))
            .overflow_hidden()
            .child(header_el)
            .child(body_el)
            // 底部极简状态栏
            .child(
                div()
                    .w_full()
                    .h(px(34.))
                    .px_4()
                    .border_t_1()
                    .border_color(palette.divider)
                    .bg(palette.footer_bg)
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .child(status_left)
                    .child(footer_hints),
            )
    }
}

pub(crate) fn format_compact_count(count: usize) -> String {
    if count >= 10_000 {
        format!("{:.1}万", count as f64 / 10_000.0)
    } else {
        format!("{count}")
    }
}

fn is_gpui_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|ext| {
            matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "ico" | "svg" | "gif" | "bmp" | "tif" | "tiff"
            )
        })
}
