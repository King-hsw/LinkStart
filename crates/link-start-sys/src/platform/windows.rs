use anyhow::{Context, Result};
use link_start_core::{Action, IconSource, SearchItem};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MAX_SCAN_DEPTH: usize = 4;

pub fn scan_applications() -> Vec<SearchItem> {
    let mut roots = Vec::new();
    if let Ok(program_data) = std::env::var("ProgramData") {
        roots.push(
            PathBuf::from(program_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Ok(app_data) = std::env::var("APPDATA") {
        roots.push(
            PathBuf::from(app_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }

    let mut items = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();

    for root in roots {
        if root.exists() {
            scan_dir(&root, 0, &mut seen_names, &mut items);
        }
    }

    items
}

fn scan_dir(
    dir: &Path,
    depth: usize,
    seen_names: &mut HashSet<String>,
    out: &mut Vec<SearchItem>,
) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan_dir(&path, depth + 1, seen_names, out);
            continue;
        }

        let is_lnk = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"));

        if !is_lnk {
            continue;
        }

        let Some(title) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
            continue;
        };

        let dedup_key = title.to_lowercase();
        if !seen_names.insert(dedup_key) {
            continue;
        }

        let subtitle = path.to_string_lossy().into_owned();
        let id = format!("app:{subtitle}");

        out.push(
            SearchItem::new(
                id,
                title,
                Action::LaunchApp {
                    path,
                    args: Vec::new(),
                },
            )
            .with_subtitle(subtitle)
            .with_icon(IconSource::None),
        );
    }
}

pub fn launch_app(path: &Path, args: &[String]) -> Result<()> {
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", "start", ""])
        .arg(path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("启动 Windows 应用失败: {}", path.display()))?;
    Ok(())
}
