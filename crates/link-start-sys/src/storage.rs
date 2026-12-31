use anyhow::{Context, Result};
use link_start_core::{ClipboardHistory, CustomCommand, SearchTemplate, UsageTracker};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// 界面外观主题偏好（保存在 `config.json` 的 `theme` 字段）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    /// 跟随操作系统浅色/深色模式自动切换（默认）
    #[default]
    System,
    /// 固定浅色主题
    Light,
    /// 固定深色主题
    Dark,
}

impl ThemePreference {
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::System => "自动",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Light => "浅色模式",
            Self::Dark => "深色模式",
        }
    }
}

/// 本地文件检索后端模式（预留后续 Windows Everything IPC / MFT 扩展点）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileSearchBackendMode {
    /// 自动选择当前平台最佳可用后端（当前默认使用跨平台内置紧凑内存索引）
    #[default]
    Auto,
    /// 强制使用跨平台内置紧凑内存索引
    Builtin,
}

/// L1 文件名索引与 L2 实时内容搜索配置（保存在 `config.json` 的 `file_search` 字段）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSearchConfig {
    /// 是否启用本地文件索引与异步文件检索
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 检索引擎模式
    #[serde(default)]
    pub backend: FileSearchBackendMode,
    /// 是否默认包含系统常用目录（Desktop / Documents / Downloads），默认开启
    #[serde(default = "default_true")]
    pub include_default_dirs: bool,
    /// 额外纳入 L1 内存索引的自定义目录（会自动与桌面/文档/下载及旧版 `search_dirs` 合并）
    #[serde(default)]
    pub index_dirs: Vec<PathBuf>,
    /// 额外排除的目录名（匹配任意层级目录名，如 `"Movies"`、`"Datasets"`）
    #[serde(default)]
    pub exclude_dirs: Vec<String>,
    /// 是否允许不输入 `f ` 前缀直接将文件名混入默认搜索结果（默认关闭，保持启动器列表整洁）
    #[serde(default)]
    pub mix_without_prefix: bool,
    /// L1 索引最大条目安全上限，防止误配大盘或网络盘导致内存暴涨
    #[serde(default = "default_max_indexed_entries")]
    pub max_indexed_entries: usize,
    /// L2 实时内容检索单文件体积上限（KB，默认 2048 KB = 2 MB）
    #[serde(default = "default_content_max_file_size_kb")]
    pub content_max_file_size_kb: usize,
    /// 预留 L3 精选文档全文索引目录（PDF / Office / 笔记库）
    #[serde(default)]
    pub fulltext_dirs: Vec<PathBuf>,
}

impl Default for FileSearchConfig {
    fn default() -> Self {
        Self {
            enabled: default_true(),
            backend: FileSearchBackendMode::Auto,
            include_default_dirs: default_true(),
            index_dirs: Vec::new(),
            exclude_dirs: Vec::new(),
            mix_without_prefix: false,
            max_indexed_entries: default_max_indexed_entries(),
            content_max_file_size_kb: default_content_max_file_size_kb(),
            fulltext_dirs: Vec::new(),
        }
    }
}

/// Link Start 用户配置（保存在应用数据目录的 `config.json`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// 全局呼出快捷键（如 `"Alt+Space"`、`"Option+Space"`、`"Cmd+Shift+K"`），留空则使用系统默认
    #[serde(default)]
    pub hotkey: Option<String>,
    /// 界面外观主题：`system`（跟随系统，默认）/ `light` / `dark`
    #[serde(default)]
    pub theme: ThemePreference,
    /// 列表最大展示条数
    #[serde(default = "default_max_results")]
    pub max_results: usize,
    /// 是否启用后台剪贴板历史记录
    #[serde(default = "default_true")]
    pub clipboard_history_enabled: bool,
    /// 登录系统后自动启动并常驻后台（以 `--background` 静默启动，仅通过全局快捷键呼出）
    #[serde(default)]
    pub launch_at_login: bool,
    /// 剪贴板历史最大保留条数
    #[serde(default = "default_max_clipboard_entries")]
    pub max_clipboard_entries: usize,
    /// 自定义快捷网页搜索模板
    #[serde(default)]
    pub search_templates: Vec<SearchTemplate>,
    /// 用户自定义静态快捷命令 / 书签 / 脚本
    #[serde(default)]
    pub custom_commands: Vec<CustomCommand>,
    /// `f <关键词>` 文件检索额外包含的自定义目录（向后兼容旧配置，自动合并进 `file_search.index_dirs`）
    #[serde(default)]
    pub search_dirs: Vec<PathBuf>,
    /// 本地文件索引与内容搜索高级配置
    #[serde(default)]
    pub file_search: FileSearchConfig,
}

impl AppConfig {
    /// 合并旧版 `search_dirs` 与新版 `file_search.index_dirs`，保证向后兼容。
    pub fn effective_file_search_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::with_capacity(self.file_search.index_dirs.len() + self.search_dirs.len());
        for p in self
            .file_search
            .index_dirs
            .iter()
            .chain(self.search_dirs.iter())
        {
            if !dirs.contains(p) {
                dirs.push(p.clone());
            }
        }
        dirs
    }
}

fn default_max_results() -> usize {
    50
}

fn default_true() -> bool {
    true
}

fn default_max_clipboard_entries() -> usize {
    100
}

fn default_max_indexed_entries() -> usize {
    500_000
}

fn default_content_max_file_size_kb() -> usize {
    2_048
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkey: None,
            theme: ThemePreference::System,
            max_results: default_max_results(),
            clipboard_history_enabled: default_true(),
            launch_at_login: false,
            max_clipboard_entries: default_max_clipboard_entries(),
            search_templates: Vec::new(),
            custom_commands: Vec::new(),
            search_dirs: Vec::new(),
            file_search: FileSearchConfig::default(),
        }
    }
}

/// 跨平台配置、Frecency 使用记录与剪贴板历史原子持久化管理。
///
/// 数据目录位置：
/// - macOS：`~/Library/Application Support/LinkStart`
/// - Windows：`%APPDATA%\LinkStart`
/// - Linux：`~/.local/share/link-start`
pub struct Storage {
    data_dir: PathBuf,
}

impl Storage {
    pub fn default_location() -> Result<Self> {
        let base = dirs::data_dir()
            .or_else(dirs::home_dir)
            .context("无法定位用户应用数据目录")?;

        #[cfg(target_os = "linux")]
        let data_dir = base.join("link-start");
        #[cfg(not(target_os = "linux"))]
        let data_dir = base.join("LinkStart");

        Ok(Self { data_dir })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn plugins_dir(&self) -> PathBuf {
        self.data_dir.join("plugins")
    }

    pub fn icons_dir(&self) -> PathBuf {
        self.data_dir.join("icons")
    }

    pub fn file_index_path(&self) -> PathBuf {
        self.data_dir.join("file_index.bin")
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(self.plugins_dir())
            .with_context(|| format!("创建插件目录失败: {}", self.plugins_dir().display()))?;
        Ok(())
    }

    /// 若 `config.json` 不存在，则写入一份默认配置模板方便用户直接编辑。
    pub fn ensure_default_config(&self) -> Result<()> {
        self.ensure_dirs()?;
        let path = self.data_dir.join("config.json");
        if !path.exists() {
            self.save_config(&AppConfig::default())?;
        }
        Ok(())
    }

    pub fn load_usage(&self) -> UsageTracker {
        let path = self.data_dir.join("usage.json");
        match fs::read_to_string(&path) {
            Ok(raw) => UsageTracker::from_json(&raw).unwrap_or_default(),
            Err(_) => UsageTracker::new(),
        }
    }

    pub fn save_usage(&self, tracker: &UsageTracker) -> Result<()> {
        let json = tracker.to_json_pretty().context("序列化使用记录失败")?;
        self.write_atomic(&self.data_dir.join("usage.json"), &json)
    }

    pub fn load_clipboard_history(&self, max_entries: usize) -> ClipboardHistory {
        let path = self.data_dir.join("clipboard_history.json");
        match fs::read_to_string(&path) {
            Ok(raw) => ClipboardHistory::from_json(&raw)
                .unwrap_or_else(|_| ClipboardHistory::new(max_entries)),
            Err(_) => ClipboardHistory::new(max_entries),
        }
    }

    pub fn save_clipboard_history(&self, history: &ClipboardHistory) -> Result<()> {
        let json = history
            .to_json_pretty()
            .context("序列化剪贴板历史失败")?;
        self.write_atomic(&self.data_dir.join("clipboard_history.json"), &json)
    }

    pub fn load_config(&self) -> AppConfig {
        let path = self.data_dir.join("config.json");
        match fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => AppConfig::default(),
        }
    }

    pub fn save_config(&self, config: &AppConfig) -> Result<()> {
        let json = serde_json::to_string_pretty(config).context("序列化配置失败")?;
        self.write_atomic(&self.data_dir.join("config.json"), &json)
    }

    /// 原子写入：先写 `.tmp` 文件再 rename，避免写入中途崩溃损坏数据文件。
    fn write_atomic(&self, target: &Path, content: &str) -> Result<()> {
        fs::create_dir_all(&self.data_dir)
            .with_context(|| format!("创建数据目录失败: {}", self.data_dir.display()))?;
        let tmp = target.with_extension("json.tmp");
        fs::write(&tmp, content)
            .with_context(|| format!("写入临时文件失败: {}", tmp.display()))?;
        fs::rename(&tmp, target)
            .with_context(|| format!("替换目标文件失败: {}", target.display()))?;
        Ok(())
    }
}
