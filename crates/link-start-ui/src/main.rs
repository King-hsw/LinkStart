mod app;

use app::LauncherView;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::prelude::*;
use gpui_kit::{WindowBounds, WindowOptions, px, size};
use link_start_sys::{HotkeyManager, Storage, SystemEvent};

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            // 必须在使用任何 gpui-component 组件前初始化
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);

            // 读取用户配置的自定义快捷键（若为空或解析失败则回退到平台默认：macOS Option+Space，Windows/Linux Ctrl+Space）
            let custom_hotkey = Storage::default_location()
                .ok()
                .and_then(|st| {
                    let _ = st.ensure_default_config();
                    st.load_config().hotkey
                })
                .and_then(|spec| HotkeyManager::parse_hotkey(&spec));

            // 在主线程注册全局快捷键（macOS 要求在主事件循环线程初始化）
            let hotkey_setup = HotkeyManager::new(custom_hotkey);
            let (hotkey_guard, hotkey_rx) = match hotkey_setup {
                Ok((manager, rx)) => (Some(manager), Some(rx)),
                Err(err) => {
                    tracing::warn!("全局快捷键注册失败，将继续以窗口模式启动: {err:#}");
                    (None, None)
                }
            };

            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(680.), px(440.)), cx)),
                titlebar: None,
                focus: true,
                show: true,
                is_movable: true,
                ..Default::default()
            };

            let open_task = gpui_kit::open_window(window_options, cx, |window, cx| {
                // Windows 上 cx.activate() 是空实现，用窗口级 activate_window 抢前台焦点，
                // 否则失焦自动隐藏逻辑会立刻把刚启动的窗口最小化。
                window.activate_window();
                let view = cx.new(|cx| LauncherView::new(window, cx));

                // 通过 GPUI 异步执行器零轮询监听全局快捷键事件
                if let Some(rx) = hotkey_rx {
                    let weak_view = view.downgrade();
                    let window_handle = window.window_handle();
                    cx.spawn(async move |cx| {
                        // 保持 HotkeyManager 存活直到应用退出
                        let _keep_alive = hotkey_guard;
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
