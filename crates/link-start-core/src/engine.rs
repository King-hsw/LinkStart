use crate::frecency::UsageTracker;
use crate::model::SearchItem;
use crate::pinyin::enrich_item_keywords;
use crate::provider::CommandProvider;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use std::collections::HashMap;
use std::sync::Arc;

const TITLE_EXACT_BONUS: i64 = 1_000;
const TITLE_PREFIX_BONUS: i64 = 400;
const TITLE_MATCH_BONUS: i64 = 300;
const KEYWORD_EXACT_BONUS: i64 = 250;
const KEYWORD_PREFIX_BONUS: i64 = 120;

/// 内存态高性能检索与排序引擎。
///
/// - 静态索引按 `provider_id` 分组维护，支持后台线程扫描完成后原子替换。
/// - 建索引时自动预计算中文全拼与首字母关键词，避免按键检索时重复计算。
/// - 集成 `UsageTracker`（Frecency 频次 + 时间衰减），越常用越靠前。
/// - 检索时合并静态模糊匹配结果与动态 Provider 实时查询结果。
pub struct SearchEngine {
    provider_items: HashMap<String, Vec<SearchItem>>,
    dynamic_providers: Vec<Arc<dyn CommandProvider>>,
    usage: UsageTracker,
    default_limit: usize,
}

impl Default for SearchEngine {
    fn default() -> Self {
        Self::new(50)
    }
}

impl SearchEngine {
    pub fn new(default_limit: usize) -> Self {
        Self {
            provider_items: HashMap::new(),
            dynamic_providers: Vec::new(),
            usage: UsageTracker::new(),
            default_limit,
        }
    }

    pub fn set_usage_tracker(&mut self, tracker: UsageTracker) {
        self.usage = tracker;
    }

    pub fn usage_tracker(&self) -> &UsageTracker {
        &self.usage
    }

    pub fn record_launch(&mut self, item_id: &str) {
        self.usage.record_launch(item_id);
    }

    /// 注册一个 `CommandProvider`：立即导入其静态条目，并保留引用用于动态查询。
    pub fn register_provider(&mut self, provider: Arc<dyn CommandProvider>) {
        let id = provider.id().to_string();
        let items = provider.items();
        if !items.is_empty() {
            self.update_provider_items(id, items);
        }
        self.dynamic_providers.push(provider);
    }

    /// 清空除保留列表外的 Provider 索引与动态列表（用于热重载配置与外部插件）。
    pub fn retain_static_providers(&mut self, keep_ids: &[&str]) {
        self.provider_items
            .retain(|id, _| keep_ids.contains(&id.as_str()));
        self.dynamic_providers.clear();
    }

    /// 原子替换指定 `provider_id` 的静态缓存条目，并在建索引时预处理拼音关键词。
    pub fn update_provider_items(&mut self, provider_id: impl Into<String>, mut items: Vec<SearchItem>) {
        for item in &mut items {
            enrich_item_keywords(item);
        }
        self.provider_items.insert(provider_id.into(), items);
    }

    /// 返回当前索引中的静态条目总数。
    pub fn indexed_count(&self) -> usize {
        self.provider_items.values().map(Vec::len).sum()
    }

    /// 执行检索：
    /// - 空查询时按 Frecency 降序（同分按标题字母序）返回前 `limit` 条默认结果；
    /// - 非空查询时综合 `title`、`keywords`、`subtitle` 模糊打分与 Frecency 加成，并合并动态 Provider 结果。
    pub fn search(&self, query: &str, limit: Option<usize>) -> Vec<SearchItem> {
        let max_results = limit.unwrap_or(self.default_limit);
        let trimmed = query.trim();

        if trimmed.is_empty() {
            let mut defaults: Vec<SearchItem> = self
                .provider_items
                .values()
                .flat_map(|items| items.iter().cloned())
                .map(|mut item| {
                    item.score = self.usage.bonus(&item.id);
                    item
                })
                .collect();
            defaults.sort_by(|a, b| {
                b.score
                    .cmp(&a.score)
                    .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
                    .then_with(|| a.id.cmp(&b.id))
            });
            defaults.truncate(max_results);
            return defaults;
        }

        let query_lower = trimmed.to_lowercase();
        let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
        let mut matcher = Matcher::new(Config::DEFAULT);
        let mut buf = Vec::new();
        let mut scored: Vec<SearchItem> = Vec::new();

        for items in self.provider_items.values() {
            for item in items {
                if let Some(base_score) =
                    Self::score_item(item, &query_lower, &pattern, &mut matcher, &mut buf)
                {
                    let mut matched = item.clone();
                    matched.score = base_score + self.usage.bonus(&item.id);
                    scored.push(matched);
                }
            }
        }

        for provider in &self.dynamic_providers {
            for mut item in provider.dynamic_query(trimmed) {
                if item.score == 0 {
                    item.score = TITLE_MATCH_BONUS;
                }
                scored.push(item);
            }
        }

        scored.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.title.len().cmp(&b.title.len()))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        scored.truncate(max_results);
        scored
    }

    fn score_item(
        item: &SearchItem,
        query_lower: &str,
        pattern: &Pattern,
        matcher: &mut Matcher,
        buf: &mut Vec<char>,
    ) -> Option<i64> {
        let mut best: Option<i64> = None;

        // 1. 标题匹配（最高优先级）
        if let Some(raw) = pattern.score(Utf32Str::new(&item.title, buf), matcher) {
            let title_lower = item.title.to_lowercase();
            let mut score = i64::from(raw) + TITLE_MATCH_BONUS;
            if title_lower == query_lower {
                score += TITLE_EXACT_BONUS;
            } else if title_lower.starts_with(query_lower) {
                score += TITLE_PREFIX_BONUS;
            }
            best = Some(best.map_or(score, |prev| prev.max(score)));
        }

        // 2. 关键词 / 英文别名 / 拼音全拼与首字母匹配
        for kw in &item.keywords {
            if let Some(raw) = pattern.score(Utf32Str::new(kw, buf), matcher) {
                let kw_lower = kw.to_lowercase();
                let mut score = i64::from(raw);
                if kw_lower == query_lower {
                    score += KEYWORD_EXACT_BONUS;
                } else if kw_lower.starts_with(query_lower) {
                    score += KEYWORD_PREFIX_BONUS;
                }
                best = Some(best.map_or(score, |prev| prev.max(score)));
            }
        }

        // 3. 副标题作为低权重兜底匹配
        if let Some(subtitle) = &item.subtitle {
            if let Some(raw) = pattern.score(Utf32Str::new(subtitle, buf), matcher) {
                let score = i64::from(raw) / 2;
                best = Some(best.map_or(score, |prev| prev.max(score)));
            }
        }

        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Action;
    use crate::providers::{CalculatorProvider, WebSearchProvider};
    use std::path::PathBuf;

    fn app_item(id: &str, title: &str, aliases: &[&str]) -> SearchItem {
        SearchItem::new(
            id,
            title,
            Action::LaunchApp {
                path: PathBuf::from(format!("/Applications/{title}.app")),
                args: vec![],
            },
        )
        .with_keywords(aliases.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn matches_chinese_full_pinyin_and_initials_and_english_alias() {
        let mut engine = SearchEngine::default();
        engine.update_provider_items(
            "builtin.apps",
            vec![
                app_item("wechat", "微信", &["WeChat"]),
                app_item("safari", "Safari", &["浏览器"]),
                app_item("netease", "网易云音乐", &["NeteaseMusic"]),
            ],
        );

        let by_initials = engine.search("wx", None);
        assert_eq!(by_initials.first().map(|i| i.id.as_str()), Some("wechat"));

        let by_full_pinyin = engine.search("weixin", None);
        assert_eq!(by_full_pinyin.first().map(|i| i.id.as_str()), Some("wechat"));

        let by_english = engine.search("wechat", None);
        assert_eq!(by_english.first().map(|i| i.id.as_str()), Some("wechat"));

        let by_han = engine.search("网易", None);
        assert_eq!(by_han.first().map(|i| i.id.as_str()), Some("netease"));

        let by_cn_alias = engine.search("llq", None);
        assert_eq!(by_cn_alias.first().map(|i| i.id.as_str()), Some("safari"));
    }

    #[test]
    fn title_prefix_match_outranks_pinyin_or_keyword_match() {
        let mut engine = SearchEngine::default();
        engine.update_provider_items(
            "builtin.apps",
            vec![
                app_item("wechat", "微信", &["WeChat"]),
                app_item("webstorm", "WebStorm", &[]),
            ],
        );

        let results = engine.search("web", None);
        assert_eq!(results.first().map(|i| i.id.as_str()), Some("webstorm"));

        let results_we = engine.search("we", None);
        assert_eq!(results_we.first().map(|i| i.id.as_str()), Some("webstorm"));
    }

    #[test]
    fn frecency_boosts_frequently_used_apps_in_empty_query() {
        let mut engine = SearchEngine::new(3);
        engine.update_provider_items(
            "builtin.apps",
            vec![
                app_item("z", "Zed", &[]),
                app_item("a", "Arc", &[]),
                app_item("c", "Chrome", &[]),
            ],
        );

        engine.record_launch("z");
        engine.record_launch("z");

        let results = engine.search("", None);
        assert_eq!(results[0].id, "z");
        assert_eq!(results[1].id, "a");
        assert_eq!(results[2].id, "c");
    }

    #[test]
    fn integrates_builtin_calculator_and_web_search_providers() {
        let mut engine = SearchEngine::default();
        engine.register_provider(Arc::new(CalculatorProvider));
        engine.register_provider(Arc::new(WebSearchProvider::new(vec![
            crate::providers::SearchTemplate {
                prefix: "s".to_string(),
                name: "Search".to_string(),
                url_template: "https://example.invalid/?q={query}".to_string(),
            },
        ])));

        let calc_res = engine.search("10 + 20 * 3", None);
        assert_eq!(calc_res.first().map(|i| i.title.as_str()), Some("70"));

        let web_res = engine.search("s rust gpui", None);
        assert!(web_res.first().is_some_and(
            |i| matches!(&i.action, Action::OpenUrl(u) if u.contains("q=rust+gpui"))
        ));

        let url_res = engine.search("github.com/rust-lang/rust", None);
        assert_eq!(url_res.first().map(|i| i.title.as_str()), Some("默认浏览器打开"));
        assert_eq!(
            url_res.first().map(|i| &i.action),
            Some(&Action::OpenUrl("https://github.com/rust-lang/rust".to_string()))
        );

        let local_res = engine.search("localhost:3000", None);
        assert_eq!(local_res.first().map(|i| i.title.as_str()), Some("默认浏览器打开"));
        assert_eq!(
            local_res.first().map(|i| &i.action),
            Some(&Action::OpenUrl("http://localhost:3000".to_string()))
        );
    }
}
