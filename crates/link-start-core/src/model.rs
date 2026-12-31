use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// 声明式图标来源，跨平台提取失败时平滑回退到 `None` 或内置图标。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum IconSource {
    FilePath(PathBuf),
    Rgba {
        width: u32,
        height: u32,
        bytes: Vec<u8>,
    },
    Builtin(String),
    #[default]
    None,
}

/// Link Start 内置控制动作（由 UI 外壳响应执行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InternalAction {
    /// 重新后台扫描本机应用与静态插件
    RescanApps,
    /// 重建本地文件与目录内存索引
    RebuildFileIndex,
    /// 热重载 config.json（自定义命令、搜索模板与外部插件）
    ReloadConfig,
    /// 打开图形化偏好设置面板
    OpenSettings,
    /// 打开全局呼出快捷键设置界面
    ConfigureHotkey,
    /// 切换界面外观主题（跟随系统 / 浅色 / 深色）
    CycleTheme,
    /// 在系统文件管理器中打开 Link Start 配置与插件目录
    OpenDataDir,
    /// 清空已保存的剪贴板历史记录
    ClearClipboardHistory,
    /// 退出 Link Start 进程
    QuitApp,
}

/// 声明式动作协议，便于后续扩展插件命令、剪贴板、系统脚本等能力。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    LaunchApp {
        path: PathBuf,
        args: Vec<String>,
    },
    OpenPath(PathBuf),
    /// 在系统文件管理器（Finder / Explorer / 文件管理器）中定位高亮目标文件或目录
    RevealInFileManager(PathBuf),
    OpenUrl(String),
    CopyToClipboard(String),
    RunCommand {
        program: String,
        args: Vec<String>,
    },
    Internal(InternalAction),
    Noop,
}

/// 启动器统一检索条目，同时作为未来外部插件协议的标准数据载体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchItem {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    /// 别名、英文原名、本地化名称、拼音全拼与首字母等辅助检索词。
    pub keywords: Vec<String>,
    pub icon: IconSource,
    pub action: Action,
    /// 副动作（如文件条目的 `Cmd/Ctrl+Enter` 在文件管理器中定位）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_action: Option<Action>,
    /// 可选右侧类型徽章（设置后 UI 直接使用，避免渲染期做磁盘 `stat` 判断）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    /// 搜索时动态写入的相关性分值。
    #[serde(default)]
    pub score: i64,
}

impl SearchItem {
    pub fn new(id: impl Into<String>, title: impl Into<String>, action: Action) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: None,
            keywords: Vec::new(),
            icon: IconSource::None,
            action,
            secondary_action: None,
            badge: None,
            score: 0,
        }
    }

    pub fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn with_keywords(mut self, keywords: Vec<String>) -> Self {
        self.keywords = keywords;
        self
    }

    pub fn with_icon(mut self, icon: IconSource) -> Self {
        self.icon = icon;
        self
    }

    pub fn with_secondary_action(mut self, action: Action) -> Self {
        self.secondary_action = Some(action);
        self
    }

    pub fn with_badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    pub fn with_score(mut self, score: i64) -> Self {
        self.score = score;
        self
    }
}
