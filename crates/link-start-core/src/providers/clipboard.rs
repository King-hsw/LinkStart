use crate::clipboard_history::ClipboardHistory;
use crate::model::SearchItem;
use crate::provider::CommandProvider;
use std::sync::{Arc, RwLock};

/// 内置剪贴板历史动态 Provider。
///
/// 触发方式：
/// - 输入 `cb <关键词>`（`clip` / `剪贴板` 同义）实时过滤历史内容，回车即可重新复制；
/// - 必须带空格分隔前缀与关键词，裸 `cb` 走普通搜索，不进入剪贴板模式。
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

        let Some((prefix, rest)) = trimmed.split_once(char::is_whitespace) else {
            return Vec::new();
        };
        if !matches!(prefix.to_lowercase().as_str(), "cb" | "clip" | "剪贴板") {
            return Vec::new();
        }
        let filter = rest.trim();

        let Ok(guard) = self.history.read() else {
            return Vec::new();
        };
        guard.query_items(filter, 30)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_whitespace_after_prefix() {
        let mut history = ClipboardHistory::new(5);
        history.push_at("alpha".into(), 1);
        let provider = ClipboardHistoryProvider::new(Arc::new(RwLock::new(history)));

        // 裸前缀不触发剪贴板模式，仍走普通搜索
        assert!(provider.dynamic_query("cb").is_empty());
        assert!(provider.dynamic_query("clip").is_empty());
        assert!(provider.dynamic_query("剪贴板").is_empty());
        // 前缀 + 空格 + 关键词才过滤历史
        assert_eq!(provider.dynamic_query("cb alpha").len(), 1);
        assert!(provider.dynamic_query("cb beta").is_empty());
        // 其他前缀不触发
        assert!(provider.dynamic_query("f alpha").is_empty());
    }
}
