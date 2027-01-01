use crate::app::{
    LauncherView, SEARCH_BAR_HEIGHT, SettingsTab, UiPalette, ViewMode, format_compact_count,
    resolve_theme_mode,
};
use crate::assets::APP_LOGO_ASSET;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, Context, Focusable, FontWeight, MouseButton, ObjectFit,
    PathPromptOptions, SharedString, SpringAnimation, SpringConfig, Window, WindowControlArea, div,
    ease_out_quint, img, px, rgba,
};
use link_start_core::SearchTemplate;
use link_start_sys::{AppConfig, AppLauncher, Clipboard, FileIndexStatus, ThemePreference};
use std::path::PathBuf;
use std::time::Duration;

const TOGGLE_SPRING: SpringConfig = SpringConfig::new(520.0, 34.0, 1.0);

/// 常用快捷搜索预设：（前缀，名称，URL 模板）
const PRESET_SEARCH_TEMPLATES: &[(&str, &str, &str)] = &[
    ("bd", "百度", "https://www.baidu.com/s?wd={query}"),
    ("gg", "Google", "https://www.google.com/search?q={query}"),
    ("bing", "Bing", "https://www.bing.com/search?q={query}"),
    ("gh", "GitHub", "https://github.com/search?q={query}"),
    ("zh", "知乎", "https://www.zhihu.com/search?type=content&q={query}"),
    ("bili", "哔哩哔哩", "https://search.bilibili.com/all?keyword={query}"),
    ("mdn", "MDN", "https://developer.mozilla.org/zh-CN/search?q={query}"),
    ("so", "Stack Overflow", "https://stackoverflow.com/search?q={query}"),
    (
        "wiki",
        "维基百科",
        "https://zh.wikipedia.org/wiki/Special:Search?search={query}",
    ),
    ("ddg", "DuckDuckGo", "https://duckduckgo.com/?q={query}"),
];

impl LauncherView {
    pub(crate) fn open_settings(
        &mut self,
        tab: SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.view_mode, ViewMode::RecordingHotkey { .. }) {
            self.cancel_hotkey_recorder(window, cx);
        }
        self.view_mode = ViewMode::Settings(tab);
        self.confirm_reset_config = false;
        self.clear_toast();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view_mode = ViewMode::Search;
        self.confirm_reset_config = false;
        self.clear_template_inputs(window, cx);
        self.editing_template_prefix = None;
        window.focus(&self.input_state.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub(crate) fn select_settings_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if self.view_mode == ViewMode::Settings(tab) {
            return;
        }
        self.view_mode = ViewMode::Settings(tab);
        self.confirm_reset_config = false;
        cx.notify();
    }

    fn save_config_with_toast(&mut self, ok_msg: impl Into<String>, cx: &mut Context<Self>) {
        let msg = ok_msg.into();
        self.confirm_reset_config = false;
        let final_msg = match self.persist_config() {
            Ok(()) => msg,
            Err(err) => format!("{msg}，但写入配置失败: {err}"),
        };
        self.set_toast(final_msg, cx);
        cx.notify();
    }

    pub(crate) fn set_theme_preference(
        &mut self,
        pref: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.config.theme = pref;
        self.apply_current_theme(window, cx);
        let msg = match pref {
            ThemePreference::System => {
                let current_name = if resolve_theme_mode(pref, window.appearance()).is_dark() {
                    "深色"
                } else {
                    "浅色"
                };
                format!("外观主题已切换为：跟随系统（当前{current_name}）")
            }
            other => format!("外观主题已切换为：{}", other.display_name()),
        };
        self.save_config_with_toast(msg, cx);
    }

    fn set_max_results(&mut self, max: usize, cx: &mut Context<Self>) {
        self.config.max_results = max;
        self.refresh_if_active(cx);
        self.save_config_with_toast(format!("最大展示条数已设为 {max}"), cx);
    }

    fn toggle_clipboard_history(&mut self, cx: &mut Context<Self>) {
        self.config.clipboard_history_enabled = !self.config.clipboard_history_enabled;
        if self.config.clipboard_history_enabled {
            self.ensure_clipboard_watcher_started(cx);
        }
        let msg = if self.config.clipboard_history_enabled {
            "已开启后台剪贴板历史记录"
        } else {
            "已暂停后台剪贴板历史记录"
        };
        self.save_config_with_toast(msg, cx);
    }

    /// 切换开机自启动：同步写入/移除系统自启动项，成功后再持久化配置。
    fn toggle_launch_at_login(&mut self, cx: &mut Context<Self>) {
        let target = !self.config.launch_at_login;
        match link_start_sys::autostart::set_enabled(target) {
            Ok(()) => {
                self.config.launch_at_login = target;
                let msg = if target {
                    "已开启开机自启动：登录系统后将静默常驻后台，可用全局快捷键随时呼出"
                } else {
                    "已关闭开机自启动"
                };
                self.save_config_with_toast(msg, cx);
            }
            Err(err) => {
                tracing::error!("设置开机自启动失败: {err:#}");
                self.set_toast(format!("设置开机自启动失败: {err}"), cx);
                cx.notify();
            }
        }
    }

    fn set_max_clipboard_entries(&mut self, max: usize, cx: &mut Context<Self>) {
        self.config.max_clipboard_entries = max;
        if let Ok(mut guard) = self.clipboard_history.write() {
            guard.set_max_entries(max);
        }
        self.persist_clipboard_history();
        self.refresh_if_active(cx);
        self.save_config_with_toast(format!("剪贴板最大保留条数已设为 {max}"), cx);
    }

    fn clear_clipboard_from_settings(&mut self, cx: &mut Context<Self>) {
        if let Ok(mut guard) = self.clipboard_history.write() {
            guard.clear();
        }
        self.persist_clipboard_history();
        self.refresh_if_active(cx);
        self.confirm_reset_config = false;
        self.set_toast("已清空全部剪贴板历史", cx);
        cx.notify();
    }

    fn toggle_file_search_enabled(&mut self, cx: &mut Context<Self>) {
        self.config.file_search.enabled = !self.config.file_search.enabled;
        self.file_search.reload_config(&self.config);
        let msg = if self.config.file_search.enabled {
            "已启用本地文件索引与检索"
        } else {
            "已禁用本地文件索引"
        };
        self.save_config_with_toast(msg, cx);
    }

    fn toggle_mix_without_prefix(&mut self, cx: &mut Context<Self>) {
        self.config.file_search.mix_without_prefix = !self.config.file_search.mix_without_prefix;
        self.file_search.reload_config(&self.config);
        let msg = if self.config.file_search.mix_without_prefix {
            "已开启无前缀混搜文件名"
        } else {
            "已关闭无前缀混搜（使用 f / g 前缀检索文件）"
        };
        self.save_config_with_toast(msg, cx);
    }

    fn toggle_include_default_dirs(&mut self, cx: &mut Context<Self>) {
        self.config.file_search.include_default_dirs =
            !self.config.file_search.include_default_dirs;
        self.file_search.reload_config(&self.config);
        let msg = if self.config.file_search.include_default_dirs {
            "已包含系统常用目录（桌面/文档/下载），正在更新索引"
        } else {
            "已取消默认系统目录，仅索引自定义目录"
        };
        self.save_config_with_toast(msg, cx);
    }

    fn set_max_indexed_entries(&mut self, max: usize, cx: &mut Context<Self>) {
        self.config.file_search.max_indexed_entries = max;
        self.file_search.reload_config(&self.config);
        self.save_config_with_toast(
            format!("L1 索引上限已设为 {} 项", format_compact_count(max)),
            cx,
        );
    }

    fn set_content_max_file_size_kb(&mut self, kb: usize, cx: &mut Context<Self>) {
        self.config.file_search.content_max_file_size_kb = kb;
        self.file_search.reload_config(&self.config);
        self.save_config_with_toast(format!("L2 内容检索单文件上限已设为 {} MB", kb / 1024), cx);
    }

    /// 调起系统原生文件夹选择弹窗（Finder / Explorer），将所选目录加入 L1 索引并立即生效。
    fn pick_index_dirs(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("选择要纳入索引的文件夹".into()),
        });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(selected))) = rx.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                let mut added = 0usize;
                for dir in selected {
                    if dir.is_dir() && !view.config.effective_file_search_dirs().contains(&dir) {
                        view.config.file_search.index_dirs.push(dir);
                        added += 1;
                    }
                }
                if added > 0 {
                    view.file_search.reload_config(&view.config);
                    view.save_config_with_toast(
                        format!("已新增 {added} 个索引目录，正在后台更新索引"),
                        cx,
                    );
                } else {
                    view.set_toast("所选目录已在索引列表中", cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn remove_index_dir(&mut self, target: PathBuf, cx: &mut Context<Self>) {
        let before = self.config.effective_file_search_dirs().len();
        self.config.file_search.index_dirs.retain(|p| p != &target);
        self.config.search_dirs.retain(|p| p != &target);
        if self.config.effective_file_search_dirs().len() != before {
            self.file_search.reload_config(&self.config);
            self.save_config_with_toast(format!("已移除索引目录: {}", target.display()), cx);
        }
    }

    pub(crate) fn add_exclude_dir_from_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.exclude_dir_input.read(cx).value().to_string();
        let name = raw.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.exclude_dir_input
            .update(cx, |state, cx| state.set_value("", window, cx));

        if self.config.file_search.exclude_dirs.iter().any(|d| d == &name) {
            self.set_toast(format!("排除目录 `{name}` 已存在"), cx);
            cx.notify();
            return;
        }

        self.config.file_search.exclude_dirs.push(name.clone());
        self.file_search.reload_config(&self.config);
        self.save_config_with_toast(format!("已添加排除目录 `{name}`，正在刷新索引"), cx);
    }

    fn remove_exclude_dir(&mut self, name: String, cx: &mut Context<Self>) {
        let before = self.config.file_search.exclude_dirs.len();
        self.config.file_search.exclude_dirs.retain(|d| d != &name);
        if self.config.file_search.exclude_dirs.len() != before {
            self.file_search.reload_config(&self.config);
            self.save_config_with_toast(format!("已移除排除目录 `{name}`"), cx);
        }
    }

    fn clear_template_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.template_prefix_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.template_name_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.template_url_input
            .update(cx, |state, cx| state.set_value("", window, cx));
    }

    /// 搜索模板变更后立即同步激活徽章、重建 Provider 索引并刷新当前输入结果，无需手动 reload。
    fn apply_search_templates_changed(
        &mut self,
        renamed_prefix: Option<(&str, &str)>,
        cx: &mut Context<Self>,
    ) {
        self.sync_active_chip_with_templates(renamed_prefix);
        self.re_register_all_providers();
        self.refresh_if_active(cx);
        cx.notify();
    }

    fn commit_search_template(&mut self, template: SearchTemplate, cx: &mut Context<Self>) {
        let editing = self.editing_template_prefix.take();
        let prefix_changed = editing
            .as_deref()
            .is_some_and(|old| !old.eq_ignore_ascii_case(&template.prefix));

        let changed = if prefix_changed {
            // 原位更新避免重命名前缀时条目跳到列表末尾
            let normalized = SearchTemplate {
                prefix: template.prefix.trim().to_string(),
                name: template.name.trim().to_string(),
                url_template: template.url_template.trim().to_string(),
            };
            if let Some(old) = editing.as_deref() {
                if let Some(slot) = self
                    .config
                    .search_templates
                    .iter_mut()
                    .find(|t| t.prefix.eq_ignore_ascii_case(old))
                {
                    *slot = normalized;
                    true
                } else {
                    self.config.upsert_search_template(normalized)
                }
            } else {
                self.config.upsert_search_template(normalized)
            }
        } else {
            self.config.upsert_search_template(template.clone())
        };

        if !changed && !prefix_changed {
            self.set_toast(format!("搜索模板 `{}` 已是最新配置", template.prefix), cx);
            cx.notify();
            return;
        }
        self.save_config_with_toast(
            format!("已保存快捷搜索：`{}` → {}", template.prefix, template.name),
            cx,
        );
        let renamed = if prefix_changed {
            editing.as_deref().map(|old| (old, template.prefix.as_str()))
        } else {
            None
        };
        self.apply_search_templates_changed(renamed, cx);
    }

    pub(crate) fn add_preset_search_template(
        &mut self,
        prefix: &str,
        name: &str,
        url_template: &str,
        cx: &mut Context<Self>,
    ) {
        if self
            .config
            .search_templates
            .iter()
            .any(|t| t.prefix.eq_ignore_ascii_case(prefix))
        {
            self.set_toast(format!("预设 `{prefix}` 已存在，可在下方编辑或删除"), cx);
            cx.notify();
            return;
        }
        let template = SearchTemplate {
            prefix: prefix.into(),
            name: name.into(),
            url_template: url_template.into(),
        };
        if !self.config.upsert_search_template(template) {
            return;
        }
        self.save_config_with_toast(format!("已添加快捷搜索：`{prefix}` → {name}"), cx);
        self.apply_search_templates_changed(None, cx);
    }

    pub(crate) fn save_search_template_from_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prefix = self
            .template_prefix_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let name = self.template_name_input.read(cx).value().trim().to_string();
        let url_template = self
            .template_url_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if prefix.is_empty() && name.is_empty() && url_template.is_empty() {
            return;
        }
        let template = SearchTemplate {
            prefix,
            name,
            url_template,
        };
        if let Err(err) = template.validate() {
            self.set_toast(format!("无法保存搜索模板：{err}"), cx);
            cx.notify();
            return;
        }

        // 新增模板或编辑时改了前缀，均禁止静默覆盖另一个已存在的同名模板
        let prefix_exists = self
            .config
            .search_templates
            .iter()
            .any(|t| t.prefix.eq_ignore_ascii_case(&template.prefix));
        let conflicts_with_other = match self.editing_template_prefix.as_deref() {
            Some(old) => !old.eq_ignore_ascii_case(&template.prefix) && prefix_exists,
            None => prefix_exists,
        };
        if conflicts_with_other {
            self.set_toast(
                format!(
                    "前缀 `{}` 已被其他模板占用，请换用其他前缀或先编辑/删除原模板",
                    template.prefix
                ),
                cx,
            );
            cx.notify();
            return;
        }

        self.clear_template_inputs(window, cx);
        self.commit_search_template(template, cx);
    }

    pub(crate) fn start_edit_search_template(
        &mut self,
        prefix: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(template) = self
            .config
            .search_templates
            .iter()
            .find(|t| t.prefix == prefix)
            .cloned()
        else {
            return;
        };
        self.template_prefix_input
            .update(cx, |state, cx| state.set_value(template.prefix.clone(), window, cx));
        self.template_name_input
            .update(cx, |state, cx| state.set_value(template.name.clone(), window, cx));
        self.template_url_input
            .update(cx, |state, cx| state.set_value(template.url_template.clone(), window, cx));
        self.editing_template_prefix = Some(template.prefix.clone());
        self.set_toast(
            format!("正在编辑 `{}`，修改后点「保存修改」或按回车", template.prefix),
            cx,
        );
        cx.notify();
    }

    pub(crate) fn cancel_edit_search_template(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_template_inputs(window, cx);
        self.editing_template_prefix = None;
        cx.notify();
    }

    pub(crate) fn remove_search_template(
        &mut self,
        prefix: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.config.remove_search_template(&prefix) {
            return;
        }
        if self
            .editing_template_prefix
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case(&prefix))
        {
            self.cancel_edit_search_template(window, cx);
        }
        self.save_config_with_toast(format!("已移除快捷搜索：`{prefix}`"), cx);
        self.apply_search_templates_changed(None, cx);
    }

    fn trigger_rebuild_file_index_from_settings(&mut self, cx: &mut Context<Self>) {
        if self.config.file_search.enabled {
            self.file_index_status = FileIndexStatus::Indexing;
            self.file_search.rebuild_index();
            self.set_toast("正在后台重建本地文件索引…", cx);
        } else {
            self.set_toast("请先启用本地文件索引", cx);
        }
        cx.notify();
    }

    fn open_data_dir_from_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(ref st) = self.storage {
            let _ = st.ensure_dirs();
            match AppLauncher::open_directory(st.data_dir()) {
                Ok(()) => {
                    self.set_toast("已在系统文件管理器中打开数据目录", cx);
                }
                Err(err) => {
                    tracing::error!("打开配置目录失败: {err:#}");
                    self.set_toast("打开配置目录失败", cx);
                }
            }
        } else {
            self.set_toast("无法定位配置目录", cx);
        }
        cx.notify();
    }

    fn copy_config_path_from_settings(&mut self, cx: &mut Context<Self>) {
        let Some(ref st) = self.storage else {
            self.set_toast("无法定位配置文件路径", cx);
            cx.notify();
            return;
        };
        let path_str = st.data_dir().join("config.json").to_string_lossy().into_owned();
        match Clipboard::copy_text(&path_str) {
            Ok(()) => self.set_toast(format!("已复制路径: {path_str}"), cx),
            Err(err) => {
                tracing::error!("复制配置路径失败: {err:#}");
                self.set_toast("复制路径失败", cx);
            }
        }
        cx.notify();
    }

    fn reset_config_to_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.confirm_reset_config {
            self.confirm_reset_config = true;
            self.set_toast(
                "再次点击「确认恢复默认」将重置全部配置（保留剪贴板与使用记录）",
                cx,
            );
            cx.notify();
            return;
        }

        self.confirm_reset_config = false;
        self.cancel_edit_search_template(window, cx);
        self.config = AppConfig::default();
        if let Err(err) = link_start_sys::autostart::set_enabled(false) {
            tracing::warn!("恢复默认设置时移除开机自启动项失败: {err:#}");
        }
        self.apply_current_theme(window, cx);
        if let Some(ref mut hm) = self.hotkey_manager {
            let _ = hm.set_hotkey(link_start_sys::HotkeyManager::default_hotkey());
        }
        if let Ok(mut guard) = self.clipboard_history.write() {
            guard.set_max_entries(self.config.max_clipboard_entries);
        }
        self.ensure_clipboard_watcher_started(cx);
        self.sync_active_chip_with_templates(None);
        self.re_register_all_providers();
        self.file_search.reload_config(&self.config);
        self.refresh_if_active(cx);
        self.save_config_with_toast("已恢复全部默认设置并写入 config.json", cx);
    }

    /// 顶部设置标题栏（标题 + 四个分组标签 + 返回搜索按钮）。
    pub(crate) fn render_settings_header(
        &self,
        active_tab: SettingsTab,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tabs = [
            (SettingsTab::General, "常规"),
            (SettingsTab::WebSearch, "网页搜索"),
            (SettingsTab::FileSearch, "文件搜索"),
            (SettingsTab::Data, "数据与插件"),
        ];

        let tab_buttons = tabs.into_iter().enumerate().map(|(idx, (tab, label))| {
            let is_active = tab == active_tab;
            div()
                .id(("settings-tab", idx))
                .px_3()
                .py(px(5.))
                .rounded(px(7.))
                .bg(if is_active {
                    palette.card_active_bg
                } else {
                    palette.pill_bg
                })
                .border_1()
                .border_color(if is_active {
                    palette.accent
                } else {
                    palette.pill_border
                })
                .text_xs()
                .font_weight(if is_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_active {
                    palette.text_primary
                } else {
                    palette.text_secondary
                })
                .cursor_pointer()
                .hover(move |s| s.bg(palette.pill_hover_bg).text_color(palette.text_primary))
                .active(move |s| s.bg(palette.pill_active_bg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_settings_tab(tab, cx);
                }))
                .child(label)
        });

        div()
            .w_full()
            .h(px(SEARCH_BAR_HEIGHT))
            .flex_shrink_0()
            .px_4()
            .border_b_1()
            .border_color(palette.divider)
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .window_control_area(WindowControlArea::Drag)
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.start_window_move();
                            })
                            .child(
                                div()
                                    .w(px(28.))
                                    .h(px(28.))
                                    .rounded(px(8.))
                                    .bg(palette.accent_soft)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(palette.accent)
                                    .child(Icon::new(IconName::Settings)),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("偏好设置"),
                            ),
                    )
                    .child(div().flex().items_center().gap_1().children(tab_buttons)),
            )
            .child(
                div()
                    .id("settings-back-to-search")
                    .px_2()
                    .py(px(5.))
                    .rounded(px(7.))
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
                        this.close_settings(window, cx);
                    }))
                    .child("返回搜索 (Esc)"),
            )
            .into_any_element()
    }

    /// 设置主内容区（支持纵向滚动，切换分组时附带丝滑淡入上浮过渡）。
    pub(crate) fn render_settings_body(
        &self,
        active_tab: SettingsTab,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content: AnyElement = match active_tab {
            SettingsTab::General => self.render_general_tab(palette, cx),
            SettingsTab::WebSearch => self.render_web_search_tab(palette, cx),
            SettingsTab::FileSearch => self.render_file_search_tab(palette, cx),
            SettingsTab::Data => self.render_data_tab(palette, cx),
        };

        div()
            .id("settings-scroll-container")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .child(
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(content)
                    .with_animation(
                        ("settings-tab-body", active_tab.index()),
                        Animation::new(Duration::from_millis(165)).with_easing(ease_out_quint()),
                        |el, t| el.opacity(t).pt(px(12.0 + (1.0 - t) * 6.0)),
                    ),
            )
            .into_any_element()
    }

    fn render_general_tab(&self, palette: UiPalette, cx: &mut Context<Self>) -> AnyElement {
        let theme_options = [
            (ThemePreference::System, "◐ 跟随系统"),
            (ThemePreference::Light, "☀ 浅色"),
            (ThemePreference::Dark, "☾ 深色"),
        ];
        let theme_pills = theme_options.into_iter().enumerate().map(|(i, (pref, label))| {
            let active = self.config.theme == pref;
            Self::pill_button(("set-theme", i), label, active, palette).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.set_theme_preference(pref, window, cx);
                },
            ))
        });

        let max_res_options = [20usize, 50, 80, 100];
        let max_res_pills = max_res_options.into_iter().enumerate().map(|(i, val)| {
            let active = self.config.max_results == val;
            Self::pill_button(("set-max-res", i), format!("{val}"), active, palette).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.set_max_results(val, cx);
                }),
            )
        });

        let clip_cap_options = [50usize, 100, 200, 500];
        let clip_cap_pills = clip_cap_options.into_iter().enumerate().map(|(i, val)| {
            let active = self.config.max_clipboard_entries == val;
            Self::pill_button(("set-clip-cap", i), format!("{val}"), active, palette).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.set_max_clipboard_entries(val, cx);
                }),
            )
        });

        let clip_count = self
            .clipboard_history
            .read()
            .map(|g| g.len())
            .unwrap_or(0);
        let hotkey_label = self.current_hotkey_label();

        div()
            .flex()
            .flex_col()
            .gap_3()
            // 1. 外观与快捷键
            .child(
                Self::section_card(palette)
                    .child(Self::setting_row(
                        "外观主题",
                        "切换跟随系统、浅色或深色毛玻璃界面",
                        palette,
                        div().flex().items_center().gap_1().children(theme_pills),
                    ))
                    .child(Self::row_divider(palette))
                    .child(Self::setting_row(
                        "全局呼出快捷键",
                        "修改或恢复系统级唤起热键，支持一键预设与实时录制",
                        palette,
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_2()
                                    .py(px(4.))
                                    .rounded(px(6.))
                                    .bg(palette.pill_bg)
                                    .border_1()
                                    .border_color(palette.pill_border)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child(hotkey_label),
                            )
                            .child(
                                Self::action_button(
                                    "settings-edit-hotkey",
                                    "录制快捷键",
                                    true,
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_hotkey_recorder_from_settings(window, cx);
                                })),
                            )
                            .child(
                                Self::action_button(
                                    "settings-reset-hotkey",
                                    "恢复默认",
                                    false,
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.reset_hotkey_to_default(window, cx);
                                })),
                            ),
                    ))
                    .child(Self::row_divider(palette))
                    .child(Self::setting_row(
                        "开机自启动",
                        "登录系统后静默启动并常驻后台（不弹出窗口、不占任务栏），随时用全局快捷键呼出",
                        palette,
                        Self::toggle_switch(
                            "toggle-launch-at-login",
                            self.config.launch_at_login,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.toggle_launch_at_login(cx);
                            }),
                        ),
                    ))
                    .child(Self::row_divider(palette))
                    .child(Self::setting_row(
                        "列表最大展示条数",
                        "每次搜索最多返回的候选结果数量",
                        palette,
                        div().flex().items_center().gap_1().children(max_res_pills),
                    )),
            )
            // 2. 剪贴板历史
            .child(
                Self::section_card(palette)
                    .child(Self::setting_row(
                        "剪贴板历史记录",
                        format!("后台记录复制过的文本，输入 cb + 空格可检索（当前 {clip_count} 条）"),
                        palette,
                        Self::toggle_switch(
                            "toggle-clipboard",
                            self.config.clipboard_history_enabled,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.toggle_clipboard_history(cx);
                            }),
                        ),
                    ))
                    .child(Self::row_divider(palette))
                    .child(Self::setting_row(
                        "剪贴板最大保留条数",
                        "超出上限时自动淘汰最早的历史记录",
                        palette,
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex().items_center().gap_1().children(clip_cap_pills))
                            .child(
                                Self::action_button("settings-clear-clip", "清空", false, palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_clipboard_from_settings(cx);
                                    })),
                            ),
                    )),
            )
            // 3. 关于 Link Start
            .child(
                Self::section_card(palette).child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    img(APP_LOGO_ASSET)
                                        .w(px(44.))
                                        .h(px(44.))
                                        .flex_shrink_0()
                                        .object_fit(ObjectFit::Contain)
                                        .image_cache(&self.icon_cache),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.))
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
                                                        .child("Link Start"),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(6.))
                                                        .py(px(1.))
                                                        .rounded(px(5.))
                                                        .bg(palette.accent_soft)
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(palette.accent)
                                                        .child(concat!(
                                                            "v",
                                                            env!("CARGO_PKG_VERSION")
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(palette.text_secondary)
                                                .truncate()
                                                .child("跨平台极速效率启动器 · MIT / Apache-2.0"),
                                        ),
                                ),
                        )
                        .child(
                            Self::action_button("settings-open-github", "GitHub 主页", false, palette)
                                .on_click(|_, _, cx| {
                                    cx.open_url("https://github.com/King-hsw/LinkStart");
                                }),
                        ),
                ),
            )
            .into_any_element()
    }

    fn render_web_search_tab(&self, palette: UiPalette, cx: &mut Context<Self>) -> AnyElement {
        let preset_chips: Vec<AnyElement> = PRESET_SEARCH_TEMPLATES
            .iter()
            .enumerate()
            .map(|(idx, &(prefix, name, url_template))| {
                let installed = self
                    .config
                    .search_templates
                    .iter()
                    .any(|t| t.prefix.eq_ignore_ascii_case(prefix));
                div()
                    .id(("preset-search-template", idx))
                    .px_2()
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(if installed {
                        palette.card_active_bg
                    } else {
                        palette.pill_bg
                    })
                    .border_1()
                    .border_color(if installed {
                        palette.accent
                    } else {
                        palette.pill_border
                    })
                    .text_xs()
                    .text_color(if installed {
                        palette.text_muted
                    } else {
                        palette.text_primary
                    })
                    .cursor_pointer()
                    .hover(move |s| s.bg(palette.pill_hover_bg).border_color(palette.accent))
                    .active(move |s| s.bg(palette.pill_active_bg))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.add_preset_search_template(prefix, name, url_template, cx);
                    }))
                    .child(format!("{prefix} · {name}"))
                    .into_any_element()
            })
            .collect();

        let template_rows: Vec<AnyElement> = self
            .config
            .search_templates
            .iter()
            .enumerate()
            .map(|(idx, tpl)| {
                let edit_prefix = tpl.prefix.clone();
                let remove_prefix = tpl.prefix.clone();
                let badge_prefix = tpl.prefix.clone();
                let is_editing =
                    self.editing_template_prefix.as_deref() == Some(tpl.prefix.as_str());
                div()
                    .w_full()
                    .px_2()
                    .py(px(5.))
                    .rounded(px(6.))
                    .bg(if is_editing {
                        palette.card_active_bg
                    } else {
                        palette.pill_bg
                    })
                    .border_1()
                    .border_color(if is_editing {
                        palette.accent
                    } else {
                        palette.pill_border
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(palette.accent_soft)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.accent)
                                    .child(badge_prefix),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .child(tpl.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.text_secondary)
                                            .truncate()
                                            .child(tpl.url_template.clone()),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id(("edit-search-template", idx))
                                    .px_2()
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(palette.pill_hover_bg)
                                            .text_color(palette.text_primary)
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_edit_search_template(
                                            edit_prefix.clone(),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child("编辑"),
                            )
                            .child(
                                div()
                                    .id(("remove-search-template", idx))
                                    .px_2()
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(palette.error_bg).text_color(palette.error_text)
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.remove_search_template(remove_prefix.clone(), window, cx);
                                    }))
                                    .child("删除"),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        let is_editing = self.editing_template_prefix.is_some();
        let submit_label = if is_editing {
            "保存修改"
        } else {
            "添加模板"
        };
        let count = self.config.search_templates.len();

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                Self::section_card(palette).child(Self::setting_row(
                    "快捷网页搜索",
                    format!("输入「前缀 + 空格 + 关键词」直达对应站点搜索（当前 {count} 条）"),
                    palette,
                    div()
                        .px_2()
                        .py(px(4.))
                        .rounded(px(6.))
                        .bg(palette.accent_soft)
                        .text_xs()
                        .text_color(palette.accent)
                        .child("例：bd rust"),
                )),
            )
            .child(
                Self::section_card(palette)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("常用预设"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child("点击即可一键添加，已添加的预设会高亮显示"),
                            ),
                    )
                    .child(div().flex().flex_wrap().gap_1().children(preset_chips)),
            )
            .child(
                Self::section_card(palette)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("自定义搜索模板"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child("支持任意带 {query} 占位符的搜索 URL，前缀不区分大小写，保存后立即生效"),
                            ),
                    )
                    .when(!template_rows.is_empty(), |el| {
                        el.child(div().flex().flex_col().gap_1().children(template_rows))
                    })
                    .child(Self::row_divider(palette))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(104.))
                                            .flex_shrink_0()
                                            .px_2()
                                            .py(px(2.))
                                            .rounded(px(6.))
                                            .bg(palette.pill_bg)
                                            .border_1()
                                            .border_color(palette.pill_border)
                                            .child(
                                                Input::new(&self.template_prefix_input)
                                                    .appearance(false),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .px_2()
                                            .py(px(2.))
                                            .rounded(px(6.))
                                            .bg(palette.pill_bg)
                                            .border_1()
                                            .border_color(palette.pill_border)
                                            .child(
                                                Input::new(&self.template_name_input)
                                                    .appearance(false),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .px_2()
                                            .py(px(2.))
                                            .rounded(px(6.))
                                            .bg(palette.pill_bg)
                                            .border_1()
                                            .border_color(palette.pill_border)
                                            .child(
                                                Input::new(&self.template_url_input)
                                                    .appearance(false),
                                            ),
                                    )
                                    .child(
                                        Self::action_button(
                                            "settings-save-search-template",
                                            submit_label,
                                            true,
                                            palette,
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.save_search_template_from_inputs(window, cx);
                                        })),
                                    )
                                    .when(is_editing, |el| {
                                        el.child(
                                            Self::action_button(
                                                "settings-cancel-search-template",
                                                "取消",
                                                false,
                                                palette,
                                            )
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.cancel_edit_search_template(window, cx);
                                            })),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child("URL 模板需包含 {query}，关键词会自动做 URL 编码；输入框内按回车即可保存"),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_file_search_tab(&self, palette: UiPalette, cx: &mut Context<Self>) -> AnyElement {
        let status_summary: SharedString = match self.file_index_status {
            FileIndexStatus::Disabled => "已禁用 · 启用后将自动在后台建立紧凑内存索引".into(),
            FileIndexStatus::LoadingSnapshot => "正在从磁盘快照恢复文件索引…".into(),
            FileIndexStatus::Indexing => "正在后台多线程构建文件索引…".into(),
            FileIndexStatus::Ready { count } => format!(
                "运行中 · 已索引 {} 项，实时监听文件变更",
                format_compact_count(count)
            )
            .into(),
        };

        let custom_dirs = self.config.effective_file_search_dirs();
        let dir_rows: Vec<AnyElement> = custom_dirs
            .into_iter()
            .enumerate()
            .map(|(idx, dir)| {
                let display = dir.to_string_lossy().into_owned();
                let target = dir.clone();
                div()
                    .w_full()
                    .px_2()
                    .py(px(5.))
                    .rounded(px(6.))
                    .bg(palette.pill_bg)
                    .border_1()
                    .border_color(palette.pill_border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_color(palette.accent)
                                    .child(Icon::new(IconName::Folder)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(palette.text_primary)
                                    .truncate()
                                    .child(display),
                            ),
                    )
                    .child(
                        div()
                            .id(("remove-index-dir", idx))
                            .px_2()
                            .py(px(2.))
                            .rounded(px(4.))
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(palette.error_bg).text_color(palette.error_text))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_index_dir(target.clone(), cx);
                            }))
                            .child("移除"),
                    )
                    .into_any_element()
            })
            .collect();

        let exclude_chips: Vec<AnyElement> = self
            .config
            .file_search
            .exclude_dirs
            .iter()
            .enumerate()
            .map(|(idx, name)| {
                let name_owned = name.clone();
                div()
                    .id(("remove-exclude-dir", idx))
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
                    .hover(move |s| s.bg(palette.error_bg).text_color(palette.error_text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.remove_exclude_dir(name_owned.clone(), cx);
                    }))
                    .child(format!("{name} ×"))
                    .into_any_element()
            })
            .collect();

        let max_entries_opts = [
            (100_000usize, "10万"),
            (300_000, "30万"),
            (500_000, "50万"),
            (1_000_000, "100万"),
        ];
        let max_entries_pills = max_entries_opts.into_iter().enumerate().map(|(i, (val, label))| {
            let active = self.config.file_search.max_indexed_entries == val;
            Self::pill_button(("set-max-idx", i), label, active, palette).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.set_max_indexed_entries(val, cx);
                },
            ))
        });

        let content_mb_opts = [
            (1_024usize, "1 MB"),
            (2_048, "2 MB"),
            (5_120, "5 MB"),
            (10_240, "10 MB"),
        ];
        let content_mb_pills = content_mb_opts.into_iter().enumerate().map(|(i, (kb, label))| {
            let active = self.config.file_search.content_max_file_size_kb == kb;
            Self::pill_button(("set-l2-mb", i), label, active, palette).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.set_content_max_file_size_kb(kb, cx);
                },
            ))
        });

        div()
            .flex()
            .flex_col()
            .gap_3()
            // 1. 索引状态 + 基础开关
            .child(
                Self::section_card(palette)
                    .child(Self::setting_row(
                        "本地文件索引状态",
                        status_summary,
                        palette,
                        Self::action_button("settings-rebuild-idx", "立即重建索引", true, palette)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_rebuild_file_index_from_settings(cx);
                            })),
                    ))
                    .child(Self::row_divider(palette))
                    .child(Self::setting_row(
                        "启用文件与内容检索",
                        "使用 f <词> 搜文件名、g <词> 搜正文，支持拼音与 ext:/in:/! 过滤",
                        palette,
                        Self::toggle_switch(
                            "toggle-fs-enabled",
                            self.config.file_search.enabled,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.toggle_file_search_enabled(cx);
                            }),
                        ),
                    ))
                    .child(Self::row_divider(palette))
                    .child(Self::setting_row(
                        "无前缀混搜文件名",
                        "开启后无需输入 f 前缀，直接输入 2 字以上即可混入文件结果",
                        palette,
                        Self::toggle_switch(
                            "toggle-fs-mix",
                            self.config.file_search.mix_without_prefix,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.toggle_mix_without_prefix(cx);
                            }),
                        ),
                    ))
                    .child(Self::row_divider(palette))
                    .child(Self::setting_row(
                        "包含系统常用目录",
                        "自动索引桌面（Desktop）、文档（Documents）与下载（Downloads）",
                        palette,
                        Self::toggle_switch(
                            "toggle-fs-default-dirs",
                            self.config.file_search.include_default_dirs,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.toggle_include_default_dirs(cx);
                            }),
                        ),
                    )),
            )
            // 2. 自定义索引目录
            .child(
                Self::section_card(palette)
                    .child(Self::setting_row(
                        "自定义索引目录",
                        "添加代码仓库、资料盘或工作文件夹纳入毫秒级检索",
                        palette,
                        Self::action_button("settings-pick-dir", "+ 选择文件夹…", true, palette)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_index_dirs(cx);
                            })),
                    ))
                    .child(if dir_rows.is_empty() {
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child("暂未添加额外目录，点击右侧「+ 选择文件夹…」即可添加")
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(dir_rows)
                            .into_any_element()
                    }),
            )
            // 3. 排除目录 + 性能上限
            .child(
                Self::section_card(palette)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .child("自定义排除目录名"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.text_secondary)
                                            .child("已默认排除 .git、node_modules、target、dist、build 等构建目录"),
                                    ),
                            )
                            .when(!exclude_chips.is_empty(), |el| {
                                el.child(div().flex().flex_wrap().gap_1().children(exclude_chips))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .px_2()
                                            .py(px(2.))
                                            .rounded(px(6.))
                                            .bg(palette.pill_bg)
                                            .border_1()
                                            .border_color(palette.pill_border)
                                            .child(
                                                Input::new(&self.exclude_dir_input)
                                                    .appearance(false),
                                            ),
                                    )
                                    .child(
                                        Self::action_button(
                                            "settings-add-exclude",
                                            "添加",
                                            false,
                                            palette,
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_exclude_dir_from_input(window, cx);
                                        })),
                                    ),
                            ),
                    )
                    .child(Self::row_divider(palette))
                    .child(Self::setting_row(
                        "L1 最大索引条目上限",
                        "限制内存安全上限，20 万条目约占用 ~12 MB 内存",
                        palette,
                        div().flex().items_center().gap_1().children(max_entries_pills),
                    ))
                    .child(Self::row_divider(palette))
                    .child(Self::setting_row(
                        "L2 内容检索单文件上限",
                        "跳过超过该大小的超大文本文件以保证毫秒响应",
                        palette,
                        div().flex().items_center().gap_1().children(content_mb_pills),
                    )),
            )
            .into_any_element()
    }

    fn render_data_tab(&self, palette: UiPalette, cx: &mut Context<Self>) -> AnyElement {
        let config_path_display = self
            .storage
            .as_ref()
            .map(|st| st.data_dir().join("config.json").to_string_lossy().into_owned())
            .unwrap_or_else(|| "未知路径".to_string());
        let plugins_path_display = self
            .storage
            .as_ref()
            .map(|st| st.plugins_dir().to_string_lossy().into_owned())
            .unwrap_or_else(|| "未知路径".to_string());

        let reset_label = if self.confirm_reset_config {
            "确认恢复默认"
        } else {
            "恢复默认设置"
        };

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                Self::section_card(palette)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("配置文件（config.json）"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child("本界面所有改动会自动写入该文件；自定义命令也可在其中高级编辑"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .bg(palette.pill_bg)
                                    .border_1()
                                    .border_color(palette.pill_border)
                                    .text_xs()
                                    .text_color(palette.text_primary)
                                    .truncate()
                                    .child(config_path_display),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Self::action_button(
                                    "settings-open-data-dir",
                                    "打开数据目录",
                                    true,
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_data_dir_from_settings(cx);
                                })),
                            )
                            .child(
                                Self::action_button(
                                    "settings-copy-cfg-path",
                                    "复制配置路径",
                                    false,
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_config_path_from_settings(cx);
                                })),
                            ),
                    ),
            )
            .child(
                Self::section_card(palette)
                    .child(Self::setting_row(
                        "外部插件目录",
                        plugins_path_display,
                        palette,
                        Self::action_button("settings-reload-all", "重载配置与插件", false, palette)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reload_config_and_plugins(window, cx);
                            })),
                    ))
                    .child(Self::row_divider(palette))
                    .child(Self::setting_row(
                        "已安装应用缓存",
                        "安装或卸载新软件后可手动刷新应用列表与图标缓存",
                        palette,
                        Self::action_button("settings-rescan-apps", "重新扫描应用", false, palette)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_rescan_apps_background(cx);
                            })),
                    ))
                    .child(Self::row_divider(palette))
                    .child(Self::setting_row(
                        "重置全部偏好设置",
                        "将主题、热键与文件索引配置恢复为默认（不清空剪贴板与常用统计）",
                        palette,
                        div()
                            .id("settings-reset-defaults")
                            .px_3()
                            .py(px(5.))
                            .rounded(px(6.))
                            .bg(if self.confirm_reset_config {
                                palette.error_bg
                            } else {
                                palette.pill_bg
                            })
                            .border_1()
                            .border_color(if self.confirm_reset_config {
                                palette.error_border
                            } else {
                                palette.pill_border
                            })
                            .text_xs()
                            .text_color(if self.confirm_reset_config {
                                palette.error_text
                            } else {
                                palette.text_primary
                            })
                            .cursor_pointer()
                            .hover(move |s| {
                                s.bg(palette.error_bg)
                                    .border_color(palette.error_border)
                                    .text_color(palette.error_text)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_config_to_defaults(window, cx);
                            }))
                            .child(reset_label),
                    )),
            )
            .into_any_element()
    }

    fn section_card(palette: UiPalette) -> gpui_kit::Div {
        div()
            .w_full()
            .px_3()
            .py_3()
            .rounded(px(10.))
            .bg(palette.card_bg)
            .border_1()
            .border_color(palette.card_border)
            .flex()
            .flex_col()
            .gap_3()
    }

    fn row_divider(palette: UiPalette) -> gpui_kit::Div {
        div().w_full().h(px(1.)).bg(palette.divider)
    }

    fn setting_row(
        title: impl Into<SharedString>,
        desc: impl Into<SharedString>,
        palette: UiPalette,
        control: impl IntoElement,
    ) -> gpui_kit::Div {
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(title.into()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .truncate()
                            .child(desc.into()),
                    ),
            )
            .child(control)
    }

    fn pill_button(
        id: (&'static str, usize),
        label: impl Into<SharedString>,
        active: bool,
        palette: UiPalette,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        div()
            .id(id)
            .px_2()
            .py(px(4.))
            .rounded(px(6.))
            .bg(if active {
                palette.card_active_bg
            } else {
                palette.pill_bg
            })
            .border_1()
            .border_color(if active {
                palette.accent
            } else {
                palette.pill_border
            })
            .text_xs()
            .text_color(if active {
                palette.text_primary
            } else {
                palette.pill_text
            })
            .cursor_pointer()
            .hover(move |s| s.bg(palette.pill_hover_bg).border_color(palette.accent))
            .active(move |s| s.bg(palette.pill_active_bg))
            .child(label.into())
    }

    fn action_button(
        id: &'static str,
        label: impl Into<SharedString>,
        primary: bool,
        palette: UiPalette,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        div()
            .id(id)
            .px_3()
            .py(px(5.))
            .rounded(px(6.))
            .bg(if primary {
                palette.card_active_bg
            } else {
                palette.pill_bg
            })
            .border_1()
            .border_color(if primary {
                palette.accent
            } else {
                palette.pill_border
            })
            .text_xs()
            .text_color(palette.text_primary)
            .cursor_pointer()
            .hover(move |s| s.bg(palette.pill_hover_bg).border_color(palette.accent))
            .active(move |s| s.bg(palette.pill_active_bg))
            .child(label.into())
    }

    /// 物理弹簧驱动的开关组件：滑块位置与轨道颜色均平滑过渡。
    fn toggle_switch(
        id: &'static str,
        enabled: bool,
        palette: UiPalette,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> AnyElement {
        let knob_off = palette.text_secondary;
        let knob_on = rgba(0xffffffff);
        let track_off = palette.pill_bg;
        let track_on = palette.accent;
        let border_off = palette.pill_border;
        let border_on = palette.accent;

        div()
            .id(id)
            .w(px(38.))
            .h(px(22.))
            .px(px(2.))
            .rounded(px(11.))
            .border_1()
            .flex()
            .items_center()
            .cursor_pointer()
            .on_click(on_click)
            .with_spring(
                (id, 1usize),
                SpringAnimation::new(TOGGLE_SPRING).to(enabled),
                move |track, phase| {
                    let track_bg = phase.interpolate_clamped(track_off, track_on);
                    let border_col = phase.interpolate_clamped(border_off, border_on);
                    let knob_col = phase.interpolate_clamped(knob_off, knob_on);
                    let offset = phase.interpolate_clamped(px(0.), px(16.));
                    track.bg(track_bg).border_color(border_col).child(
                        div()
                            .w(px(16.))
                            .h(px(16.))
                            .ml(offset)
                            .rounded(px(8.))
                            .bg(knob_col),
                    )
                },
            )
            .into_any_element()
    }
}
