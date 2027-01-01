use anyhow::Result;
use gpui::{AssetSource, Hsla, Img, SharedString, Svg, img, prelude::*, px, svg};
use std::borrow::Cow;

/// 应用内嵌原版 ZeroView 品牌图标（128×128 PNG，用于标题栏、空状态与关于弹窗）。
pub const BRAND_LOGO_ASSET_PATH: &str = "icons/zeroview.png";
const BRAND_LOGO_PNG_BYTES: &[u8] = include_bytes!("../../../assets/icons/png/128x128.png");

/// Embedded monochrome line-art icon bundle resolved at compile time so
/// portable builds and installers never depend on external asset files.
pub struct ZeroViewAssets;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UiIcon {
    BrandMark,
    Menu,
    SidebarOpen,
    SidebarClose,
    SourceCode,
    WindowMin,
    WindowMax,
    WindowRestore,
    Close,
    Plus,
    Minus,
    ChevronRight,
    ChevronDown,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    Check,
    Folder,
    FolderOpen,
    FolderPlus,
    FileText,
    FileOpen,
    FilePlus,
    Edit,
    Trash,
    Refresh,
    Info,
    Tip,
    Important,
    Warning,
    Caution,
    Cloud,
    Outline,
    Focus,
    Typewriter,
    Search,
    Palette,
    Save,
    Export,
    Settings,
    Copy,
    PopOut,
    Reset,
    ZoomIn,
    ZoomOut,
}

impl UiIcon {
    pub const ALL: &'static [Self] = &[
        Self::BrandMark,
        Self::Menu,
        Self::SidebarOpen,
        Self::SidebarClose,
        Self::SourceCode,
        Self::WindowMin,
        Self::WindowMax,
        Self::WindowRestore,
        Self::Close,
        Self::Plus,
        Self::Minus,
        Self::ChevronRight,
        Self::ChevronDown,
        Self::ArrowUp,
        Self::ArrowDown,
        Self::ArrowLeft,
        Self::Check,
        Self::Folder,
        Self::FolderOpen,
        Self::FolderPlus,
        Self::FileText,
        Self::FileOpen,
        Self::FilePlus,
        Self::Edit,
        Self::Trash,
        Self::Refresh,
        Self::Info,
        Self::Tip,
        Self::Important,
        Self::Warning,
        Self::Caution,
        Self::Cloud,
        Self::Outline,
        Self::Focus,
        Self::Typewriter,
        Self::Search,
        Self::Palette,
        Self::Save,
        Self::Export,
        Self::Settings,
        Self::Copy,
        Self::PopOut,
        Self::Reset,
        Self::ZoomIn,
        Self::ZoomOut,
    ];

    pub const fn asset_path(self) -> &'static str {
        match self {
            Self::BrandMark => "icons/ui/brand-mark.svg",
            Self::Menu => "icons/ui/menu.svg",
            Self::SidebarOpen => "icons/ui/sidebar-open.svg",
            Self::SidebarClose => "icons/ui/sidebar-close.svg",
            Self::SourceCode => "icons/ui/source-code.svg",
            Self::WindowMin => "icons/ui/window-min.svg",
            Self::WindowMax => "icons/ui/window-max.svg",
            Self::WindowRestore => "icons/ui/window-restore.svg",
            Self::Close => "icons/ui/close.svg",
            Self::Plus => "icons/ui/plus.svg",
            Self::Minus => "icons/ui/minus.svg",
            Self::ChevronRight => "icons/ui/chevron-right.svg",
            Self::ChevronDown => "icons/ui/chevron-down.svg",
            Self::ArrowUp => "icons/ui/arrow-up.svg",
            Self::ArrowDown => "icons/ui/arrow-down.svg",
            Self::ArrowLeft => "icons/ui/arrow-left.svg",
            Self::Check => "icons/ui/check.svg",
            Self::Folder => "icons/ui/folder.svg",
            Self::FolderOpen => "icons/ui/folder-open.svg",
            Self::FolderPlus => "icons/ui/folder-plus.svg",
            Self::FileText => "icons/ui/file-text.svg",
            Self::FileOpen => "icons/ui/file-open.svg",
            Self::FilePlus => "icons/ui/file-plus.svg",
            Self::Edit => "icons/ui/edit.svg",
            Self::Trash => "icons/ui/trash.svg",
            Self::Refresh => "icons/ui/refresh.svg",
            Self::Info => "icons/ui/info.svg",
            Self::Tip => "icons/ui/tip.svg",
            Self::Important => "icons/ui/important.svg",
            Self::Warning => "icons/ui/warning.svg",
            Self::Caution => "icons/ui/caution.svg",
            Self::Cloud => "icons/ui/cloud.svg",
            Self::Outline => "icons/ui/outline.svg",
            Self::Focus => "icons/ui/focus.svg",
            Self::Typewriter => "icons/ui/typewriter.svg",
            Self::Search => "icons/ui/search.svg",
            Self::Palette => "icons/ui/palette.svg",
            Self::Save => "icons/ui/save.svg",
            Self::Export => "icons/ui/export.svg",
            Self::Settings => "icons/ui/settings.svg",
            Self::Copy => "icons/ui/copy.svg",
            Self::PopOut => "icons/ui/pop-out.svg",
            Self::Reset => "icons/ui/reset.svg",
            Self::ZoomIn => "icons/ui/zoom-in.svg",
            Self::ZoomOut => "icons/ui/zoom-out.svg",
        }
    }

    const fn svg_bytes(self) -> &'static [u8] {
        match self {
            Self::BrandMark => include_bytes!("../../../assets/icons/ui/brand-mark.svg"),
            Self::Menu => include_bytes!("../../../assets/icons/ui/menu.svg"),
            Self::SidebarOpen => include_bytes!("../../../assets/icons/ui/sidebar-open.svg"),
            Self::SidebarClose => include_bytes!("../../../assets/icons/ui/sidebar-close.svg"),
            Self::SourceCode => include_bytes!("../../../assets/icons/ui/source-code.svg"),
            Self::WindowMin => include_bytes!("../../../assets/icons/ui/window-min.svg"),
            Self::WindowMax => include_bytes!("../../../assets/icons/ui/window-max.svg"),
            Self::WindowRestore => include_bytes!("../../../assets/icons/ui/window-restore.svg"),
            Self::Close => include_bytes!("../../../assets/icons/ui/close.svg"),
            Self::Plus => include_bytes!("../../../assets/icons/ui/plus.svg"),
            Self::Minus => include_bytes!("../../../assets/icons/ui/minus.svg"),
            Self::ChevronRight => include_bytes!("../../../assets/icons/ui/chevron-right.svg"),
            Self::ChevronDown => include_bytes!("../../../assets/icons/ui/chevron-down.svg"),
            Self::ArrowUp => include_bytes!("../../../assets/icons/ui/arrow-up.svg"),
            Self::ArrowDown => include_bytes!("../../../assets/icons/ui/arrow-down.svg"),
            Self::ArrowLeft => include_bytes!("../../../assets/icons/ui/arrow-left.svg"),
            Self::Check => include_bytes!("../../../assets/icons/ui/check.svg"),
            Self::Folder => include_bytes!("../../../assets/icons/ui/folder.svg"),
            Self::FolderOpen => include_bytes!("../../../assets/icons/ui/folder-open.svg"),
            Self::FolderPlus => include_bytes!("../../../assets/icons/ui/folder-plus.svg"),
            Self::FileText => include_bytes!("../../../assets/icons/ui/file-text.svg"),
            Self::FileOpen => include_bytes!("../../../assets/icons/ui/file-open.svg"),
            Self::FilePlus => include_bytes!("../../../assets/icons/ui/file-plus.svg"),
            Self::Edit => include_bytes!("../../../assets/icons/ui/edit.svg"),
            Self::Trash => include_bytes!("../../../assets/icons/ui/trash.svg"),
            Self::Refresh => include_bytes!("../../../assets/icons/ui/refresh.svg"),
            Self::Info => include_bytes!("../../../assets/icons/ui/info.svg"),
            Self::Tip => include_bytes!("../../../assets/icons/ui/tip.svg"),
            Self::Important => include_bytes!("../../../assets/icons/ui/important.svg"),
            Self::Warning => include_bytes!("../../../assets/icons/ui/warning.svg"),
            Self::Caution => include_bytes!("../../../assets/icons/ui/caution.svg"),
            Self::Cloud => include_bytes!("../../../assets/icons/ui/cloud.svg"),
            Self::Outline => include_bytes!("../../../assets/icons/ui/outline.svg"),
            Self::Focus => include_bytes!("../../../assets/icons/ui/focus.svg"),
            Self::Typewriter => include_bytes!("../../../assets/icons/ui/typewriter.svg"),
            Self::Search => include_bytes!("../../../assets/icons/ui/search.svg"),
            Self::Palette => include_bytes!("../../../assets/icons/ui/palette.svg"),
            Self::Save => include_bytes!("../../../assets/icons/ui/save.svg"),
            Self::Export => include_bytes!("../../../assets/icons/ui/export.svg"),
            Self::Settings => include_bytes!("../../../assets/icons/ui/settings.svg"),
            Self::Copy => include_bytes!("../../../assets/icons/ui/copy.svg"),
            Self::PopOut => include_bytes!("../../../assets/icons/ui/pop-out.svg"),
            Self::Reset => include_bytes!("../../../assets/icons/ui/reset.svg"),
            Self::ZoomIn => include_bytes!("../../../assets/icons/ui/zoom-in.svg"),
            Self::ZoomOut => include_bytes!("../../../assets/icons/ui/zoom-out.svg"),
        }
    }
}

impl AssetSource for ZeroViewAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let normalized = path.trim_start_matches('/');
        if normalized == BRAND_LOGO_ASSET_PATH {
            return Ok(Some(Cow::Borrowed(BRAND_LOGO_PNG_BYTES)));
        }
        for icon in UiIcon::ALL {
            if icon.asset_path() == normalized {
                return Ok(Some(Cow::Borrowed(icon.svg_bytes())));
            }
        }
        Ok(None)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let prefix = path.trim_matches('/');
        Ok(UiIcon::ALL
            .iter()
            .map(|i| i.asset_path())
            .filter(|p| prefix.is_empty() || p.starts_with(prefix))
            .map(SharedString::from)
            .collect())
    }
}

/// Renders a unified monochrome line-art icon from the ZeroView SVG set.
pub fn ui_icon(icon: UiIcon, size_px: f32, color: Hsla) -> Svg {
    svg()
        .path(icon.asset_path())
        // 统一在这里做平台缩放，各调用点仍按设计尺寸书写。
        .size(crate::ui_scale::icon(size_px))
        .flex_shrink_0()
        .text_color(color)
}

/// Renders the original full-color ZeroView brand mark embedded inside the binary.
pub fn brand_logo(size_px: f32) -> Img {
    img(BRAND_LOGO_ASSET_PATH)
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
}

/// Renders the sidebar state toggle icon in the unified line-art style.
pub fn sidebar_toggle_icon(open: bool, fg: Hsla) -> Svg {
    let icon = if open {
        UiIcon::SidebarClose
    } else {
        UiIcon::SidebarOpen
    };
    ui_icon(icon, 14.0, fg)
}

#[cfg(test)]
mod tests {
    use super::{UiIcon, ZeroViewAssets};
    use gpui::AssetSource;
    use std::collections::HashSet;

    #[test]
    fn all_ui_icons_are_embedded_with_uniform_monoline_style() {
        let assets = ZeroViewAssets;
        let mut seen_paths = HashSet::new();
        for &icon in UiIcon::ALL {
            let path = icon.asset_path();
            assert!(seen_paths.insert(path), "duplicate icon path: {path}");
            let bytes = assets
                .load(path)
                .expect("asset load should succeed")
                .expect("icon asset missing");
            let text = std::str::from_utf8(&bytes).expect("icon SVG must be UTF-8");
            assert!(
                text.contains(r#"viewBox="0 0 24 24""#),
                "{path} must use unified 24x24 viewBox"
            );
            assert!(
                text.contains(r#"fill="none""#) && text.contains(r##"stroke="#000000""##),
                "{path} must use monochrome stroke-only style"
            );
            assert!(
                text.contains(r#"stroke-linecap="round""#)
                    && text.contains(r#"stroke-linejoin="round""#),
                "{path} must use round caps and joins"
            );
            assert!(
                text.contains("<path ") || text.contains("<rect ") || text.contains("<circle "),
                "{path} must contain SVG stroke geometry"
            );
        }
        assert_eq!(assets.list("icons/ui").unwrap().len(), UiIcon::ALL.len());
    }
}
