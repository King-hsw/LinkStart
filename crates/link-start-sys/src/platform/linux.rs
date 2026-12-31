use anyhow::{Context, Result};
use link_start_core::{Action, IconSource, SearchItem};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn scan_applications() -> Vec<SearchItem> {
    let mut roots = vec![PathBuf::from("/usr/share/applications")];
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join(".local/share/applications"));
    }

    let mut items = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    for root in roots {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_desktop = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext == "desktop");
            if !is_desktop {
                continue;
            }
            if let Some(item) = parse_desktop_file(&path) {
                if seen_ids.insert(item.id.clone()) {
                    items.push(item);
                }
            }
        }
    }

    items
}

fn parse_desktop_file(path: &Path) -> Option<SearchItem> {
    let content = fs::read_to_string(path).ok()?;
    let mut in_desktop_entry = false;
    let mut name: Option<String> = None;
    let mut name_zh: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut exec_raw: Option<String> = None;
    let mut icon_raw: Option<String> = None;
    let mut no_display = false;
    let mut hidden = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_desktop_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "Name" => name = Some(val.to_owned()),
            "Name[zh_CN]" => name_zh = Some(val.to_owned()),
            "Comment" => comment = Some(val.to_owned()),
            "Exec" => exec_raw = Some(val.to_owned()),
            "Icon" => icon_raw = Some(val.to_owned()),
            "NoDisplay" => no_display = val.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if no_display || hidden {
        return None;
    }

    let exec_str = exec_raw?;
    let (exec_path, exec_args) = parse_exec_command(&exec_str)?;
    let title = name_zh.clone().or_else(|| name.clone())?;

    let mut keywords = Vec::new();
    if let Some(en_name) = name {
        if !en_name.eq_ignore_ascii_case(&title) {
            keywords.push(en_name);
        }
    }

    let icon = match icon_raw {
        Some(icon_str) if Path::new(&icon_str).is_file() => {
            IconSource::FilePath(PathBuf::from(icon_str))
        }
        Some(icon_name) if !icon_name.is_empty() => resolve_linux_theme_icon(&icon_name)
            .map(IconSource::FilePath)
            .unwrap_or(IconSource::Builtin(icon_name)),
        _ => IconSource::None,
    };

    let id = format!(
        "app:{}",
        path.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| title.clone())
    );

    let mut item = SearchItem::new(
        id,
        title,
        Action::LaunchApp {
            path: exec_path,
            args: exec_args,
        },
    )
    .with_keywords(keywords)
    .with_icon(icon);

    if let Some(sub) = comment {
        item = item.with_subtitle(sub);
    }

    Some(item)
}

fn parse_exec_command(exec: &str) -> Option<(PathBuf, Vec<String>)> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in exec.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ' ' | '\t' if !in_quotes => {
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }

    let filtered: Vec<String> = parts
        .into_iter()
        .filter(|tok| !matches!(tok.as_str(), "%u" | "%U" | "%f" | "%F" | "%i" | "%c" | "%k"))
        .collect();

    let (program, rest) = filtered.split_first()?;
    Some((PathBuf::from(program), rest.to_vec()))
}

pub fn launch_app(path: &Path, args: &[String]) -> Result<()> {
    Command::new(path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("启动 Linux 应用失败: {}", path.display()))?;
    Ok(())
}

/// 按 FreeDesktop 常见图标主题目录解析 `.desktop` 中声明的图标名（优先 64/128/48px PNG 与 SVG）。
fn resolve_linux_theme_icon(icon_name: &str) -> Option<PathBuf> {
    let mut base_dirs = Vec::new();
    if let Some(home) = dirs::home_dir() {
        base_dirs.push(home.join(".local/share/icons/hicolor"));
        base_dirs.push(home.join(".icons/hicolor"));
    }
    base_dirs.push(PathBuf::from("/usr/share/icons/hicolor"));
    base_dirs.push(PathBuf::from("/usr/local/share/icons/hicolor"));

    let sizes = ["64x64", "128x128", "48x48", "256x256", "scalable"];
    let exts = ["png", "svg"];

    for base in &base_dirs {
        for size in &sizes {
            for ext in &exts {
                let candidate = base.join(size).join("apps").join(format!("{icon_name}.{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    for ext in &exts {
        let pixmap = PathBuf::from("/usr/share/pixmaps").join(format!("{icon_name}.{ext}"));
        if pixmap.is_file() {
            return Some(pixmap);
        }
    }

    None
}
