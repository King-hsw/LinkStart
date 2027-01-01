//! 平台窗口几何辅助能力（主要用于 macOS 保持窗口顶边锚定、向下平滑展开/收起）。

#[cfg(target_os = "macos")]
mod imp {
    use objc2::rc::Retained;
    use objc2_app_kit::{NSView, NSWindow};
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use std::ffi::c_void;

    /// 持有底层 `NSWindow` 强引用的轻量句柄，用于在主线程执行顶边锚定的尺寸调整。
    ///
    /// AppKit 默认坐标系原点在屏幕左下角，GPUI 内置的 `Window::resize` 直接调用
    /// `NSWindow::setContentSize:` 会导致窗口底边固定、顶边上下跳动；本句柄在调整
    /// 内容区高度时显式锁定 `top = frame.origin.y + frame.size.height`，保证顶部搜索栏纹丝不动。
    #[derive(Clone)]
    pub struct TopAnchoredWindow {
        ns_window: Retained<NSWindow>,
    }

    impl TopAnchoredWindow {
        /// 从 `raw_window_handle::AppKitWindowHandle::ns_view` 指针提取所属 `NSWindow`。
        ///
        /// # Safety
        /// `ns_view` 必须是当前主线程上有效且存活的 `NSView` 指针。
        pub unsafe fn from_ns_view(ns_view: *mut c_void) -> Option<Self> {
            let view = unsafe { (ns_view as *const NSView).as_ref()? };
            let ns_window = view.window()?;
            Some(Self { ns_window })
        }

        /// 保持窗口左上角（屏幕坐标顶边与左边）绝对不动，将内容区尺寸更新为 `width × height`。
        pub fn set_content_size_top_anchored(&self, width: f64, height: f64) {
            if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
                return;
            }
            let current_frame = self.ns_window.frame();
            let current_content = self.ns_window.contentRectForFrameRect(current_frame);
            if (current_content.size.width - width).abs() < 0.25
                && (current_content.size.height - height).abs() < 0.25
            {
                return;
            }

            let target_content = NSRect::new(current_content.origin, NSSize::new(width, height));
            let target_frame = self.ns_window.frameRectForContentRect(target_content);
            let top_y = current_frame.origin.y + current_frame.size.height;
            let new_frame = NSRect::new(
                NSPoint::new(current_frame.origin.x, top_y - target_frame.size.height),
                target_frame.size,
            );
            self.ns_window.setFrame_display(new_frame, true);
        }
    }
}

#[cfg(target_os = "macos")]
pub use imp::TopAnchoredWindow;

/// Windows 原生窗口显隐：常驻后台时把窗口真正隐藏（不再占用任务栏），
/// 而不是仅最小化留下一个任务栏按钮；重新呼出时以不抢激活的方式先显示再激活。
#[cfg(target_os = "windows")]
mod win32_visibility {
    use core::ffi::c_void;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SW_HIDE, SW_SHOWNA, ShowWindow, IsWindowVisible,
    };

    /// 隐藏窗口（`SW_HIDE`）：窗口从任务栏与 Alt+Tab 消失，消息循环与后台服务继续运行。
    pub fn hide_window(hwnd: isize) {
        unsafe {
            ShowWindow(hwnd as *mut c_void, SW_HIDE);
        }
    }

    /// 显示窗口但不改变前台激活状态（`SW_SHOWNA`），随后由 GPUI `activate_window` 置顶抢焦点。
    pub fn show_window_no_activate(hwnd: isize) {
        unsafe {
            ShowWindow(hwnd as *mut c_void, SW_SHOWNA);
        }
    }

    /// 查询窗口当前是否处于可见（非原生隐藏）状态。
    pub fn is_window_visible(hwnd: isize) -> bool {
        unsafe { IsWindowVisible(hwnd as *mut c_void) != 0 }
    }

    /// 启动时对启动器窗口做一次性原生调整：
    /// 1. 去除 Windows 11 顶层窗口自带的圆角、外框描边与系统投影：
    ///    本应用窗口采用透明背景 + 自绘 12px 圆角卡片，若保留系统圆角与描边会形成
    ///    「外圈白边 + 内圈边框」的双重轮廓；系统投影围着「矩形窗口」绘制而非「圆角卡片」，
    ///    会在卡片自身的柔和投影之外再套一圈矩形阴影轮廓，因此一并关闭，
    ///    仅保留应用自绘的双层 BoxShadow。旧版 Windows 不支持该属性时调用失败可忽略。
    /// 2. 清除 GPUI 默认设置的 `WS_EX_APPWINDOW` 并追加 `WS_EX_TOOLWINDOW` 扩展样式，再通过
    ///    `SetWindowPos(..., SWP_FRAMECHANGED | ...)` 刷新窗口管理器样式缓存：
    ///    从根上声明为工具窗口，不参与任务栏与 Alt+Tab。若残留 `WS_EX_APPWINDOW` 会覆盖
    ///    `WS_EX_TOOLWINDOW` 效果；没有该样式时窗口一旦可见并激活就会出现任务栏按钮。
    ///    注意不要追加 `WS_EX_NOACTIVATE`，否则唤起后输入框无法获得键盘焦点。
    pub fn tune_launcher_window(hwnd: isize) {
        use windows_sys::Win32::Graphics::Dwm::{
            DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
        };
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetSystemMetrics, GetWindowLongPtrW, ICON_BIG, ICON_SMALL, IMAGE_ICON,
            LR_SHARED, LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW,
            SetWindowLongPtrW, SetWindowPos, WM_SETICON, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
        };

        let hwnd = hwnd as *mut c_void;
        let corner_preference = DWMWCP_DONOTROUND;
        let border_color = DWMWA_COLOR_NONE;
        let nc_rendering = DWMNCRP_DISABLED;
        unsafe {
            // 为窗口绑定内嵌应用图标（资源 ID = 1，由 link-start-ui/build.rs 编入），
            // 确保任务管理器、窗口切换器等系统界面展示一致的品牌图标。
            let hmodule = GetModuleHandleW(core::ptr::null());
            if !hmodule.is_null() {
                let icon_res_id = 1usize as *const u16;
                let big_icon = LoadImageW(
                    hmodule,
                    icon_res_id,
                    IMAGE_ICON,
                    GetSystemMetrics(SM_CXICON),
                    GetSystemMetrics(SM_CYICON),
                    LR_SHARED,
                );
                if !big_icon.is_null() {
                    SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, big_icon as isize);
                }
                let small_icon = LoadImageW(
                    hmodule,
                    icon_res_id,
                    IMAGE_ICON,
                    GetSystemMetrics(SM_CXSMICON),
                    GetSystemMetrics(SM_CYSMICON),
                    LR_SHARED,
                );
                if !small_icon.is_null() {
                    SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small_icon as isize);
                }
            }

            // 工具窗口样式：清除 WS_EX_APPWINDOW 并追加 WS_EX_TOOLWINDOW，然后通知窗口管理器刷新缓存
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as usize;
            let updated_ex_style =
                (ex_style & !(WS_EX_APPWINDOW as usize)) | (WS_EX_TOOLWINDOW as usize);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, updated_ex_style as isize);
            let _ = SetWindowPos(
                hwnd,
                core::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );

            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&corner_preference as *const i32).cast(),
                std::mem::size_of_val(&corner_preference) as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                (&border_color as *const u32).cast(),
                std::mem::size_of_val(&border_color) as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY as u32,
                (&nc_rendering as *const i32).cast(),
                std::mem::size_of_val(&nc_rendering) as u32,
            );
        }
    }
}

#[cfg(target_os = "windows")]
pub use win32_visibility::{
    hide_window, is_window_visible, show_window_no_activate, tune_launcher_window,
};

/// 交互区域（如输入框）的自定义窗口拖动：GPUI 在 Windows 上没有实现
/// `Window::start_window_move`，而 `window_control_area(Drag)` 会把整块区域变成
/// `HTCAPTION` 导致输入框无法点击，因此改为按住移动超过阈值后由应用手动跟随光标移动窗口。
#[cfg(target_os = "windows")]
mod win32_drag {
    use core::ffi::c_void;
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };

    /// 一次进行中的窗口拖动会话：记录起始光标与窗口位置，鼠标移动时按位移更新窗口坐标。
    pub struct WindowDrag {
        hwnd: isize,
        start_cursor: (i32, i32),
        start_origin: (i32, i32),
    }

    /// 以当前光标位置为起点开始拖动窗口；获取光标或窗口位置失败时返回 `None`。
    pub fn begin_window_drag(hwnd: isize) -> Option<WindowDrag> {
        let mut cursor = POINT { x: 0, y: 0 };
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe {
            if GetCursorPos(&mut cursor) == 0 {
                return None;
            }
            if GetWindowRect(hwnd as *mut c_void, &mut rect) == 0 {
                return None;
            }
        }
        Some(WindowDrag {
            hwnd,
            start_cursor: (cursor.x, cursor.y),
            start_origin: (rect.left, rect.top),
        })
    }

    impl WindowDrag {
        /// 把窗口移动到与当前光标位移一致的位置（不改变大小、层级与焦点）。
        pub fn move_to_cursor(&self) {
            let mut cursor = POINT { x: 0, y: 0 };
            unsafe {
                if GetCursorPos(&mut cursor) == 0 {
                    return;
                }
                let dx = cursor.x - self.start_cursor.0;
                let dy = cursor.y - self.start_cursor.1;
                let _ = SetWindowPos(
                    self.hwnd as *mut c_void,
                    core::ptr::null_mut(),
                    self.start_origin.0 + dx,
                    self.start_origin.1 + dy,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub use win32_drag::{WindowDrag, begin_window_drag};
