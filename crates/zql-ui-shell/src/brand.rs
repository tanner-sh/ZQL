//! ZQL 产品品牌图标组件（三层数据库圆柱 + Z 徽章）。
//!
//! 图标资源由 `scripts/generate_icons.py` 统一生成，静态内嵌至二进制，
//! 不依赖任何外部原生库或运行时文件路径。

use crate::theme::ThemeTokens;
use gpui_kit::{
    Div, Hsla, Image, ImageFormat, ImageSource, IntoElement, ParentElement as _, Styled as _, div,
    img, px, svg,
};
use std::sync::{Arc, OnceLock};

/// 满幅 128×128 RGBA 品牌标（用于 30px 顶栏、48px 空态等 GPUI 全彩展示场景）。
pub const ZQL_BRAND_MARK_PNG: &[u8] = include_bytes!("../../../assets/icons/zql-mark-128.png");

/// 32×32 单色数据库 + Z 徽章模板矢量（用于需要主题着色的单色 UI 场景）。
pub const ZQL_BRAND_GLYPH_SVG: &[u8] = include_bytes!("../../../assets/icons/zql-tray.svg");

/// 单色 ZQL 徽标在桌面端 `ZqlAssets` 中的静态资产路径。
pub const ZQL_BRAND_GLYPH_SVG_PATH: &str = "zql/brand/zql-tray.svg";

fn brand_mark_image() -> Arc<Image> {
    static IMAGE: OnceLock<Arc<Image>> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Png,
                ZQL_BRAND_MARK_PNG.to_vec(),
            ))
        })
        .clone()
}

/// 渲染全彩 ZQL 产品图标（`img()`，自动复用静态缓存图像对象）。
pub fn zql_brand_icon(size_px: f32) -> impl IntoElement {
    img(ImageSource::Image(brand_mark_image()))
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
}

/// 渲染单色可着色 ZQL 数据库 + Z 矢量徽标（通过 `svg().path(...)` 复用 `AssetSource` 零每帧拷贝）。
pub fn zql_brand_glyph(size_px: f32, color: Hsla) -> impl IntoElement {
    svg()
        .path(ZQL_BRAND_GLYPH_SVG_PATH)
        .w(px(size_px))
        .h(px(size_px))
        .text_color(color)
        .flex_shrink_0()
}

/// 渲染高锐度纯矢量钴蓝圆角品牌徽章（`primary_button_bg` 底色 + 微高光描边 + `zql_brand_glyph` 矢量图元），
/// 专为 28px–48px 欢迎页等中小尺寸场景设计，避免 128×128 烘焙投影 PNG 缩小后的边缘发灰。
pub fn zql_brand_emblem(size_px: f32, tokens: &ThemeTokens) -> Div {
    let radius = (size_px * 0.24).clamp(6.0, 14.0);
    let glyph_size = (size_px * 0.64).round().max(14.0);
    let fg = ThemeTokens::color(tokens.primary_foreground());
    let border = ThemeTokens::color_alpha(tokens.primary_foreground(), 0.20);
    div()
        .size(px(size_px))
        .flex_shrink_0()
        .rounded(px(radius))
        .bg(ThemeTokens::color(tokens.primary_button_bg()))
        .border_1()
        .border_color(border)
        .shadow(tokens.thumb_shadow())
        .flex()
        .items_center()
        .justify_center()
        .child(zql_brand_glyph(glyph_size, fg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_brand_assets_are_valid_png_and_svg() {
        // 验证 PNG 魔数与 128x128 IHDR 尺寸
        assert!(ZQL_BRAND_MARK_PNG.len() > 24);
        assert_eq!(&ZQL_BRAND_MARK_PNG[..8], b"\x89PNG\r\n\x1a\n");
        let w = u32::from_be_bytes(ZQL_BRAND_MARK_PNG[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(ZQL_BRAND_MARK_PNG[20..24].try_into().unwrap());
        assert_eq!((w, h), (128, 128));

        // 验证单色矢量 SVG 基本结构
        let svg_text = std::str::from_utf8(ZQL_BRAND_GLYPH_SVG).expect("valid utf-8 svg");
        assert!(svg_text.contains("<svg"));
        assert!(svg_text.contains("viewBox=\"0 0 32 32\""));
        assert!(svg_text.contains("<path"));
    }
}
