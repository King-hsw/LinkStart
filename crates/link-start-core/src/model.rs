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
    /// 热重载 config.json（自定义命令、搜索模板与外部插件）
    ReloadConfig,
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

    pub fn with_score(mut self, score: i64) -> Self {
        self.score = score;
        self
    }
}
