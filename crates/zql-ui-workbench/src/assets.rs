//! 跨端 100% 离线按需裁剪的 GPUI 矢量图标资产源（替换 `gpui_kit::assets::AllAssets` 全量 1,830 个 Lucide 图标）。
//!
//! 组合策略：
//! - 桌面端（`cfg(not(target_family = "wasm"))`）：复用 `gpui_kit::assets::Assets`（107 个默认组件图标，
//!   零重复嵌入）+ `ZqlExtraIcons`（45 个按需 Lucide 图标）+ 12 个 ZQL 自有静态品牌/方言 SVG；
//! - WebAssembly 端（`cfg(target_family = "wasm")`）：`gpui_kit::assets::Assets` 在 WASM 下会触发远程
//!   CDN 拉取，故改用 `ZqlDefaultWebIcons`（静态内嵌与默认集 1:1 对应的 107 个图标）+ `ZqlExtraIcons`
//!   + 12 个 ZQL SVG，实现 **100% 离线零 HTTP SVG 渲染**；
//! - 附带全仓源码守卫单元测试，同时校验桌面端与 Web 端两套离线资产源覆盖全仓所有 `IconName::*` 引用。

use gpui_kit::{AssetSource, Result, SharedString, assets::icon_assets};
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
        LogOut,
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
        Users,
        X,
        Zap,
    ]
);

// WASM 端离线内嵌的 107 个 `gpui-kit` 默认组件图标（与 `gpui-kit-assets/default-icons.txt` 1:1 对齐），
// 彻底避免 `gpui_kit::assets::Assets` 在 `wasm32` 下触发远程 CDN 拉取。
// 在原生 `cfg(test)` 下同步编译以便单元测试同时验证桌面与 Web 两套离线资产源。
#[cfg(any(target_family = "wasm", test))]
icon_assets!(
    ZqlDefaultWebIcons,
    [
        ALargeSmall,
        ArrowDown,
        ArrowLeft,
        ArrowRight,
        ArrowUp,
        Asterisk,
        Ban,
        Battery,
        BatteryCharging,
        BatteryFull,
        BatteryLow,
        BatteryMedium,
        BatteryWarning,
        Bell,
        BookOpen,
        Bot,
        Building2,
        Calendar,
        CaseSensitive,
        ChartPie,
        Check,
        ChevronDown,
        ChevronLeft,
        ChevronRight,
        ChevronUp,
        ChevronsUpDown,
        CircleAlert,
        CircleCheck,
        CircleUser,
        CircleX,
        Close,
        Copy,
        Cpu,
        Dash,
        Delete,
        Ellipsis,
        EllipsisVertical,
        ExternalLink,
        Eye,
        EyeOff,
        File,
        FileText,
        Folder,
        FolderClosed,
        FolderOpen,
        Frame,
        GalleryVerticalEnd,
        Github,
        Globe,
        HardDrive,
        Heart,
        HeartOff,
        Inbox,
        Info,
        Inspector,
        LayoutDashboard,
        Loader,
        LoaderCircle,
        Map,
        Maximize,
        MemoryStick,
        Menu,
        Mic,
        Minimize,
        Minus,
        Moon,
        Network,
        Palette,
        PanelBottom,
        PanelBottomOpen,
        PanelLeft,
        PanelLeftClose,
        PanelLeftOpen,
        PanelRight,
        PanelRightClose,
        PanelRightOpen,
        Pause,
        Play,
        Plus,
        Redo,
        Redo2,
        RefreshCw,
        Replace,
        ResizeCorner,
        RotateCw,
        Search,
        Settings,
        Settings2,
        SortAscending,
        SortDescending,
        Square,
        SquareTerminal,
        Star,
        StarFill,
        StarOff,
        Sun,
        ThumbsDown,
        ThumbsUp,
        TriangleAlert,
        Undo,
        Undo2,
        User,
        WholeWord,
        WindowClose,
        WindowMaximize,
        WindowMinimize,
        WindowRestore,
    ]
);

/// ZQL 跨端组合离线矢量资产源：
/// - ZQL 自有 12 个静态产品/品牌 SVG（11 数据库方言图标 + 品牌徽章，零拷贝借用）
/// - `ZqlExtraIcons`（45 个按需 Lucide 图标）
/// - 默认 107 个组件图标（桌面端复用 `gpui_kit::assets::Assets`，WASM 端复用静态内嵌 `ZqlDefaultWebIcons`）
#[derive(Clone, Copy, Debug, Default)]
pub struct ZqlAssets;

impl ZqlAssets {
    fn load_common(path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.is_empty() {
            return Ok(None);
        }
        if path == zql_ui_shell::ZQL_BRAND_GLYPH_SVG_PATH {
            return Ok(Some(Cow::Borrowed(zql_ui_shell::ZQL_BRAND_GLYPH_SVG)));
        }
        if let Some(bytes) = zql_ui_shell::load_db_type_svg(path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        ZqlExtraIcons.load(path)
    }

    #[cfg(test)]
    pub(crate) fn load_web_offline(path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = Self::load_common(path)? {
            return Ok(Some(bytes));
        }
        ZqlDefaultWebIcons.load(path)
    }
}

impl AssetSource for ZqlAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = Self::load_common(path)? {
            return Ok(Some(bytes));
        }
        #[cfg(not(target_family = "wasm"))]
        {
            gpui_kit::assets::Assets.load(path)
        }
        #[cfg(target_family = "wasm")]
        {
            ZqlDefaultWebIcons.load(path)
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut merged: BTreeSet<SharedString> = BTreeSet::new();
        #[cfg(not(target_family = "wasm"))]
        for item in gpui_kit::assets::Assets.list(path)? {
            merged.insert(item);
        }
        #[cfg(target_family = "wasm")]
        for item in ZqlDefaultWebIcons.list(path)? {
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

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use gpui_kit::assets::{Assets, IconName};
    use std::collections::{BTreeSet, HashMap};
    use std::fs;
    use std::path::{Path, PathBuf};

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("zql-ui-workbench must reside at <workspace>/crates/zql-ui-workbench")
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
    fn all_workspace_icon_name_references_are_loadable_from_desktop_and_web_offline_assets() {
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

        let mut missing_desktop = Vec::new();
        let mut missing_web = Vec::new();
        for variant in &used_variants {
            let Some(&icon) = all_by_name.get(variant) else {
                missing_desktop.push(format!("{variant} (unknown IconName variant)"));
                continue;
            };
            let path = icon.path();
            match ZqlAssets.load(path.as_ref()) {
                Ok(Some(bytes)) if !bytes.is_empty() && bytes.windows(4).any(|w| w == b"<svg") => {}
                Ok(Some(_)) => {
                    missing_desktop.push(format!("{variant} ({path}): non-svg or empty bytes"))
                }
                Ok(None) => missing_desktop.push(format!("{variant} ({path}): Ok(None)")),
                Err(err) => missing_desktop.push(format!("{variant} ({path}): Err({err})")),
            }
            match ZqlAssets::load_web_offline(path.as_ref()) {
                Ok(Some(bytes)) if !bytes.is_empty() && bytes.windows(4).any(|w| w == b"<svg") => {}
                Ok(Some(_)) => {
                    missing_web.push(format!("{variant} ({path}): non-svg or empty bytes"))
                }
                Ok(None) => missing_web.push(format!("{variant} ({path}): Ok(None)")),
                Err(err) => missing_web.push(format!("{variant} ({path}): Err({err})")),
            }
        }
        assert!(
            missing_desktop.is_empty(),
            "IconName variants referenced in crates/*/src missing from desktop ZqlAssets:\n{}",
            missing_desktop.join("\n")
        );
        assert!(
            missing_web.is_empty(),
            "IconName variants referenced in crates/*/src missing from WASM offline ZqlAssets:\n{}",
            missing_web.join("\n")
        );
    }

    #[test]
    fn zql_extra_icons_and_web_defaults_match_gpui_kit_default_assets_with_zero_duplication() {
        let extra = ZqlExtraIcons.list("icons/").expect("list extra icons");
        assert_eq!(extra.len(), 45);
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

        let native_defaults: BTreeSet<String> = Assets
            .list("icons/")
            .expect("list native default icons")
            .into_iter()
            .map(|s| s.to_string())
            .collect();
        let web_defaults: BTreeSet<String> = ZqlDefaultWebIcons
            .list("icons/")
            .expect("list web default icons")
            .into_iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            web_defaults, native_defaults,
            "ZqlDefaultWebIcons must mirror gpui_kit::assets::Assets 1:1 (107 default icons)"
        );
    }

    #[test]
    fn all_12_zql_static_brand_and_db_svgs_load_from_zql_assets_zero_copy() {
        for load_fn in [
            |p: &str| ZqlAssets.load(p),
            |p: &str| ZqlAssets::load_web_offline(p),
        ] {
            let brand = load_fn(zql_ui_shell::ZQL_BRAND_GLYPH_SVG_PATH)
                .expect("load brand glyph")
                .expect("brand glyph present");
            assert!(matches!(brand, Cow::Borrowed(_)));
            assert!(brand.windows(4).any(|w| w == b"<svg"));

            for &db in zql_core::DbType::ALL {
                let path = zql_ui_shell::db_type_icon_path(db);
                let bytes = load_fn(path)
                    .expect("load db icon")
                    .unwrap_or_else(|| panic!("missing db svg asset for {db:?} at {path}"));
                assert!(matches!(bytes, Cow::Borrowed(_)));
                assert!(bytes.windows(4).any(|w| w == b"<svg"));
            }
        }
    }
}
