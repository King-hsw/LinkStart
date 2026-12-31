mod app;
mod settings;

use app::{
    COMPACT_HEIGHT, COMPACT_TOAST_HEIGHT, LAUNCHER_WIDTH, LauncherView, MAX_DROPDOWN_WINDOW_HEIGHT,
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
    let target_size = size(px(LAUNCHER_WIDTH), px(initial_height));
    let bounds = cx
        .primary_display()
        .map(|display| {
            let visible = display.visible_bounds();
            let clamped_width = target_size.width.min(visible.size.width);
            let clamped_height = target_size.height.min(visible.size.height);
            let origin_x = visible.origin.x + ((visible.size.width - clamped_width) * 0.5).max(px(0.));
            let top_offset =
                ((visible.size.height - px(MAX_DROPDOWN_WINDOW_HEIGHT)) * 0.34).max(px(72.));
            let origin_y = (visible.origin.y + top_offset)
                .min((visible.origin.y + visible.size.height - clamped_height).max(visible.origin.y));
            Bounds {
                origin: point(origin_x, origin_y),
                size: size(clamped_width, clamped_height),
            }
        })
        .unwrap_or_else(|| Bounds {
            origin: point(px(300.), px(160.)),
            size: target_size,
        });
    WindowBounds::Windowed(bounds)
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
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

            // 在创建窗口前先同步一次主题，避免首帧闪烁
            match config.theme {
                ThemePreference::System => Theme::sync_system_appearance(None, cx),
                ThemePreference::Light => Theme::change(ThemeMode::Light, None, cx),
                ThemePreference::Dark => Theme::change(ThemeMode::Dark, None, cx),
            }
            #[cfg(target_os = "macos")]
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

            // macOS 启用原生 NSVisualEffectView 毛玻璃模糊背景；Windows/Linux 保持不透明以保证兼容性
            #[cfg(target_os = "macos")]
            let window_background = WindowBackgroundAppearance::Blurred;
            #[cfg(not(target_os = "macos"))]
            let window_background = WindowBackgroundAppearance::Opaque;

            let initial_height = if hotkey_warning.is_some() {
                COMPACT_TOAST_HEIGHT
            } else {
                COMPACT_HEIGHT
            };

            let window_options = WindowOptions {
                window_bounds: Some(initial_launcher_bounds(initial_height, cx)),
                titlebar: None,
                focus: true,
                show: true,
                is_movable: true,
                is_resizable: false,
                window_background,
                ..Default::default()
            };

            let open_task = gpui_kit::open_window(window_options, cx, |window, cx| {
                // Windows 上 cx.activate() 是空实现，用窗口级 activate_window 抢前台焦点，
                // 否则失焦自动隐藏逻辑会立刻把刚启动的窗口最小化。
                window.activate_window();
                let view =
                    cx.new(|cx| LauncherView::new(window, cx, hotkey_manager, hotkey_warning));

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
            cx.activate(true);
        });
}
