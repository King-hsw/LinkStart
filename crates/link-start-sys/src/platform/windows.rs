use crate::storage::Storage;
use anyhow::{Context, Result};
use link_start_core::{Action, IconSource, SearchItem};
use std::collections::HashSet;
use std::ffi::c_void;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;
use windows::core::{Interface, PCWSTR};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{IShellLinkW, SHGetImageList, SHIL_EXTRALARGE, ShellLink};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, HDC, ReleaseDC,
};
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::UI::Shell::{
    SHDefExtractIconW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SYSICONINDEX,
    SHGetFileInfoW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

const MAX_SCAN_DEPTH: usize = 4;
/// 缓存图标的目标像素边长（与 macOS 64px 对齐，在 150%/200% DPI 缩放下依然清晰锐利）。
const ICON_SIZE_PX: u32 = 64;

/// COM STA 生命周期守卫：在应用扫描线程顶层初始化一次，退出作用域时配对反初始化，
/// 确保 `IShellLinkW`、`SHDefExtractIconW`、`SHGetFileInfoW` 与 `SHGetImageList` 全程处于
/// 合法的 COM STA 环境中，避免在 `CoUninitialize()` 后调用 Shell API 或逐个快捷方式反复开关 COM。
struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init_sta() -> Self {
        let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // S_OK / S_FALSE 需要配对 CoUninitialize；RPC_E_CHANGED_MODE 等失败码无需也不可反初始化
        Self {
            should_uninit: init.is_ok(),
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

pub fn scan_applications() -> Vec<SearchItem> {
    let _com_guard = ComGuard::init_sta();
    let icon_cache_dir = Storage::default_location().ok().map(|st| st.icons_dir());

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
            scan_dir(
                &root,
                0,
                &mut seen_names,
                &mut items,
                icon_cache_dir.as_deref(),
            );
        }
    }

    items
}

fn scan_dir(
    dir: &Path,
    depth: usize,
    seen_names: &mut HashSet<String>,
    out: &mut Vec<SearchItem>,
    icon_cache_dir: Option<&Path>,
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
            scan_dir(&path, depth + 1, seen_names, out, icon_cache_dir);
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
        let icon = resolve_cached_icon(&path, icon_cache_dir);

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
            .with_icon(icon),
        );
    }
}

/// 提取 `.lnk` 对应的应用图标并转成 PNG 缓存到本地磁盘，后续启动直接命中缓存。
/// 先经 `IShellLinkW` 解析快捷方式的图标位置/目标程序再取图标（避免箭头角标），
/// 解析失败时退回 `SHGetFileInfoW` 直接取 `.lnk` 图标。
fn resolve_cached_icon(lnk_path: &Path, icon_cache_dir: Option<&Path>) -> IconSource {
    let Some(cache_dir) = icon_cache_dir else {
        return IconSource::None;
    };

    let cache_path = cache_dir.join(format!("{:016x}.png", icon_cache_key(lnk_path)));
    if cache_path
        .metadata()
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
    {
        return IconSource::FilePath(cache_path);
    }

    let Some(png_bytes) = render_lnk_icon_png(lnk_path) else {
        return IconSource::None;
    };

    if fs::create_dir_all(cache_dir).is_err() {
        return IconSource::None;
    }
    let tmp_path = cache_path.with_extension("png.tmp");
    if fs::write(&tmp_path, &png_bytes).is_ok() && fs::rename(&tmp_path, &cache_path).is_ok() {
        IconSource::FilePath(cache_path)
    } else {
        let _ = fs::remove_file(&tmp_path);
        IconSource::None
    }
}

fn icon_cache_key(lnk_path: &Path) -> u64 {
    // 组合快捷方式路径、修改时间与目标尺寸生成稳定的 64 位 FNV-1a 缓存键；
    // 快捷方式更新或图标规格升级时缓存自动失效。
    let mtime_secs = lnk_path
        .metadata()
        .and_then(|m| m.modified())
        .and_then(|t| {
            t.duration_since(UNIX_EPOCH)
                .map_err(|_| std::io::Error::other("before epoch"))
        })
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in lnk_path.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    for byte in mtime_secs.to_le_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    for byte in ICON_SIZE_PX.to_le_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// 判断快捷方式记录的图标路径是否应交由 `SHDefExtractIconW` 解析：
/// - 显式存在的本地文件直接放行；
/// - 无目录部分的裸文件名（如 `shell32.dll`、`imageres.dll`）也直接放行，由 Windows
///   按系统目录搜索顺序定位；
/// - 带目录但目标不存在的陈旧路径则跳过，回退到目标程序或 `.lnk` 自身图标。
fn should_try_icon_location(path: &Path) -> bool {
    if path.is_file() {
        return true;
    }
    path.parent()
        .is_none_or(|parent| parent.as_os_str().is_empty())
        && path.file_name().is_some()
}

fn render_lnk_icon_png(lnk_path: &Path) -> Option<Vec<u8>> {
    unsafe {
        let (target, icon_location) = resolve_lnk(lnk_path);

        // 优先使用快捷方式本身记录的图标位置（含系统裸 DLL + 索引/资源 ID），
        // 其次从目标程序资源直接提取 64px 图标或走 Shell 高清图像列表，
        // 最后退回 .lnk 自身图标（可能带快捷方式箭头角标）。
        let hicon = icon_location
            .filter(|(file, _)| should_try_icon_location(file))
            .and_then(|(file, index)| extract_icon_resource(&file, index))
            .or_else(|| {
                target.filter(|path| path.is_file()).and_then(|path| {
                    extract_icon_resource(&path, 0).or_else(|| shell_icon(&path))
                })
            })
            .or_else(|| shell_icon(lnk_path))?;

        let extracted = hicon_to_rgba(hicon);
        DestroyIcon(hicon);

        let (width, height, rgba) = extracted?;
        encode_png_rgba(width, height, &rgba)
    }
}

/// 通过 `IShellLinkW` 解析快捷方式的真实目标与自定义图标位置，
/// 用于绕开直接对 `.lnk` 取图标时附带的快捷方式箭头角标。
/// 调用线程需已通过 [`ComGuard`] 初始化 COM STA。
unsafe fn resolve_lnk(lnk_path: &Path) -> (Option<PathBuf>, Option<(PathBuf, i32)>) {
    let mut target = None;
    let mut icon_location = None;

    let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) else {
        return (target, icon_location);
    };
    let Ok(persist) = link.cast::<IPersistFile>() else {
        return (target, icon_location);
    };
    let wide = encode_wide_null(lnk_path);
    if persist.Load(PCWSTR(wide.as_ptr()), STGM_READ).is_err() {
        return (target, icon_location);
    }

    let mut path_buf = [0u16; 1024];
    if link
        .GetPath(&mut path_buf, std::ptr::null_mut(), 0)
        .is_ok()
    {
        let expanded = expand_env(&utf16_buffer_to_string(&path_buf));
        if !expanded.is_empty() {
            target = Some(PathBuf::from(expanded));
        }
    }

    let mut icon_buf = [0u16; 1024];
    let mut icon_index = 0i32;
    if link.GetIconLocation(&mut icon_buf, &mut icon_index).is_ok() {
        let expanded = expand_env(&utf16_buffer_to_string(&icon_buf));
        if !expanded.is_empty() {
            icon_location = Some((PathBuf::from(expanded), icon_index));
        }
    }

    (target, icon_location)
}

fn encode_wide_null(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn utf16_buffer_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// 展开 `%SystemRoot%` 这类环境变量，未定义或失败时原样返回。
fn expand_env(value: &str) -> String {
    if !value.contains('%') {
        return value.to_owned();
    }
    let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let needed = ExpandEnvironmentStringsW(wide.as_ptr(), std::ptr::null_mut(), 0);
        if needed == 0 {
            return value.to_owned();
        }
        let mut buf = vec![0u16; needed as usize];
        let written = ExpandEnvironmentStringsW(wide.as_ptr(), buf.as_mut_ptr(), needed);
        if written == 0 {
            return value.to_owned();
        }
        let len = (written as usize).saturating_sub(1).min(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }
}

/// 走 shell 关联取图标（对目标 exe 或普通文件返回无角标的原始图标）：
/// 优先经 `SHGetFileInfoW(SHGFI_SYSICONINDEX)` + `SHGetImageList(SHIL_EXTRALARGE)` 获取高清图标，
/// 失败时回退 `SHGetFileInfoW(SHGFI_ICON | SHGFI_LARGEICON)`。
unsafe fn shell_icon(path: &Path) -> Option<HICON> {
    let wide = encode_wide_null(path);

    let mut sys_info: SHFILEINFOW = std::mem::zeroed();
    if SHGetFileInfoW(
        wide.as_ptr(),
        0,
        &mut sys_info,
        std::mem::size_of::<SHFILEINFOW>() as u32,
        SHGFI_SYSICONINDEX,
    ) != 0
    {
        if let Ok(image_list) = SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32) {
            if let Ok(hicon) = image_list.GetIcon(sys_info.iIcon, ILD_TRANSPARENT.0) {
                if !hicon.is_invalid() {
                    return Some(hicon.0);
                }
            }
        }
    }

    let mut info: SHFILEINFOW = std::mem::zeroed();
    let ok = SHGetFileInfoW(
        wide.as_ptr(),
        0,
        &mut info,
        std::mem::size_of::<SHFILEINFOW>() as u32,
        SHGFI_ICON | SHGFI_LARGEICON,
    );
    (ok != 0 && !info.hIcon.is_null()).then_some(info.hIcon)
}

/// 按快捷方式记录的图标位置（文件 + 索引，负索引表示资源 ID）直接从资源中提取 64px 图标。
/// 仅当 `SHDefExtractIconW` 返回 `S_OK (0)` 时采纳，避免把 `S_FALSE (1)` 误判为成功。
unsafe fn extract_icon_resource(file: &Path, index: i32) -> Option<HICON> {
    let wide = encode_wide_null(file);
    let mut large: HICON = std::ptr::null_mut();
    let hr = SHDefExtractIconW(
        wide.as_ptr(),
        index,
        0,
        &mut large,
        std::ptr::null_mut(),
        ICON_SIZE_PX | (ICON_SIZE_PX << 16),
    );
    if hr == 0 && !large.is_null() {
        Some(large)
    } else {
        if !large.is_null() {
            DestroyIcon(large);
        }
        None
    }
}

/// 将 HICON 转为 RGBA 像素。32 位图标直接取颜色位图的 alpha 通道；
/// 若颜色位图不含 alpha（旧式 24 位图标），回退用掩码位图判定透明度。
unsafe fn hicon_to_rgba(hicon: HICON) -> Option<(u32, u32, Vec<u8>)> {
    let mut info: ICONINFO = std::mem::zeroed();
    if GetIconInfo(hicon, &mut info) == 0 {
        return None;
    }

    let result = if info.hbmColor.is_null() {
        None
    } else {
        convert_icon_bitmaps(info.hbmColor, info.hbmMask)
    };

    if !info.hbmMask.is_null() {
        DeleteObject(info.hbmMask);
    }
    if !info.hbmColor.is_null() {
        DeleteObject(info.hbmColor);
    }
    result
}

unsafe fn convert_icon_bitmaps(
    hbm_color: HBITMAP,
    hbm_mask: HBITMAP,
) -> Option<(u32, u32, Vec<u8>)> {
    let (width, height, mut bgra) = bitmap_to_bgra(hbm_color)?;
    let has_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);

    if !has_alpha {
        // 旧式图标没有 alpha 通道：用掩码位图（白色=透明）补全透明度
        let mask = if hbm_mask.is_null() {
            None
        } else {
            bitmap_to_bgra(hbm_mask).filter(|(w, h, _)| *w == width && *h == height)
        };
        match mask {
            Some((_, _, mask)) => {
                for (px, mask_px) in bgra.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
                    px[3] = if mask_px[0] == 0 { 255 } else { 0 };
                }
            }
            None => {
                for px in bgra.chunks_exact_mut(4) {
                    px[3] = 255;
                }
            }
        }
    }

    // BGRA -> RGBA
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }

    Some((width, height, bgra))
}

/// 用 `GetDIBits` 读取 HBITMAP 为顶行优先的 32bpp BGRA 缓冲区。
unsafe fn bitmap_to_bgra(hbm: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    let mut bmp: BITMAP = std::mem::zeroed();
    if GetObjectW(
        hbm,
        std::mem::size_of::<BITMAP>() as i32,
        &mut bmp as *mut _ as *mut c_void,
    ) == 0
    {
        return None;
    }
    let width = bmp.bmWidth;
    let height = bmp.bmHeight;
    if width <= 0 || height <= 0 {
        return None;
    }

    let hdc: HDC = GetDC(std::ptr::null_mut());
    if hdc.is_null() {
        return None;
    }

    let mut info: BITMAPINFO = std::mem::zeroed();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biHeight = -height; // 负高度 = 顶行优先，避免上下翻转
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;

    let mut buf = vec![0u8; (width as usize) * (height as usize) * 4];
    let lines = GetDIBits(
        hdc,
        hbm,
        0,
        height as u32,
        buf.as_mut_ptr() as *mut c_void,
        &mut info,
        DIB_RGB_COLORS,
    );
    ReleaseDC(std::ptr::null_mut(), hdc);

    if lines == 0 {
        return None;
    }
    Some((width as u32, height as u32, buf))
}

fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgba).ok()?;
    writer.finish().ok()?;
    Some(out)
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
