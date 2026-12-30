//! 按需裁剪的 GPUI 矢量图标资产源（替换 `gpui_kit::assets::AllAssets` 全量 1,830 个 Lucide 图标）。
//!
//! 组合策略：
//! - 复用 `gpui_kit::assets::Assets`（107 个 GPUI Component 默认图标，零重复嵌入）；
//! - 通过 `gpui_kit::assets::icon_assets!` 仅静态内嵌 ZQL 额外实际引用的 43 个 Lucide 图标；
//! - 附带全仓源码守卫单元测试，自动扫描 `crates/*/src/**/*.rs` 中全部 `IconName::*` 使用，
//!   杜绝任何未注册图标在运行时静默空白，并保证与默认资产集零重叠。

use gpui_kit::{
    AssetSource, Result, SharedString,
    assets::{Assets, icon_assets},
};
use std::borrow::Cow;
use std::collections::BTreeSet;

icon_assets!(
    ZqlExtraIcons,
    [
        Activity,
        Braces,
        ChevronsDownUp,
        CircleSlash,
        ClipboardPaste,
        Clock,
        Code,
        Database,
        Download,
        FileCode,
        FilePlus,
        FolderPlus,
        GitCompare,
        Hash,
        Key,
        Keyboard,
        Layers,
        Link,
        ListFilter,
        Lock,
        Maximize2,
        Minimize2,
        Package,
        Pencil,
        Pin,
        Plug,
        Save,
        Scissors,
        Server,
        ShieldAlert,
        ShieldCheck,
        SlidersHorizontal,
        Sparkles,
        Table,
        Table2,
        TableProperties,
        Terminal,
        TextAlignStart,
        TextWrap,
        Trash,
        Upload,
        X,
        Zap,
    ]
);

/// ZQL 桌面端组合资产源：
/// - `ZqlExtraIcons`（43 个按需 Lucide 图标）
/// - ZQL 自有 12 个静态产品/品牌 SVG（11 数据库方言图标 + `zql-tray.svg`，供 `svg().path(...)` 零拷贝复用）
/// - `gpui_kit::assets::Assets`（107 个默认组件图标）
#[derive(Clone, Copy, Debug, Default)]
pub struct ZqlAssets;

impl AssetSource for ZqlAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.is_empty() {
            return Ok(None);
        }
        if path == zql_ui_shell::ZQL_BRAND_GLYPH_SVG_PATH {
            return Ok(Some(Cow::Borrowed(zql_ui_shell::ZQL_BRAND_GLYPH_SVG)));
        }
        if let Some(bytes) = zql_ui_shell::load_db_type_svg(path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(bytes) = ZqlExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut merged: BTreeSet<SharedString> = BTreeSet::new();
        for item in Assets.list(path)? {
            merged.insert(item);
        }
        for item in ZqlExtraIcons.list(path)? {
            merged.insert(item);
        }
        if zql_ui_shell::ZQL_BRAND_GLYPH_SVG_PATH.starts_with(path) {
            merged.insert(zql_ui_shell::ZQL_BRAND_GLYPH_SVG_PATH.into());
        }
        for &(svg_path, _) in zql_ui_shell::ALL_DB_TYPE_SVG_ASSETS {
            if svg_path.starts_with(path) {
                merged.insert(svg_path.into());
            }
        }
        Ok(merged.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;
    use std::collections::{BTreeSet, HashMap};
    use std::fs;
    use std::path::{Path, PathBuf};

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("zql-app must reside at <workspace>/crates/zql-app")
            .to_path_buf()
    }

    fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    fn scan_icon_variants_in_src(src: &str, out: &mut BTreeSet<String>) {
        const NEEDLE: &str = "IconName::";
        let bytes = src.as_bytes();
        let mut idx = 0usize;
        while let Some(rel) = src[idx..].find(NEEDLE) {
            let start = idx + rel + NEEDLE.len();
            let mut end = start;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            if end > start {
                let ident = &src[start..end];
                if ident.starts_with(|c: char| c.is_ascii_uppercase()) && ident != "ALL" {
                    out.insert(ident.to_string());
                }
            }
            idx = end;
        }
    }

    #[test]
    fn all_workspace_icon_name_references_are_loadable_from_zql_assets() {
        let root = workspace_root();
        let crates_dir = root.join("crates");
        let mut rs_files = Vec::new();
        for entry in fs::read_dir(&crates_dir).expect("read crates/") {
            let src_dir = entry.expect("crate entry").path().join("src");
            if src_dir.is_dir() {
                collect_rs_files(&src_dir, &mut rs_files);
            }
        }
        assert!(
            !rs_files.is_empty(),
            "workspace crates/*/src must contain Rust source files"
        );

        let mut used_variants = BTreeSet::new();
        for file in &rs_files {
            let content = fs::read_to_string(file).expect("read rust source");
            scan_icon_variants_in_src(&content, &mut used_variants);
        }
        assert!(
            used_variants.len() >= 50,
            "expected workspace to reference dozens of IconName variants, found {}",
            used_variants.len()
        );

        let all_by_name: HashMap<String, IconName> = IconName::ALL
            .iter()
            .copied()
            .map(|icon| (format!("{icon:?}"), icon))
            .collect();

        let mut missing = Vec::new();
        for variant in &used_variants {
            let Some(&icon) = all_by_name.get(variant) else {
                missing.push(format!("{variant} (unknown IconName variant)"));
                continue;
            };
            let path = icon.path();
            match ZqlAssets.load(path.as_ref()) {
                Ok(Some(bytes)) if !bytes.is_empty() && bytes.windows(4).any(|w| w == b"<svg") => {}
                Ok(Some(_)) => missing.push(format!("{variant} ({path}): non-svg or empty bytes")),
                Ok(None) => missing.push(format!("{variant} ({path}): Ok(None)")),
                Err(err) => missing.push(format!("{variant} ({path}): Err({err})")),
            }
        }
        assert!(
            missing.is_empty(),
            "IconName variants referenced in crates/*/src missing from ZqlAssets:\n{}",
            missing.join("\n")
        );
    }

    #[test]
    fn zql_extra_icons_do_not_duplicate_default_assets() {
        let extra = ZqlExtraIcons.list("icons/").expect("list extra icons");
        assert_eq!(extra.len(), 43);
        let mut duplicates = Vec::new();
        for path in &extra {
            if Assets.load(path.as_ref()).is_ok_and(|opt| opt.is_some()) {
                duplicates.push(path.to_string());
            }
        }
        assert!(
            duplicates.is_empty(),
            "ZqlExtraIcons duplicates icons already bundled in gpui_kit::assets::Assets: {duplicates:?}"
        );
    }

    #[test]
    fn all_12_zql_static_brand_and_db_svgs_load_from_zql_assets_zero_copy() {
        let brand = ZqlAssets
            .load(zql_ui_shell::ZQL_BRAND_GLYPH_SVG_PATH)
            .expect("load brand glyph")
            .expect("brand glyph present");
        assert!(matches!(brand, Cow::Borrowed(_)));
        assert!(brand.windows(4).any(|w| w == b"<svg"));

        for &db in zql_core::DbType::ALL {
            let path = zql_ui_shell::db_type_icon_path(db);
            let bytes = ZqlAssets
                .load(path)
                .expect("load db icon")
                .unwrap_or_else(|| panic!("missing db svg asset for {db:?} at {path}"));
            assert!(matches!(bytes, Cow::Borrowed(_)));
            assert!(bytes.windows(4).any(|w| w == b"<svg"));
        }
    }
}
