use crate::model::{Action, IconSource, SearchItem};
use crate::provider::CommandProvider;
use serde::{Deserialize, Serialize};

/// 可配置的快捷搜索模板（通过配置文件自定义前缀与 URL 模板，其中 `{query}` 会被替换为编码后的关键词）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchTemplate {
    pub prefix: String,
    pub name: String,
    pub url_template: String,
}

/// 内置直达链接与自定义前缀搜索 Provider。
///
/// - 直接输入 `http://...` 或 `https://...` 时，生成浏览器直达条目；
/// - 输入 `<prefix> <关键词>` 时，按已注册的 `SearchTemplate` 拼装目标 URL。
#[derive(Debug, Clone, Default)]
pub struct WebSearchProvider {
    templates: Vec<SearchTemplate>,
}

impl WebSearchProvider {
    pub fn new(templates: Vec<SearchTemplate>) -> Self {
        Self { templates }
    }
}

impl CommandProvider for WebSearchProvider {
    fn id(&self) -> &str {
        "builtin.web_search"
    }

    fn dynamic_query(&self, query: &str) -> Vec<SearchItem> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }

        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            return vec![
                SearchItem::new(
                    format!("url:{trimmed}"),
                    format!("打开链接: {trimmed}"),
                    Action::OpenUrl(trimmed.to_string()),
                )
                .with_subtitle("在默认浏览器中访问")
                .with_icon(IconSource::Builtin("globe".to_string()))
                .with_score(2_000),
            ];
        }

        let Some((prefix, rest)) = trimmed.split_once(' ') else {
            return Vec::new();
        };
        let keyword = rest.trim();
        if keyword.is_empty() {
            return Vec::new();
        }

        let prefix_lower = prefix.to_lowercase();
        let Some(template) = self
            .templates
            .iter()
            .find(|t| t.prefix.eq_ignore_ascii_case(&prefix_lower))
        else {
            return Vec::new();
        };

        let encoded = percent_encode(keyword);
        let url = template.url_template.replace("{query}", &encoded);

        vec![
            SearchItem::new(
                format!("web:{}:{keyword}", template.prefix),
                format!("使用 {} 搜索 “{keyword}”", template.name),
                Action::OpenUrl(url.clone()),
            )
            .with_subtitle(url)
            .with_icon(IconSource::Builtin("globe".to_string()))
            .with_score(2_100),
        ]
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_custom_prefix_templates_and_direct_urls() {
        let provider = WebSearchProvider::new(vec![SearchTemplate {
            prefix: "docs".to_string(),
            name: "Docs".to_string(),
            url_template: "https://example.invalid/search?q={query}".to_string(),
        }]);

        let hits = provider.dynamic_query("docs rust gpui");
        assert_eq!(hits.len(), 1);
        assert_eq!(
            hits[0].action,
            Action::OpenUrl("https://example.invalid/search?q=rust+gpui".to_string())
        );

        let url_hits = provider.dynamic_query("https://example.invalid/home");
        assert_eq!(url_hits.len(), 1);
        assert_eq!(
            url_hits[0].action,
            Action::OpenUrl("https://example.invalid/home".to_string())
        );
    }
}
