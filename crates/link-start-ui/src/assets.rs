use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

/// 内嵌于二进制的 Link Start 品牌图标资源路径（用于搜索栏默认态与设置页「关于」卡片）。
pub(crate) const APP_LOGO_ASSET: &str = "brand/link-start-logo.png";

const APP_LOGO_BYTES: &[u8] = include_bytes!("../../../assets/icon-256.png");

/// 组合资源源：优先提供内嵌的 Link Start 品牌 Logo，其余组件图标完全委托给 `gpui-kit` 内置资源集。
pub(crate) struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == APP_LOGO_ASSET {
            return Ok(Some(Cow::Borrowed(APP_LOGO_BYTES)));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = gpui_kit::assets::Assets.list(path)?;
        if path.is_empty() || path == "brand" {
            items.push(SharedString::from(APP_LOGO_ASSET));
        }
        Ok(items)
    }
}
