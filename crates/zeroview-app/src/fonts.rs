//! 字体解析与回退辅助：集中管理全应用正文字体、代码字体及斜体替代策略。
//!
//! PingFang SC（macOS）与 Microsoft YaHei UI（Windows）都只有正体字面，直接请求
//! `FontStyle::Italic` 会被平台字体匹配静默回退成正体，导致 Markdown 斜体不生效。
//! 这里检测“斜体请求是否真的解析到了另一个字面”，失败时改用带斜体的西文字族，
//! 并把原字族放进 fallback 列表，保证中日韩字形仍来自正文字体。

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use gpui::{Font, FontFallbacks, FontStyle, FontWeight, TextSystem};
use zeroview_theme::Theme;
use zeroview_workspace::AppConfig;

/// 用户自选字族：把平台惯用字族放进 fallback 列表，
/// 避免选中只有拉丁字形的字体后中文变成豆腐块。
/// 若平台无需显式 fallback（如 macOS 依赖 CoreText 原生级联表），则保持 `fallbacks = None`。
fn user_font(family: &str, fallbacks: &[&str]) -> Font {
    let mut font = gpui::font(family.to_string());
    if fallbacks.is_empty() {
        return font;
    }
    let mut families = vec![family.to_string()];
    families.extend(
        fallbacks
            .iter()
            .filter(|name| !name.eq_ignore_ascii_case(family))
            .map(|name| (*name).to_string()),
    );
    font.fallbacks = Some(FontFallbacks::from_fonts(families));
    font
}

fn platform_body_fallbacks() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    const FAMILIES: &[&str] = &["Microsoft YaHei UI", "Segoe UI", "Arial"];
    // macOS 下 CoreText 原生级联表已包含 PingFang.ttc 并能按字重自动匹配（如 Semibold）；
    // 显式写入 "PingFang SC" 会被 gpui 0.2.2 的 CTFontDescriptorCreateWithNameAndSize 解析到
    // 字形编号表（GID）不兼容的 PingFangUI.ttc，并与已缓存的 PingFang.ttc 发生 PostScript 名冲突导致中文乱码。
    #[cfg(target_os = "macos")]
    const FAMILIES: &[&str] = &[];
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    const FAMILIES: &[&str] = &["Noto Sans CJK SC", "DejaVu Sans"];
    FAMILIES
}

fn platform_mono_fallbacks() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    const FAMILIES: &[&str] = &["Consolas", "Cascadia Mono"];
    // macOS 下同样保留 CoreText 原生级联表，避免覆盖系统回退链与字重匹配。
    #[cfg(target_os = "macos")]
    const FAMILIES: &[&str] = &[];
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    const FAMILIES: &[&str] = &["DejaVu Sans Mono", "Noto Sans Mono"];
    FAMILIES
}

/// 根据主题与用户配置解析正文字体；自选字族附加平台 CJK/西文回退链，默认主题字族按平台映射。
pub fn resolve_body_font(theme: &Theme, config: &AppConfig) -> Font {
    // 用户在偏好设置里选了字族时直接用它，主题的 sans_font 只作为默认值。
    if let Some(family) = config.body_font.as_deref().filter(|f| !f.is_empty()) {
        return user_font(family, platform_body_fallbacks());
    }
    #[cfg(target_os = "windows")]
    {
        if theme.sans_font == "Segoe UI" {
            // 西文字体优先 Segoe UI 时显式挂接 Microsoft YaHei UI 回退链，保证中英混排字重与基线一致。
            return user_font("Segoe UI", platform_body_fallbacks());
        }
        gpui::font(theme.sans_font.clone())
    }
    #[cfg(target_os = "macos")]
    {
        let is_windows_default_sans =
            theme.sans_font == "Microsoft YaHei UI" || theme.sans_font == "Segoe UI";
        let family = if is_windows_default_sans {
            "PingFang SC".to_string()
        } else {
            theme.sans_font.clone()
        };
        gpui::font(family)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let is_windows_default_sans =
            theme.sans_font == "Microsoft YaHei UI" || theme.sans_font == "Segoe UI";
        let family = if is_windows_default_sans {
            "Noto Sans CJK SC".to_string()
        } else {
            theme.sans_font.clone()
        };
        gpui::font(family)
    }
}

/// 根据主题与用户配置解析代码等宽字体；自选字族附加平台等宽回退链，默认主题字族按平台映射。
pub fn resolve_mono_font(theme: &Theme, config: &AppConfig) -> Font {
    if let Some(family) = config.code_font.as_deref().filter(|f| !f.is_empty()) {
        return user_font(family, platform_mono_fallbacks());
    }
    let is_windows_default_mono =
        theme.mono_font == "Consolas" || theme.mono_font == "Cascadia Mono";
    #[cfg(target_os = "windows")]
    let family = theme.mono_font.clone();
    #[cfg(target_os = "macos")]
    let family = if is_windows_default_mono {
        "Menlo".to_string()
    } else {
        theme.mono_font.clone()
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let family = if is_windows_default_mono {
        "monospace".to_string()
    } else {
        theme.mono_font.clone()
    };
    let _ = is_windows_default_mono;
    gpui::font(family)
}

/// 备选斜体字族，按平台常见程度排序。只使用系统自带字体，不引入额外字体文件。
const FALLBACK_ITALIC_FAMILIES: &[&str] = &[
    // macOS
    "Helvetica Neue",
    "Helvetica",
    "Times New Roman",
    "Georgia",
    "Arial",
    // Windows
    "Segoe UI",
    "Cambria",
    "Calibri",
    // Linux
    "DejaVu Sans",
    "Liberation Sans",
    "Noto Sans",
    "Ubuntu",
];

static AVAILABLE_FAMILIES: LazyLock<Mutex<Option<HashSet<String>>>> =
    LazyLock::new(|| Mutex::new(None));
static ITALIC_CACHE: LazyLock<Mutex<HashMap<(String, u32), Font>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn family_available(text_system: &TextSystem, family: &str) -> bool {
    let mut cache = match AVAILABLE_FAMILIES.lock() {
        Ok(cache) => cache,
        Err(poisoned) => poisoned.into_inner(),
    };
    let names = cache.get_or_insert_with(|| {
        text_system
            .all_font_names()
            .into_iter()
            .collect::<HashSet<String>>()
    });
    names.contains(family)
}

/// 正体与斜体请求是否解析到了不同的字面（字族确实带斜体）。
fn has_distinct_italic_face(text_system: &TextSystem, upright: &Font, slanted: &Font) -> bool {
    text_system.resolve_font(upright) != text_system.resolve_font(slanted)
}

/// 返回可安全用于斜体渲染的字体。
///
/// - 字族自带斜体字面时，仅把 style 改为 Italic（保持原有观感）。
/// - 否则挑选一个系统自带的带斜体西文字族，并把原字族压进 fallback 列表。
/// - 全部失败时退回仅设置 style 的版本（等比于当前行为，不会更糟）。
pub fn italic_font(text_system: &TextSystem, base: &Font) -> Font {
    let key = (base.family.to_string(), base.weight.0.to_bits());
    if let Ok(cache) = ITALIC_CACHE.lock()
        && let Some(cached) = cache.get(&key)
    {
        return cached.clone();
    }

    let resolved = resolve_italic_font(text_system, base);
    if let Ok(mut cache) = ITALIC_CACHE.lock() {
        cache.insert(key, resolved.clone());
    }
    resolved
}

/// macOS 下把容易被 `gpui` 0.2.2 解析到 `PingFangUI.ttc` 的 PingFang 家族名规整为
/// 对应字重的精确 PostScript 名，确保与 `font_kit` 加载的 `PingFang.ttc` 字形编号表一致。
#[cfg(target_os = "macos")]
fn normalize_fallback_family(name: &str, weight: FontWeight) -> String {
    let prefix = if name.eq_ignore_ascii_case("PingFang SC") {
        "PingFangSC"
    } else if name.eq_ignore_ascii_case("PingFang TC") {
        "PingFangTC"
    } else if name.eq_ignore_ascii_case("PingFang HK") {
        "PingFangHK"
    } else if name.eq_ignore_ascii_case("PingFang MO") {
        "PingFangMO"
    } else {
        return name.to_string();
    };
    let suffix = if weight.0 <= 150.0 {
        "Ultralight"
    } else if weight.0 <= 250.0 {
        "Thin"
    } else if weight.0 <= 350.0 {
        "Light"
    } else if weight.0 <= 450.0 {
        "Regular"
    } else if weight.0 <= 550.0 {
        "Medium"
    } else {
        "Semibold"
    };
    format!("{prefix}-{suffix}")
}

#[cfg(not(target_os = "macos"))]
fn normalize_fallback_family(name: &str, _weight: FontWeight) -> String {
    name.to_string()
}

/// 为斜体替代字族构建回退列表，保证非拉丁字符仍回退到原正文字族。
fn build_italic_fallbacks(base: &Font) -> Option<FontFallbacks> {
    let mut families = Vec::with_capacity(8);
    families.push(normalize_fallback_family(&base.family, base.weight));
    if let Some(fallbacks) = &base.fallbacks {
        for name in fallbacks.fallback_list() {
            let normalized = normalize_fallback_family(name, base.weight);
            if !families.iter().any(|existing| existing == &normalized) {
                families.push(normalized);
            }
        }
    }
    Some(FontFallbacks::from_fonts(families))
}

fn resolve_italic_font(text_system: &TextSystem, base: &Font) -> Font {
    let mut direct = base.clone();
    direct.style = FontStyle::Italic;
    if has_distinct_italic_face(text_system, base, &direct) {
        return direct;
    }

    for family in FALLBACK_ITALIC_FAMILIES {
        if family.eq_ignore_ascii_case(&base.family) || !family_available(text_system, family) {
            continue;
        }
        let mut candidate = base.clone();
        candidate.family = (*family).into();
        candidate.style = FontStyle::Italic;
        if !has_distinct_italic_face(text_system, base, &candidate) {
            continue;
        }
        candidate.fallbacks = build_italic_fallbacks(base);
        return candidate;
    }

    direct
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_italic_pingfang_uses_postscript_fallback_matching_weight() {
        for (family, weight, expected_ps) in [
            ("PingFang SC", FontWeight::THIN, "PingFangSC-Ultralight"),
            ("PingFang SC", FontWeight::EXTRA_LIGHT, "PingFangSC-Thin"),
            ("PingFang SC", FontWeight::LIGHT, "PingFangSC-Light"),
            ("PingFang SC", FontWeight::NORMAL, "PingFangSC-Regular"),
            ("PingFang SC", FontWeight::MEDIUM, "PingFangSC-Medium"),
            ("PingFang SC", FontWeight::SEMIBOLD, "PingFangSC-Semibold"),
            ("PingFang SC", FontWeight::BOLD, "PingFangSC-Semibold"),
            ("PingFang TC", FontWeight::NORMAL, "PingFangTC-Regular"),
            ("PingFang HK", FontWeight::NORMAL, "PingFangHK-Regular"),
            ("PingFang MO", FontWeight::NORMAL, "PingFangMO-Regular"),
        ] {
            let mut base = gpui::font(family);
            base.weight = weight;
            let list = build_italic_fallbacks(&base)
                .map(|fb| fb.fallback_list().to_vec())
                .unwrap_or_default();
            assert!(
                !list.iter().any(|name| name.eq_ignore_ascii_case(family)),
                "fallback 列表不应包含易解析到 PingFangUI.ttc 的家族名 `{family}`: {list:?}"
            );
            assert!(
                list.iter().any(|name| name == expected_ps),
                "fallback 列表应包含指向 PingFang.ttc 的 PostScript 名 `{expected_ps}`: {list:?}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_italic_normalizes_inherited_pingfang_fallbacks() {
        let mut base = gpui::font("Menlo");
        base.fallbacks = Some(FontFallbacks::from_fonts(vec![
            "Menlo".to_string(),
            "PingFang SC".to_string(),
        ]));
        let list = build_italic_fallbacks(&base)
            .map(|fb| fb.fallback_list().to_vec())
            .unwrap_or_default();
        assert_eq!(list, vec!["Menlo", "PingFangSC-Regular"]);
    }

    #[test]
    fn italic_fallbacks_preserve_non_pingfang_family_and_deduplicate() {
        let mut base = gpui::font("Songti SC");
        base.fallbacks = Some(FontFallbacks::from_fonts(vec![
            "Songti SC".to_string(),
            "Helvetica Neue".to_string(),
        ]));
        let list = build_italic_fallbacks(&base)
            .map(|fb| fb.fallback_list().to_vec())
            .unwrap_or_default();
        assert_eq!(list, vec!["Songti SC", "Helvetica Neue"]);
    }

    #[test]
    fn user_font_with_empty_fallbacks_keeps_fallbacks_none() {
        let font = user_font("FiraCode Nerd Font", &[]);
        assert_eq!(font.family.as_ref(), "FiraCode Nerd Font");
        assert!(
            font.fallbacks.is_none(),
            "空 fallback 列表不应构造自定义 FontFallbacks 覆盖平台原生级联表"
        );
    }

    #[test]
    fn user_font_with_non_empty_fallbacks_deduplicates_primary_family() {
        let font = user_font("Segoe UI", &["Microsoft YaHei UI", "segoe ui", "Arial"]);
        let list = font
            .fallbacks
            .as_ref()
            .expect("非空 fallback 列表应写入 FontFallbacks")
            .fallback_list();
        assert_eq!(list, &["Segoe UI", "Microsoft YaHei UI", "Arial"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_user_body_and_mono_fonts_do_not_override_native_cascade() {
        let theme = zeroview_theme::find_theme("github", None);
        for family in ["FiraCode Nerd Font", "Menlo", "Georgia", "PingFang SC"] {
            let cfg = zeroview_workspace::AppConfig {
                body_font: Some(family.to_string()),
                code_font: Some(family.to_string()),
                ..zeroview_workspace::AppConfig::default()
            };

            let body_font = resolve_body_font(&theme, &cfg);
            assert_eq!(body_font.family.as_ref(), family);
            assert!(
                body_font.fallbacks.is_none(),
                "macOS 自选正文字体 `{family}` 不应挂自定义 FontFallbacks（会触发 PingFangUI.ttc GID 错配）"
            );

            let mono_font = resolve_mono_font(&theme, &cfg);
            assert_eq!(mono_font.family.as_ref(), family);
            assert!(
                mono_font.fallbacks.is_none(),
                "macOS 自选代码字体 `{family}` 不应挂自定义 FontFallbacks"
            );
        }
    }

    #[test]
    fn resolve_body_font_maps_default_theme_font_for_platform() {
        let theme = zeroview_theme::find_theme("github", None);
        let cfg = zeroview_workspace::AppConfig::default();
        let body = resolve_body_font(&theme, &cfg);
        #[cfg(target_os = "macos")]
        assert_eq!(body.family.as_ref(), "PingFang SC");
        #[cfg(target_os = "windows")]
        assert_eq!(body.family.as_ref(), "Microsoft YaHei UI");
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        assert_eq!(body.family.as_ref(), "Noto Sans CJK SC");
        assert!(body.fallbacks.is_none());
    }

    #[test]
    fn resolve_mono_font_maps_default_theme_font_for_platform() {
        let theme = zeroview_theme::find_theme("github", None);
        let cfg = zeroview_workspace::AppConfig::default();
        let mono = resolve_mono_font(&theme, &cfg);
        #[cfg(target_os = "macos")]
        assert_eq!(mono.family.as_ref(), "Menlo");
        #[cfg(target_os = "windows")]
        assert_eq!(mono.family.as_ref(), "Consolas");
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        assert_eq!(mono.family.as_ref(), "monospace");
        assert!(mono.fallbacks.is_none());
    }
}
