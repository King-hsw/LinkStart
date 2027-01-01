// Windows 发布构建切到 GUI 子系统，避免开机自启动 / 后台常驻时弹出控制台黑框。
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod assets;
mod settings;

use app::{
    COMPACT_HEIGHT, COMPACT_TOAST_HEIGHT, LAUNCHER_WIDTH, LauncherView, MAX_DROPDOWN_WINDOW_HEIGHT,
    WINDOW_SHADOW_MARGIN,
};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, WindowBackgroundAppearance, WindowBounds, WindowOptions, point, px, size,
};
use link_start_sys::{HotkeyManager, Storage, SystemEvent, ThemePreference};

/// 将启动器定位在主屏幕水平居中、垂直偏上的黄金视觉区（类似 Spotlight / Raycast），
/// 这样展开下拉结果时窗口恰好落在视觉中心，顶部搜索栏始终锚定不跳动。
fn initial_launcher_bounds(initial_height: f32, cx: &App) -> WindowBounds {
    // `initial_height` 为卡片内容高度；窗口实际尺寸额外包含四周投影透明留白（仅 Windows 非 0）。
    // 窗口原点向左上偏移同样的留白，保持卡片本身的位置与视觉口径不变。
    let margin = px(WINDOW_SHADOW_MARGIN);
    let card_size = size(px(LAUNCHER_WIDTH), px(initial_height));
    let bounds = cx
        .primary_display()
        .map(|display| {
            let visible = display.visible_bounds();
            let max_card_width = (visible.size.width - margin * 2.0).max(px(1.));
            let max_card_height = (visible.size.height - margin * 2.0).max(px(1.));
            let card_width = card_size.width.min(max_card_width);
            let card_height = card_size.height.min(max_card_height);
            let origin_x =
                visible.origin.x + ((visible.size.width - card_width) * 0.5).max(px(0.));
            let top_offset =
                ((visible.size.height - px(MAX_DROPDOWN_WINDOW_HEIGHT)) * 0.34).max(px(72.));
            let origin_y = (visible.origin.y + top_offset).min(
                (visible.origin.y + visible.size.height - card_height - margin)
                    .max(visible.origin.y + margin),
            );
            Bounds {
                origin: point(origin_x - margin, origin_y - margin),
                size: size(card_width + margin * 2.0, card_height + margin * 2.0),
            }
        })
        .unwrap_or_else(|| Bounds {
            origin: point(px(300.), px(160.)),
            size: size(
                card_size.width + margin * 2.0,
                card_size.height + margin * 2.0,
            ),
        });
    WindowBounds::Windowed(bounds)
}

fn main() {
    // `--background`（开机自启动注册时写入）：静默拉起并常驻后台，不主动弹出/抢占焦点，
    // 仅注册全局快捷键与后台服务，等待用户按快捷键呼出。
    let start_in_background = std::env::args()
        .skip(1)
        .any(|arg| arg == link_start_sys::autostart::BACKGROUND_ARG);

    gpui_kit::application()
        .with_assets(assets::AppAssets)
        .run(move |cx| {
            // 必须在使用任何 gpui-component 组件前初始化
            gpui_kit::init(cx);

            // 读取用户配置（快捷键与主题偏好）
            let config = Storage::default_location()
                .ok()
                .map(|st| {
                    let _ = st.ensure_default_config();
                    st.load_config()
                })
                .unwrap_or_default();

            // 已开启开机自启动时校正注册项为当前可执行文件（应用被移动/升级后自动修复路径）
            if config.launch_at_login {
                if let Err(err) = link_start_sys::autostart::enable() {
                    tracing::warn!("同步开机自启动项失败: {err:#}");
                }
            }

            // 在创建窗口前先同步一次主题，避免首帧闪烁
            match config.theme {
                ThemePreference::System => Theme::sync_system_appearance(None, cx),
                ThemePreference::Light => Theme::change(ThemeMode::Light, None, cx),
                ThemePreference::Dark => Theme::change(ThemeMode::Dark, None, cx),
            }
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                Theme::global_mut(cx).tokens.background = gpui_kit::transparent_black().into();
            }

            let custom_hotkey = config
                .hotkey
                .as_deref()
                .and_then(HotkeyManager::parse_hotkey);

            // 在主线程初始化全局快捷键管理器（macOS/Windows 均要求在主事件循环线程初始化与修改）
            let (hotkey_manager, hotkey_rx, hotkey_warning) =
                match HotkeyManager::start(custom_hotkey) {
                    Ok((manager, rx, warning)) => {
                        if let Some(ref msg) = warning {
                            tracing::warn!("{msg}");
                        }
                        (Some(manager), Some(rx), warning)
                    }
                    Err(err) => {
                        tracing::warn!("全局快捷键初始化失败，将继续以窗口模式启动: {err:#}");
                        (None, None, Some(format!("全局快捷键初始化失败: {err}")))
                    }
                };

            // 若要求 `--background` 静默启动但无任何生效的全局快捷键（管理器初始化失败或热键冲突），
            // 本应用不占托盘/任务栏，继续隐藏会变成无法唤起也无法退出的“幽灵进程”；
            // 此时强制回退为前台显示窗口，让用户看到报错提示并更换快捷键或退出。
            let has_active_hotkey = hotkey_rx.is_some()
                && hotkey_manager
                    .as_ref()
                    .and_then(HotkeyManager::current_hotkey)
                    .is_some();
            let effective_background = start_in_background && has_active_hotkey;
            if start_in_background && !effective_background {
                tracing::warn!("--background 启动但全局快捷键未生效，已回退为显示窗口以避免无法唤起");
            }

            // macOS 启用原生 NSVisualEffectView 毛玻璃模糊背景；Windows 使用逐像素透明背景，
            // 让窗口四角由应用自绘的 12px 圆角卡片决定，避免系统白底 + 系统圆角形成双重外框；
            // Linux 保持不透明以保证兼容性
            #[cfg(target_os = "macos")]
            let window_background = WindowBackgroundAppearance::Blurred;
            #[cfg(target_os = "windows")]
            let window_background = WindowBackgroundAppearance::Transparent;
            #[cfg(target_os = "linux")]
            let window_background = WindowBackgroundAppearance::Opaque;

            let initial_height = if hotkey_warning.is_some() {
                COMPACT_TOAST_HEIGHT
            } else {
                COMPACT_HEIGHT
            };

            let window_options = WindowOptions {
                window_bounds: Some(initial_launcher_bounds(initial_height, cx)),
                titlebar: None,
                focus: !effective_background,
                show: !effective_background,
                is_movable: true,
                is_resizable: false,
                window_background,
                ..Default::default()
            };

            let open_task = gpui_kit::open_window(window_options, cx, move |window, cx| {
                // Windows 上必须在首次激活显示前就清除 WS_EX_APPWINDOW / 设置 WS_EX_TOOLWINDOW
                // 并关闭系统圆角与投影，避免首次启动瞬间出现或残留任务栏按钮。
                #[cfg(target_os = "windows")]
                LauncherView::tune_windows_window(window);

                // Windows 上 cx.activate() 是空实现，用窗口级 activate_window 抢前台焦点，
                // 否则失焦自动隐藏逻辑会立刻把刚启动的窗口最小化。
                // 后台启动时不激活窗口，避免登录时抢焦点。
                if !effective_background {
                    window.activate_window();
                }
                let view = cx.new(|cx| {
                    LauncherView::new(
                        window,
                        cx,
                        hotkey_manager,
                        hotkey_warning,
                        effective_background,
                    )
                });

                // 通过 GPUI 异步执行器零轮询监听全局快捷键事件
                if let Some(rx) = hotkey_rx {
                    let weak_view = view.downgrade();
                    let window_handle = window.window_handle();
                    cx.spawn(async move |cx| {
                        while let Ok(event) = rx.recv().await {
                            if event == SystemEvent::ToggleWindow {
                                let _ = window_handle.update(cx, |_, window, cx| {
                                    let _ = weak_view.update(cx, |view, cx| {
                                        view.toggle_visibility(window, cx);
                                    });
                                });
                            }
                        }
                    })
                    .detach();
                }

                view
            });

            open_task.detach_and_log_err(cx);
            if !effective_background {
                cx.activate(true);
            }
        });
}
