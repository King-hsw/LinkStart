use gpui_kit::component::{
    ActiveTheme, Icon, IconName,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent, Render, ScrollStrategy,
    SharedString, Subscription, UniformListScrollHandle, Window, div, px, rgb, uniform_list,
};
use link_start_core::{
    Action, BuiltinCommandsProvider, CalculatorProvider, ClipboardHistory,
    ClipboardHistoryProvider, CustomCommandsProvider, DevToolsProvider, IconSource, InternalAction,
    SearchEngine, SearchItem, WebSearchProvider,
};
use link_start_sys::scanner::APPS_PROVIDER_ID;
use link_start_sys::{
    AppConfig, AppLauncher, AppScanner, Clipboard, ClipboardWatcher, FileSearchProvider, Storage,
    discover_plugins,
};
use std::ops::Range;
use std::sync::{Arc, RwLock};
use std::time::Duration;

/// Link Start 主启动器视图（极薄展示与键盘交互外壳，业务逻辑全部委托给 core/sys）。
pub struct LauncherView {
    focus_handle: FocusHandle,
    engine: SearchEngine,
    storage: Option<Storage>,
    config: AppConfig,
    clipboard_history: Arc<RwLock<ClipboardHistory>>,
    input_state: Entity<InputState>,
    results: Vec<SearchItem>,
    selected_index: usize,
    is_scanning: bool,
    is_hidden: bool,
    status_toast: Option<SharedString>,
    scroll_handle: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl LauncherView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let input_state = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Link Start · 搜索应用、算式（如 128*3.5）或链接")
        });

        // 启动时默认聚焦顶部搜索框
        window.focus(&input_state.read(cx).focus_handle(cx), cx);

        let storage = Storage::default_location().ok();
        let config = storage
            .as_ref()
            .map(Storage::load_config)
            .unwrap_or_default();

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

        let input_sub = cx.subscribe_in(&input_state, window, |this, state, event, window, cx| {
            match event {
                InputEvent::Change => {
                    this.status_toast = None;
                    let query = state.read(cx).value().to_string();
                    this.refresh_results(&query);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.launch_selected(window, cx);
                }
                _ => {}
            }
        });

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

        // 若启用剪贴板历史，启动后台变更监听并异步持久化
        if config.clipboard_history_enabled {
            let clip_rx = ClipboardWatcher::start(Duration::from_millis(800));
            cx.spawn(async move |this, cx| {
                while let Ok(text) = clip_rx.recv().await {
                    let _ = this.update(cx, |view, cx| {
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

        Self {
            focus_handle,
            engine,
            storage,
            config,
            clipboard_history,
            input_state,
            results: Vec::new(),
            selected_index: 0,
            is_scanning: true,
            is_hidden: false,
            status_toast: None,
            scroll_handle: UniformListScrollHandle::new(),
            _subscriptions: vec![input_sub],
        }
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
        engine.register_provider(Arc::new(FileSearchProvider::new(
            config.search_dirs.clone(),
        )));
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

    /// 供全局快捷键调用：按显式隐藏状态切换，避免依赖 Windows 上不可靠的窗口激活状态。
    pub fn toggle_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_hidden {
            self.is_hidden = false;
            self.reset_and_focus(window, cx);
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
        self.is_hidden = true;
        self.status_toast = None;
        self.input_state
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.refresh_results("");
        // Windows 上 GPUI 的 cx.hide() 是空实现，需调用窗口级 minimize 才能真正隐藏；
        // macOS 仍由 cx.hide() 处理，两者同时调用可跨平台生效。
        cx.hide();
        window.minimize_window();
    }

    fn refresh_results(&mut self, query: &str) {
        self.results = self.engine.search(query, Some(self.config.max_results));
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

    fn persist_clipboard_history(&self) {
        if let Some(ref st) = self.storage {
            if let Ok(guard) = self.clipboard_history.read() {
                if let Err(err) = st.save_clipboard_history(&guard) {
                    tracing::warn!("保存剪贴板历史失败: {err:#}");
                }
            }
        }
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
            Action::OpenUrl(url) => {
                cx.open_url(url);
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
                    should_hide = false;
                }
                InternalAction::ReloadConfig => {
                    if let Some(ref st) = self.storage {
                        self.config = st.load_config();
                    }
                    self.engine.retain_static_providers(&[APPS_PROVIDER_ID]);
                    Self::register_providers_into(
                        &mut self.engine,
                        self.storage.as_ref(),
                        &self.config,
                        &self.clipboard_history,
                    );
                    self.status_toast = Some("已热重载配置与外部插件".into());
                    let query = self.input_state.read(cx).value().to_string();
                    self.refresh_results(&query);
                    should_hide = false;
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

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let ctrl = event.keystroke.modifiers.control;
        let cmd = event.keystroke.modifiers.platform;

        // 支持 Cmd/Ctrl + 1..9 快捷直达前 9 条结果
        if (cmd || ctrl) && key.len() == 1 {
            if let Some(digit) = key.chars().next().and_then(|c| c.to_digit(10)) {
                if (1..=9).contains(&digit) {
                    let target_idx = (digit - 1) as usize;
                    if target_idx < self.results.len() {
                        self.launch_index(target_idx, window, cx);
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
                self.launch_selected(window, cx);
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

    fn render_row(&self, idx: usize, item: &SearchItem, cx: &mut Context<Self>) -> impl IntoElement {
        let is_selected = idx == self.selected_index;
        let bg = if is_selected {
            rgb(0x2a2f3d)
        } else {
            rgb(0x181a20)
        };
        let border = if is_selected {
            rgb(0x4c78ff)
        } else {
            rgb(0x181a20)
        };

        let subtitle: SharedString = item.subtitle.clone().unwrap_or_default().into();
        let title: SharedString = item.title.clone().into();

        // 图标优雅降级：按类型渲染清晰图标，避免跨平台 .icns/.ico 解码阻塞或 panic
        let icon_badge = match &item.icon {
            IconSource::Builtin(name) if name == "globe" => Icon::new(IconName::Globe),
            IconSource::Builtin(name) if name == "calculator" => Icon::new(IconName::Copy),
            IconSource::Builtin(name) if name == "settings" => Icon::new(IconName::Settings),
            IconSource::Builtin(name) if name == "folder" => Icon::new(IconName::Folder),
            IconSource::Builtin(name) if name == "file" => Icon::new(IconName::File),
            IconSource::FilePath(_) | IconSource::Rgba { .. } | IconSource::Builtin(_) => {
                Icon::new(IconName::SquareTerminal)
            }
            IconSource::None => Icon::new(IconName::Search),
        };

        let (kind_label, shortcut_hint): (&'static str, Option<SharedString>) = (
            match &item.action {
                Action::LaunchApp { .. } => "应用",
                Action::OpenPath(p) if p.is_dir() => "目录",
                Action::OpenPath(_) => "文件",
                Action::OpenUrl(_) => "网页",
                Action::CopyToClipboard(_) => "复制",
                Action::RunCommand { .. } => "命令",
                Action::Internal(_) => "系统",
                Action::Noop => "信息",
            },
            if idx < 9 {
                Some(format!("⌘{}", idx + 1).into())
            } else {
                None
            },
        );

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
            .child(
                div()
                    .w(px(28.))
                    .h(px(28.))
                    .rounded(px(6.))
                    .bg(rgb(0x242834))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(0x9fb4ff))
                    .child(icon_badge),
            )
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
                            .text_color(rgb(0xf3f5f9))
                            .truncate()
                            .child(title),
                    )
                    .when(!subtitle.is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(rgb(0x8c93a4))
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
                            .bg(rgb(0x232733))
                            .text_xs()
                            .text_color(rgb(0x9aa3b8))
                            .child(kind_label),
                    )
                    .when_some(shortcut_hint, |el, hint| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(rgb(0x6c7385))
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.results.len();
        let status_left: SharedString = if let Some(ref toast) = self.status_toast {
            toast.clone()
        } else if self.is_scanning {
            "正在后台索引本机应用…".into()
        } else {
            format!("共 {count} 项结果").into()
        };

        div()
            .id("link-start-root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x181a20))
            .text_color(cx.theme().foreground)
            .border_1()
            .border_color(rgb(0x2e3340))
            .rounded(px(12.))
            .overflow_hidden()
            // 顶部搜索栏
            .child(
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(0x282c37))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(rgb(0x6e8cff))
                            .child(Icon::new(IconName::Search)),
                    )
                    .child(div().flex_1().child(Input::new(&self.input_state))),
            )
            // 中部结果列表
            .child(
                div()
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
                            .text_color(rgb(0x7c8496))
                            .child(if self.is_scanning {
                                "正在扫描本机应用…"
                            } else {
                                "未找到匹配的应用或命令"
                            })
                            .into_any_element()
                    } else {
                        uniform_list(
                            "link-start-results",
                            count,
                            cx.processor(
                                |this, range: Range<usize>, _window: &mut Window, cx| {
                                    range
                                        .filter_map(|idx| {
                                            let item = this.results.get(idx)?.clone();
                                            Some(this.render_row(idx, &item, cx))
                                        })
                                        .collect()
                                },
                            ),
                        )
                        .size_full()
                        .track_scroll(&self.scroll_handle)
                        .into_any_element()
                    }),
            )
            // 底部极简状态栏
            .child(
                div()
                    .w_full()
                    .h(px(34.))
                    .px_4()
                    .border_t_1()
                    .border_color(rgb(0x282c37))
                    .bg(rgb(0x14161b))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(0x8c93a4))
                    .child(status_left)
                    .child("↵ 执行 · ⌘1-9 直达 · ↑↓/Ctrl+N/P 选择 · Esc 隐藏"),
            )
    }
}
