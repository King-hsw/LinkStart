use anyhow::{Context, Result};
use link_start_core::{ClipboardHistory, CustomCommand, SearchTemplate, UsageTracker};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Link Start 用户配置（保存在应用数据目录的 `config.json`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// 全局呼出快捷键（如 `"Alt+Space"`、`"Option+Space"`、`"Cmd+Shift+K"`），留空则使用系统默认
    #[serde(default)]
    pub hotkey: Option<String>,
    /// 列表最大展示条数
    #[serde(default = "default_max_results")]
    pub max_results: usize,
    /// 是否启用后台剪贴板历史记录
    #[serde(default = "default_true")]
    pub clipboard_history_enabled: bool,
    /// 剪贴板历史最大保留条数
    #[serde(default = "default_max_clipboard_entries")]
    pub max_clipboard_entries: usize,
    /// 自定义快捷网页搜索模板
    #[serde(default)]
    pub search_templates: Vec<SearchTemplate>,
    /// 用户自定义静态快捷命令 / 书签 / 脚本
    #[serde(default)]
    pub custom_commands: Vec<CustomCommand>,
    /// `f <关键词>` 文件检索额外包含的自定义目录
    #[serde(default)]
    pub search_dirs: Vec<PathBuf>,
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

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkey: None,
            max_results: default_max_results(),
            clipboard_history_enabled: default_true(),
            max_clipboard_entries: default_max_clipboard_entries(),
            search_templates: Vec::new(),
            custom_commands: Vec::new(),
            search_dirs: Vec::new(),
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
