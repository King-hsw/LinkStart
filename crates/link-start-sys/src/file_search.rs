use link_start_core::{Action, CommandProvider, IconSource, SearchItem};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 3;
const MAX_VISITED: usize = 2_500;
const MAX_RESULTS: usize = 20;

const IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    "__pycache__",
    ".venv",
    "venv",
    "Library",
];

/// 本地常用目录快速文件/文件夹检索 Provider。
///
/// 触发方式：输入 `f <关键词>`、`file <关键词>` 或 `文件 <关键词>`。
/// 默认检索 `Desktop`、`Documents`、`Downloads` 以及用户在 `config.json` 中配置的 `search_dirs`。
pub struct FileSearchProvider {
    extra_dirs: Vec<PathBuf>,
}

impl FileSearchProvider {
    pub fn new(extra_dirs: Vec<PathBuf>) -> Self {
        Self { extra_dirs }
    }

    fn roots(&self) -> Vec<PathBuf> {
        let mut dirs_list = Vec::new();
        let mut seen = HashSet::new();

        let mut push_unique = |p: PathBuf| {
            if p.is_dir() && seen.insert(p.clone()) {
                dirs_list.push(p);
            }
        };

        for dir in &self.extra_dirs {
            push_unique(dir.clone());
        }
        if let Some(p) = dirs::desktop_dir() {
            push_unique(p);
        }
        if let Some(p) = dirs::document_dir() {
            push_unique(p);
        }
        if let Some(p) = dirs::download_dir() {
            push_unique(p);
        }

        dirs_list
    }
}

impl CommandProvider for FileSearchProvider {
    fn id(&self) -> &str {
        "builtin.file_search"
    }

    fn dynamic_query(&self, query: &str) -> Vec<SearchItem> {
        let trimmed = query.trim();
        let Some((prefix, rest)) = trimmed.split_once(' ') else {
            return Vec::new();
        };
        if !matches!(prefix.to_lowercase().as_str(), "f" | "file" | "文件") {
            return Vec::new();
        }
        let needle = rest.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }

        let mut visited = 0usize;
        let mut matches: Vec<SearchItem> = Vec::new();

        for root in self.roots() {
            if visited >= MAX_VISITED {
                break;
            }
            walk_dir(&root, 0, &needle, &mut visited, &mut matches);
        }

        matches.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.title.len().cmp(&b.title.len()))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        matches.truncate(MAX_RESULTS);
        matches
    }
}

fn walk_dir(
    dir: &Path,
    depth: usize,
    needle: &str,
    visited: &mut usize,
    out: &mut Vec<SearchItem>,
) {
    if depth > MAX_DEPTH || *visited >= MAX_VISITED {
        return;
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        if *visited >= MAX_VISITED {
            break;
        }
        *visited += 1;

        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();

        // 跳过隐藏文件与常见构建产物目录，保持检索高速与干净
        if name_str.starts_with('.') {
            continue;
        }

        let path = entry.path();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir && IGNORED_DIRS.iter().any(|&ignored| ignored == name_str) {
            continue;
        }

        let name_lower = name_str.to_lowercase();
        if let Some(pos) = name_lower.find(needle) {
            let mut score = 1_600_i64;
            if name_lower == needle {
                score += 400;
            } else if pos == 0 {
                score += 200;
            } else {
                score -= (pos as i64).min(100);
            }
            if is_dir {
                score += 20;
            }

            let subtitle = path.to_string_lossy().into_owned();
            let id = format!("file:{subtitle}");
            let icon = if is_dir {
                IconSource::Builtin("folder".into())
            } else {
                IconSource::Builtin("file".into())
            };

            out.push(
                SearchItem::new(id, name_str.into_owned(), Action::OpenPath(path.clone()))
                    .with_subtitle(subtitle)
                    .with_icon(icon)
                    .with_score(score),
            );
        }

        if is_dir && depth < MAX_DEPTH {
            // macOS `.app` 包不向内递归
            let is_app_bundle = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("app"));
            if !is_app_bundle {
                walk_dir(&path, depth + 1, needle, visited, out);
            }
        }
    }
}
