/// 文件检索触发模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileQueryMode {
    /// L1：文件名与路径极速检索（`f <...>` / `file <...>` / `文件 <...>` 或无前缀混搜）
    FileName,
    /// L2：文件内容实时检索（`g <...>` / `grep <...>` / `内容 <...>`，或携带 `content:` / `c:`）
    Content,
}

/// 文件/目录类型过滤器。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileTypeFilter {
    #[default]
    Any,
    FileOnly,
    DirOnly,
}

/// 统一的文件与内容检索语法 AST（Everything 风格过滤语法，零 OS 依赖）。
///
/// 支持语法示例：
/// - `f report 2026 ext:pdf;docx !draft in:docs`
/// - `f folder:src !target`
/// - `f app ext:rs content:"fn main"` / `f app ext:rs c:tokio`
/// - `g async_channel ext:rs in:crates`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileQuery {
    pub mode: FileQueryMode,
    /// 是否由显式前缀（`f ` / `file ` / `文件 ` / `g ` / `grep ` / `内容 `）触发
    pub explicit_prefix: bool,
    /// 文件名正向关键词（AND 语义，保留原始大小写供智能匹配）
    pub name_terms: Vec<String>,
    /// 排除词（`!<词>`，统一小写）
    pub exclude_terms: Vec<String>,
    /// 扩展名过滤（`ext:rs;md`，统一小写且不含前导 `.`）
    pub extensions: Vec<String>,
    /// 路径片段限定（`in:docs` / `path:src`，统一小写）
    pub path_filters: Vec<String>,
    /// 类型过滤（`folder:` / `dir:` / `file:`）
    pub type_filter: FileTypeFilter,
    /// 内容检索关键词（AND 语义，保留原始大小写供智能大小写匹配）
    pub content_terms: Vec<String>,
}

impl FileQuery {
    /// 解析原始用户输入；若未命中触发条件或有效过滤条件为空则返回 `None`。
    pub fn parse(raw: &str, allow_unprefixed: bool) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }

        let (base_mode, explicit_prefix, body) = match split_explicit_prefix(trimmed) {
            Some((mode, rest)) => (mode, true, rest.trim()),
            None => {
                if !allow_unprefixed || trimmed.chars().count() < 2 {
                    return None;
                }
                if trimmed.len() >= 7
                    && trimmed.is_char_boundary(7)
                    && (trimmed[..7].eq_ignore_ascii_case("http://")
                        || (trimmed.len() >= 8
                            && trimmed.is_char_boundary(8)
                            && trimmed[..8].eq_ignore_ascii_case("https://")))
                {
                    return None;
                }
                (FileQueryMode::FileName, false, trimmed)
            }
        };

        if body.is_empty() {
            return None;
        }

        let mut query = Self {
            mode: base_mode,
            explicit_prefix,
            name_terms: Vec::new(),
            exclude_terms: Vec::new(),
            extensions: Vec::new(),
            path_filters: Vec::new(),
            type_filter: FileTypeFilter::Any,
            content_terms: Vec::new(),
        };

        let default_to_content = base_mode == FileQueryMode::Content;

        for token in tokenize(body) {
            if token.text.is_empty() {
                continue;
            }

            // 带引号的整段文本直接作为字面关键词，不拆前缀操作符
            if token.was_quoted {
                if default_to_content {
                    query.content_terms.push(token.text);
                } else {
                    query.name_terms.push(token.text);
                }
                continue;
            }

            let raw_tok = token.text.as_str();

            // 1. 排除词：!<term>
            if let Some(excluded) = raw_tok.strip_prefix('!') {
                let excluded = excluded.trim();
                if !excluded.is_empty() {
                    query.exclude_terms.push(excluded.to_lowercase());
                }
                continue;
            }

            // 2. 键值修饰符（兼容英文冒号 `:` 与中文冒号 `：`）
            if let Some((key_raw, val_raw)) = split_modifier(raw_tok) {
                let key = key_raw.to_ascii_lowercase();
                let val = strip_surrounding_quotes(val_raw.trim());

                match key.as_str() {
                    "ext" => {
                        for part in val.split([';', ',']) {
                            let ext = part.trim().trim_start_matches('.').to_ascii_lowercase();
                            if !ext.is_empty() && !query.extensions.contains(&ext) {
                                query.extensions.push(ext);
                            }
                        }
                        continue;
                    }
                    "in" | "path" => {
                        if !val.is_empty() {
                            query.path_filters.push(val.to_lowercase());
                        }
                        continue;
                    }
                    "folder" | "dir" => {
                        query.type_filter = FileTypeFilter::DirOnly;
                        if !val.is_empty() {
                            query.name_terms.push(val.to_string());
                        }
                        continue;
                    }
                    "file" => {
                        query.type_filter = FileTypeFilter::FileOnly;
                        if !val.is_empty() {
                            query.name_terms.push(val.to_string());
                        }
                        continue;
                    }
                    "content" => {
                        if !val.is_empty() {
                            query.mode = FileQueryMode::Content;
                            query.content_terms.push(val.to_string());
                        }
                        continue;
                    }
                    // 简写 `c:<词>`，但显式放行 Windows 盘符路径（如 `c:\Users` 或 `c:/Users`）
                    "c" if !val_raw.starts_with('\\') && !val_raw.starts_with('/') => {
                        if !val.is_empty() {
                            query.mode = FileQueryMode::Content;
                            query.content_terms.push(val.to_string());
                        }
                        continue;
                    }
                    "name" => {
                        if !val.is_empty() {
                            query.name_terms.push(val.to_string());
                        }
                        continue;
                    }
                    _ => {}
                }
            }

            // 3. 普通检索词
            if default_to_content {
                query.content_terms.push(token.text);
            } else {
                query.name_terms.push(token.text);
            }
        }

        if query.is_effective_empty() {
            return None;
        }

        // 若处于内容模式但未提供任何 content_terms（例如用户只输入了 `g ext:rs`），暂不触发扫描
        if query.mode == FileQueryMode::Content && query.content_terms.is_empty() {
            return None;
        }

        Some(query)
    }

    pub fn is_effective_empty(&self) -> bool {
        self.name_terms.is_empty()
            && self.content_terms.is_empty()
            && self.extensions.is_empty()
            && self.path_filters.is_empty()
            && self.type_filter == FileTypeFilter::Any
    }
}

fn split_explicit_prefix(trimmed: &str) -> Option<(FileQueryMode, &str)> {
    let (prefix, rest) = trimmed.split_once(char::is_whitespace)?;
    match prefix.to_lowercase().as_str() {
        "f" | "file" | "文件" => Some((FileQueryMode::FileName, rest)),
        "g" | "grep" | "内容" => Some((FileQueryMode::Content, rest)),
        _ => None,
    }
}

fn split_modifier(token: &str) -> Option<(&str, &str)> {
    let ascii_idx = token.find(':');
    let full_idx = token.find('：');
    match (ascii_idx, full_idx) {
        (Some(a), Some(f)) => {
            if a < f {
                Some((&token[..a], &token[a + 1..]))
            } else {
                Some((&token[..f], &token[f + '：'.len_utf8()..]))
            }
        }
        (Some(a), None) => Some((&token[..a], &token[a + 1..])),
        (None, Some(f)) => Some((&token[..f], &token[f + '：'.len_utf8()..])),
        (None, None) => None,
    }
}

fn strip_surrounding_quotes(s: &str) -> &str {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

struct Token {
    text: String,
    was_quoted: bool,
}

/// 按空白切分，保留双引号短语（支持 `content:"fn main"` 以及 `"my report"`）。
fn tokenize(input: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut started_with_quote = false;

    for ch in input.chars() {
        match ch {
            '"' => {
                if !in_quotes && current.is_empty() {
                    started_with_quote = true;
                    in_quotes = true;
                } else if in_quotes {
                    in_quotes = false;
                    if !started_with_quote {
                        // 修饰符内引号（例如 content:"fn main"）保留引号给后续裁剪逻辑
                        current.push('"');
                    }
                } else {
                    in_quotes = true;
                    current.push('"');
                }
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(Token {
                        text: std::mem::take(&mut current),
                        was_quoted: started_with_quote,
                    });
                    started_with_quote = false;
                }
            }
            _ => current.push(ch),
        }
    }

    if !current.is_empty() {
        tokens.push(Token {
            text: current,
            was_quoted: started_with_quote,
        });
    }

    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_filename_prefixes() {
        let q = FileQuery::parse("f report 2026", false).unwrap();
        assert_eq!(q.mode, FileQueryMode::FileName);
        assert!(q.explicit_prefix);
        assert_eq!(q.name_terms, vec!["report", "2026"]);

        let q_cn = FileQuery::parse("文件 季度总结", false).unwrap();
        assert_eq!(q_cn.mode, FileQueryMode::FileName);
        assert_eq!(q_cn.name_terms, vec!["季度总结"]);
    }

    #[test]
    fn parses_everything_style_modifiers() {
        let q = FileQuery::parse(
            "f app ext:.RS;md,toml !target !lock in:LinkStart folder:src",
            false,
        )
        .unwrap();
        assert_eq!(q.mode, FileQueryMode::FileName);
        assert_eq!(q.name_terms, vec!["app", "src"]);
        assert_eq!(q.extensions, vec!["rs", "md", "toml"]);
        assert_eq!(q.exclude_terms, vec!["target", "lock"]);
        assert_eq!(q.path_filters, vec!["linkstart"]);
        assert_eq!(q.type_filter, FileTypeFilter::DirOnly);
    }

    #[test]
    fn parses_content_prefix_and_quoted_phrases() {
        let q = FileQuery::parse(r#"g "fn main" async ext:rs in:crates"#, false).unwrap();
        assert_eq!(q.mode, FileQueryMode::Content);
        assert!(q.explicit_prefix);
        assert_eq!(q.content_terms, vec!["fn main", "async"]);
        assert_eq!(q.extensions, vec!["rs"]);
        assert_eq!(q.path_filters, vec!["crates"]);
        assert!(q.name_terms.is_empty());
    }

    #[test]
    fn upgrades_filename_query_with_content_modifier() {
        let q = FileQuery::parse(r#"f app ext:rs content:"hello world" c:rust"#, false).unwrap();
        assert_eq!(q.mode, FileQueryMode::Content);
        assert_eq!(q.name_terms, vec!["app"]);
        assert_eq!(q.extensions, vec!["rs"]);
        assert_eq!(q.content_terms, vec!["hello world", "rust"]);
    }

    #[test]
    fn does_not_misparse_windows_drive_letter_as_content_modifier() {
        let q = FileQuery::parse(r#"f c:\Users\demo"#, false).unwrap();
        assert_eq!(q.mode, FileQueryMode::FileName);
        assert_eq!(q.name_terms, vec![r#"c:\Users\demo"#]);
        assert!(q.content_terms.is_empty());
    }

    #[test]
    fn respects_allow_unprefixed_toggle_and_min_length() {
        assert!(FileQuery::parse("readme", false).is_none());
        assert!(FileQuery::parse("r", true).is_none());

        let q = FileQuery::parse("readme", true).unwrap();
        assert_eq!(q.mode, FileQueryMode::FileName);
        assert!(!q.explicit_prefix);
        assert_eq!(q.name_terms, vec!["readme"]);

        // 无前缀混搜模式下跳过显式 http(s):// 网址，避免触发无效本地文件检索
        assert!(FileQuery::parse("https://github.com/rust-lang/rust", true).is_none());
        assert!(FileQuery::parse("HTTP://localhost:3000", true).is_none());
    }

    #[test]
    fn rejects_empty_or_content_without_terms() {
        assert!(FileQuery::parse("", true).is_none());
        assert!(FileQuery::parse("f   ", false).is_none());
        assert!(FileQuery::parse("g   ", false).is_none());
        assert!(FileQuery::parse("g ext:rs", false).is_none());
        // 仅扩展名在文件名模式下是合法的（列举该扩展名文件）
        let ext_only = FileQuery::parse("f ext:pdf", false).unwrap();
        assert_eq!(ext_only.extensions, vec!["pdf"]);
    }
}
