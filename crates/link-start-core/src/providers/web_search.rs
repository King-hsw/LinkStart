use crate::model::{Action, IconSource, SearchItem};
use crate::provider::CommandProvider;
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

/// 识别并规范化后的 URL 信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedUrl {
    /// 供系统默认浏览器打开的安全 URL（协议小写，非 ASCII 与不安全字符做百分号编码）
    pub open_url: String,
    /// 供界面展示的可读 URL（补全协议头并保留可读 UTF-8 文本）
    pub display_url: String,
    /// 是否由高置信度形式触发（显式 `http(s)://`、`www.`、`localhost`、IP 或携带路径/端口）
    pub is_explicit: bool,
}

/// 常见可无协议直接识别的顶级域名（排除 `.md`/`.py`/`.pl` 等极易与本地文件名冲突的后缀）。
const COMMON_WEB_TLDS: &[&str] = &[
    // 通用与高频互联网后缀
    "com", "org", "net", "edu", "gov", "mil", "int", "info", "biz", "name", "pro", "xyz", "top",
    "vip", "icu", "site", "online", "store", "shop", "tech", "cloud", "dev", "app", "io", "ai",
    "co", "me", "tv", "gg", "fm", "im", "to", "ly", "is", "la", "fun", "pub", "club", "blog",
    "wiki", "news", "live", "page", "link", "click", "work", "world", "today", "space", "zone",
    "run", "win", "lol", "art", "design", "studio", "digital", "agency", "media", "games", "game",
    "chat", "email", "tools", "codes", "systems", "network", "software", "solutions", "services",
    "support", "center", "guide", "academy", "finance", "capital", "market", "company", "group",
    "team", "life", "love", "plus", "one", "mobi", "asia", "tel", "moe", "ac", "cat", "so", "rs",
    "sh", "cc", "cx", "vc", "st", "gs", "ms",
    // 国家与地区顶级域名
    "cn", "hk", "tw", "jp", "kr", "sg", "uk", "de", "fr", "ca", "au", "nz", "in", "ru", "br",
    "mx", "es", "it", "nl", "se", "no", "fi", "dk", "ch", "at", "be", "ie", "pt", "cz", "tr",
    "il", "ae", "sa", "za", "id", "my", "th", "vn", "ph", "eu", "us", "ar", "cl", "ua", "ro",
    "gr", "hu", "by", "kz", "pk", "bd", "ng", "ke", "eg", "ma",
];

/// 内置命令前缀，避免在 `url https://...`、`f ...`、`cb ...` 等命令中误提取内嵌 URL。
const RESERVED_COMMAND_PREFIXES: &[&str] = &[
    "f", "file", "文件", "g", "grep", "内容", "cb", "clip", "剪贴板", "url", "urld", "b64",
    "b64d", "len", "ts", "timestamp", "hex", "bin",
];

/// 可配置的快捷搜索模板（通过配置文件自定义前缀与 URL 模板，其中 `{query}` 会被替换为编码后的关键词）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchTemplate {
    pub prefix: String,
    pub name: String,
    pub url_template: String,
}

impl SearchTemplate {
    /// 校验模板字段，避免配置出无法触发或无法打开的无效搜索规则。
    pub fn validate(&self) -> Result<(), &'static str> {
        let prefix = self.prefix.trim();
        if prefix.is_empty() {
            return Err("搜索前缀不能为空");
        }
        if prefix.chars().count() > 16 {
            return Err("搜索前缀不能超过 16 个字符");
        }
        if prefix.chars().any(char::is_whitespace) {
            return Err("搜索前缀不能包含空格");
        }
        if prefix == "{query}" {
            return Err("搜索前缀不能使用保留占位符");
        }
        let lower_prefix = prefix.to_lowercase();
        if RESERVED_COMMAND_PREFIXES.contains(&lower_prefix.as_str()) {
            return Err("搜索前缀与内置命令保留前缀冲突，请换用其他前缀");
        }
        if self.name.trim().is_empty() {
            return Err("搜索名称不能为空");
        }
        let url = self.url_template.trim();
        let lower = url.to_ascii_lowercase();
        if !lower.starts_with("https://") && !lower.starts_with("http://") {
            return Err("URL 模板需以 http:// 或 https:// 开头");
        }
        if !url.contains("{query}") {
            return Err("URL 模板需包含 {query} 占位符");
        }
        Ok(())
    }
}

/// 内置 URL 识别直达与自定义前缀搜索 Provider。
///
/// - 识别显式 `http://` / `https://`、无协议域名（如 `github.com`、`www.baidu.com`、`docs.rs/gpui`）、
///   `localhost:3000`、IPv4/IPv6 地址以及粘贴文本中的显式链接，并在候选框中提供「默认浏览器打开」；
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

        // 1. 优先响应已配置的 `<prefix> <关键词>` 自定义搜索模板
        if let Some((prefix, rest)) = trimmed.split_once(char::is_whitespace) {
            let keyword = rest.trim();
            if !keyword.is_empty() {
                if let Some(template) = self
                    .templates
                    .iter()
                    .find(|t| t.prefix.eq_ignore_ascii_case(prefix))
                {
                    let encoded = percent_encode_query(keyword);
                    let url = template.url_template.replace("{query}", &encoded);

                    return vec![
                        SearchItem::new(
                            format!("web:{}:{keyword}", template.prefix),
                            format!("使用 {} 搜索 “{keyword}”", template.name),
                            Action::OpenUrl(sanitize_url_for_open(&url)),
                        )
                        .with_subtitle(url)
                        .with_badge("搜索")
                        .with_icon(IconSource::Builtin("globe".to_string()))
                        .with_score(2_100),
                    ];
                }
            }
        }

        // 2. 识别直接输入的 URL（含 http/https、www.、域名、localhost、IPv4/IPv6）或粘贴文本中的显式链接
        let detected = detect_url(trimmed).or_else(|| extract_embedded_http_url(trimmed));
        if let Some(url) = detected {
            let score = if url.is_explicit { 2_500 } else { 2_200 };
            return vec![
                SearchItem::new(
                    format!("url:{}", url.open_url),
                    "默认浏览器打开",
                    Action::OpenUrl(url.open_url.clone()),
                )
                .with_subtitle(url.display_url.clone())
                .with_secondary_action(Action::CopyToClipboard(url.display_url))
                .with_badge("网址")
                .with_icon(IconSource::Builtin("globe".to_string()))
                .with_score(score),
            ];
        }

        Vec::new()
    }
}

/// 识别单个输入字符串是否为 URL（支持显式 `http(s)://`、`www.`、常见域名、`localhost` 与 IPv4/IPv6）。
pub fn detect_url(raw: &str) -> Option<DetectedUrl> {
    let trimmed = strip_matching_wrappers(raw.trim());
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }

    // 1. 显式 http:// 或 https://（大小写不敏感）
    if let Some((scheme, rest)) = strip_http_scheme(trimmed) {
        return parse_explicit_http_url(scheme, rest);
    }

    // 2. 无协议 URL：排除常见本地路径与非法前导字符
    if trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.starts_with('.')
        || trimmed.starts_with('~')
        || trimmed.starts_with('?')
        || trimmed.starts_with('#')
        || trimmed.starts_with(':')
        || looks_like_windows_drive_path(trimmed)
    {
        return None;
    }

    let (authority, tail) = split_authority_and_tail(trimmed);
    // 排除邮箱地址（如 user@example.com）
    if authority.is_empty() || authority.contains('@') {
        return None;
    }

    let (host, port) = split_host_and_port(authority)?;

    // 2a. 带方括号的 IPv6（如 [::1]:8080/api）
    if host.starts_with('[') && host.ends_with(']') {
        let inner = &host[1..host.len() - 1];
        Ipv6Addr::from_str(inner).ok()?;
        let display_url = format!("http://{trimmed}");
        return Some(DetectedUrl {
            open_url: sanitize_url_for_open(&display_url),
            display_url,
            is_explicit: true,
        });
    }

    // 2b. localhost（如 localhost:3000、localhost/admin、localhost）
    if host.eq_ignore_ascii_case("localhost") {
        let display_url = format!("http://{trimmed}");
        return Some(DetectedUrl {
            open_url: sanitize_url_for_open(&display_url),
            display_url,
            is_explicit: true,
        });
    }

    // 2c. IPv4（如 127.0.0.1、192.168.1.1:8080/login）
    if Ipv4Addr::from_str(host).is_ok() {
        let display_url = format!("http://{trimmed}");
        return Some(DetectedUrl {
            open_url: sanitize_url_for_open(&display_url),
            display_url,
            is_explicit: true,
        });
    }

    // 2d. 域名（如 www.baidu.com、github.com/rust-lang/rust、docs.rs、mybox.local:8080）
    let labels = validate_domain_labels(host, true)?;
    let tld = labels.last()?.to_ascii_lowercase();
    if !is_valid_tld_syntax(&tld) {
        return None;
    }

    let has_www = labels.len() >= 3 && labels[0].eq_ignore_ascii_case("www");
    let has_port = port.is_some();
    let has_tail = !tail.is_empty();
    let is_local_tld = matches!(tld.as_str(), "local" | "localhost" | "internal" | "lan");
    let is_known_tld = is_common_web_tld(&tld) || tld.starts_with("xn--");

    let accepted = has_www || is_known_tld || (has_port && is_local_tld);
    if !accepted {
        return None;
    }

    let scheme = if is_local_tld || port == Some(80) {
        "http"
    } else {
        "https"
    };
    let display_url = format!("{scheme}://{trimmed}");
    Some(DetectedUrl {
        open_url: sanitize_url_for_open(&display_url),
        display_url,
        is_explicit: has_www || has_port || has_tail,
    })
}

/// 从粘贴文本中提取首个显式 `http://` 或 `https://` 链接（支持 Markdown 链接与中文前缀，跳过已知命令前缀）。
fn extract_embedded_http_url(trimmed: &str) -> Option<DetectedUrl> {
    if let Some((first_word, _)) = trimmed.split_once(char::is_whitespace) {
        let lower = first_word.to_lowercase();
        if RESERVED_COMMAND_PREFIXES.contains(&lower.as_str()) {
            return None;
        }
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("content:") || lower.starts_with("c:") {
        return None;
    }

    let start = match (lower.find("https://"), lower.find("http://")) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };

    let candidate = trimmed[start..]
        .split_whitespace()
        .next()
        .unwrap_or_default();
    let cleaned = trim_trailing_url_punctuation(candidate);
    detect_url(cleaned)
}

/// 将 URL 中非 ASCII 或不安全 ASCII 字符转为百分号编码，保留已有合法 URI 字符（避免重复编码 `%XX`）。
///
/// macOS 上 `NSURL::URLWithString` 遇到未编码中文/空格会返回 `nil`，提前编码可确保三端默认浏览器稳定打开。
pub fn sanitize_url_for_open(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for byte in url.bytes() {
        let is_safe_uri_ascii = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b':'
                    | b'/'
                    | b'?'
                    | b'#'
                    | b'['
                    | b']'
                    | b'@'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b'%'
            );
        if is_safe_uri_ascii {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

fn parse_explicit_http_url(scheme: &'static str, rest: &str) -> Option<DetectedUrl> {
    if rest.is_empty() {
        return None;
    }

    let (authority, _tail) = split_authority_and_tail(rest);
    if authority.is_empty() {
        return None;
    }

    let host_port = if let Some((userinfo, hp)) = authority.rsplit_once('@') {
        if userinfo.is_empty() || hp.is_empty() {
            return None;
        }
        hp
    } else {
        authority
    };

    let (host, _port) = split_host_and_port(host_port)?;
    let valid_host = if host.starts_with('[') && host.ends_with(']') {
        Ipv6Addr::from_str(&host[1..host.len() - 1]).is_ok()
    } else if host.eq_ignore_ascii_case("localhost") || Ipv4Addr::from_str(host).is_ok() {
        true
    } else {
        validate_domain_labels(host, false).is_some()
    };

    if !valid_host {
        return None;
    }

    let display_url = format!("{scheme}://{rest}");
    Some(DetectedUrl {
        open_url: sanitize_url_for_open(&display_url),
        display_url,
        is_explicit: true,
    })
}

fn strip_http_scheme(input: &str) -> Option<(&'static str, &str)> {
    if input.len() >= 8 && input.is_char_boundary(8) && input[..8].eq_ignore_ascii_case("https://")
    {
        return Some(("https", &input[8..]));
    }
    if input.len() >= 7 && input.is_char_boundary(7) && input[..7].eq_ignore_ascii_case("http://") {
        return Some(("http", &input[7..]));
    }
    None
}

fn strip_matching_wrappers(mut s: &str) -> &str {
    loop {
        let next = if s.len() >= 2
            && ((s.starts_with('<') && s.ends_with('>'))
                || (s.starts_with('"') && s.ends_with('"'))
                || (s.starts_with('\'') && s.ends_with('\''))
                || (s.starts_with('(') && s.ends_with(')'))
                || (s.starts_with('[') && s.ends_with(']') && !s.starts_with("[:")))
        {
            // 避免把合法 IPv6 `[::1]` 误脱壳
            let inner = &s[1..s.len() - 1];
            if s.starts_with('[') && Ipv6Addr::from_str(inner).is_ok() {
                break;
            }
            inner.trim()
        } else {
            break;
        };
        s = next;
    }
    s
}

fn trim_trailing_url_punctuation(mut s: &str) -> &str {
    loop {
        let Some(last) = s.chars().last() else {
            break;
        };
        let should_strip = match last {
            '。' | '，' | '；' | '：' | '！' | '？' | '、' | '》' | '」' | '』' | '】' | '）'
            | ',' | ';' | '.' | '!' | '?' | '>' | '"' | '\'' => true,
            ')' => {
                let open = s.chars().filter(|&c| c == '(').count();
                let close = s.chars().filter(|&c| c == ')').count();
                close > open
            }
            ']' => {
                let open = s.chars().filter(|&c| c == '[').count();
                let close = s.chars().filter(|&c| c == ']').count();
                close > open
            }
            _ => false,
        };
        if should_strip {
            s = &s[..s.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    s
}

fn looks_like_windows_drive_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn split_authority_and_tail(input: &str) -> (&str, &str) {
    match input.find(['/', '?', '#']) {
        Some(idx) => (&input[..idx], &input[idx..]),
        None => (input, ""),
    }
}

fn split_host_and_port(authority: &str) -> Option<(&str, Option<u16>)> {
    if authority.is_empty() {
        return None;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &authority[..=end + 1];
        let after = &rest[end + 1..];
        if after.is_empty() {
            return Some((host, None));
        }
        let port_str = after.strip_prefix(':')?;
        let port = parse_valid_port(port_str)?;
        return Some((host, Some(port)));
    }

    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if host.is_empty() || host.contains(':') {
            return None;
        }
        let port = parse_valid_port(port_str)?;
        Some((host, Some(port)))
    } else {
        Some((authority, None))
    }
}

fn parse_valid_port(port_str: &str) -> Option<u16> {
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u16 = port_str.parse().ok()?;
    (port > 0).then_some(port)
}

fn validate_domain_labels(host: &str, require_dot: bool) -> Option<Vec<&str>> {
    if host.is_empty() || host.len() > 253 || host.starts_with('.') || host.ends_with('.') {
        return None;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if require_dot && labels.len() < 2 {
        return None;
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return None;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return None;
        }
    }
    Some(labels)
}

fn is_valid_tld_syntax(tld: &str) -> bool {
    if let Some(rest) = tld.strip_prefix("xn--") {
        return !rest.is_empty()
            && rest.len() <= 59
            && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    }
    (2..=24).contains(&tld.len()) && tld.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_common_web_tld(tld: &str) -> bool {
    COMMON_WEB_TLDS.contains(&tld)
}

fn percent_encode_query(input: &str) -> String {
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
    fn validates_search_template_fields() {
        let valid = SearchTemplate {
            prefix: "bd".into(),
            name: "百度".into(),
            url_template: "https://www.baidu.com/s?wd={query}".into(),
        };
        assert_eq!(valid.validate(), Ok(()));

        let cases = [
            (
                SearchTemplate { prefix: " ".into(), ..valid.clone() },
                "搜索前缀不能为空",
            ),
            (
                SearchTemplate { prefix: "b d".into(), ..valid.clone() },
                "搜索前缀不能包含空格",
            ),
            (
                SearchTemplate { prefix: "12345678901234567".into(), ..valid.clone() },
                "搜索前缀不能超过 16 个字符",
            ),
            (
                SearchTemplate { name: " ".into(), ..valid.clone() },
                "搜索名称不能为空",
            ),
            (
                SearchTemplate { url_template: "www.baidu.com/s?wd={query}".into(), ..valid.clone() },
                "URL 模板需以 http:// 或 https:// 开头",
            ),
            (
                SearchTemplate { url_template: "https://www.baidu.com".into(), ..valid.clone() },
                "URL 模板需包含 {query} 占位符",
            ),
            (
                SearchTemplate { prefix: "cb".into(), ..valid.clone() },
                "搜索前缀与内置命令保留前缀冲突，请换用其他前缀",
            ),
            (
                SearchTemplate { prefix: "CB".into(), ..valid.clone() },
                "搜索前缀与内置命令保留前缀冲突，请换用其他前缀",
            ),
            (
                SearchTemplate { prefix: "剪贴板".into(), ..valid.clone() },
                "搜索前缀与内置命令保留前缀冲突，请换用其他前缀",
            ),
            (
                SearchTemplate { prefix: "f".into(), ..valid.clone() },
                "搜索前缀与内置命令保留前缀冲突，请换用其他前缀",
            ),
            (
                SearchTemplate { prefix: "grep".into(), ..valid.clone() },
                "搜索前缀与内置命令保留前缀冲突，请换用其他前缀",
            ),
            (
                SearchTemplate { prefix: "url".into(), ..valid.clone() },
                "搜索前缀与内置命令保留前缀冲突，请换用其他前缀",
            ),
        ];
        for (template, expected) in cases {
            assert_eq!(template.validate(), Err(expected));
        }
    }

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
        assert_eq!(url_hits[0].title, "默认浏览器打开");
        assert_eq!(
            url_hits[0].action,
            Action::OpenUrl("https://example.invalid/home".to_string())
        );
        assert_eq!(
            url_hits[0].secondary_action,
            Some(Action::CopyToClipboard(
                "https://example.invalid/home".to_string()
            ))
        );
    }

    #[test]
    fn detects_schemeless_domains_localhost_and_ip_addresses() {
        let github = detect_url("github.com/rust-lang/rust").expect("domain with path");
        assert_eq!(github.open_url, "https://github.com/rust-lang/rust");
        assert!(github.is_explicit);

        let baidu = detect_url("www.baidu.com").expect("www domain");
        assert_eq!(baidu.open_url, "https://www.baidu.com");
        assert!(baidu.is_explicit);

        let bare = detect_url("12306.cn").expect("numeric label domain");
        assert_eq!(bare.open_url, "https://12306.cn");

        let docs_rs = detect_url("docs.rs/gpui").expect("docs.rs");
        assert_eq!(docs_rs.open_url, "https://docs.rs/gpui");

        let local = detect_url("localhost:3000/api?v=1").expect("localhost");
        assert_eq!(local.open_url, "http://localhost:3000/api?v=1");

        let ipv4 = detect_url("192.168.1.1:8080/admin").expect("ipv4");
        assert_eq!(ipv4.open_url, "http://192.168.1.1:8080/admin");

        let ipv6 = detect_url("[::1]:5173/app").expect("ipv6");
        assert_eq!(ipv6.open_url, "http://[::1]:5173/app");

        let uppercase_scheme = detect_url("HTTPS://Example.COM/Path").expect("uppercase scheme");
        assert_eq!(uppercase_scheme.open_url, "https://Example.COM/Path");

        let local_tld = detect_url("nas.local:5000").expect("local tld with port");
        assert_eq!(local_tld.open_url, "http://nas.local:5000");
    }

    #[test]
    fn encodes_unicode_urls_without_double_encoding_percent_sequences() {
        let detected = detect_url("https://zh.wikipedia.org/wiki/中文?a=1%202").expect("unicode");
        assert_eq!(
            detected.display_url,
            "https://zh.wikipedia.org/wiki/中文?a=1%202"
        );
        assert_eq!(
            detected.open_url,
            "https://zh.wikipedia.org/wiki/%E4%B8%AD%E6%96%87?a=1%202"
        );
    }

    #[test]
    fn extracts_embedded_http_url_from_pasted_text_without_hijacking_commands() {
        let provider = WebSearchProvider::default();

        let embedded = provider.dynamic_query("看下这个文档 https://en.wikipedia.org/wiki/Rust_(programming_language)。");
        assert_eq!(embedded.len(), 1);
        assert_eq!(embedded[0].title, "默认浏览器打开");
        assert_eq!(
            embedded[0].action,
            Action::OpenUrl("https://en.wikipedia.org/wiki/Rust_(programming_language)".to_string())
        );

        let wrapped = provider.dynamic_query("链接 (https://github.com/rust-lang/rust)");
        assert_eq!(wrapped.len(), 1);
        assert_eq!(
            wrapped[0].action,
            Action::OpenUrl("https://github.com/rust-lang/rust".to_string())
        );

        let markdown = provider.dynamic_query("[文档](https://docs.rs/gpui)");
        assert_eq!(markdown.len(), 1);
        assert_eq!(
            markdown[0].action,
            Action::OpenUrl("https://docs.rs/gpui".to_string())
        );

        let cn_prefix = provider.dynamic_query("官网：https://github.com/rust-lang/rust");
        assert_eq!(cn_prefix.len(), 1);
        assert_eq!(
            cn_prefix[0].action,
            Action::OpenUrl("https://github.com/rust-lang/rust".to_string())
        );

        // 不劫持内置命令前缀
        assert!(provider.dynamic_query("url https://github.com").is_empty());
        assert!(provider.dynamic_query("f https://github.com").is_empty());
        assert!(provider.dynamic_query("cb https://github.com").is_empty());
    }

    #[test]
    fn rejects_non_urls_filenames_emails_paths_and_invalid_hosts() {
        for sample in [
            "",
            "safari",
            "设置",
            "http://",
            "https://",
            "https:///",
            "https://example.com:99999",
            "https://example.com:0",
            "https://example.com:abc",
            "www.",
            "user@example.com",
            "/Users/demo/github.com",
            "./script.sh",
            r"C:\Users\demo\github.com",
            "Cargo.toml",
            "config.json",
            "index.html",
            "README.md",
            "main.py",
            "notes.txt",
            "photo.png",
            "1.2",
            "3.14",
            "10/2",
            "999.999.999.999",
            "1.2.3.4.5",
            "example..com",
            "-bad.com",
        ] {
            assert!(
                detect_url(sample).is_none(),
                "expected `{sample}` NOT to be detected as a URL"
            );
        }
    }
}
