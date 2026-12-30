use crate::clipboard_history::ClipboardHistory;
use crate::model::SearchItem;
use crate::provider::CommandProvider;
use std::sync::{Arc, RwLock};

/// 内置剪贴板历史动态 Provider。
///
/// 触发方式：
/// - 输入 `cb` / `clip` / `剪贴板` 查看最近复制记录；
/// - 输入 `cb <关键词>` 实时过滤历史内容，回车即可重新复制。
pub struct ClipboardHistoryProvider {
    history: Arc<RwLock<ClipboardHistory>>,
}

impl ClipboardHistoryProvider {
    pub fn new(history: Arc<RwLock<ClipboardHistory>>) -> Self {
        Self { history }
    }
}

impl CommandProvider for ClipboardHistoryProvider {
    fn id(&self) -> &str {
        "builtin.clipboard_history"
    }

    fn dynamic_query(&self, query: &str) -> Vec<SearchItem> {
        let trimmed = query.trim();
        let lower = trimmed.to_lowercase();

        let filter = if matches!(lower.as_str(), "cb" | "clip" | "剪贴板") {
            ""
        } else if let Some((prefix, rest)) = trimmed.split_once(' ') {
            if matches!(prefix.to_lowercase().as_str(), "cb" | "clip" | "剪贴板") {
                rest.trim()
            } else {
                return Vec::new();
            }
        } else {
            return Vec::new();
        };

        let Ok(guard) = self.history.read() else {
            return Vec::new();
        };
        guard.query_items(filter, 30)
    }
}
