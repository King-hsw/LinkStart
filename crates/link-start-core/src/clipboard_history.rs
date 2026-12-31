use crate::frecency::current_epoch_secs;
use crate::model::{Action, IconSource, SearchItem};
use crate::providers::detect_url;
use serde::{Deserialize, Serialize};

const DEFAULT_MAX_ENTRIES: usize = 100;
const MAX_PREVIEW_CHARS: usize = 96;

/// 单条剪贴板历史记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEntry {
    pub id: String,
    pub text: String,
    pub preview: String,
    pub copied_at_epoch_secs: u64,
}

/// 纯内存剪贴板历史管理器（零 OS / IO 依赖，由 `link-start-sys` 负责持久化）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardHistory {
    #[serde(default = "default_max_entries")]
    max_entries: usize,
    #[serde(default)]
    entries: Vec<ClipboardEntry>,
}

fn default_max_entries() -> usize {
    DEFAULT_MAX_ENTRIES
}

impl Default for ClipboardHistory {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_ENTRIES)
    }
}

impl ClipboardHistory {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            entries: Vec::new(),
        }
    }

    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn entries(&self) -> &[ClipboardEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// 动态调整剪贴板历史最大保留条数，若当前条数超出上限则立即截断。
    pub fn set_max_entries(&mut self, max_entries: usize) {
        self.max_entries = max_entries.max(1);
        self.entries.truncate(self.max_entries);
    }

    /// 写入新文本：忽略空字符串，若已存在相同内容则去重并置顶，返回是否发生变更。
    pub fn push(&mut self, text: String) -> bool {
        self.push_at(text, current_epoch_secs())
    }

    pub fn push_at(&mut self, text: String, copied_at_epoch_secs: u64) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        if self.entries.first().is_some_and(|first| first.text == text) {
            return false;
        }

        self.entries.retain(|e| e.text != text);

        let preview = make_preview(&text);
        let id = format!("clip:{copied_at_epoch_secs}:{}", self.entries.len());
        self.entries.insert(
            0,
            ClipboardEntry {
                id,
                text,
                preview,
                copied_at_epoch_secs,
            },
        );
        self.entries.truncate(self.max_entries);
        true
    }

    /// 按关键词过滤剪贴板历史并转换为 `SearchItem`（最新记录排在最前）。
    pub fn query_items(&self, filter: &str, limit: usize) -> Vec<SearchItem> {
        let needle = filter.trim().to_lowercase();
        let mut results = Vec::new();

        for (idx, entry) in self.entries.iter().enumerate() {
            if !needle.is_empty() && !entry.text.to_lowercase().contains(&needle) {
                continue;
            }

            let detected_url = detect_url(&entry.text);
            let char_count = entry.text.chars().count();
            let line_count = entry.text.lines().count().max(1);
            let subtitle = if detected_url.is_some() {
                "剪贴板网址 · 回车复制 · ⌘/Ctrl+回车 默认浏览器打开".to_string()
            } else {
                format!("剪贴板历史 · {char_count} 字符 · {line_count} 行 · 回车复制")
            };
            let icon = if detected_url.is_some() {
                IconSource::Builtin("globe".to_string())
            } else {
                IconSource::Builtin("calculator".to_string())
            };
            let score = 2_000_i64.saturating_sub(idx as i64 * 10);

            let mut item = SearchItem::new(
                entry.id.clone(),
                entry.preview.clone(),
                Action::CopyToClipboard(entry.text.clone()),
            )
            .with_subtitle(subtitle)
            .with_icon(icon)
            .with_score(score);
            if let Some(url) = detected_url {
                item = item.with_secondary_action(Action::OpenUrl(url.open_url));
            }
            results.push(item);

            if results.len() >= limit {
                break;
            }
        }

        results
    }
}

fn make_preview(text: &str) -> String {
    let single_line: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = single_line.chars();
    let preview: String = chars.by_ref().take(MAX_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else {
        preview
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_and_promotes_latest_entry() {
        let mut history = ClipboardHistory::new(3);
        assert!(history.push_at("alpha".into(), 10));
        assert!(history.push_at("beta".into(), 20));
        assert!(!history.push_at("beta".into(), 25)); // 与顶部重复不重复记录
        assert!(history.push_at("alpha".into(), 30)); // 已存在条目被置顶

        assert_eq!(history.len(), 2);
        assert_eq!(history.entries()[0].text, "alpha");
        assert_eq!(history.entries()[1].text, "beta");
    }

    #[test]
    fn enforces_max_capacity_and_filters_entries() {
        let mut history = ClipboardHistory::new(2);
        history.push_at("first rust snippet".into(), 1);
        history.push_at("second gpui note".into(), 2);
        history.push_at("third link start".into(), 3);

        assert_eq!(history.len(), 2);
        let hits = history.query_items("gpui", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "second gpui note");
    }

    #[test]
    fn attaches_open_url_secondary_action_for_clipboard_urls() {
        let mut history = ClipboardHistory::new(5);
        history.push_at("github.com/rust-lang/rust".into(), 10);
        history.push_at("plain text".into(), 20);

        let hits = history.query_items("", 10);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].secondary_action, None);
        assert_eq!(
            hits[1].secondary_action,
            Some(Action::OpenUrl("https://github.com/rust-lang/rust".to_string()))
        );
    }
}
