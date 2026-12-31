use crate::model::{Action, IconSource, InternalAction, SearchItem};
use crate::provider::CommandProvider;

/// 内置 Link Start 控制命令 Provider（刷新索引、打开配置目录、退出应用）。
pub struct BuiltinCommandsProvider;

impl CommandProvider for BuiltinCommandsProvider {
    fn id(&self) -> &str {
        "builtin.commands"
    }

    fn items(&self) -> Vec<SearchItem> {
        vec![
            SearchItem::new(
                "cmd:rescan_apps",
                "重新扫描本机应用",
                Action::Internal(InternalAction::RescanApps),
            )
            .with_subtitle("Link Start · 刷新应用列表与拼音索引")
            .with_keywords(vec![
                "reload".into(),
                "refresh".into(),
                "rescan".into(),
                "刷新应用".into(),
                "重建索引".into(),
            ])
            .with_icon(IconSource::Builtin("settings".into())),
            SearchItem::new(
                "cmd:rebuild_file_index",
                "重建本地文件索引",
                Action::Internal(InternalAction::RebuildFileIndex),
            )
            .with_subtitle("Link Start · 后台重新扫描文件索引并刷新磁盘快照")
            .with_keywords(vec![
                "reindex".into(),
                "rebuild".into(),
                "file index".into(),
                "everything".into(),
                "重建文件索引".into(),
                "刷新文件索引".into(),
                "文件索引".into(),
            ])
            .with_icon(IconSource::Builtin("settings".into())),
            SearchItem::new(
                "cmd:reload_config",
                "热重载配置与外部插件",
                Action::Internal(InternalAction::ReloadConfig),
            )
            .with_subtitle("Link Start · 重新加载 config.json、自定义命令与 plugins 目录")
            .with_keywords(vec![
                "reload config".into(),
                "plugins".into(),
                "重载配置".into(),
                "刷新插件".into(),
            ])
            .with_icon(IconSource::Builtin("settings".into())),
            SearchItem::new(
                "cmd:open_settings",
                "打开偏好设置",
                Action::Internal(InternalAction::OpenSettings),
            )
            .with_subtitle("Link Start · 图形化管理外观、快捷键、文件索引目录与剪贴板历史（⌘,）")
            .with_keywords(vec![
                "settings".into(),
                "preferences".into(),
                "options".into(),
                "config".into(),
                "设置".into(),
                "偏好设置".into(),
                "选项".into(),
                "配置界面".into(),
            ])
            .with_icon(IconSource::Builtin("settings".into())),
            SearchItem::new(
                "cmd:configure_hotkey",
                "设置全局呼出快捷键",
                Action::Internal(InternalAction::ConfigureHotkey),
            )
            .with_subtitle("Link Start · 在界面中录制、切换或恢复默认唤起快捷键")
            .with_keywords(vec![
                "hotkey".into(),
                "shortcut".into(),
                "keybind".into(),
                "快捷键".into(),
                "热键".into(),
                "呼出".into(),
                "唤起".into(),
            ])
            .with_icon(IconSource::Builtin("settings".into())),
            SearchItem::new(
                "cmd:cycle_theme",
                "切换界面外观主题",
                Action::Internal(InternalAction::CycleTheme),
            )
            .with_subtitle("Link Start · 在跟随系统、浅色与深色毛玻璃主题间循环切换")
            .with_keywords(vec![
                "theme".into(),
                "dark".into(),
                "light".into(),
                "system".into(),
                "appearance".into(),
                "主题".into(),
                "浅色".into(),
                "深色".into(),
                "暗黑".into(),
                "跟随系统".into(),
                "外观".into(),
            ])
            .with_icon(IconSource::Builtin("settings".into())),
            SearchItem::new(
                "cmd:open_data_dir",
                "打开配置与插件目录",
                Action::Internal(InternalAction::OpenDataDir),
            )
            .with_subtitle("Link Start · 管理 config.json、usage.json 与外部 plugins")
            .with_keywords(vec![
                "config".into(),
                "settings".into(),
                "plugins".into(),
                "配置".into(),
                "插件目录".into(),
            ])
            .with_icon(IconSource::Builtin("settings".into())),
            SearchItem::new(
                "cmd:clear_clipboard",
                "清空剪贴板历史",
                Action::Internal(InternalAction::ClearClipboardHistory),
            )
            .with_subtitle("Link Start · 立即清除所有已记录的剪贴板历史")
            .with_keywords(vec![
                "clear".into(),
                "clipboard".into(),
                "cb".into(),
                "清空剪贴板".into(),
            ])
            .with_icon(IconSource::Builtin("settings".into())),
            SearchItem::new(
                "cmd:quit_app",
                "退出 Link Start",
                Action::Internal(InternalAction::QuitApp),
            )
            .with_subtitle("Link Start · 完全关闭后台驻留进程")
            .with_keywords(vec!["quit".into(), "exit".into(), "关闭".into()])
            .with_icon(IconSource::Builtin("settings".into())),
        ]
    }
}
