use crate::assets::APP_LOGO_ASSET;
use gpui_kit::component::{
    ActiveTheme, Icon, IconName, Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, BoxShadow, Context, DispatchPhase, Entity,
    FocusHandle, Focusable, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels, Point, Render, RetainAllImageCache, Rgba, ScrollStrategy,
    SharedString, SpringConfig, SpringState, Subscription, UniformListScrollHandle, Window,
    WindowAppearance, WindowControlArea, canvas, div, ease_out_quint, hsla, img, point,
    pulsating_between, px, rgba, transparent_black, uniform_list,
};
#[cfg(not(target_os = "macos"))]
use gpui_kit::size;
use link_start_core::{
    Action, BuiltinCommandsProvider, CalculatorProvider, ClipboardHistory,
    ClipboardHistoryProvider, CustomCommandsProvider, DevToolsProvider, FileQuery, FileQueryMode,
    IconSource, InternalAction, SearchEngine, SearchItem, SearchTemplate, WebSearchProvider,
    detect_url, sanitize_url_for_open,
};
use link_start_sys::scanner::APPS_PROVIDER_ID;
#[cfg(target_os = "macos")]
use link_start_sys::TopAnchoredWindow;
use link_start_sys::{
    AppConfig, AppLauncher, AppScanner, Clipboard, ClipboardWatcher, FileIndexStatus,
    FileSearchEvent, FileSearchService, HotkeyManager, Storage, ThemePreference, discover_plugins,
};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

pub(crate) const LAUNCHER_WIDTH: f32 = 680.0;
/// 悬浮窗投影预留的透明边距（逻辑像素）：窗口实际尺寸 = 卡片尺寸 + 2 × 该值。
/// 仅 Windows 启用（窗口逐像素透明且无系统投影）；macOS 由系统提供窗口阴影，Linux 保持不透明窗口。
#[cfg(target_os = "windows")]
pub(crate) const WINDOW_SHADOW_MARGIN: f32 = 12.0;
#[cfg(not(target_os = "windows"))]
pub(crate) const WINDOW_SHADOW_MARGIN: f32 = 0.0;
pub(crate) const SEARCH_BAR_HEIGHT: f32 = 60.0;
/// 仅包含搜索栏（含上下 1px 边框）的紧凑高度：打开程序时不展示下拉框。
pub(crate) const COMPACT_HEIGHT: f32 = 62.0;
/// 紧凑状态下存在瞬态提示条（Toast）时的高度，提示消失后自动平滑收回至 `COMPACT_HEIGHT`。
pub(crate) const COMPACT_TOAST_HEIGHT: f32 = 94.0;
const ROW_OUTER_HEIGHT: f32 = 52.0;
const ROW_INNER_HEIGHT: f32 = 48.0;
const LIST_VERTICAL_PADDING: f32 = 16.0;
const MAX_VISIBLE_ROWS: usize = 7;
const FOOTER_HEIGHT: f32 = 36.0;
const EMPTY_BODY_HEIGHT: f32 = 128.0;
pub(crate) const MAX_DROPDOWN_WINDOW_HEIGHT: f32 = SEARCH_BAR_HEIGHT
    + 2.0
    + 1.0
    + (MAX_VISIBLE_ROWS as f32 * ROW_OUTER_HEIGHT + LIST_VERTICAL_PADDING)
    + FOOTER_HEIGHT;
pub(crate) const SETTINGS_WINDOW_HEIGHT: f32 = 508.0;
pub(crate) const HOTKEY_WINDOW_HEIGHT: f32 = 428.0;

/// 临界微欠阻尼物理弹簧（ζ ≈ 0.93，~190ms 收敛）：展开/收起利落顺滑，连续键入时保留动量无顿挫。
const WINDOW_HEIGHT_SPRING: SpringConfig = SpringConfig::new(560.0, 44.0, 1.0);
const TOAST_AUTO_DISMISS: Duration = Duration::from_millis(3200);

/// 自适应浅色 / 深色毛玻璃配色板。
/// macOS 上配合 `WindowBackgroundAppearance::Blurred` 使用半透明着色层，
/// Windows / Linux 上自动使用不透明底色，确保三端视觉清晰一致。
#[derive(Clone, Copy)]
pub(crate) struct UiPalette {
    pub(crate) surface: Rgba,
    pub(crate) footer_bg: Rgba,
    pub(crate) outer_border: Rgba,
    pub(crate) outer_border_active: Rgba,
    pub(crate) divider: Rgba,
    pub(crate) row_selected_bg: Rgba,
    pub(crate) row_selected_border: Rgba,
    pub(crate) row_hover_bg: Rgba,
    pub(crate) row_active_bg: Rgba,
    pub(crate) text_primary: Rgba,
    pub(crate) text_secondary: Rgba,
    pub(crate) text_muted: Rgba,
    pub(crate) accent: Rgba,
    pub(crate) accent_soft: Rgba,
    pub(crate) pill_bg: Rgba,
    pub(crate) pill_border: Rgba,
    pub(crate) pill_hover_bg: Rgba,
    pub(crate) pill_active_bg: Rgba,
    pub(crate) pill_text: Rgba,
    pub(crate) keycap_bg: Rgba,
    pub(crate) keycap_border: Rgba,
    pub(crate) keycap_text: Rgba,
    pub(crate) badge_bg: Rgba,
    pub(crate) badge_selected_bg: Rgba,
    pub(crate) badge_icon: Rgba,
    pub(crate) card_bg: Rgba,
    pub(crate) card_active_bg: Rgba,
    pub(crate) card_border: Rgba,
    pub(crate) error_bg: Rgba,
    pub(crate) error_border: Rgba,
    pub(crate) error_text: Rgba,
    pub(crate) mode_file_bg: Rgba,
    pub(crate) mode_file_text: Rgba,
    pub(crate) mode_content_bg: Rgba,
    pub(crate) mode_content_text: Rgba,
    pub(crate) mode_clip_bg: Rgba,
    pub(crate) mode_clip_text: Rgba,
    pub(crate) mode_url_bg: Rgba,
    pub(crate) mode_url_text: Rgba,
    pub(crate) mode_tool_bg: Rgba,
    pub(crate) mode_tool_text: Rgba,
}

impl UiPalette {
    fn for_mode(is_dark: bool) -> Self {
        let translucent = cfg!(target_os = "macos");
        if is_dark {
            Self {
                surface: if translucent {
                    rgba(0x141720cc)
                } else {
                    rgba(0x171920ff)
                },
                footer_bg: if translucent {
                    rgba(0x0f1118bc)
                } else {
                    rgba(0x12141bff)
                },
                outer_border: rgba(0xffffff24),
                outer_border_active: rgba(0x7aa2ff68),
                divider: rgba(0xffffff16),
                row_selected_bg: rgba(0x5c85ff2e),
                row_selected_border: rgba(0x7aa2ff8c),
                row_hover_bg: rgba(0xffffff0c),
                row_active_bg: rgba(0x5c85ff42),
                text_primary: rgba(0xf4f6fbff),
                text_secondary: rgba(0x9ea7bdff),
                text_muted: rgba(0x788196ff),
                accent: rgba(0x7aa2ffff),
                accent_soft: rgba(0x7aa2ff28),
                pill_bg: rgba(0xffffff10),
                pill_border: rgba(0xffffff1c),
                pill_hover_bg: rgba(0x5c85ff28),
                pill_active_bg: rgba(0x5c85ff3d),
                pill_text: rgba(0xcad3e8ff),
                keycap_bg: rgba(0xffffff10),
                keycap_border: rgba(0xffffff20),
                keycap_text: rgba(0xb4bfd6ff),
                badge_bg: rgba(0xffffff12),
                badge_selected_bg: rgba(0x7aa2ff2e),
                badge_icon: rgba(0xa5b9ffff),
                card_bg: rgba(0xffffff0a),
                card_active_bg: rgba(0x5c85ff2c),
                card_border: rgba(0xffffff18),
                error_bg: rgba(0xd9534f2b),
                error_border: rgba(0xd9534faa),
                error_text: rgba(0xffb4b4ff),
                mode_file_bg: rgba(0x4c82ff2e),
                mode_file_text: rgba(0x99b9ffff),
                mode_content_bg: rgba(0x9b6dff2e),
                mode_content_text: rgba(0xc9b0ffff),
                mode_clip_bg: rgba(0x28c7962b),
                mode_clip_text: rgba(0x7ae8c4ff),
                mode_url_bg: rgba(0x22b8e82b),
                mode_url_text: rgba(0x80dfffff),
                mode_tool_bg: rgba(0xf59e0b2b),
                mode_tool_text: rgba(0xfcd37dff),
            }
        } else {
            Self {
                surface: if translucent {
                    rgba(0xf8f9fdd9)
                } else {
                    rgba(0xf7f8fcff)
                },
                footer_bg: if translucent {
                    rgba(0xebeff7c4)
                } else {
                    rgba(0xedeff6ff)
                },
                outer_border: rgba(0x0000001c),
                outer_border_active: rgba(0x2f68f666),
                divider: rgba(0x00000014),
                row_selected_bg: rgba(0x2f68f61f),
                row_selected_border: rgba(0x2f68f678),
                row_hover_bg: rgba(0x00000008),
                row_active_bg: rgba(0x2f68f630),
                text_primary: rgba(0x16181fff),
                text_secondary: rgba(0x525a6bff),
                text_muted: rgba(0x747d8fff),
                accent: rgba(0x2f68f6ff),
                accent_soft: rgba(0x2f68f61a),
                pill_bg: rgba(0x0000000b),
                pill_border: rgba(0x00000017),
                pill_hover_bg: rgba(0x2f68f61a),
                pill_active_bg: rgba(0x2f68f62c),
                pill_text: rgba(0x3a4252ff),
                keycap_bg: rgba(0xffffffb8),
                keycap_border: rgba(0x0000001a),
                keycap_text: rgba(0x475063ff),
                badge_bg: rgba(0x2f68f612),
                badge_selected_bg: rgba(0x2f68f626),
                badge_icon: rgba(0x2f68f6ff),
                card_bg: rgba(0xffffffa0),
                card_active_bg: rgba(0x2f68f61e),
                card_border: rgba(0x00000016),
                error_bg: rgba(0xd9383a18),
                error_border: rgba(0xd9383a80),
                error_text: rgba(0xb42318ff),
                mode_file_bg: rgba(0x2f68f61c),
                mode_file_text: rgba(0x2354d6ff),
                mode_content_bg: rgba(0x7c3aed1a),
                mode_content_text: rgba(0x6d28d9ff),
                mode_clip_bg: rgba(0x0d94881a),
                mode_clip_text: rgba(0x0f766eff),
                mode_url_bg: rgba(0x0284c71a),
                mode_url_text: rgba(0x0369a1ff),
                mode_tool_bg: rgba(0xd977061a),
                mode_tool_text: rgba(0xb45309ff),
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
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        // 清除 gpui-component Root 默认绘制的不透明底色：macOS 让原生毛玻璃层透出来，
        // Windows 让窗口四角保持透明，只显示应用自绘的 12px 圆角卡片（否则四角露出白底）。
        Theme::global_mut(cx).tokens.background = transparent_black().into();
    }
}

/// 搜索输入实时识别出的上下文模式，用于在搜索栏展示动态模式徽章与图标反馈。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ActiveQueryMode {
    Default,
    File,
    Content,
    Clipboard,
    Url,
    Tool,
    WebSearch(String),
}

impl ActiveQueryMode {
    fn tag_id(&self) -> usize {
        match self {
            Self::Default => 0,
            Self::File => 1,
            Self::Content => 2,
            Self::Clipboard => 3,
            Self::Url => 4,
            Self::Tool => 5,
            Self::WebSearch(_) => 6,
        }
    }
}

/// 设置面板分组标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsTab {
    #[default]
    General,
    WebSearch,
    FileSearch,
    Data,
}

impl SettingsTab {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::General => 0,
            Self::WebSearch => 1,
            Self::FileSearch => 2,
            Self::Data => 3,
        }
    }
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
    pub(crate) template_prefix_input: Entity<InputState>,
    pub(crate) template_name_input: Entity<InputState>,
    pub(crate) template_url_input: Entity<InputState>,
    pub(crate) editing_template_prefix: Option<String>,
    /// 已被模式徽章吞掉的查询前缀及对应模式（搜索模板 / 文件 / 正文 / 剪贴板）；输入框此后只承载查询词。
    active_chip: Option<(String, ActiveQueryMode)>,
    /// 程序内部同步调用 `input_state.set_value` 期间为 `true`，用于防止若底层在
    /// `set_value` 内同步派发 `InputEvent::Change` 导致 `refresh_results` 重复执行两遍。
    setting_input_value: bool,
    query_seq: u64,
    last_query_non_empty: bool,
    sync_results: Vec<SearchItem>,
    async_file_results: Vec<SearchItem>,
    results: Vec<SearchItem>,
    /// 收起下拉框期间短暂保留的末帧结果快照，配合弹簧窗口高度同步淡出，避免折叠瞬间白屏闪断。
    closing_results: Vec<SearchItem>,
    closing_selected_index: usize,
    selected_index: usize,
    /// 键盘导航后暂时屏蔽静态鼠标悬浮抢焦，待指针实际移动后再恢复悬停跟随。
    pointer_hover_enabled: bool,
    is_scanning: bool,
    is_file_searching: bool,
    last_file_search_ms: Option<u64>,
    is_hidden: bool,
    pub(crate) view_mode: ViewMode,
    pub(crate) confirm_reset_config: bool,
    clipboard_watcher_started: bool,
    hotkey_error: Option<SharedString>,
    pub(crate) status_toast: Option<SharedString>,
    toast_seq: u64,
    /// 动效世代计数器，用于精准触发入场/切换/选中条微动效。
    show_epoch: u64,
    dropdown_open_epoch: u64,
    selection_epoch: u64,
    view_transition_epoch: u64,
    /// 窗口高度物理弹簧状态（支持连续键入实时重定向并保持动量）。
    window_height_spring: SpringState,
    window_height_target: f32,
    window_height_last_step: Option<Instant>,
    window_height_animating: bool,
    /// 输入框内按下左键的起点（逻辑像素）与按下时输入是否为空：
    /// - 输入为空时任意方向越过阈值即可拖动窗口；
    /// - 输入非空时水平拖动优先保留给文本拖选，仅明显纵向拖拽才转为拖动窗口。
    input_drag_origin: Option<(Point<Pixels>, bool)>,
    /// Windows 上已激活的输入框窗口拖动会话（仅在越过拖动阈值后创建，松手/失焦立即清理）。
    #[cfg(target_os = "windows")]
    input_window_drag: Option<link_start_sys::WindowDrag>,
    #[cfg(target_os = "macos")]
    top_anchored_window: Option<TopAnchoredWindow>,
    pub(crate) icon_cache: Entity<RetainAllImageCache>,
    scroll_handle: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl LauncherView {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        hotkey_manager: Option<HotkeyManager>,
        hotkey_warning: Option<String>,
        start_in_background: bool,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let input_state = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Link Start · 输入应用、文件 (f)、正文 (g)、剪贴板 (cb)、网址或算式")
        });
        let exclude_dir_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入要排除的目录名（如 Movies），回车添加")
        });
        let template_prefix_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("前缀，如 bd"));
        let template_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("名称，如 百度"));
        let template_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("URL 模板，如 https://www.baidu.com/s?wd={query}")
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
        let activation_sub = cx.observe_window_activation(window, |this, window, cx| {
            // 失焦时务必清理可能残余的窗口拖动状态，防止系统取消鼠标捕获后下次划过触发跳变。
            if !window.is_window_active() {
                this.reset_input_drag();
            }
            // Windows 上 SW_HIDE 后 GPUI 仍可能补发一次 active=true 的激活回调，
            // 必须结合原生可见性判断，避免把已隐藏窗口的 is_hidden 误清为 false 导致热键二次失效。
            if window.is_window_active() && Self::native_window_visible(window) {
                this.is_hidden = false;
                cx.notify();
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

        let input_sub = cx.subscribe_in(&input_state, window, |this, state, event, window, cx| {
            // 注意：单行 InputState::enter 会调用 cx.propagate() 并排队发射 PressEnter，
            // 若在此处和 handle_key_down 同时响应回车，会导致同一按键执行两次（第二次会误打开重置后的首项）。
            // 因此 Enter 与 Cmd/Ctrl+Enter 统一由 handle_key_down 唯一处理。
            if matches!(event, InputEvent::Change) {
                if this.setting_input_value {
                    return;
                }
                this.clear_toast();
                let raw = state.read(cx).value().to_string();
                if this.active_chip.is_some() {
                    // 前缀已吞入模式徽章：输入框只承载查询词，检索时拼回 `<prefix> <词>`
                    let query = this.compose_query(&raw);
                    this.refresh_results(&query);
                } else if !state.read(cx).is_composing() {
                    if let Some((prefix, mode, rest)) =
                        consume_prefix_chip(&this.config.search_templates, &raw)
                    {
                        // 命中模式前缀：吞掉 `<prefix> `，输入框只保留查询词（退格到空可还原前缀）
                        this.active_chip = Some((prefix, mode));
                        this.set_search_input_value(&rest, window, cx);
                        let query = this.compose_query(&rest);
                        this.refresh_results(&query);
                    } else {
                        this.refresh_results(&raw);
                    }
                } else {
                    this.refresh_results(&raw);
                }
                cx.notify();
            }
        });

        let exclude_sub =
            cx.subscribe_in(&exclude_dir_input, window, |this, _state, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_exclude_dir_from_input(window, cx);
                }
            });

        let template_prefix_sub = cx.subscribe_in(
            &template_prefix_input,
            window,
            |this, _state, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_search_template_from_inputs(window, cx);
                }
            },
        );
        let template_name_sub = cx.subscribe_in(
            &template_name_input,
            window,
            |this, _state, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_search_template_from_inputs(window, cx);
                }
            },
        );
        let template_url_sub = cx.subscribe_in(
            &template_url_input,
            window,
            |this, _state, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_search_template_from_inputs(window, cx);
                }
            },
        );

        // 零轮询监听后台 L1/L2 文件检索事件与索引状态变更
        cx.spawn(async move |this, cx| {
            while let Ok(event) = file_rx.recv().await {
                let _ = this.update(cx, |view, cx| match event {
                    FileSearchEvent::Status(status) => {
                        let became_ready = matches!(status, FileIndexStatus::Ready { .. })
                            && !matches!(view.file_index_status, FileIndexStatus::Ready { .. });
                        view.file_index_status = status;
                        if became_ready {
                            let query = view.effective_query(cx);
                            if !query.trim().is_empty()
                                && FileQuery::parse(
                                    &query,
                                    view.config.file_search.mix_without_prefix,
                                )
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
                        if seq != view.query_seq || !view.last_query_non_empty {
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

        // 后台线程扫描本机应用，不阻塞首屏拉起；若此时输入框仍为空，仅静默更新索引不弹下拉框
        let scan_rx = AppScanner::scan_in_background();
        cx.spawn(async move |this, cx| {
            if let Ok(apps) = scan_rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.engine.update_provider_items(APPS_PROVIDER_ID, apps);
                    view.is_scanning = false;
                    view.refresh_if_active(cx);
                    cx.notify();
                });
            }
        })
        .detach();

        let initial_height = if hotkey_warning.is_some() {
            COMPACT_TOAST_HEIGHT
        } else {
            COMPACT_HEIGHT
        };

        #[cfg(target_os = "macos")]
        let top_anchored_window = Self::extract_top_anchored_window(window);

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
            template_prefix_input,
            template_name_input,
            template_url_input,
            editing_template_prefix: None,
            active_chip: None,
            setting_input_value: false,
            query_seq: 0,
            last_query_non_empty: false,
            sync_results: Vec::new(),
            async_file_results: Vec::new(),
            results: Vec::new(),
            closing_results: Vec::new(),
            closing_selected_index: 0,
            selected_index: 0,
            pointer_hover_enabled: true,
            is_scanning: true,
            is_file_searching: false,
            last_file_search_ms: None,
            is_hidden: start_in_background,
            view_mode: ViewMode::Search,
            confirm_reset_config: false,
            clipboard_watcher_started: false,
            hotkey_error: None,
            status_toast: None,
            toast_seq: 0,
            show_epoch: 1,
            dropdown_open_epoch: 0,
            selection_epoch: 0,
            view_transition_epoch: 0,
            window_height_spring: SpringState {
                position: initial_height,
                velocity: 0.0,
            },
            window_height_target: initial_height,
            window_height_last_step: None,
            window_height_animating: false,
            input_drag_origin: None,
            #[cfg(target_os = "windows")]
            input_window_drag: None,
            #[cfg(target_os = "macos")]
            top_anchored_window,
            icon_cache: RetainAllImageCache::new(cx),
            scroll_handle: UniformListScrollHandle::new(),
            _subscriptions: vec![
                input_sub,
                exclude_sub,
                template_prefix_sub,
                template_name_sub,
                template_url_sub,
                appearance_sub,
                activation_sub,
            ],
        };

        if let Some(warning) = hotkey_warning {
            view.set_toast(warning, cx);
        }

        if view.config.clipboard_history_enabled {
            view.ensure_clipboard_watcher_started(cx);
        }

        view
    }

    #[cfg(target_os = "macos")]
    fn extract_top_anchored_window(window: &Window) -> Option<TopAnchoredWindow> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::AppKit(appkit) => unsafe {
                TopAnchoredWindow::from_ns_view(appkit.ns_view.as_ptr())
            },
            _ => None,
        }
    }

    /// 提取 Windows 顶层窗口 HWND，用于后台常驻时原生隐藏/恢复窗口。
    #[cfg(target_os = "windows")]
    fn current_hwnd(window: &Window) -> Option<isize> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
            _ => None,
        }
    }

    /// Windows 首次激活前执行一次性原生窗口调整（清除任务栏样式与系统圆角/投影）。
    #[cfg(target_os = "windows")]
    pub(crate) fn tune_windows_window(window: &Window) {
        if let Some(hwnd) = Self::current_hwnd(window) {
            link_start_sys::tune_launcher_window(hwnd);
        }
    }

    /// 在输入框区域按下左键时记录起点；真正的点击 / 文本选择仍由输入框正常处理。
    pub(crate) fn on_input_mouse_down(&mut self, position: Point<Pixels>, cx: &Context<Self>) {
        let input_is_empty = self.input_state.read(cx).value().is_empty();
        self.input_drag_origin = Some((position, input_is_empty));
        #[cfg(target_os = "windows")]
        {
            // 仅在越过拖动阈值后再启动窗口拖动，避免单击或文本拖选误留旧坐标。
            self.input_window_drag = None;
        }
    }

    fn is_input_drag_tracking(&self) -> bool {
        #[cfg(target_os = "windows")]
        if self.input_window_drag.is_some() {
            return true;
        }
        self.input_drag_origin.is_some()
    }

    /// 窗口级鼠标移动跟踪（不受输入框 30px 区域裁剪，Windows 借助 GPUI 鼠标捕获持续跟随光标）：
    /// - 输入为空：任意方向位移 >= 4px 即可拖动窗口；
    /// - 输入非空：水平位移优先让位给文本拖选，仅明显纵向拖拽才转为拖动窗口。
    ///
    /// 返回 `true` 表示当前处于窗口拖动中，调用方应拦截事件避免输入框同时产生文本选区。
    pub(crate) fn on_window_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
    ) -> bool {
        if !self.is_input_drag_tracking() {
            return false;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.reset_input_drag();
            return false;
        }
        if let Some((origin, input_is_empty)) = self.input_drag_origin {
            let delta = event.position - origin;
            match classify_input_drag(delta.x.as_f32(), delta.y.as_f32(), input_is_empty) {
                InputDragDecision::Pending => return false,
                InputDragDecision::CancelForTextSelection => {
                    self.reset_input_drag();
                    return false;
                }
                InputDragDecision::StartWindowDrag => {
                    self.input_drag_origin = None;
                    #[cfg(not(target_os = "windows"))]
                    {
                        window.start_window_move();
                        return true;
                    }
                    #[cfg(target_os = "windows")]
                    {
                        self.input_window_drag =
                            Self::current_hwnd(window).and_then(link_start_sys::begin_window_drag);
                    }
                }
            }
        }
        #[cfg(target_os = "windows")]
        if let Some(drag) = self.input_window_drag.as_ref() {
            drag.move_to_cursor();
            return true;
        }
        let _ = window;
        false
    }

    /// 结束输入框拖动状态（松开左键、失焦或隐藏窗口时调用）。
    pub(crate) fn reset_input_drag(&mut self) {
        self.input_drag_origin = None;
        #[cfg(target_os = "windows")]
        {
            self.input_window_drag = None;
        }
    }

    /// 窗口当前是否在系统层面真实可见（Windows 以 `IsWindowVisible` 为准；其他平台沿用 GPUI 状态）。
    fn native_window_visible(window: &Window) -> bool {
        #[cfg(target_os = "windows")]
        {
            match Self::current_hwnd(window) {
                Some(hwnd) => link_start_sys::is_window_visible(hwnd),
                None => true,
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = window;
            true
        }
    }

    /// 设置自动淡出消失的瞬态提示条；在紧凑栏模式下会自动展开提示带并在到期后平滑收起。
    pub(crate) fn set_toast(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let my_seq = self.toast_seq;
        self.status_toast = Some(msg.into());

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_AUTO_DISMISS).await;
            let _ = this.update(cx, |view, cx| {
                if view.toast_seq == my_seq {
                    view.status_toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn clear_toast(&mut self) {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        self.status_toast = None;
    }

    /// 根据当前视图模式、输入状态和结果数量计算目标窗口高度。
    fn desired_window_height(&self, cx: &Context<Self>) -> f32 {
        match self.view_mode {
            ViewMode::Settings(_) => SETTINGS_WINDOW_HEIGHT,
            ViewMode::RecordingHotkey { .. } => HOTKEY_WINDOW_HEIGHT,
            ViewMode::Search => {
                let show_dropdown = self.should_show_search_dropdown(cx);
                if !show_dropdown {
                    if self.status_toast.is_some() {
                        COMPACT_TOAST_HEIGHT
                    } else {
                        COMPACT_HEIGHT
                    }
                } else if self.results.is_empty() {
                    SEARCH_BAR_HEIGHT + 2.0 + 1.0 + EMPTY_BODY_HEIGHT + FOOTER_HEIGHT
                } else {
                    let visible_rows = self.results.len().min(MAX_VISIBLE_ROWS) as f32;
                    let list_h = visible_rows * ROW_OUTER_HEIGHT + LIST_VERTICAL_PADDING;
                    SEARCH_BAR_HEIGHT + 2.0 + 1.0 + list_h + FOOTER_HEIGHT
                }
            }
        }
    }

    /// 将当前期望窗口高度同步到弹簧控制器；`snap = true` 时立即到位（如隐藏复位）。
    pub(crate) fn sync_window_height(
        &mut self,
        snap: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.desired_window_height(cx);
        let target_changed = (target - self.window_height_target).abs() >= 0.5;
        self.window_height_target = target;

        if snap || cx.reduce_motion() {
            let needs_resize =
                (self.window_height_spring.position - target).abs() >= 0.5 || snap;
            self.window_height_spring = SpringState {
                position: target,
                velocity: 0.0,
            };
            self.window_height_animating = false;
            self.window_height_last_step = None;
            if target <= COMPACT_HEIGHT + 2.0 {
                self.closing_results.clear();
            }
            if needs_resize {
                self.apply_os_window_height(target, window, cx);
            }
            return;
        }

        if !target_changed && !self.window_height_animating {
            return;
        }

        if !self.window_height_animating {
            self.window_height_animating = true;
            self.window_height_last_step = Some(Instant::now());
            self.schedule_window_height_frame(window, cx);
        }
    }

    fn schedule_window_height_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_next_frame(window, |this, window, cx| {
            this.step_window_height(window, cx);
        });
    }

    fn step_window_height(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.window_height_animating {
            return;
        }

        let now = Instant::now();
        let dt = self
            .window_height_last_step
            .map(|prev| now.duration_since(prev).as_secs_f32())
            .unwrap_or(1.0 / 60.0)
            .clamp(0.004, 0.045);
        self.window_height_last_step = Some(now);

        self.window_height_spring = WINDOW_HEIGHT_SPRING.step(
            self.window_height_spring,
            self.window_height_target,
            dt,
        );

        let settled = WINDOW_HEIGHT_SPRING.is_settled(
            self.window_height_spring,
            self.window_height_target,
            0.75,
        );

        if settled {
            let final_h = self.window_height_target;
            self.window_height_spring = SpringState {
                position: final_h,
                velocity: 0.0,
            };
            self.window_height_animating = false;
            self.window_height_last_step = None;
            let cleared_snapshot = !self.closing_results.is_empty() && final_h <= COMPACT_HEIGHT + 2.0;
            if cleared_snapshot {
                self.closing_results.clear();
            }
            self.apply_os_window_height(final_h, window, cx);
            if cleared_snapshot {
                cx.notify();
            }
        } else {
            let next_h = self
                .window_height_spring
                .position
                .clamp(COMPACT_HEIGHT, SETTINGS_WINDOW_HEIGHT + 24.0);
            self.apply_os_window_height(next_h, window, cx);
            if !self.closing_results.is_empty() {
                cx.notify();
            }
            self.schedule_window_height_frame(window, cx);
        }
    }

    /// 跨平台调整窗口尺寸：
    /// - macOS：通过 `TopAnchoredWindow` 在主线程异步微任务中执行顶边锚定的 `NSWindow::setFrame:display:`，
    ///   既避免在渲染借用期间触发重入 panic，又彻底消除 AppKit 默认底边锚定导致的搜索栏跳动；
    /// - Windows / Linux：直接调用 `window.resize`（原生已保持左上角锚定）。
    fn apply_os_window_height(
        &mut self,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clamped_h = height.max(COMPACT_HEIGHT).round();
        // 窗口尺寸在卡片内容尺寸基础上加上四周投影留白；窗口原点不动，卡片顶边保持锚定。
        let window_width = LAUNCHER_WIDTH + WINDOW_SHADOW_MARGIN * 2.0;
        let window_height = clamped_h + WINDOW_SHADOW_MARGIN * 2.0;

        #[cfg(target_os = "macos")]
        {
            if self.top_anchored_window.is_none() {
                self.top_anchored_window = Self::extract_top_anchored_window(window);
            }
            if let Some(top_win) = self.top_anchored_window.clone() {
                cx.foreground_executor()
                    .spawn(async move {
                        top_win.set_content_size_top_anchored(
                            f64::from(window_width),
                            f64::from(window_height),
                        );
                    })
                    .detach();
                return;
            }
            let _ = (window, cx);
        }

        #[cfg(not(target_os = "macos"))]
        {
            let _ = cx;
            window.resize(size(px(window_width), px(window_height)));
        }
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
                        if view.refresh_if_active(cx)
                            || view.view_mode == ViewMode::Settings(SettingsTab::General)
                        {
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
        // Windows 以原生可见性为准：隐藏态无论 is_hidden 是否被激活回调污染，都应以当前真实显隐取反。
        #[cfg(target_os = "windows")]
        let should_show = !Self::native_window_visible(window);
        #[cfg(target_os = "linux")]
        let should_show = self.is_hidden;

        if should_show {
            self.is_hidden = false;
            self.show_epoch = self.show_epoch.wrapping_add(1);
            self.reset_and_focus(window, cx);
            // 拉起时直接确保窗口处于干净紧凑栏尺寸，不出现残留下拉框
            self.closing_results.clear();
            self.sync_window_height(true, window, cx);
            // macOS 上 cx.hide() 隐藏了整个 NSApplication，必须先调用 cx.activate(true)
            // 把应用拉回前台，再通过 window.activate_window() 置顶并聚焦窗口。
            // Windows 上常驻后台时窗口被原生 SW_HIDE 隐藏，需先 SW_SHOWNA 重新显示再激活。
            #[cfg(target_os = "windows")]
            if let Some(hwnd) = Self::current_hwnd(window) {
                link_start_sys::show_window_no_activate(hwnd);
            }
            cx.activate(true);
            window.activate_window();
            cx.notify();
        } else {
            self.hide_window(window, cx);
        }
    }

    /// 以编程方式更新顶部搜索框内容：`gpui-base` 的 `InputState::set_value` 内部会静默
    /// `InputEvent::Change`，调用方仍需按需手动刷新；同时在调用期间置位 `setting_input_value`
    /// 防止同步重入触发二次 `refresh_results`。
    fn set_search_input_value(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.setting_input_value = true;
        self.input_state
            .update(cx, |state, cx| state.set_value(value, window, cx));
        self.setting_input_value = false;
    }

    /// 重置搜索输入、清零结果并重新聚焦输入框。
    pub fn reset_and_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_toast();
        self.active_chip = None;
        self.set_search_input_value("", window, cx);
        self.refresh_results("");
        window.focus(&self.input_state.read(cx).focus_handle(cx), cx);
    }

    /// 组合被模式徽章吞掉的前缀：`active_chip` 存在且输入非空时拼回 `<prefix> <词>`。
    pub(crate) fn compose_query(&self, raw: &str) -> String {
        match &self.active_chip {
            Some((prefix, _)) if !raw.trim().is_empty() => format!("{prefix} {raw}"),
            _ => raw.to_string(),
        }
    }

    /// 徽章激活（已吞前缀）或已有查询词时为真；用于前缀命中瞬间立即显示模式徽章、清空按钮与 Esc 退回逻辑。
    pub(crate) fn has_active_query(&self, cx: &Context<Self>) -> bool {
        self.active_chip.is_some() || !self.input_state.read(cx).value().trim().is_empty()
    }

    /// 搜索结果下拉区是否应展开：
    /// - 剪贴板模式（`cb `）：即使关键词为空也立即展开并列出全部历史；
    /// - 其他模式徽章（`f ` / `g ` / 网页搜索模板）：先在搜索栏展示模式徽章，待输入关键词后再展开下拉区，
    ///   避免刚按空格吞入徽章就弹出空结果提示或引起窗口高度跳动；
    /// - 普通模式：输入框非空即展开。
    fn should_show_search_dropdown(&self, cx: &Context<Self>) -> bool {
        let raw_non_empty = !self.input_state.read(cx).value().trim().is_empty();
        match &self.active_chip {
            Some((_, ActiveQueryMode::Clipboard)) => true,
            Some(_) | None => raw_non_empty,
        }
    }

    /// 搜索模板变更（编辑/重命名/删除/重置/重载）后同步已激活的 `WebSearch` 模式徽章：
    /// - 前缀被重命名时自动跟随更新为新前缀与新名称；
    /// - 模板仍存在时同步刷新名称；
    /// - 模板已被删除时清空残留徽章，避免返回搜索页继续拼接失效前缀。
    pub(crate) fn sync_active_chip_with_templates(
        &mut self,
        renamed_prefix: Option<(&str, &str)>,
    ) {
        let Some((chip_prefix, ActiveQueryMode::WebSearch(_))) = self.active_chip.clone() else {
            return;
        };
        let lookup_prefix = match renamed_prefix {
            Some((old, new)) if chip_prefix.eq_ignore_ascii_case(old) => new,
            _ => chip_prefix.as_str(),
        };
        if let Some(tpl) = self
            .config
            .search_templates
            .iter()
            .find(|t| t.prefix.eq_ignore_ascii_case(lookup_prefix))
        {
            self.active_chip = Some((
                tpl.prefix.clone(),
                ActiveQueryMode::WebSearch(tpl.name.clone()),
            ));
        } else {
            self.active_chip = None;
        }
    }

    /// 若当前存在激活的搜索词或模式徽章（含 `cb ` 空关键词浏览），立即刷新结果列表并返回 `true`。
    /// 若已无激活查询但结果列表仍残留旧条目（例如对应模板徽章刚被删除），顺带清零结果。
    pub(crate) fn refresh_if_active(&mut self, cx: &Context<Self>) -> bool {
        if !self.has_active_query(cx) {
            if !self.results.is_empty() {
                self.refresh_results("");
            }
            return false;
        }
        let query = self.effective_query(cx);
        self.refresh_results(&query);
        true
    }

    /// 供结果刷新与模式判定使用的实际查询词（含被徽章吞掉的前缀）。
    pub(crate) fn effective_query(&self, cx: &Context<Self>) -> String {
        let raw = self.input_state.read(cx).value().to_string();
        self.compose_query(&raw)
    }

    /// 以编程方式填充搜索词（用于空状态快捷建议按钮），立即触发检索并聚焦输入框。
    fn apply_quick_query(
        &mut self,
        text: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = text.into();
        self.clear_toast();
        self.active_chip = None;
        // 快捷建议同样可能携带 `<prefix> <词>`：命中模式前缀时把前缀吞进徽章
        let refresh_query = if let Some((prefix, mode, rest)) =
            consume_prefix_chip(&self.config.search_templates, &query)
        {
            self.active_chip = Some((prefix, mode));
            // 关键词为空（如 `cb `）时按空查询刷新，剪贴板模式会直接列出全部历史
            let refresh_query = self.compose_query(&rest);
            self.set_search_input_value(&rest, window, cx);
            refresh_query
        } else {
            self.set_search_input_value(&query, window, cx);
            query
        };
        self.refresh_results(&refresh_query);
        window.focus(&self.input_state.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn hide_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_input_drag();
        if matches!(self.view_mode, ViewMode::RecordingHotkey { .. }) {
            self.cancel_hotkey_recorder(window, cx);
        }
        self.view_mode = ViewMode::Search;
        self.confirm_reset_config = false;
        self.is_hidden = true;
        self.clear_toast();
        self.closing_results.clear();
        self.active_chip = None;
        self.set_search_input_value("", window, cx);
        self.refresh_results("");
        self.closing_results.clear();
        // 隐藏时直接复位至紧凑搜索栏高度，保证下次热键唤起首帧即紧凑无闪动
        self.sync_window_height(true, window, cx);

        // macOS 上仅调用 cx.hide()（NSApplication::hide）即可隐藏并归还焦点给前一个应用，
        // 若再调用 window.minimize_window() 会把窗口最小化进 Dock，导致热键无法正常唤起；
        // Windows 上最小化会残留任务栏按钮，改为原生 SW_HIDE 彻底隐藏为后台常驻进程；
        // Linux 上 cx.hide() 无实际隐藏效果，保留最小化兜底。
        #[cfg(target_os = "macos")]
        {
            cx.hide();
        }
        #[cfg(target_os = "windows")]
        match Self::current_hwnd(window) {
            Some(hwnd) => link_start_sys::hide_window(hwnd),
            None => {
                cx.hide();
                window.minimize_window();
            }
        }
        #[cfg(target_os = "linux")]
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

        let msg = match save_err {
            Some(err) => format!("{status}，但写入配置失败: {err}"),
            None => status,
        };
        self.set_toast(msg, cx);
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
        self.view_transition_epoch = self.view_transition_epoch.wrapping_add(1);
        self.hotkey_error = None;
        self.clear_toast();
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
        self.view_transition_epoch = self.view_transition_epoch.wrapping_add(1);
        self.hotkey_error = None;
        if let Some(ref mut hm) = self.hotkey_manager {
            if let Err(err) = hm.resume() {
                self.set_toast(err.to_string(), cx);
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
                self.set_toast(msg, cx);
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
                self.view_transition_epoch = self.view_transition_epoch.wrapping_add(1);
                self.hotkey_error = None;
                let msg = match save_err {
                    Some(err) => format!("快捷键已切换为 {label}，但写入配置失败: {err}"),
                    None => format!("全局呼出快捷键已更换为 {label}"),
                };
                self.set_toast(msg, cx);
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
                    self.set_toast(msg, cx);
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

    /// 剪贴板徽章模式的结果刷新：按关键词过滤剪贴板历史并独占结果列表。
    fn show_clipboard_results(&mut self, keyword: &str) {
        let items = self
            .clipboard_history
            .read()
            .map(|guard| guard.query_items(keyword, 30))
            .unwrap_or_default();
        if self.results.is_empty() && !items.is_empty() {
            self.dropdown_open_epoch = self.dropdown_open_epoch.wrapping_add(1);
        }
        self.last_query_non_empty = true;
        self.closing_results.clear();
        self.async_file_results.clear();
        self.is_file_searching = false;
        self.last_file_search_ms = None;
        self.file_search.cancel_pending();
        self.sync_results = items;
        self.merge_results();
    }

    pub(crate) fn refresh_results(&mut self, query: &str) {
        self.query_seq = self.query_seq.wrapping_add(1);
        let trimmed = query.trim();

        // 剪贴板徽章模式（`cb ` 已吞入徽章）：结果列表由剪贴板历史独占，
        // 空关键词列出全部、非空按关键词过滤，不再混入静态模糊匹配或文件搜索结果
        if let Some((prefix, ActiveQueryMode::Clipboard)) = &self.active_chip {
            let keyword = strip_chip_prefix(trimmed, prefix).to_string();
            self.show_clipboard_results(&keyword);
            return;
        }

        // 输入为空时不展示下拉列表，保留退场快照以配合弹簧窗口高度平滑折回收起
        if trimmed.is_empty() {
            if self.last_query_non_empty && !self.results.is_empty() {
                self.closing_results = self
                    .results
                    .iter()
                    .take(MAX_VISIBLE_ROWS)
                    .cloned()
                    .collect();
                self.closing_selected_index =
                    self.selected_index.min(self.closing_results.len().saturating_sub(1));
            }
            self.last_query_non_empty = false;
            self.sync_results.clear();
            self.async_file_results.clear();
            self.results.clear();
            self.selected_index = 0;
            self.is_file_searching = false;
            self.last_file_search_ms = None;
            self.file_search.cancel_pending();
            return;
        }

        if !self.last_query_non_empty {
            self.dropdown_open_epoch = self.dropdown_open_epoch.wrapping_add(1);
        }
        self.last_query_non_empty = true;
        self.closing_results.clear();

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
        let mut merged =
            Vec::with_capacity(self.sync_results.len() + self.async_file_results.len());
        let mut seen_ids =
            HashSet::with_capacity(self.sync_results.len() + self.async_file_results.len());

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
        self.selection_epoch = self.selection_epoch.wrapping_add(1);
        if !self.results.is_empty() {
            self.scroll_handle
                .scroll_to_item(0, ScrollStrategy::Nearest);
        }
    }

    fn set_selected_index(
        &mut self,
        next: usize,
        from_keyboard: bool,
        cx: &mut Context<Self>,
    ) {
        if self.results.is_empty() {
            return;
        }
        let clamped = next.min(self.results.len() - 1);
        if from_keyboard {
            self.pointer_hover_enabled = false;
        }
        if self.selected_index != clamped {
            self.selected_index = clamped;
            self.selection_epoch = self.selection_epoch.wrapping_add(1);
            if from_keyboard {
                self.scroll_handle
                    .scroll_to_item(self.selected_index, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    fn move_selection(&mut self, delta: isize, wrap: bool, cx: &mut Context<Self>) {
        if self.results.is_empty() {
            return;
        }
        let len = self.results.len() as isize;
        let next = if wrap {
            (self.selected_index as isize + delta).rem_euclid(len) as usize
        } else {
            (self.selected_index as isize + delta).clamp(0, len - 1) as usize
        };
        self.set_selected_index(next, true, cx);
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
        self.set_toast("正在重新扫描本机应用…", cx);
        let scan_rx = AppScanner::scan_in_background();
        cx.spawn(async move |this, cx| {
            if let Ok(apps) = scan_rx.recv().await {
                let count = apps.len();
                let _ = this.update(cx, |view, cx| {
                    view.engine.update_provider_items(APPS_PROVIDER_ID, apps);
                    view.is_scanning = false;
                    view.set_toast(format!("已刷新 {count} 个本机应用"), cx);
                    view.refresh_if_active(cx);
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

        let mut warnings: Vec<String> = Vec::new();
        if let Err(err) = link_start_sys::autostart::set_enabled(self.config.launch_at_login) {
            tracing::warn!("重载配置时同步开机自启动项失败: {err:#}");
            warnings.push(format!("开机自启动未生效: {err}"));
        }

        if let Some(ref mut hm) = self.hotkey_manager {
            let target = self
                .config
                .hotkey
                .as_deref()
                .and_then(HotkeyManager::parse_hotkey)
                .unwrap_or_else(HotkeyManager::default_hotkey);
            if let Err(err) = hm.set_hotkey(target) {
                warnings.push(format!("快捷键未生效: {err}"));
            }
        }
        if let Ok(mut guard) = self.clipboard_history.write() {
            guard.set_max_entries(self.config.max_clipboard_entries);
        }
        if self.config.clipboard_history_enabled {
            self.ensure_clipboard_watcher_started(cx);
        }
        self.sync_active_chip_with_templates(None);
        self.re_register_all_providers();
        self.file_search.reload_config(&self.config);
        let msg = if warnings.is_empty() {
            "已热重载配置、主题、快捷键、自启动、文件索引与外部插件".to_string()
        } else {
            format!("配置已重载，但{}", warnings.join("；"))
        };
        self.set_toast(msg, cx);
        self.refresh_if_active(cx);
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
                    self.set_toast(format!("启动失败: {}", item.title), cx);
                    should_hide = false;
                } else {
                    self.engine.record_launch(&item.id);
                    self.persist_usage();
                }
            }
            Action::OpenPath(path) => {
                if let Err(err) = AppLauncher::open_path(path) {
                    tracing::error!("打开路径失败 ({}): {err:#}", path.display());
                    self.set_toast(format!("打开失败: {}", item.title), cx);
                    should_hide = false;
                } else {
                    self.engine.record_launch(&item.id);
                    self.persist_usage();
                }
            }
            Action::RevealInFileManager(path) => {
                if let Err(err) = AppLauncher::reveal_in_file_manager(path) {
                    tracing::error!("定位路径失败 ({}): {err:#}", path.display());
                    self.set_toast(format!("定位失败: {}", item.title), cx);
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
                    self.set_toast(format!("已复制到剪贴板: {text}"), cx);
                }
                Err(err) => {
                    tracing::error!("复制剪贴板失败: {err:#}");
                    self.set_toast("复制剪贴板失败", cx);
                    should_hide = false;
                }
            },
            Action::RunCommand { program, args } => {
                if let Err(err) = AppLauncher::run_command(program, args) {
                    tracing::error!("执行命令失败 ({program}): {err:#}");
                    self.set_toast(format!("命令执行失败: {program}"), cx);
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
                        self.set_toast("正在后台重建本地文件索引…", cx);
                    } else {
                        self.set_toast("本地文件索引已在配置中禁用", cx);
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
                            self.set_toast("打开配置目录失败", cx);
                            should_hide = false;
                        }
                    } else {
                        self.set_toast("无法定位配置目录", cx);
                        should_hide = false;
                    }
                }
                InternalAction::ClearClipboardHistory => {
                    if let Ok(mut guard) = self.clipboard_history.write() {
                        guard.clear();
                    }
                    self.persist_clipboard_history();
                    self.set_toast("已清空剪贴板历史", cx);
                    let query = self.effective_query(cx);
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

    /// 执行指定索引项的副动作（`Cmd/Ctrl + Enter` 或行内快捷按钮：定位文件/复制链接/打开链接）。
    fn launch_secondary_index(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.results.get(idx).cloned() else {
            return;
        };

        let target_action = item
            .secondary_action
            .clone()
            .or_else(|| Self::extract_item_path(&item).map(Action::RevealInFileManager));

        match target_action {
            Some(Action::RevealInFileManager(path)) => {
                if let Err(err) = AppLauncher::reveal_in_file_manager(&path) {
                    tracing::error!("定位路径失败 ({}): {err:#}", path.display());
                    self.set_toast(format!("定位失败: {}", item.title), cx);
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
                    Ok(()) => self.set_toast(format!("已复制: {text}"), cx),
                    Err(err) => {
                        tracing::error!("复制剪贴板失败: {err:#}");
                        self.set_toast("复制剪贴板失败", cx);
                    }
                }
                cx.notify();
            }
            _ => self.launch_index(idx, window, cx),
        }
    }

    fn launch_secondary_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.launch_secondary_index(self.selected_index, window, cx);
    }

    /// 复制当前选中项的完整本地路径，若非路径条目则回退复制链接或结果文本（`Cmd/Ctrl + Shift + C`）。
    fn copy_selected_path(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = self.results.get(self.selected_index) else {
            return false;
        };
        let (label, value) = if let Some(path) = Self::extract_item_path(item) {
            ("路径", path.to_string_lossy().into_owned())
        } else {
            match &item.action {
                Action::OpenUrl(url) => ("链接", url.clone()),
                Action::CopyToClipboard(text) => ("内容", text.clone()),
                _ => ("标题", item.title.clone()),
            }
        };

        match Clipboard::copy_text(&value) {
            Ok(()) => {
                self.set_toast(format!("已复制{label}: {value}"), cx);
            }
            Err(err) => {
                tracing::error!("复制{label}失败: {err:#}");
                self.set_toast(format!("复制{label}失败"), cx);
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

    fn detect_active_mode(&self, query: &str) -> ActiveQueryMode {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return ActiveQueryMode::Default;
        }
        if trimmed
            .split_once(char::is_whitespace)
            .is_some_and(|(p, _)| matches!(p.to_lowercase().as_str(), "cb" | "clip" | "剪贴板"))
        {
            return ActiveQueryMode::Clipboard;
        }

        if let Some(parsed) = FileQuery::parse(trimmed, false) {
            return match parsed.mode {
                FileQueryMode::Content => ActiveQueryMode::Content,
                FileQueryMode::FileName => ActiveQueryMode::File,
            };
        }
        if let Some((prefix, _)) = trimmed.split_once(char::is_whitespace) {
            match prefix.to_lowercase().as_str() {
                "f" | "file" | "文件" => return ActiveQueryMode::File,
                "g" | "grep" | "内容" => return ActiveQueryMode::Content,
                _ => {}
            }
            if let Some(tpl) = self
                .config
                .search_templates
                .iter()
                .find(|t| t.prefix.eq_ignore_ascii_case(prefix))
            {
                return ActiveQueryMode::WebSearch(tpl.name.clone());
            }
        }

        if detect_url(trimmed).is_some()
            || self
                .results
                .first()
                .is_some_and(|item| item.badge.as_deref() == Some("网址"))
        {
            return ActiveQueryMode::Url;
        }

        if self
            .results
            .first()
            .is_some_and(|item| item.id.starts_with("calc:") || item.id.starts_with("dev:"))
        {
            return ActiveQueryMode::Tool;
        }

        ActiveQueryMode::Default
    }

    /// 捕获阶段拦截被单行 `InputState` 静默吞掉且不与输入法冲突的导航键（PageUp/PageDown/Alt+↑↓/Tab）。
    fn handle_capture_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view_mode != ViewMode::Search {
            return;
        }
        let key = event.keystroke.key.as_str();
        let ctrl = event.keystroke.modifiers.control;
        let cmd = event.keystroke.modifiers.platform;
        let shift = event.keystroke.modifiers.shift;
        let alt = event.keystroke.modifiers.alt;

        if alt && !cmd && !ctrl {
            match key {
                "up" if !self.results.is_empty() => {
                    self.set_selected_index(0, true, cx);
                    cx.stop_propagation();
                    return;
                }
                "down" if !self.results.is_empty() => {
                    self.set_selected_index(self.results.len() - 1, true, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        if !cmd && !ctrl && !alt {
            match key {
                "backspace"
                    if self.active_chip.is_some()
                        && self.input_state.read(cx).value().is_empty()
                        && !self.input_state.read(cx).is_composing() =>
                {
                    // 查询词已删空：把吞进徽章的前缀还原成可编辑文本
                    if let Some((prefix, _)) = self.active_chip.take() {
                        self.set_search_input_value(&prefix, window, cx);
                        self.refresh_results(&prefix);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
                "pageup" if !self.results.is_empty() => {
                    self.move_selection(-5, false, cx);
                    cx.stop_propagation();
                }
                "pagedown" if !self.results.is_empty() => {
                    self.move_selection(5, false, cx);
                    cx.stop_propagation();
                }
                "tab" => {
                    if !self.results.is_empty() {
                        self.move_selection(if shift { -1 } else { 1 }, true, cx);
                    }
                    // 始终阻止 Tab 把焦点切离顶部搜索输入框
                    cx.stop_propagation();
                }
                _ => {}
            }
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
            ViewMode::Settings(active_tab) => {
                if (cmd || ctrl) && !shift && key == "," {
                    self.close_settings(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if (cmd || ctrl) && !shift {
                    match key {
                        "1" => {
                            self.select_settings_tab(SettingsTab::General, cx);
                            cx.stop_propagation();
                            return;
                        }
                        "2" => {
                            self.select_settings_tab(SettingsTab::WebSearch, cx);
                            cx.stop_propagation();
                            return;
                        }
                        "3" => {
                            self.select_settings_tab(SettingsTab::FileSearch, cx);
                            cx.stop_propagation();
                            return;
                        }
                        "4" => {
                            self.select_settings_tab(SettingsTab::Data, cx);
                            cx.stop_propagation();
                            return;
                        }
                        _ => {}
                    }
                }
                if key == "escape" && !cmd && !ctrl && !shift {
                    // 仅检查当前激活分组下的输入框，避免在其他 Tab 按 Esc 时静默清空隐藏页表单
                    match active_tab {
                        SettingsTab::WebSearch => {
                            let has_template_input =
                                !self.template_prefix_input.read(cx).value().is_empty()
                                    || !self.template_name_input.read(cx).value().is_empty()
                                    || !self.template_url_input.read(cx).value().is_empty()
                                    || self.editing_template_prefix.is_some();
                            if has_template_input {
                                self.cancel_edit_search_template(window, cx);
                            } else {
                                self.close_settings(window, cx);
                            }
                        }
                        SettingsTab::FileSearch => {
                            let exclude_val = self.exclude_dir_input.read(cx).value().to_string();
                            if !exclude_val.is_empty() {
                                self.exclude_dir_input
                                    .update(cx, |state, cx| state.set_value("", window, cx));
                                cx.notify();
                            } else {
                                self.close_settings(window, cx);
                            }
                        }
                        SettingsTab::General | SettingsTab::Data => {
                            self.close_settings(window, cx);
                        }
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

        // Cmd/Ctrl + Shift + C：复制当前选中项的完整本地路径或值
        if (cmd || ctrl) && shift && key.eq_ignore_ascii_case("c") && self.copy_selected_path(cx) {
            cx.stop_propagation();
            return;
        }

        // Cmd/Ctrl + Enter：执行副动作（在文件管理器定位 / 复制链接等）
        if (cmd || ctrl) && !shift && key == "enter" {
            if !event.is_held && !self.results.is_empty() {
                self.launch_secondary_selected(window, cx);
            }
            cx.stop_propagation();
            return;
        }

        // 支持 Cmd/Ctrl + 1..9 快捷直达前 9 条结果
        if (cmd || ctrl) && !shift && key.len() == 1 {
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
                if !self.results.is_empty() {
                    self.move_selection(1, true, cx);
                }
                cx.stop_propagation();
            }
            ("up", false) | ("p", true) => {
                if !self.results.is_empty() {
                    self.move_selection(-1, true, cx);
                }
                cx.stop_propagation();
            }
            ("enter", false) => {
                if !event.is_held && !self.results.is_empty() {
                    self.launch_selected(window, cx);
                }
                cx.stop_propagation();
            }
            ("escape", false) => {
                if !self.has_active_query(cx) {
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

    fn render_keycap(label: impl Into<SharedString>, palette: UiPalette) -> AnyElement {
        div()
            .px(px(5.))
            .py(px(1.5))
            .rounded(px(4.))
            .bg(palette.keycap_bg)
            .border_1()
            .border_color(palette.keycap_border)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.keycap_text)
            .child(label.into())
            .into_any_element()
    }

    fn render_mode_pill(mode: &ActiveQueryMode, palette: UiPalette) -> Option<AnyElement> {
        let (label, bg, fg): (SharedString, Rgba, Rgba) = match mode {
            ActiveQueryMode::Default => return None,
            ActiveQueryMode::File => ("文件".into(), palette.mode_file_bg, palette.mode_file_text),
            ActiveQueryMode::Content => (
                "正文".into(),
                palette.mode_content_bg,
                palette.mode_content_text,
            ),
            ActiveQueryMode::Clipboard => (
                "剪贴板".into(),
                palette.mode_clip_bg,
                palette.mode_clip_text,
            ),
            ActiveQueryMode::Url => ("网址".into(), palette.mode_url_bg, palette.mode_url_text),
            ActiveQueryMode::Tool => ("工具".into(), palette.mode_tool_bg, palette.mode_tool_text),
            ActiveQueryMode::WebSearch(name) => (
                format!("搜索 · {name}").into(),
                palette.mode_url_bg,
                palette.mode_url_text,
            ),
        };

        Some(
            div()
                .flex_shrink_0()
                .px_2()
                .py(px(2.))
                .rounded(px(6.))
                .bg(bg)
                .border_1()
                .border_color(fg.opacity(0.28))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .child(label)
                .with_animation(
                    ("mode-pill", mode.tag_id()),
                    Animation::new(Duration::from_millis(140)).with_easing(ease_out_quint()),
                    |el, delta| el.opacity(delta).ml(px((1.0 - delta) * -4.0)),
                )
                .into_any_element(),
        )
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
                let is_default =
                    HotkeyManager::parse_hotkey(spec) == Some(HotkeyManager::default_hotkey());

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
                    .active(move |s| s.bg(palette.pill_active_bg))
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
                                        .font_weight(FontWeight::MEDIUM)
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
            // 实时按键录制框（呼吸脉冲指示灯）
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
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(8.))
                                    .h(px(8.))
                                    .rounded_full()
                                    .bg(palette.accent)
                                    .with_animation(
                                        "hotkey-listen-pulse",
                                        Animation::new(Duration::from_millis(1200))
                                            .repeat()
                                            .with_easing(pulsating_between(0.3, 1.0)),
                                        |el, alpha| el.opacity(alpha),
                                    ),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("正在监听键盘 · 请直接按下新的组合键"),
                            ),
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
                        .child(err)
                        .with_animation(
                            "hotkey-error-in",
                            Animation::new(Duration::from_millis(150))
                                .with_easing(ease_out_quint()),
                            |el, t| el.opacity(t),
                        ),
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
                    .child(div().flex().flex_wrap().gap_2().children(preset_chips)),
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
                            .active(move |s| s.bg(palette.pill_active_bg))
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
                            .active(move |s| s.bg(palette.pill_active_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_hotkey_recorder(window, cx);
                            }))
                            .child("取消 (Esc)"),
                    ),
            )
            .with_animation(
                ("hotkey-view-in", self.view_transition_epoch as usize),
                Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                |el, t| el.opacity(t).pt(px(12.0 + (1.0 - t) * 6.0)),
            )
    }

    fn render_fallback_badge(
        icon_name: IconName,
        is_selected: bool,
        palette: UiPalette,
    ) -> AnyElement {
        div()
            .w(px(30.))
            .h(px(30.))
            .rounded(px(7.))
            .bg(if is_selected {
                palette.badge_selected_bg
            } else {
                palette.badge_bg
            })
            .flex()
            .items_center()
            .justify_center()
            .text_color(if is_selected {
                palette.accent
            } else {
                palette.badge_icon
            })
            .child(Icon::new(icon_name))
            .into_any_element()
    }

    fn render_item_icon(
        &self,
        item: &SearchItem,
        is_selected: bool,
        palette: UiPalette,
    ) -> AnyElement {
        match &item.icon {
            IconSource::FilePath(path) if is_gpui_supported_image(path) => img(path.clone())
                .w(px(30.))
                .h(px(30.))
                .rounded(px(7.))
                .object_fit(ObjectFit::Contain)
                .image_cache(&self.icon_cache)
                .with_loading(move || {
                    Self::render_fallback_badge(IconName::SquareTerminal, is_selected, palette)
                })
                .with_fallback(move || {
                    Self::render_fallback_badge(IconName::SquareTerminal, is_selected, palette)
                })
                .into_any_element(),
            IconSource::Builtin(name) if name == "globe" => {
                Self::render_fallback_badge(IconName::Globe, is_selected, palette)
            }
            IconSource::Builtin(name) if name == "calculator" => {
                Self::render_fallback_badge(IconName::Copy, is_selected, palette)
            }
            IconSource::Builtin(name) if name == "settings" => {
                Self::render_fallback_badge(IconName::Settings, is_selected, palette)
            }
            IconSource::Builtin(name) if name == "folder" => {
                Self::render_fallback_badge(IconName::Folder, is_selected, palette)
            }
            IconSource::Builtin(name) if name == "file" => {
                Self::render_fallback_badge(IconName::File, is_selected, palette)
            }
            IconSource::FilePath(_) | IconSource::Rgba { .. } | IconSource::Builtin(_) => {
                Self::render_fallback_badge(IconName::SquareTerminal, is_selected, palette)
            }
            IconSource::None => Self::render_fallback_badge(IconName::Search, is_selected, palette),
        }
    }

    fn primary_action_hint(item: &SearchItem) -> &'static str {
        match &item.action {
            Action::LaunchApp { .. } => "启动",
            Action::OpenPath(_) => "打开",
            Action::RevealInFileManager(_) => "定位",
            Action::OpenUrl(_) => "访问",
            Action::CopyToClipboard(_) => "复制",
            Action::RunCommand { .. } | Action::Internal(_) => "执行",
            Action::Noop => "查看",
        }
    }

    fn render_row(
        &self,
        idx: usize,
        item: &SearchItem,
        is_selected: bool,
        interactive: bool,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
        let icon_element = self.render_item_icon(item, is_selected, palette);
        let has_secondary_reveal = Self::extract_item_path(item).is_some();
        let secondary_is_copy = matches!(item.secondary_action, Some(Action::CopyToClipboard(_)));
        let secondary_is_open_url = matches!(item.secondary_action, Some(Action::OpenUrl(_)));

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
            if cfg!(target_os = "macos") {
                Some(format!("⌘{}", idx + 1).into())
            } else {
                Some(format!("^{}", idx + 1).into())
            }
        } else {
            None
        };

        // 左侧焦点光条：切换选中项时以 ease_out_quint 弹性展开，提供清晰的视觉锚点
        let accent_bar: AnyElement = if is_selected {
            div()
                .w(px(3.))
                .rounded_full()
                .bg(palette.accent)
                .with_animation(
                    ("sel-accent-bar", self.selection_epoch as usize),
                    Animation::new(Duration::from_millis(145)).with_easing(ease_out_quint()),
                    |el, t| el.h(px(8.0 + 16.0 * t)).opacity(0.35 + 0.65 * t),
                )
                .into_any_element()
        } else {
            div().w(px(3.)).h(px(24.)).into_any_element()
        };

        let mut row = div()
            .id(("result-row", idx))
            .h(px(ROW_INNER_HEIGHT))
            .w_full()
            .pl(px(6.))
            .pr_3()
            .rounded(px(9.))
            .bg(bg)
            .border_1()
            .border_color(border)
            .flex()
            .items_center()
            .gap(px(10.));

        if interactive {
            row = row
                .cursor_pointer()
                .when(!is_selected, |el| {
                    el.hover(move |s| s.bg(palette.row_hover_bg))
                })
                .active(move |s| s.bg(palette.row_active_bg))
                .on_hover(cx.listener(move |this, hovered, _, cx| {
                    if *hovered && this.pointer_hover_enabled && this.selected_index != idx {
                        this.set_selected_index(idx, false, cx);
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.launch_index(idx, window, cx);
                }));
        }

        let quick_secondary_btn: Option<AnyElement> =
            if is_selected && interactive && (has_secondary_reveal || secondary_is_copy || secondary_is_open_url) {
                let (icon_name, label) = if secondary_is_copy {
                    (IconName::Copy, "复制")
                } else if secondary_is_open_url {
                    (IconName::ExternalLink, "打开")
                } else {
                    (IconName::FolderOpen, "定位")
                };
                Some(
                    div()
                        .id(("row-secondary-action", idx))
                        .px_2()
                        .py(px(3.))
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
                        .active(move |s| s.bg(palette.pill_active_bg))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.launch_secondary_index(idx, window, cx);
                        }))
                        .child(Icon::new(icon_name))
                        .child(label)
                        .into_any_element(),
                )
            } else {
                None
            };

        let right_controls: AnyElement = if is_selected && interactive {
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .children(quick_secondary_btn)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py(px(3.))
                        .rounded(px(6.))
                        .bg(palette.accent_soft)
                        .border_1()
                        .border_color(palette.row_selected_border)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.accent)
                        .child(format!("↵ {}", Self::primary_action_hint(item))),
                )
                .into_any_element()
        } else {
            div()
                .flex_shrink_0()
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
                    el.child(Self::render_keycap(hint, palette))
                })
                .into_any_element()
        };

        div()
            .h(px(ROW_OUTER_HEIGHT))
            .w_full()
            .py(px(2.))
            .child(
                row.child(accent_bar)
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
                    .child(right_controls),
            )
    }

    fn render_empty_state(
        &self,
        query: &str,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let trimmed = query.trim().to_string();
        let raw_trimmed = self.input_state.read(cx).value().trim().to_string();
        let active_chip_mode = self.active_chip.as_ref().map(|(_, mode)| mode);

        let headline: SharedString = if self.is_file_searching {
            match active_chip_mode {
                Some(ActiveQueryMode::Content) => "正在高速检索文件内容…".into(),
                _ => "正在高速检索本地文件…".into(),
            }
        } else if self.is_scanning && active_chip_mode.is_none() {
            "正在后台索引本机应用…".into()
        } else {
            match active_chip_mode {
                Some(ActiveQueryMode::Clipboard) => {
                    if raw_trimmed.is_empty() {
                        "暂无剪贴板历史记录 · 复制文本后将自动记录".into()
                    } else {
                        format!("剪贴板历史中未找到与 “{raw_trimmed}” 匹配的记录").into()
                    }
                }
                Some(ActiveQueryMode::File) => {
                    if raw_trimmed.is_empty() {
                        "输入文件名或修饰符（如 ext:pdf、in:docs）开始检索".into()
                    } else {
                        format!("未找到与 “{raw_trimmed}” 匹配的本地文件").into()
                    }
                }
                Some(ActiveQueryMode::Content) => {
                    if raw_trimmed.is_empty() {
                        "输入正文关键词开始全文检索（可搭配 ext: / in: 过滤）".into()
                    } else if FileQuery::parse(&trimmed, false).is_none() {
                        "请输入要检索的正文关键词（仅修饰符暂不触发扫描）".into()
                    } else {
                        format!("未在文件内容中找到与 “{raw_trimmed}” 匹配的记录").into()
                    }
                }
                Some(ActiveQueryMode::WebSearch(name)) => {
                    format!("输入关键词以使用 {name} 搜索").into()
                }
                _ => format!("未找到与 “{trimmed}” 匹配的应用、文件或命令").into(),
            }
        };

        let mut quick_chips: Vec<AnyElement> = Vec::new();
        match active_chip_mode {
            Some(ActiveQueryMode::Clipboard) => {
                if !raw_trimmed.is_empty() {
                    quick_chips.push(
                        Self::empty_action_chip(
                            "empty-cb-show-all",
                            IconName::Copy,
                            "查看全部剪贴板历史",
                            palette,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.apply_quick_query("cb ", window, cx);
                        }))
                        .into_any_element(),
                    );
                }
            }
            Some(ActiveQueryMode::File) => {
                if !self.is_file_searching && !raw_trimmed.is_empty() {
                    let g_val = format!("g {raw_trimmed}");
                    quick_chips.push(
                        Self::empty_action_chip(
                            "empty-try-grep",
                            IconName::FileText,
                            format!("改搜正文：{g_val}"),
                            palette,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_quick_query(g_val.clone(), window, cx);
                        }))
                        .into_any_element(),
                    );
                }
            }
            Some(ActiveQueryMode::Content) => {
                if !self.is_file_searching && !raw_trimmed.is_empty() {
                    let f_val = format!("f {raw_trimmed}");
                    quick_chips.push(
                        Self::empty_action_chip(
                            "empty-try-file",
                            IconName::Folder,
                            format!("改搜文件名：{f_val}"),
                            palette,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_quick_query(f_val.clone(), window, cx);
                        }))
                        .into_any_element(),
                    );
                }
            }
            Some(ActiveQueryMode::WebSearch(_)) => {}
            _ => {
                let already_prefixed = trimmed.split_once(char::is_whitespace).is_some_and(
                    |(p, _)| {
                        matches!(
                            p.to_lowercase().as_str(),
                            "f" | "file" | "文件" | "g" | "grep" | "内容" | "cb" | "clip" | "剪贴板"
                        )
                    },
                );
                if !self.is_file_searching && !already_prefixed && !trimmed.is_empty() {
                    let file_query_preview = format!("f {trimmed}");
                    let f_val = file_query_preview.clone();
                    quick_chips.push(
                        Self::empty_action_chip(
                            "empty-try-file",
                            IconName::Folder,
                            format!("搜文件名：{file_query_preview}"),
                            palette,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_quick_query(f_val.clone(), window, cx);
                        }))
                        .into_any_element(),
                    );
                    let grep_query_preview = format!("g {trimmed}");
                    let g_val = grep_query_preview.clone();
                    quick_chips.push(
                        Self::empty_action_chip(
                            "empty-try-grep",
                            IconName::FileText,
                            format!("搜正文：{grep_query_preview}"),
                            palette,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_quick_query(g_val.clone(), window, cx);
                        }))
                        .into_any_element(),
                    );
                }
                quick_chips.push(
                    Self::empty_action_chip(
                        "empty-try-cb",
                        IconName::Copy,
                        "剪贴板历史 (cb)",
                        palette,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.apply_quick_query("cb ", window, cx);
                    }))
                    .into_any_element(),
                );
            }
        }
        quick_chips.push(
            Self::empty_action_chip("empty-open-settings", IconName::Settings, "偏好设置", palette)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings(SettingsTab::General, window, cx);
                }))
                .into_any_element(),
        );

        let leading_icon: AnyElement = if self.is_file_searching || self.is_scanning {
            div()
                .text_color(palette.accent)
                .child(Icon::new(IconName::LoaderCircle))
                .with_animation(
                    "empty-searching-pulse",
                    Animation::new(Duration::from_millis(900))
                        .repeat()
                        .with_easing(pulsating_between(0.35, 1.0)),
                    |el, alpha| el.opacity(alpha),
                )
                .into_any_element()
        } else {
            div()
                .text_color(palette.text_muted)
                .child(Icon::new(IconName::Search))
                .into_any_element()
        };

        div()
            .size_full()
            .px_4()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(palette.text_secondary)
                    .child(leading_icon)
                    .child(headline),
            )
            .when(!quick_chips.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .children(quick_chips),
                )
            })
            .into_any_element()
    }

    fn empty_action_chip(
        id: &'static str,
        icon: IconName,
        label: impl Into<SharedString>,
        palette: UiPalette,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        div()
            .id(id)
            .px_2()
            .py(px(4.))
            .rounded(px(7.))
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
            .active(move |s| s.bg(palette.pill_active_bg))
            .child(div().text_color(palette.accent).child(Icon::new(icon)))
            .child(label.into())
    }
}

/// 若输入以「内置模式前缀或搜索模板前缀 + 空格」开头，返回（前缀, 对应模式, 剩余查询词）；
/// 用于把前缀吞进模式徽章。前缀优先级与 `detect_active_mode` 一致：剪贴板 → 文件/正文 → 搜索模板。
/// 统一要求前缀后必须跟空格才吞入；裸前缀（如 `cb`）保留普通搜索与原有徽章提示行为。
fn consume_prefix_chip(
    templates: &[SearchTemplate],
    raw: &str,
) -> Option<(String, ActiveQueryMode, String)> {
    let (first, rest) = raw.split_once(char::is_whitespace)?;
    let mode = match first.to_lowercase().as_str() {
        "cb" | "clip" | "剪贴板" => ActiveQueryMode::Clipboard,
        "f" | "file" | "文件" => ActiveQueryMode::File,
        "g" | "grep" | "内容" => ActiveQueryMode::Content,
        _ => {
            return templates
                .iter()
                .find(|t| t.prefix.eq_ignore_ascii_case(first))
                .map(|t| {
                    (
                        t.prefix.clone(),
                        ActiveQueryMode::WebSearch(t.name.clone()),
                        rest.trim().to_string(),
                    )
                });
        }
    };
    Some((first.to_string(), mode, rest.trim().to_string()))
}

/// 从查询词中剥掉已被模式徽章吞掉的前缀（如 `cb `），返回模式内的关键词。
/// 前缀比较忽略 ASCII 大小写，且要求前缀后为空白字符或字符串结尾；
/// 若查询不含该前缀（例如原始词 `"cbc"` 与前缀 `"cb"`），原样返回。
fn strip_chip_prefix<'a>(trimmed: &'a str, prefix: &str) -> &'a str {
    if prefix.is_empty() {
        return trimmed;
    }
    let prefix_chars = prefix.chars().count();
    let head: String = trimmed.chars().take(prefix_chars).collect();
    if !head.eq_ignore_ascii_case(prefix) {
        return trimmed;
    }
    let byte_idx = trimmed
        .char_indices()
        .nth(prefix_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(trimmed.len());
    let rest = &trimmed[byte_idx..];
    if rest.is_empty() {
        ""
    } else if rest.chars().next().is_some_and(char::is_whitespace) {
        rest.trim_start()
    } else {
        trimmed
    }
}

impl Focusable for LauncherView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for LauncherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 每次视图状态变更时同步目标窗口高度并平滑推进物理弹簧
        self.sync_window_height(false, window, cx);

        let is_dark = resolve_theme_mode(self.config.theme, window.appearance()).is_dark();
        let palette = UiPalette::for_mode(is_dark);

        let current_query = self.effective_query(cx);
        let has_query = self.has_active_query(cx);
        let is_input_focused = self.input_state.read(cx).focus_handle(cx).is_focused(window);
        // 已吞前缀时直接使用记录的模式，保证徽章在输入查询词之前就立即显示
        let active_mode = match &self.active_chip {
            Some((_, mode)) => mode.clone(),
            None => self.detect_active_mode(&current_query),
        };

        // 搜索模式下在剪贴板徽章激活或输入非空时展示下拉结果区；收起弹簧期间平滑淡出末帧快照
        let show_search_dropdown =
            self.view_mode == ViewMode::Search && self.should_show_search_dropdown(cx);
        let show_closing_drawer = self.view_mode == ViewMode::Search
            && !show_search_dropdown
            && !self.closing_results.is_empty()
            && self.window_height_spring.position > COMPACT_HEIGHT + 8.0;
        let show_compact_toast = self.view_mode == ViewMode::Search
            && !show_search_dropdown
            && !show_closing_drawer
            && self.status_toast.is_some();
        let show_full_footer = match self.view_mode {
            ViewMode::Search => show_search_dropdown,
            ViewMode::Settings(_) | ViewMode::RecordingHotkey { .. } => true,
        };

        let count = self.results.len();
        let selected_item = self.results.get(self.selected_index);
        let selected_has_path = selected_item.and_then(Self::extract_item_path).is_some();
        let selected_is_url =
            selected_item.is_some_and(|item| matches!(item.action, Action::OpenUrl(_)));
        let selected_secondary_is_url =
            selected_item.is_some_and(|item| matches!(item.secondary_action, Some(Action::OpenUrl(_))));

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
                        FileIndexStatus::LoadingSnapshot => parts.push("加载文件快照…".into()),
                        FileIndexStatus::Indexing => parts.push("后台构建文件索引…".into()),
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
                    "⌘1-4 切换分组 · ⌘, 或 Esc 返回"
                } else {
                    "Ctrl+1-4 切换分组 · Ctrl+, 或 Esc 返回"
                }
            }
            ViewMode::Search => {
                if count == 0 {
                    if cfg!(target_os = "macos") {
                        "Esc 清空 · ⌘, 设置"
                    } else {
                        "Esc 清空 · Ctrl+, 设置"
                    }
                } else if selected_is_url {
                    if cfg!(target_os = "macos") {
                        "↵ 浏览器打开 · ⌘↵ 复制链接 · ↑↓/Tab 选择 · Esc 清空"
                    } else {
                        "↵ 浏览器打开 · Ctrl+↵ 复制链接 · ↑↓/Tab 选择 · Esc 清空"
                    }
                } else if selected_secondary_is_url {
                    if cfg!(target_os = "macos") {
                        "↵ 复制 · ⌘↵ 浏览器打开 · ↑↓/Tab 选择 · Esc 清空"
                    } else {
                        "↵ 复制 · Ctrl+↵ 浏览器打开 · ↑↓/Tab 选择 · Esc 清空"
                    }
                } else if selected_has_path {
                    if cfg!(target_os = "macos") {
                        "↵ 打开 · ⌘↵ 访达定位 · ⇧⌘C 复制路径 · Esc 清空"
                    } else {
                        "↵ 打开 · Ctrl+↵ 定位目录 · Ctrl+Shift+C 复制路径 · Esc 清空"
                    }
                } else if cfg!(target_os = "macos") {
                    "↵ 执行 · ⌘1-9 直达 · ↑↓/Tab 选择 · ⌘, 设置 · Esc 清空"
                } else {
                    "↵ 执行 · Ctrl+1-9 直达 · ↑↓/Tab 选择 · Ctrl+, 设置 · Esc 清空"
                }
            }
        };

        let header_has_bottom_divider =
            show_search_dropdown || show_closing_drawer || show_compact_toast || self.view_mode != ViewMode::Search;

        let show_brand_logo = !self.is_file_searching && active_mode == ActiveQueryMode::Default;

        let search_leading_icon: AnyElement = if self.is_file_searching {
            div()
                .text_color(palette.accent)
                .child(Icon::new(IconName::LoaderCircle))
                .with_animation(
                    "header-search-pulse",
                    Animation::new(Duration::from_millis(850))
                        .repeat()
                        .with_easing(pulsating_between(0.35, 1.0)),
                    |el, alpha| el.opacity(alpha),
                )
                .into_any_element()
        } else if show_brand_logo {
            img(APP_LOGO_ASSET)
                .w(px(28.))
                .h(px(28.))
                .object_fit(ObjectFit::Contain)
                .image_cache(&self.icon_cache)
                .with_fallback(move || {
                    div()
                        .text_color(if is_input_focused || has_query {
                            palette.accent
                        } else {
                            palette.text_secondary
                        })
                        .child(Icon::new(IconName::Search))
                        .into_any_element()
                })
                .into_any_element()
        } else {
            let (icon_name, icon_color) = match active_mode {
                ActiveQueryMode::File => (IconName::Folder, palette.mode_file_text),
                ActiveQueryMode::Content => (IconName::FileText, palette.mode_content_text),
                ActiveQueryMode::Clipboard => (IconName::Copy, palette.mode_clip_text),
                ActiveQueryMode::Url | ActiveQueryMode::WebSearch(_) => {
                    (IconName::Globe, palette.mode_url_text)
                }
                ActiveQueryMode::Tool => (IconName::SquareTerminal, palette.mode_tool_text),
                ActiveQueryMode::Default => unreachable!("handled by show_brand_logo branch"),
            };
            div()
                .text_color(icon_color)
                .child(Icon::new(icon_name))
                .into_any_element()
        };

        let mode_pill = if has_query {
            Self::render_mode_pill(&active_mode, palette)
        } else {
            None
        };

        let header_el: AnyElement = match self.view_mode {
            ViewMode::RecordingHotkey { return_to_settings } => div()
                .w_full()
                .h(px(SEARCH_BAR_HEIGHT))
                .flex_shrink_0()
                .px_4()
                .border_b_1()
                .border_color(palette.divider)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .window_control_area(WindowControlArea::Drag)
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move();
                        })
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
                        .hover(move |s| {
                            s.bg(palette.pill_hover_bg)
                                .border_color(palette.accent)
                                .text_color(palette.text_primary)
                        })
                        .active(move |s| s.bg(palette.pill_active_bg))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.cancel_hotkey_recorder(window, cx);
                        }))
                        .child(if return_to_settings { "返回设置" } else { "返回" }),
                )
                .into_any_element(),
            ViewMode::Settings(tab) => self.render_settings_header(tab, palette, cx),
            ViewMode::Search => div()
                .w_full()
                .h(px(SEARCH_BAR_HEIGHT))
                .flex_shrink_0()
                .px_4()
                .when(header_has_bottom_divider, |el| {
                    el.border_b_1().border_color(palette.divider)
                })
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .w(px(28.))
                        .h(px(28.))
                        .flex_shrink_0()
                        .rounded(px(8.))
                        .when(!show_brand_logo, |el| {
                            el.bg(if has_query || is_input_focused {
                                palette.accent_soft
                            } else {
                                palette.pill_bg
                            })
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .window_control_area(WindowControlArea::Drag)
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move();
                        })
                        .child(search_leading_icon),
                )
                .children(mode_pill)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_base()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                this.on_input_mouse_down(event.position, cx);
                            }),
                        )
                        .child(Input::new(&self.input_state).appearance(false)),
                )
                // 非空时显示一键清空按钮（点击即收回紧凑搜索栏）
                .when(has_query, |el| {
                    el.child(
                        div()
                            .id("clear-search-button")
                            .w(px(24.))
                            .h(px(24.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(palette.pill_bg)
                            .border_1()
                            .border_color(palette.pill_border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(palette.text_secondary)
                            .cursor_pointer()
                            .hover(move |s| {
                                s.bg(palette.pill_hover_bg)
                                    .border_color(palette.accent)
                                    .text_color(palette.text_primary)
                            })
                            .active(move |s| s.bg(palette.pill_active_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_and_focus(window, cx);
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::Close))
                            .with_animation(
                                ("clear-btn-in", self.dropdown_open_epoch as usize),
                                Animation::new(Duration::from_millis(130))
                                    .with_easing(ease_out_quint()),
                                |btn, t| btn.opacity(t),
                            ),
                    )
                })
                // 紧凑搜索栏右侧：干净的偏好设置按钮（空态下顺带轻量提示 ⌘,）
                .child(
                    div()
                        .id("open-settings-button")
                        .h(px(28.))
                        .px_2()
                        .flex_shrink_0()
                        .rounded(px(7.))
                        .bg(palette.pill_bg)
                        .border_1()
                        .border_color(palette.pill_border)
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_xs()
                        .text_color(palette.pill_text)
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(palette.pill_hover_bg)
                                .border_color(palette.accent)
                                .text_color(palette.text_primary)
                        })
                        .active(move |s| s.bg(palette.pill_active_bg))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings(SettingsTab::General, window, cx);
                        }))
                        .child(Icon::new(IconName::Settings))
                        .when(!has_query, |el| {
                            el.child(
                                div()
                                    .text_color(palette.text_muted)
                                    .child(if cfg!(target_os = "macos") { "⌘," } else { "^," }),
                            )
                        }),
                )
                .into_any_element(),
        };

        let body_el: Option<AnyElement> = match self.view_mode {
            ViewMode::RecordingHotkey { .. } => {
                Some(self.render_hotkey_recorder(palette, cx).into_any_element())
            }
            ViewMode::Settings(tab) => Some(self.render_settings_body(tab, palette, cx)),
            ViewMode::Search if show_search_dropdown => {
                let inner: AnyElement = if count == 0 {
                    self.render_empty_state(&current_query, palette, cx)
                } else {
                    uniform_list(
                        "link-start-results",
                        count,
                        cx.processor(
                            move |this, range: Range<usize>, _window: &mut Window, cx| {
                                range
                                    .filter_map(|idx| {
                                        let item = this.results.get(idx)?.clone();
                                        let is_selected = idx == this.selected_index;
                                        Some(this.render_row(
                                            idx,
                                            &item,
                                            is_selected,
                                            true,
                                            palette,
                                            cx,
                                        ))
                                    })
                                    .collect()
                            },
                        ),
                    )
                    .size_full()
                    .track_scroll(&self.scroll_handle)
                    .into_any_element()
                };

                Some(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .px_2()
                        .py_2()
                        .overflow_hidden()
                        .on_mouse_move(cx.listener(|this, _, _, _| {
                            this.pointer_hover_enabled = true;
                        }))
                        .child(inner)
                        .with_animation(
                            ("dropdown-reveal", self.dropdown_open_epoch as usize),
                            Animation::new(Duration::from_millis(180))
                                .with_easing(ease_out_quint()),
                            |el, t| el.opacity(t).pt(px(8.0 + (1.0 - t) * 6.0)),
                        )
                        .into_any_element(),
                )
            }
            ViewMode::Search if show_closing_drawer => {
                let fade = ((self.window_height_spring.position - COMPACT_HEIGHT) / 110.0)
                    .clamp(0.0, 1.0);
                let snapshot_rows: Vec<AnyElement> = self
                    .closing_results
                    .iter()
                    .enumerate()
                    .map(|(idx, item)| {
                        self.render_row(
                            idx,
                            item,
                            idx == self.closing_selected_index,
                            false,
                            palette,
                            cx,
                        )
                        .into_any_element()
                    })
                    .collect();

                Some(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .px_2()
                        .py_2()
                        .overflow_hidden()
                        .opacity(fade)
                        .flex()
                        .flex_col()
                        .children(snapshot_rows)
                        .into_any_element(),
                )
            }
            ViewMode::Search => None,
        };

        let footer_el: Option<AnyElement> = if show_full_footer {
            Some(
                div()
                    .w_full()
                    .h(px(FOOTER_HEIGHT))
                    .flex_shrink_0()
                    .px_4()
                    .border_t_1()
                    .border_color(palette.divider)
                    .bg(palette.footer_bg)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(self.status_toast.is_some(), |el| {
                                el.text_color(palette.accent)
                                    .font_weight(FontWeight::MEDIUM)
                            })
                            .truncate()
                            .child(status_left),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(palette.text_muted)
                            .child(footer_hints),
                    )
                    .with_animation(
                        ("footer-reveal", self.dropdown_open_epoch as usize),
                        Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                        |el, t| el.opacity(t),
                    )
                    .into_any_element(),
            )
        } else if show_compact_toast {
            let toast_text = self.status_toast.clone().unwrap_or_default();
            Some(
                div()
                    .id("compact-toast-bar")
                    .w_full()
                    .h(px(COMPACT_TOAST_HEIGHT - COMPACT_HEIGHT))
                    .flex_shrink_0()
                    .px_4()
                    .bg(palette.footer_bg)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_toast();
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_color(palette.accent)
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(Icon::new(IconName::Info))
                            .child(toast_text),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(palette.text_muted)
                            .child("点击关闭"),
                    )
                    .with_animation(
                        ("compact-toast-in", self.toast_seq as usize),
                        Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                        |el, t| el.opacity(t),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let outer_border = if is_input_focused || has_query || self.view_mode != ViewMode::Search {
            palette.outer_border_active
        } else {
            palette.outer_border
        };

        // 窗口级鼠标移动与松开监听器（不受内部 div 命中区域裁剪）：
        // Windows 上快速拖出搜索框/窗口时仍持续跟随光标，在窗口外松开左键也必定重置拖动状态。
        let weak_move = cx.weak_entity();
        let weak_up = cx.weak_entity();
        let window_drag_tracker = canvas(
            |_, _, _| {},
            move |_bounds, (), window, _| {
                let weak_move = weak_move.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let dragging = weak_move
                            .update(cx, |view, _| view.on_window_mouse_move(event, window))
                            .unwrap_or(false);
                        if dragging {
                            cx.stop_propagation();
                        }
                    }
                });
                let weak_up = weak_up.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        let _ = weak_up.update(cx, |view, _| {
                            view.reset_input_drag();
                        });
                    }
                });
            },
        )
        .absolute()
        .size_0();

        // 窗口四周留出透明留白，让圆角卡片外侧能画出柔和投影（浅色背景下也保持清晰轮廓）。
        div()
            .id("link-start-root")
            .relative()
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::handle_capture_key_down))
            .on_key_down(cx.listener(Self::handle_key_down))
            .size_full()
            .p(px(WINDOW_SHADOW_MARGIN))
            .child(window_drag_tracker)
            .child(
                div()
                    .id("link-start-card")
                    .size_full()
                    .flex()
                    .flex_col()
                    .bg(palette.surface)
                    .text_color(cx.theme().foreground)
                    .border_1()
                    .border_color(outer_border)
                    .rounded(px(12.))
                    .when(WINDOW_SHADOW_MARGIN > 0.0, |el| {
                        // 收紧的贴身投影：环境光层 blur 8 / alpha 0.12，贴边层 blur 2 / alpha 0.08，
                        // 向外扩散约 3px 即收敛，避免浅色背景上晕出一大圈灰雾。
                        let (ambient, contact) = if is_dark {
                            (hsla(0., 0., 0., 0.45), hsla(0., 0., 0., 0.30))
                        } else {
                            (hsla(0., 0., 0., 0.12), hsla(0., 0., 0., 0.08))
                        };
                        el.shadow(vec![
                            BoxShadow {
                                color: ambient,
                                offset: point(px(0.), px(2.)),
                                blur_radius: px(8.),
                                spread_radius: px(-3.),
                                inset: false,
                            },
                            BoxShadow {
                                color: contact,
                                offset: point(px(0.), px(1.)),
                                blur_radius: px(2.),
                                spread_radius: px(0.),
                                inset: false,
                            },
                        ])
                    })
                    .overflow_hidden()
                    .child(header_el)
                    .children(body_el)
                    .children(footer_el)
                    .with_animation(
                        ("launcher-entrance", self.show_epoch as usize),
                        Animation::new(Duration::from_millis(150)).with_easing(ease_out_quint()),
                        |el, t| el.opacity(0.65 + 0.35 * t),
                    ),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputDragDecision {
    Pending,
    StartWindowDrag,
    CancelForTextSelection,
}

/// 判定输入框内按下左键拖动时的手势意图：
/// - 输入为空：无文本可选，任意方向越过 4px 即进入窗口拖动；
/// - 输入非空：水平拖动优先让位给文本拖选，仅明显纵向拖拽（|dy| >= 6 且 |dy| > 1.5 * |dx|）才触发窗口拖动。
fn classify_input_drag(dx: f32, dy: f32, input_is_empty: bool) -> InputDragDecision {
    let abs_x = dx.abs();
    let abs_y = dy.abs();
    if input_is_empty {
        if abs_x >= 4.0 || abs_y >= 4.0 {
            InputDragDecision::StartWindowDrag
        } else {
            InputDragDecision::Pending
        }
    } else if abs_y >= 6.0 && abs_y > abs_x * 1.5 {
        InputDragDecision::StartWindowDrag
    } else if abs_x >= 4.0 {
        InputDragDecision::CancelForTextSelection
    } else {
        InputDragDecision::Pending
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_drag_allows_empty_drag_but_preserves_horizontal_text_selection() {
        // 空输入框：任意方向 >= 4px 进入窗口拖动
        assert_eq!(classify_input_drag(2.0, 1.0, true), InputDragDecision::Pending);
        assert_eq!(
            classify_input_drag(5.0, 0.0, true),
            InputDragDecision::StartWindowDrag
        );
        assert_eq!(
            classify_input_drag(0.0, -4.5, true),
            InputDragDecision::StartWindowDrag
        );

        // 非空输入框：水平拖动让位给文本拖选，纵向明显拖动才移动窗口
        assert_eq!(classify_input_drag(2.0, 3.0, false), InputDragDecision::Pending);
        assert_eq!(
            classify_input_drag(4.5, 1.0, false),
            InputDragDecision::CancelForTextSelection
        );
        assert_eq!(
            classify_input_drag(-10.0, 5.0, false),
            InputDragDecision::CancelForTextSelection
        );
        assert_eq!(
            classify_input_drag(2.0, 7.0, false),
            InputDragDecision::StartWindowDrag
        );
        assert_eq!(
            classify_input_drag(0.0, -6.5, false),
            InputDragDecision::StartWindowDrag
        );
    }

    #[test]
    fn strip_chip_prefix_requires_word_boundary() {
        assert_eq!(strip_chip_prefix("cb hello", "cb"), "hello");
        assert_eq!(strip_chip_prefix("CB   hello world", "cb"), "hello world");
        assert_eq!(strip_chip_prefix("cb", "cb"), "");
        assert_eq!(strip_chip_prefix("剪贴板 密码", "剪贴板"), "密码");
        // 未带空格分隔的原始词不应被误剥前缀
        assert_eq!(strip_chip_prefix("cbc", "cb"), "cbc");
        assert_eq!(strip_chip_prefix("cb_note", "cb"), "cb_note");
        assert_eq!(strip_chip_prefix("剪贴板测试", "剪贴板"), "剪贴板测试");
        assert_eq!(strip_chip_prefix("hello", "cb"), "hello");
        assert_eq!(strip_chip_prefix("", "cb"), "");
        assert_eq!(strip_chip_prefix("cb hello", ""), "cb hello");
    }

    #[test]
    fn consume_prefix_chip_requires_trailing_space() {
        let templates = vec![SearchTemplate {
            prefix: "bd".into(),
            name: "百度".into(),
            url_template: "https://www.baidu.com/s?wd={query}".into(),
        }];

        // 裸前缀不吞入
        assert!(consume_prefix_chip(&templates, "cb").is_none());
        assert!(consume_prefix_chip(&templates, "f").is_none());
        assert!(consume_prefix_chip(&templates, "bd").is_none());

        // 前缀 + 空格吞入徽章
        assert_eq!(
            consume_prefix_chip(&templates, "cb "),
            Some(("cb".into(), ActiveQueryMode::Clipboard, "".into()))
        );
        assert_eq!(
            consume_prefix_chip(&templates, "BD rust"),
            Some((
                "bd".into(),
                ActiveQueryMode::WebSearch("百度".into()),
                "rust".into()
            ))
        );
        assert_eq!(
            consume_prefix_chip(&templates, "f Cargo.toml"),
            Some(("f".into(), ActiveQueryMode::File, "Cargo.toml".into()))
        );
        assert_eq!(
            consume_prefix_chip(&templates, "g tokio"),
            Some(("g".into(), ActiveQueryMode::Content, "tokio".into()))
        );
    }
}
