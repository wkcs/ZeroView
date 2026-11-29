//! 字体辅助：为缺少真斜体字面的字体挑选可用的斜体替代字体。
//!
//! PingFang SC（macOS）与 Microsoft YaHei UI（Windows）都只有正体字面，直接请求
//! `FontStyle::Italic` 会被平台字体匹配静默回退成正体，导致 Markdown 斜体不生效。
//! 这里检测“斜体请求是否真的解析到了另一个字面”，失败时改用带斜体的西文字族，
//! 并把原字族放进 fallback 列表，保证中日韩字形仍来自正文字体。

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use gpui::{Font, FontFallbacks, FontStyle, TextSystem};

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
        let mut families = Vec::with_capacity(8);
        families.push(base.family.to_string());
        if let Some(fallbacks) = &base.fallbacks {
            families.extend(
                fallbacks
                    .fallback_list()
                    .iter()
                    .filter(|name| **name != base.family.as_ref())
                    .cloned(),
            );
        }
        candidate.fallbacks = Some(FontFallbacks::from_fonts(families));
        return candidate;
    }

    direct
}
