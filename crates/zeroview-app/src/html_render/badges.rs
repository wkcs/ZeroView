//! Markdown/HTML 文本中的徽章行、标题/列表行识别、`shields.io` 离线降级胶囊渲染与目标跳转。

use crate::theme_ext::RgbaExt;
use gpui::{AnyElement, App, FontWeight, IntoElement, div, prelude::*, px};
use std::path::Path;
use zeroview_theme::Theme;

#[derive(Clone, Debug)]
pub(super) struct BadgeLink {
    pub(super) alt: String,
    pub(super) img_url: String,
    pub(super) href: String,
}

pub(super) fn looks_like_markdown_block_or_badge(trimmed: &str) -> bool {
    parse_atx_heading(trimmed).is_some()
        || is_hr_line(trimmed)
        || parse_badge_links_line(trimmed).is_some()
        || trimmed.starts_with('>')
        || parse_list_line(trimmed).is_some()
}

pub(super) fn parse_atx_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &trimmed[hashes..];
        if rest.starts_with(' ') || rest.starts_with('\t') {
            return Some((hashes as u8, rest.trim()));
        }
    }
    None
}

pub(super) fn is_hr_line(trimmed: &str) -> bool {
    let no_ws: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if no_ws.len() < 3 {
        return false;
    }
    let first = no_ws.chars().next().unwrap();
    matches!(first, '-' | '*' | '_') && no_ws.chars().all(|c| c == first)
}

pub(super) fn parse_list_line(trimmed: &str) -> Option<(String, &str)> {
    for prefix in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let body = rest.trim_start();
            if let Some(task_rest) = body.strip_prefix("[ ] ") {
                return Some(("☐".to_string(), task_rest));
            }
            if let Some(task_rest) = body
                .strip_prefix("[x] ")
                .or_else(|| body.strip_prefix("[X] "))
            {
                return Some(("☑".to_string(), task_rest));
            }
            return Some(("•".to_string(), body));
        }
    }
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 4 {
        let rest = &trimmed[digits..];
        if let Some(body) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((format!("{}.", &trimmed[..digits]), body.trim_start()));
        }
    }
    None
}

pub(super) fn parse_badge_links_line(trimmed: &str) -> Option<Vec<BadgeLink>> {
    if !trimmed.starts_with("[![") {
        return None;
    }
    let mut badges = Vec::new();
    let mut rest = trimmed;
    while !rest.is_empty() {
        rest = rest.trim_start();
        if !rest.starts_with("[![") {
            return None;
        }
        let after_img_open = &rest[3..];
        let alt_end = find_matching_bracket(after_img_open)?;
        let alt = after_img_open[..alt_end].trim().to_string();
        let after_alt = &after_img_open[alt_end + 1..];
        if !after_alt.starts_with('(') {
            return None;
        }
        let img_paren_end = find_matching_paren(&after_alt[1..])?;
        let img_url = after_alt[1..1 + img_paren_end].trim().to_string();
        let after_img = &after_alt[1 + img_paren_end + 1..];
        if !after_img.starts_with("](") {
            return None;
        }
        let href_start = &after_img[2..];
        let href_paren_end = find_matching_paren(href_start)?;
        let href = href_start[..href_paren_end].trim().to_string();
        badges.push(BadgeLink { alt, img_url, href });
        rest = &href_start[href_paren_end + 1..];
    }
    (!badges.is_empty()).then_some(badges)
}

fn find_matching_bracket(s: &str) -> Option<usize> {
    let mut depth = 1usize;
    let mut i = 0usize;
    while i < s.len() {
        let ch = s[i..].chars().next()?;
        if ch == '\\' && i + 1 < s.len() {
            let nl = s[i + 1..].chars().next().map(|c| c.len_utf8()).unwrap_or(0);
            i += 1 + nl;
            continue;
        }
        if ch == '[' {
            depth += 1;
        } else if ch == ']' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += ch.len_utf8();
    }
    None
}

fn find_matching_paren(s: &str) -> Option<usize> {
    let mut depth = 1usize;
    let mut i = 0usize;
    while i < s.len() {
        let ch = s[i..].chars().next()?;
        if ch == '\\' && i + 1 < s.len() {
            let nl = s[i + 1..].chars().next().map(|c| c.len_utf8()).unwrap_or(0);
            i += 1 + nl;
            continue;
        }
        if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += ch.len_utf8();
    }
    None
}

/// `shields.io` 徽章离线降级/过渡胶囊的解析结果，供 `html_render` 与 `editor_view` 共享。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShieldsBadgeFallback {
    pub label: String,
    pub message: Option<String>,
    pub color: Option<u32>,
}

/// 识别 `shields.io` / `*.shields.io` 徽章链接并解析出胶囊文本与色值；普通外链返回 `None`。
pub(crate) fn parse_shields_badge_fallback(url: &str, alt: &str) -> Option<ShieldsBadgeFallback> {
    if !is_shields_io_url(url) {
        return None;
    }
    let trimmed_alt = alt.trim();
    if url.contains("/badge/") {
        let (label, message, color) = parse_shields_badge(url, trimmed_alt);
        return Some(ShieldsBadgeFallback {
            label,
            message,
            color: color.or_else(|| parse_shields_query_color(url)),
        });
    }
    let query_label = parse_shields_query_param(url, "label");
    let label = query_label
        .filter(|s| !s.is_empty())
        .or_else(|| (!trimmed_alt.is_empty()).then(|| trimmed_alt.to_string()))
        .or_else(|| extract_shields_dynamic_label(url))
        .unwrap_or_else(|| "badge".to_string());
    Some(ShieldsBadgeFallback {
        label,
        message: None,
        color: parse_shields_query_color(url),
    })
}

/// 渲染 `shields.io` 离线降级/加载过渡原生胶囊，供 `html_render` 与 `editor_view` 共用。
pub(crate) fn render_shields_badge_pill(
    badge: &ShieldsBadgeFallback,
    theme: &Theme,
    base_sz: f32,
) -> AnyElement {
    let badge_sz = px((base_sz * 0.68).clamp(10.0, 13.0));
    if let Some(msg) = badge.message.as_ref().filter(|m| !m.is_empty()) {
        // shields.io `flat` 风格：左侧深灰标签 + 右侧彩色值，平滑衔接真图渲染。
        let value_bg = badge.color.unwrap_or(0x2F81F7);
        let fg = badge_value_text_color(value_bg);
        return div()
            .h(px(20.0))
            .rounded(px(3.0))
            // shields.io 用无衬线字体，跟随衬线正文主题会显得发胖。
            .font_family(theme.sans_font.clone())
            .overflow_hidden()
            .flex()
            .flex_row()
            .items_center()
            .child(
                div()
                    .h_full()
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .bg(gpui::rgb(0x555555))
                    .text_size(badge_sz)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(gpui::white())
                    .child(badge.label.clone()),
            )
            .child(
                div()
                    .h_full()
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .bg(gpui::rgb(value_bg))
                    .text_size(badge_sz)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(gpui::rgb(fg))
                    .child(msg.clone()),
            )
            .into_any_element();
    }

    // 无拆分值（如动态 GitHub/crates 徽章）使用紧凑色点胶囊。
    let dot_rgba = badge.color.unwrap_or(0x4A90D9);
    div()
        .h(px(20.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(theme.colors.border_subtle.gpui())
        .bg(theme.colors.code_bg.gpui())
        .font_family(theme.sans_font.clone())
        .px_2()
        .flex()
        .flex_row()
        .items_center()
        .gap_1p5()
        .child(
            div()
                .w(px(7.0))
                .h(px(7.0))
                .rounded(px(4.0))
                .bg(gpui::rgb(dot_rgba)),
        )
        .child(
            div()
                .text_size(badge_sz)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.colors.text_secondary.gpui())
                .child(badge.label.clone()),
        )
        .into_any_element()
}

fn is_shields_io_url(raw: &str) -> bool {
    let cleaned = raw
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim();
    let bytes = cleaned.as_bytes();
    // 使用字节切片做 ASCII 大小写不敏感前缀校验，避免对含多字节 UTF-8 的路径切字 panic。
    let rest = if bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://") {
        &cleaned[8..]
    } else if bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://") {
        &cleaned[7..]
    } else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or(authority)
        .split(':')
        .next()
        .unwrap_or("");
    let host_bytes = host.as_bytes();
    const SUFFIX: &[u8] = b".shields.io";
    host.eq_ignore_ascii_case("shields.io")
        || (host_bytes.len() > SUFFIX.len()
            && host_bytes[host_bytes.len() - SUFFIX.len()..].eq_ignore_ascii_case(SUFFIX))
}

fn parse_shields_query_param(url: &str, key: &str) -> Option<String> {
    let query = url.split_once('?')?.1.split('#').next().unwrap_or("");
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        if k.eq_ignore_ascii_case(key) {
            return Some(percent_decode_simple(&v.replace('+', " ")));
        }
    }
    None
}

fn parse_shields_query_color(url: &str) -> Option<u32> {
    parse_shields_query_param(url, "color").and_then(|v| parse_shields_color(&v))
}

fn extract_shields_dynamic_label(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let path_start = rest.find('/')?;
    let path = rest[path_start + 1..]
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    let trimmed = path
        .trim_matches('/')
        .strip_suffix(".svg")
        .or_else(|| path.trim_matches('/').strip_suffix(".png"))
        .unwrap_or(path.trim_matches('/'));
    if trimmed.is_empty() {
        return None;
    }
    let segs: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() >= 2 {
        Some(percent_decode_simple(&format!("{}/{}", segs[0], segs[1])))
    } else {
        segs.first().map(|s| percent_decode_simple(s))
    }
}

pub(super) fn parse_shields_badge(
    img_url: &str,
    alt: &str,
) -> (String, Option<String>, Option<u32>) {
    if let Some(pos) = img_url.find("/badge/") {
        let after = &img_url[pos + 7..];
        let path_part = after.split(['?', '#']).next().unwrap_or(after);
        let path_part = path_part
            .strip_suffix(".svg")
            .or_else(|| path_part.strip_suffix(".png"))
            .unwrap_or(path_part);
        // Shields syntax uses single `-` separator and `--` for literal `-`
        let segs = split_shields_segments(path_part);
        if segs.len() >= 3 {
            let color = parse_shields_color(segs.last().unwrap());
            let label = decode_shields_text(segs[0]);
            let msg = decode_shields_text(&segs[1..segs.len() - 1].join("-"));
            return (
                if label.is_empty() {
                    alt.to_string()
                } else {
                    label
                },
                (!msg.is_empty()).then_some(msg),
                color,
            );
        } else if segs.len() == 2 {
            let color = parse_shields_color(segs[1]);
            let label = decode_shields_text(segs[0]);
            return (
                if label.is_empty() {
                    alt.to_string()
                } else {
                    label
                },
                None,
                color,
            );
        }
    }
    (
        if alt.is_empty() {
            "badge".to_string()
        } else {
            alt.to_string()
        },
        None,
        None,
    )
}

fn split_shields_segments(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = input.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'-' {
            if bytes.get(i + 1) == Some(&b'-') {
                i += 2;
                continue;
            }
            parts.push(&input[start..i]);
            i += 1;
            start = i;
            continue;
        }
        i += 1;
    }
    parts.push(&input[start..]);
    parts
}

fn decode_shields_text(raw: &str) -> String {
    let unescaped = raw
        .replace("--", "-")
        .replace("__", "\x00")
        .replace('_', " ")
        .replace('\x00', "_");
    percent_decode_simple(&unescaped)
}

fn percent_decode_simple(raw: &str) -> String {
    let mut bytes = Vec::with_capacity(raw.len());
    let src = raw.as_bytes();
    let mut i = 0usize;
    while i < src.len() {
        if src[i] == b'%'
            && i + 2 < src.len()
            && let Ok(hex) = std::str::from_utf8(&src[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            bytes.push(val);
            i += 3;
            continue;
        }
        bytes.push(src[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn parse_shields_color(s: &str) -> Option<u32> {
    if let Some(hex) = parse_hex_color(s) {
        return Some(hex);
    }
    match s.trim().to_ascii_lowercase().as_str() {
        "brightgreen" | "success" => Some(0x44CC11),
        "green" => Some(0x97CA00),
        "yellowgreen" => Some(0xA4A61D),
        "yellow" => Some(0xDFB317),
        "orange" | "important" => Some(0xFE7D37),
        "red" | "critical" => Some(0xE05D44),
        "blue" | "informational" => Some(0x007EC6),
        "lightgrey" | "lightgray" | "inactive" => Some(0x9F9F9F),
        "blueviolet" => Some(0x8A2BE2),
        "ff69b4" | "pink" => Some(0xFF69B4),
        _ => None,
    }
}

fn parse_hex_color(s: &str) -> Option<u32> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        u32::from_str_radix(hex, 16).ok()
    } else if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut expanded = String::with_capacity(6);
        for c in hex.chars() {
            expanded.push(c);
            expanded.push(c);
        }
        u32::from_str_radix(&expanded, 16).ok()
    } else {
        None
    }
}

/// shields.io 按背景亮度自动选黑/白字，保持徽章在亮色与暗色主题下都可读。
fn badge_value_text_color(bg: u32) -> u32 {
    let r = ((bg >> 16) & 0xFF) as f32;
    let g = ((bg >> 8) & 0xFF) as f32;
    let b = (bg & 0xFF) as f32;
    let luminance = 0.299 * r + 0.587 * g + 0.114 * b;
    if luminance > 165.0 {
        0x1F2328
    } else {
        0xFFFFFF
    }
}

pub(super) fn open_badge_target(href: &str, doc_dir: Option<&Path>, cx: &mut App) {
    if href.is_empty() {
        return;
    }
    if href.starts_with("http://") || href.starts_with("https://") || href.starts_with("mailto:") {
        cx.open_url(href);
        return;
    }
    if let Some(dir) = doc_dir {
        let candidate = dir.join(href.trim_start_matches("./"));
        let href_owned = href.to_string();
        cx.spawn(async move |cx| {
            let opened = crate::io_pool::run_blocking_io(move || {
                if candidate.exists() {
                    let _ = open_path_with_default(&candidate);
                    true
                } else {
                    false
                }
            })
            .await;
            if !opened {
                let _ = cx.update(|app| app.open_url(&href_owned));
            }
        })
        .detach();
        return;
    }
    cx.open_url(href);
}

#[cfg(target_os = "windows")]
fn open_path_with_default(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("cmd")
        .args(["/C", "start", "", &path.to_string_lossy()])
        .spawn()
        .map(|_| ())
}

#[cfg(target_os = "macos")]
fn open_path_with_default(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("open")
        .arg(path)
        .spawn()
        .map(|_| ())
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn open_path_with_default(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map(|_| ())
}
