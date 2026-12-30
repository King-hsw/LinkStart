use anyhow::{Context, Result};
use link_start_core::{Action, IconSource, SearchItem};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MAX_SCAN_DEPTH: usize = 3;

pub fn scan_applications() -> Vec<SearchItem> {
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
    ];
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join("Applications"));
    }

    let mut items = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();

    for root in roots {
        if root.exists() {
            scan_dir(&root, 0, &mut seen_paths, &mut items);
        }
    }

    // 补充常见核心系统应用（如访达 Finder）
    let core_services_apps = [PathBuf::from("/System/Library/CoreServices/Finder.app")];
    for app_path in core_services_apps {
        if app_path.exists() && seen_paths.insert(app_path.clone()) {
            if let Some(item) = parse_app_bundle(&app_path) {
                items.push(item);
            }
        }
    }

    items
}

/// 有界递归扫描目录：
/// - 覆盖 `/System/Applications/Utilities` 等子目录；
/// - 一旦遇到 `.app` 包立即收录并停止向其内部递归，避免扫入 `Contents/` 里的辅助 Helper `.app`。
fn scan_dir(
    dir: &Path,
    depth: usize,
    seen_paths: &mut HashSet<PathBuf>,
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
        let is_app = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));

        if is_app {
            if seen_paths.insert(path.clone()) {
                if let Some(item) = parse_app_bundle(&path) {
                    out.push(item);
                }
            }
            // 遇到 `.app` 立即截断，不再向包内递归
            continue;
        }

        if depth < MAX_SCAN_DEPTH && path.is_dir() {
            scan_dir(&path, depth + 1, seen_paths, out);
        }
    }
}

fn parse_app_bundle(app_path: &Path) -> Option<SearchItem> {
    let fallback_name = app_path.file_stem()?.to_string_lossy().into_owned();
    let info_plist_path = app_path.join("Contents/Info.plist");

    let mut bundle_display_name: Option<String> = None;
    let mut bundle_name: Option<String> = None;
    let mut icon_file: Option<String> = None;

    if let Ok(plist::Value::Dictionary(dict)) = plist::Value::from_file(&info_plist_path) {
        bundle_display_name = dict
            .get("CFBundleDisplayName")
            .and_then(|v| v.as_string())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        bundle_name = dict
            .get("CFBundleName")
            .and_then(|v| v.as_string())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        icon_file = dict
            .get("CFBundleIconFile")
            .and_then(|v| v.as_string())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
    }

    let localized_zh_name = read_localized_zh_name(app_path);

    let title = localized_zh_name
        .clone()
        .or_else(|| bundle_display_name.clone())
        .or_else(|| bundle_name.clone())
        .unwrap_or_else(|| fallback_name.clone());

    let mut keywords = Vec::new();
    for candidate in [
        Some(fallback_name),
        bundle_display_name,
        bundle_name,
        localized_zh_name,
    ]
    .into_iter()
    .flatten()
    {
        if !candidate.eq_ignore_ascii_case(&title) {
            keywords.push(candidate);
        }
    }

    let icon = resolve_icon(app_path, icon_file.as_deref());
    let id = format!("app:{}", app_path.to_string_lossy());
    let subtitle = app_path.to_string_lossy().into_owned();

    Some(
        SearchItem::new(
            id,
            title,
            Action::LaunchApp {
                path: app_path.to_path_buf(),
                args: Vec::new(),
            },
        )
        .with_subtitle(subtitle)
        .with_keywords(keywords)
        .with_icon(icon),
    )
}

/// 尝试读取简体中文本地化名称（支持二进制/XML plist 及纯文本 `.strings` 格式）。
fn read_localized_zh_name(app_path: &Path) -> Option<String> {
    let candidates = [
        "Contents/Resources/zh-Hans.lproj/InfoPlist.strings",
        "Contents/Resources/zh_CN.lproj/InfoPlist.strings",
    ];

    for rel in candidates {
        let strings_path = app_path.join(rel);
        if !strings_path.exists() {
            continue;
        }

        if let Ok(plist::Value::Dictionary(dict)) = plist::Value::from_file(&strings_path) {
            for key in ["CFBundleDisplayName", "CFBundleName"] {
                if let Some(name) = dict
                    .get(key)
                    .and_then(|v| v.as_string())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(name.to_owned());
                }
            }
        }

        if let Ok(bytes) = fs::read(&strings_path) {
            if let Some(content) = decode_strings_bytes(&bytes) {
                for key in ["CFBundleDisplayName", "CFBundleName"] {
                    if let Some(val) = parse_strings_value(&content, key) {
                        return Some(val);
                    }
                }
            }
        }
    }

    None
}

/// 兼容 UTF-8、UTF-16 LE BOM 与 UTF-16 BE BOM 的 macOS `.strings` 文件解码。
fn decode_strings_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16(&u16s).ok();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16(&u16s).ok();
    }
    String::from_utf8(bytes.to_vec()).ok()
}

fn parse_strings_value(content: &str, key: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if !trimmed.contains(key) {
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once('=') else {
            continue;
        };
        let lhs_clean = lhs.trim().trim_matches('"');
        if lhs_clean != key {
            continue;
        }
        let val = rhs.trim().trim_end_matches(';').trim().trim_matches('"');
        if !val.is_empty() {
            return Some(val.to_owned());
        }
    }
    None
}

fn resolve_icon(app_path: &Path, icon_file: Option<&str>) -> IconSource {
    let Some(name) = icon_file else {
        return IconSource::None;
    };
    let resources = app_path.join("Contents/Resources");
    let direct = resources.join(name);
    if direct.is_file() {
        return IconSource::FilePath(direct);
    }
    let with_ext = resources.join(format!("{name}.icns"));
    if with_ext.is_file() {
        return IconSource::FilePath(with_ext);
    }
    IconSource::None
}

pub fn launch_app(path: &Path, args: &[String]) -> Result<()> {
    let mut cmd = Command::new("open");
    cmd.arg(path);
    if !args.is_empty() {
        cmd.arg("--args").args(args);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("启动 macOS 应用失败: {}", path.display()))?;
    Ok(())
}
