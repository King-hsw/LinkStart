use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon_src = manifest_dir.join("../../assets/icon.ico");
    println!("cargo:rerun-if-changed={}", icon_src.display());

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let icon_dst = out_dir.join("icon.ico");
    fs::copy(&icon_src, &icon_dst).unwrap_or_else(|err| {
        panic!(
            "复制 Windows 图标资源失败 ({} -> {}): {err}",
            icon_src.display(),
            icon_dst.display()
        )
    });

    let major: u16 = env::var("CARGO_PKG_VERSION_MAJOR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let minor: u16 = env::var("CARGO_PKG_VERSION_MINOR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let patch: u16 = env::var("CARGO_PKG_VERSION_PATCH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());

    // 仅写入 ICON（资源 ID = 1）与 VERSIONINFO；不重复声明 RT_MANIFEST，
    // 以便与 gpui 内置的 gpui.manifest.xml（Common Controls v6 + PerMonitorV2 DPI）由链接器无冲突合并。
    let rc_content = format!(
        concat!(
            "#pragma code_page(65001)\n",
            "1 ICON \"icon.ico\"\n",
            "1 VERSIONINFO\n",
            "FILEVERSION {major},{minor},{patch},0\n",
            "PRODUCTVERSION {major},{minor},{patch},0\n",
            "FILEOS 0x40004\n",
            "FILETYPE 0x1\n",
            "BEGIN\n",
            "    BLOCK \"StringFileInfo\"\n",
            "    BEGIN\n",
            "        BLOCK \"040904B0\"\n",
            "        BEGIN\n",
            "            VALUE \"CompanyName\", \"Link Start\"\n",
            "            VALUE \"FileDescription\", \"Link Start - Cross-Platform Launcher\"\n",
            "            VALUE \"FileVersion\", \"{pkg_version}\"\n",
            "            VALUE \"InternalName\", \"link-start\"\n",
            "            VALUE \"OriginalFilename\", \"link-start.exe\"\n",
            "            VALUE \"ProductName\", \"Link Start\"\n",
            "            VALUE \"ProductVersion\", \"{pkg_version}\"\n",
            "        END\n",
            "    END\n",
            "    BLOCK \"VarFileInfo\"\n",
            "    BEGIN\n",
            "        VALUE \"Translation\", 0x0409, 0x04B0\n",
            "    END\n",
            "END\n"
        ),
        major = major,
        minor = minor,
        patch = patch,
        pkg_version = pkg_version,
    );

    let rc_path = out_dir.join("link-start.rc");
    fs::write(&rc_path, rc_content)
        .unwrap_or_else(|err| panic!("生成 Windows 资源脚本失败 ({}): {err}", rc_path.display()));

    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_required()
        .expect("编译并嵌入 Windows 图标与版本信息资源失败");
}
