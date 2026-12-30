use crate::model::SearchItem;
use pinyin::ToPinyin;
use std::collections::HashSet;

/// 为包含中文的文本生成拼音全拼与首字母检索词（小写）。
///
/// 示例：
/// - `"微信"` -> `["weixin", "wx"]`
/// - `"网易云Music"` -> `["wangyiyunmusic", "wyymusic"]`
/// - `"Safari"` -> `[]`（纯非中文文本无需额外生成重复拼音）
pub fn build_pinyin_keywords(text: &str) -> Vec<String> {
    let mut full = String::new();
    let mut initials = String::new();
    let mut has_han = false;

    for ch in text.chars() {
        if let Some(py) = ch.to_pinyin() {
            has_han = true;
            full.push_str(py.plain());
            initials.push_str(py.first_letter());
        } else if ch.is_ascii_alphanumeric() {
            let lower = ch.to_ascii_lowercase();
            full.push(lower);
            initials.push(lower);
        }
    }

    if !has_han {
        return Vec::new();
    }

    let mut result = Vec::with_capacity(2);
    if !full.is_empty() {
        result.push(full);
    }
    if !initials.is_empty() && result.first().map(String::as_str) != Some(initials.as_str()) {
        result.push(initials);
    }
    result
}

/// 在建索引阶段为 `SearchItem` 预计算并去重拼音关键词（覆盖 `title` 及已有 `keywords`）。
pub fn enrich_item_keywords(item: &mut SearchItem) {
    let mut seen: HashSet<String> = HashSet::new();
    let mut merged: Vec<String> = Vec::new();

    let mut push_unique = |kw: String| {
        let trimmed = kw.trim();
        if trimmed.is_empty() {
            return;
        }
        let key = trimmed.to_lowercase();
        if seen.insert(key) {
            merged.push(trimmed.to_string());
        }
    };

    for kw in std::mem::take(&mut item.keywords) {
        let extra = build_pinyin_keywords(&kw);
        push_unique(kw);
        for py in extra {
            push_unique(py);
        }
    }

    for py in build_pinyin_keywords(&item.title) {
        push_unique(py);
    }

    item.keywords = merged;
}
