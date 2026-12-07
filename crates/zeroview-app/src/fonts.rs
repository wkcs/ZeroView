//! 字体辅助：为缺少真斜体字面的字体挑选可用的斜体替代字体。
//!
//! PingFang SC（macOS）与 Microsoft YaHei UI（Windows）都只有正体字面，直接请求
//! `FontStyle::Italic` 会被平台字体匹配静默回退成正体，导致 Markdown 斜体不生效。
//! 这里检测“斜体请求是否真的解析到了另一个字面”，失败时改用带斜体的西文字族，
//! 并把原字族放进 fallback 列表，保证中日韩字形仍来自正文字体。

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use gpui::{Font, FontFallbacks, FontStyle, FontWeight, TextSystem};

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
}
