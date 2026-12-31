use crate::storage::Storage;
use anyhow::{Context, Result};
use link_start_core::{Action, IconSource, SearchItem};
use objc2::AnyThread;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
use objc2_core_foundation::{CGPoint, CGRect, CFRetained, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGInterpolationQuality,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

const MAX_SCAN_DEPTH: usize = 3;
/// 缓存图标的像素边长（对应 UI 28×28pt 区域的 2x Retina 清晰度）
const ICON_CACHE_SIZE_PX: usize = 64;

pub fn scan_applications() -> Vec<SearchItem> {
    let icon_cache_dir = Storage::default_location().ok().map(|st| st.icons_dir());
    if let Some(ref dir) = icon_cache_dir {
        let _ = fs::create_dir_all(dir);
    }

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
            scan_dir(
                &root,
                0,
                icon_cache_dir.as_deref(),
                &mut seen_paths,
                &mut items,
            );
        }
    }

    // 补充常见核心系统应用（如访达 Finder）
    let core_services_apps = [PathBuf::from("/System/Library/CoreServices/Finder.app")];
    for app_path in core_services_apps {
        if app_path.exists() && seen_paths.insert(app_path.clone()) {
            if let Some(item) = parse_app_bundle(&app_path, icon_cache_dir.as_deref()) {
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
    icon_cache_dir: Option<&Path>,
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
                if let Some(item) = parse_app_bundle(&path, icon_cache_dir) {
                    out.push(item);
                }
            }
            // 遇到 `.app` 立即截断，不再向包内递归
            continue;
        }

        if depth < MAX_SCAN_DEPTH && path.is_dir() {
            scan_dir(&path, depth + 1, icon_cache_dir, seen_paths, out);
        }
    }
}

fn parse_app_bundle(app_path: &Path, icon_cache_dir: Option<&Path>) -> Option<SearchItem> {
    let fallback_name = app_path.file_stem()?.to_string_lossy().into_owned();
    let info_plist_path = app_path.join("Contents/Info.plist");

    let mut bundle_display_name: Option<String> = None;
    let mut bundle_name: Option<String> = None;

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

    let icon = resolve_cached_icon(app_path, icon_cache_dir);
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
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16(&u16s).ok();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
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

/// 通过 macOS 原生 `NSWorkspace::iconForFile` 提取应用图标（自动覆盖 `.icns`、`Assets.car` 与系统应用），
/// 并以 64×64 PNG 缓存到本地磁盘，后续启动直接零开销命中缓存。
fn resolve_cached_icon(app_path: &Path, icon_cache_dir: Option<&Path>) -> IconSource {
    let Some(cache_dir) = icon_cache_dir else {
        return IconSource::None;
    };

    let cache_path = cache_dir.join(format!("{:016x}.png", icon_cache_key(app_path)));
    if cache_path
        .metadata()
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
    {
        return IconSource::FilePath(cache_path);
    }

    let Some(png_bytes) = render_app_icon_png(app_path, ICON_CACHE_SIZE_PX) else {
        return IconSource::None;
    };

    let tmp_path = cache_path.with_extension("png.tmp");
    if fs::write(&tmp_path, &png_bytes).is_ok() && fs::rename(&tmp_path, &cache_path).is_ok() {
        IconSource::FilePath(cache_path)
    } else {
        let _ = fs::remove_file(&tmp_path);
        IconSource::None
    }
}

fn icon_cache_key(app_path: &Path) -> u64 {
    // 组合应用路径与修改时间戳（优先 Info.plist）生成稳定的 64 位 FNV-1a 缓存键，应用更新时自动失效
    let mtime_secs = app_path
        .join("Contents/Info.plist")
        .metadata()
        .or_else(|_| app_path.metadata())
        .and_then(|m| m.modified())
        .and_then(|t| {
            t.duration_since(UNIX_EPOCH)
                .map_err(|_| std::io::Error::other("before epoch"))
        })
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in app_path.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    for byte in mtime_secs.to_le_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn render_app_icon_png(app_path: &Path, target_px: usize) -> Option<Vec<u8>> {
    let path_str = app_path.to_str()?;

    objc2::rc::autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let ns_path = NSString::from_str(path_str);
        let image = workspace.iconForFile(&ns_path);

        let mut proposed_rect = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(target_px as f64, target_px as f64),
        );
        let cg_image = unsafe {
            image.CGImageForProposedRect_context_hints(&mut proposed_rect, None, None)
        }?;

        let src_w = CGImage::width(Some(&cg_image));
        let src_h = CGImage::height(Some(&cg_image));
        if src_w == 0 || src_h == 0 {
            return None;
        }

        // 若系统给出的位图大于 128px（例如只包含 512/1024px 的单分辨率图标），
        // 使用线程安全的 CoreGraphics CGBitmapContext 等比高质量缩放至 target_px × target_px。
        let scaled_cg = if src_w > target_px * 2 || src_h > target_px * 2 {
            scale_cg_image(&cg_image, target_px)
        } else {
            None
        };
        let final_cg: &CGImage = scaled_cg.as_deref().unwrap_or(&cg_image);

        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), final_cg);
        let props = NSDictionary::new();
        let png_data = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props)
        }?;
        let bytes = png_data.to_vec();
        if bytes.is_empty() { None } else { Some(bytes) }
    })
}

fn scale_cg_image(src: &CGImage, target_px: usize) -> Option<CFRetained<CGImage>> {
    let src_w = CGImage::width(Some(src)) as f64;
    let src_h = CGImage::height(Some(src)) as f64;
    if src_w <= 0.0 || src_h <= 0.0 {
        return None;
    }

    let color_space = CGColorSpace::new_device_rgb()?;
    let bitmap_info = CGImageAlphaInfo::PremultipliedLast.0;
    let ctx = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            target_px,
            target_px,
            8,
            target_px * 4,
            Some(&color_space),
            bitmap_info,
        )
    }?;

    CGContext::set_interpolation_quality(Some(&ctx), CGInterpolationQuality::High);

    let canvas = target_px as f64;
    let scale = (canvas / src_w).min(canvas / src_h);
    let draw_w = src_w * scale;
    let draw_h = src_h * scale;
    let draw_rect = CGRect::new(
        CGPoint::new((canvas - draw_w) * 0.5, (canvas - draw_h) * 0.5),
        CGSize::new(draw_w, draw_h),
    );
    CGContext::draw_image(Some(&ctx), draw_rect, Some(src));
    CGBitmapContextCreateImage(Some(&ctx))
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
