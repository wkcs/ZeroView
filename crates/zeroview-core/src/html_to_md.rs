//! 无头 HTML→Markdown 富文本转换器、IDE 纯代码剪贴板启发式识别与选字贴 URL 自动成链。

use crate::buffer::Selection;
use crate::document::Document;
use crate::html::{HtmlNode, parse_html_nodes};
use crate::markdown::BlockKind;

/// HTML DOM 遍历允许的最大递归深度，防止手动构造或极端畸形深嵌套树导致栈溢出。
const MAX_DOM_DEPTH: usize = 256;

/// 转换与富文本探测中需要整体跳过的非正文标签。
fn is_ignored_tag(tag: &str) -> bool {
    matches!(
        tag,
        "head" | "title" | "meta" | "link" | "script" | "style" | "noscript" | "template" | "svg"
    )
}

/// 判断标签在块级流中是否按块级元素切分。
fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "body"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "hgroup"
            | "p"
            | "div"
            | "section"
            | "article"
            | "main"
            | "header"
            | "footer"
            | "aside"
            | "nav"
            | "figure"
            | "figcaption"
            | "address"
            | "center"
            | "details"
            | "summary"
            | "dialog"
            | "form"
            | "fieldset"
            | "dl"
            | "dt"
            | "dd"
            | "blockquote"
            | "pre"
            | "ul"
            | "ol"
            | "li"
            | "table"
            | "hr"
    )
}

/// 从 `style` 属性中解析出的常见内联 CSS 语义样式。
#[derive(Debug, Default, Clone, Copy)]
struct InlineCssStyle {
    /// `Some(true)` 表示显式加粗，`Some(false)` 表示显式常规/非粗体（如 `font-weight: normal` / `100..=599`）。
    bold: Option<bool>,
    /// `Some(true)` 表示显式斜体，`Some(false)` 表示显式 `font-style: normal`。
    italic: Option<bool>,
    /// `Some(true)` 表示显式删除线，`Some(false)` 表示显式 `text-decoration: none`。
    strikethrough: Option<bool>,
    /// 是否显式声明等宽字体族。
    monospace: bool,
    /// `style` 中声明的 `width` 像素值（供追踪像素检测）。
    width_px: Option<u32>,
    /// `style` 中声明的 `height` 像素值（供追踪像素检测）。
    height_px: Option<u32>,
    /// 是否包含 `display: none`。
    display_none: bool,
}

/// 解析 HTML 节点的 `style` 属性，提取加粗、斜体、删除线、等宽字体及尺寸信息。
fn parse_inline_css(style: Option<&str>) -> InlineCssStyle {
    let mut parsed = InlineCssStyle::default();
    let Some(raw) = style else {
        return parsed;
    };

    for decl in raw.split(';') {
        let Some((prop, val)) = decl.split_once(':') else {
            continue;
        };
        let prop = prop.trim().to_ascii_lowercase();
        let val_lower = val.trim().to_ascii_lowercase();
        let val_clean = val_lower
            .strip_suffix("!important")
            .unwrap_or(&val_lower)
            .trim();

        match prop.as_str() {
            "font-family" if is_monospace_font_family(val_clean) => {
                parsed.monospace = true;
            }
            "font-weight" => {
                if val_clean == "bold" || val_clean == "bolder" {
                    parsed.bold = Some(true);
                } else if val_clean == "normal" || val_clean == "lighter" {
                    parsed.bold = Some(false);
                } else if let Ok(weight) = val_clean.parse::<u32>() {
                    if (600..=900).contains(&weight) {
                        parsed.bold = Some(true);
                    } else if (1..=599).contains(&weight) {
                        parsed.bold = Some(false);
                    }
                }
            }
            "font-style" => {
                if val_clean == "italic"
                    || val_clean == "oblique"
                    || val_clean.starts_with("oblique ")
                {
                    parsed.italic = Some(true);
                } else if val_clean == "normal" {
                    parsed.italic = Some(false);
                }
            }
            "text-decoration" | "text-decoration-line" => {
                if val_clean.split_whitespace().any(|t| t == "line-through") {
                    parsed.strikethrough = Some(true);
                } else if val_clean == "none" {
                    parsed.strikethrough = Some(false);
                }
            }
            "width" => {
                parsed.width_px = parse_px_dimension(val_clean);
            }
            "height" => {
                parsed.height_px = parse_px_dimension(val_clean);
            }
            "display" if val_clean == "none" => {
                parsed.display_none = true;
            }
            _ => {}
        }
    }

    parsed
}

/// 判断 CSS `font-family` 值是否指向等宽代码字体。
///
/// 按逗号逐项切分并去除首尾引号后再匹配，避免 `"hack"` 误伤非等宽字体名。
fn is_monospace_font_family(val_lower: &str) -> bool {
    const MONO_HINTS: &[&str] = &[
        "monospace",
        "ui-monospace",
        "menlo",
        "monaco",
        "consolas",
        "courier",
        "fira code",
        "firacode",
        "jetbrains mono",
        "jetbrainsmono",
        "source code pro",
        "sourcecodepro",
        "sf mono",
        "sfmono",
        "cascadia",
        "cascadiacode",
        "cascadiamono",
        "inconsolata",
        "roboto mono",
        "ibm plex mono",
        "ubuntu mono",
        "dejavu sans mono",
    ];
    for entry in val_lower.split(',') {
        let family = entry
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .trim();
        if family.is_empty() {
            continue;
        }
        if family == "hack" || family.starts_with("hack ") {
            return true;
        }
        if MONO_HINTS.iter().any(|hint| family.contains(hint)) {
            return true;
        }
    }
    false
}

/// 若文档中存在 `<body>` 节点则优先提取其子树，否则直接返回原始节点切片。
fn extract_body_nodes(nodes: &[HtmlNode]) -> &[HtmlNode] {
    find_body_children(nodes, 0).unwrap_or(nodes)
}

fn find_body_children(nodes: &[HtmlNode], depth: usize) -> Option<&[HtmlNode]> {
    if depth > MAX_DOM_DEPTH {
        return None;
    }
    for node in nodes {
        if let HtmlNode::Element { tag, children, .. } = node {
            if tag == "body" {
                return Some(children.as_slice());
            }
            if !is_ignored_tag(tag)
                && let Some(found) = find_body_children(children, depth + 1)
            {
                return Some(found);
            }
        }
    }
    None
}

/// 过滤无效或危险的 URL（空值或 `javascript:` / `vbscript:` 伪协议）。
fn valid_href(href: Option<&str>) -> Option<&str> {
    let trimmed = href?.trim();
    if trimmed.is_empty() {
        return None;
    }
    // 剔除空白和控制字符后再检查伪协议，防止 `java\tscript:` 绕过。
    let normalized: String = trimmed
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if normalized.starts_with("javascript:") || normalized.starts_with("vbscript:") {
        return None;
    }
    Some(trimmed)
}

/// 将 Markdown 链接目标中的 `(` `)` 转义为 `%28` / `%29`，编码空格为 `%20`，并剔除非法换行/制表符。
fn escape_markdown_link_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            ' ' => out.push_str("%20"),
            '\n' | '\r' | '\t' => {}
            _ => out.push(ch),
        }
    }
    out
}

/// 转义 Markdown 链接标签文本中未转义的 `]` 为 `\]`，避免对已转义 `\]` 重复加反斜杠。
fn escape_markdown_link_label(text: &str) -> String {
    if !text.contains(']') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 4);
    let mut trailing_backslashes = 0usize;
    for ch in text.chars() {
        if ch == ']' {
            if trailing_backslashes.is_multiple_of(2) {
                out.push('\\');
            }
            out.push(']');
            trailing_backslashes = 0;
        } else if ch == '\\' {
            out.push('\\');
            trailing_backslashes += 1;
        } else {
            out.push(ch);
            trailing_backslashes = 0;
        }
    }
    out
}

/// 解析类似 `"1"`、`"1px"` 的 HTML / CSS 尺寸值。
fn parse_px_dimension(val: &str) -> Option<u32> {
    let cleaned = val.trim().to_ascii_lowercase();
    let num = cleaned.strip_suffix("px").unwrap_or(&cleaned).trim();
    if let Ok(n) = num.parse::<u32>() {
        return Some(n);
    }
    num.parse::<f32>()
        .ok()
        .filter(|f| f.is_finite() && *f >= 0.0)
        .map(|f| f.round() as u32)
}

/// 判断图片是否为空/危险 `src`、隐藏图片或 `1×1` / `0` 尺寸追踪像素（同时检查属性与内联 `style`）。
fn is_ignored_image(node: &HtmlNode) -> bool {
    if valid_href(node.attr("src")).is_none() {
        return true;
    }
    let css = parse_inline_css(node.attr("style"));
    if css.display_none {
        return true;
    }
    let attr_w = node.attr("width").and_then(parse_px_dimension);
    let attr_h = node.attr("height").and_then(parse_px_dimension);
    if matches!((attr_w, attr_h), (Some(0), _) | (_, Some(0)))
        || matches!((css.width_px, css.height_px), (Some(0), _) | (_, Some(0)))
    {
        return true;
    }
    let width = attr_w.or(css.width_px);
    let height = attr_h.or(css.height_px);
    matches!((width, height), (Some(1), Some(1)))
}

/// 检查子树中是否存在任意非空白可见文本（用于过滤空格式标签如 `<i class="icon"></i>` 误判）。
fn has_non_whitespace_text(nodes: &[HtmlNode], depth: usize) -> bool {
    if depth > MAX_DOM_DEPTH {
        return false;
    }
    for node in nodes {
        match node {
            HtmlNode::Comment => {}
            HtmlNode::Text(t) => {
                if !t.trim().is_empty() {
                    return true;
                }
            }
            HtmlNode::Element { tag, children, .. } => {
                if is_ignored_tag(tag) {
                    continue;
                }
                if has_non_whitespace_text(children, depth + 1) {
                    return true;
                }
            }
        }
    }
    false
}

/// 判断解析后的 HTML DOM 树是否包含真正的富文本语义结构。
///
/// - 命中标题、非空强调、合法链接、有效图片、列表、引用、代码块、表格、分割线等语义标签返回 `true`；
/// - 显式声明 `font-weight: normal` / `font-style: normal` 的 `<b>`/`<i>` 及空格式标签（如 `<i class="icon"></i>`）不会误判；
/// - 飞书/Notion/Word 常用的内联 `font-weight: bold/600..900`、`font-style: italic` 或
///   `text-decoration: line-through` 仅在非等宽代码容器内返回 `true`；
/// - 典型 IDE（VS Code / JetBrains / 终端）复制的扁平 `div` + 等宽字体 + 纯着色 `span` 返回 `false`。
pub fn is_semantic_rich_html(nodes: &[HtmlNode]) -> bool {
    let root = extract_body_nodes(nodes);
    has_semantic_rich_node(root, false, 0)
}

fn has_semantic_rich_node(nodes: &[HtmlNode], in_monospace: bool, depth: usize) -> bool {
    if depth > MAX_DOM_DEPTH {
        return false;
    }
    for node in nodes {
        let HtmlNode::Element { tag, children, .. } = node else {
            continue;
        };
        if is_ignored_tag(tag) {
            continue;
        }

        let css = parse_inline_css(node.attr("style"));
        let next_mono = in_monospace || css.monospace;

        match tag.as_str() {
            "ul" | "ol" | "li" | "blockquote" | "pre" | "code" | "table" | "hr" => return true,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "mark"
                if has_non_whitespace_text(children, depth + 1) =>
            {
                return true;
            }
            "strong" | "b"
                if css.bold != Some(false) && has_non_whitespace_text(children, depth + 1) =>
            {
                return true;
            }
            "em" | "i"
                if css.italic != Some(false) && has_non_whitespace_text(children, depth + 1) =>
            {
                return true;
            }
            "del" | "s" | "strike"
                if css.strikethrough != Some(false)
                    && has_non_whitespace_text(children, depth + 1) =>
            {
                return true;
            }
            "a" if valid_href(node.attr("href")).is_some() => return true,
            "img" if !is_ignored_image(node) => return true,
            _ => {}
        }

        if !next_mono
            && (css.bold == Some(true)
                || css.italic == Some(true)
                || css.strikethrough == Some(true))
            && has_non_whitespace_text(children, depth + 1)
        {
            return true;
        }

        if has_semantic_rich_node(children, next_mono, depth + 1) {
            return true;
        }
    }
    false
}

/// HTML 转 Markdown 转换上下文。
#[derive(Debug, Clone, Copy, Default)]
struct ConvertCtx {
    /// 是否处于表格单元格内（`<br>` 保留为 `<br>`，普通换行折为空格）。
    in_table_cell: bool,
    /// 是否处于等宽代码容器内（抑制 CSS 粗体/斜体/删除线误转）。
    in_monospace: bool,
    /// 是否处于 Markdown 链接标签文本内（仅对纯文本节点中的 `]` 转义，不破坏嵌套 `<img>`）。
    in_link_label: bool,
    /// 列表嵌套深度（每增加一层缩进 2 个空格）。
    list_depth: usize,
    /// 外层是否已经包裹加粗标记，避免重复套用 `**`。
    in_bold: bool,
    /// 外层是否已经包裹斜体标记，避免重复套用 `*`。
    in_italic: bool,
    /// 外层是否已经包裹删除线标记，避免重复套用 `~~`。
    in_strike: bool,
    /// 外层是否已经包裹高亮标记，避免重复套用 `==`。
    in_mark: bool,
}

/// 将任意 HTML 字符串转换为干净的 Markdown 文本。
pub fn html_to_markdown(html: &str) -> String {
    let nodes = parse_html_nodes(html);
    render_document_nodes(&nodes)
}

/// 仅当 HTML 包含语义化富文本结构时转换为 Markdown；否则返回 `None` 以便回退剪贴板纯文本。
pub fn html_to_markdown_if_rich(html: &str) -> Option<String> {
    let nodes = parse_html_nodes(html);
    if !is_semantic_rich_html(&nodes) {
        return None;
    }
    let md = render_document_nodes(&nodes);
    if md.trim().is_empty() { None } else { Some(md) }
}

/// 将解析好的根节点列表渲染为规范化的 Markdown 字符串。
fn render_document_nodes(nodes: &[HtmlNode]) -> String {
    let root = extract_body_nodes(nodes);
    let blocks = render_block_sequence_owned(root, ConvertCtx::default(), 0);
    normalize_markdown_output(&blocks.join("\n\n"))
}

/// 递归检测节点子树中是否包含块级后代（带深度上限，跳过忽略标签与行内 `<code>` 内部）。
fn contains_block_descendant(nodes: &[HtmlNode], depth: usize) -> bool {
    if depth > MAX_DOM_DEPTH {
        return false;
    }
    for node in nodes {
        let HtmlNode::Element { tag, children, .. } = node else {
            continue;
        };
        if is_ignored_tag(tag) {
            continue;
        }
        if is_block_tag(tag) {
            return true;
        }
        if tag == "code" {
            continue;
        }
        if contains_block_descendant(children, depth + 1) {
            return true;
        }
    }
    false
}

/// 对 `&[HtmlNode]` 切片提供零深拷贝借用视图，转调 [`render_block_sequence`]。
fn render_block_sequence_owned(nodes: &[HtmlNode], ctx: ConvertCtx, depth: usize) -> Vec<String> {
    if depth > MAX_DOM_DEPTH || nodes.is_empty() {
        return Vec::new();
    }
    let refs: Vec<&HtmlNode> = nodes.iter().collect();
    render_block_sequence(&refs, ctx, depth)
}

/// 按块级流渲染节点序列，自动合并相邻行内节点为段落，并将包裹块级后代的非块容器透明展开。
fn render_block_sequence(nodes: &[&HtmlNode], ctx: ConvertCtx, depth: usize) -> Vec<String> {
    if depth > MAX_DOM_DEPTH {
        return Vec::new();
    }
    let mut blocks: Vec<String> = Vec::new();
    let mut inline_buf: Vec<&HtmlNode> = Vec::new();

    for &node in nodes {
        match node {
            HtmlNode::Comment => {}
            HtmlNode::Text(_) => inline_buf.push(node),
            HtmlNode::Element { tag, children, .. } => {
                if is_ignored_tag(tag) {
                    continue;
                }
                if is_block_tag(tag) {
                    flush_inline_block(&mut inline_buf, ctx, depth, &mut blocks);
                    render_block_element(node, ctx, depth, &mut blocks);
                } else if !matches!(tag.as_str(), "code" | "a" | "img" | "br" | "input")
                    && contains_block_descendant(children, depth + 1)
                {
                    // 非块标签（如 `<span>`、自定义元素、Google Docs `<b style="font-weight:normal">`）
                    // 包裹块级后代时作为透明块容器递归展开，避免内部块结构被抹平。
                    flush_inline_block(&mut inline_buf, ctx, depth, &mut blocks);
                    let css = parse_inline_css(node.attr("style"));
                    let child_ctx = ConvertCtx {
                        in_monospace: ctx.in_monospace || css.monospace,
                        ..ctx
                    };
                    let nested = render_block_sequence_owned(children, child_ctx, depth + 1);
                    blocks.extend(nested);
                } else {
                    inline_buf.push(node);
                }
            }
        }
    }

    flush_inline_block(&mut inline_buf, ctx, depth, &mut blocks);
    blocks
}

/// 将累积的连续行内节点冲刷为一个独立的 Markdown 段落块。
fn flush_inline_block(
    inline_buf: &mut Vec<&HtmlNode>,
    ctx: ConvertCtx,
    depth: usize,
    blocks: &mut Vec<String>,
) {
    if inline_buf.is_empty() {
        return;
    }
    let rendered = render_inline_slice(inline_buf, ctx, depth);
    inline_buf.clear();
    let cleaned = trim_block_inline(&rendered);
    if !cleaned.is_empty() {
        blocks.push(cleaned);
    }
}

/// 渲染单个块级 HTML 元素，并把产生的 Markdown 块追加到 `blocks`。
fn render_block_element(
    node: &HtmlNode,
    ctx: ConvertCtx,
    depth: usize,
    blocks: &mut Vec<String>,
) {
    if depth > MAX_DOM_DEPTH {
        return;
    }
    let HtmlNode::Element { tag, children, .. } = node else {
        return;
    };
    if is_ignored_tag(tag) {
        return;
    }

    let css = parse_inline_css(node.attr("style"));
    let child_ctx = ConvertCtx {
        in_monospace: ctx.in_monospace || css.monospace,
        ..ctx
    };

    match tag.as_str() {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = tag.as_bytes()[1].saturating_sub(b'0').clamp(1, 6) as usize;
            let raw = render_inline_nodes(children, child_ctx, depth + 1);
            let title = clean_single_line(&raw);
            if !title.is_empty() {
                blocks.push(format!("{} {title}", "#".repeat(level)));
            }
        }
        "hr" => {
            blocks.push("---".to_string());
        }
        "pre" => {
            blocks.push(render_pre_block(node, depth));
        }
        "blockquote" => {
            let inner = render_block_sequence_owned(children, child_ctx, depth + 1).join("\n\n");
            let normalized = normalize_markdown_output(&inner);
            if !normalized.is_empty() {
                let quoted = normalized
                    .split('\n')
                    .map(|line| {
                        if line.trim().is_empty() {
                            ">".to_string()
                        } else {
                            format!("> {line}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                blocks.push(quoted);
            }
        }
        "ul" => {
            let list_md = render_list(children, false, 1, child_ctx, depth + 1);
            if !list_md.is_empty() {
                blocks.push(list_md);
            }
        }
        "ol" => {
            let start = node
                .attr("start")
                .and_then(|s| s.trim().parse::<usize>().ok())
                .unwrap_or(1);
            let list_md = render_list(children, true, start, child_ctx, depth + 1);
            if !list_md.is_empty() {
                blocks.push(list_md);
            }
        }
        "li" => {
            // 孤立 `<li>` 兜底按无序列表单项处理。
            let item = render_list_item(children, "- ", child_ctx, depth + 1);
            if !item.is_empty() {
                blocks.push(item);
            }
        }
        "table" => {
            if let Some(table_md) = render_table(children, child_ctx, depth + 1) {
                blocks.push(table_md);
            }
        }
        // 段落与通用块容器（含 `html`/`body`/`div`/`section` 等）：若包含块级后代则递归展开，
        // 否则按单段渲染并尊重块级 CSS 内联样式。
        _ => {
            if contains_block_descendant(children, depth + 1) {
                let nested = render_block_sequence_owned(children, child_ctx, depth + 1);
                blocks.extend(nested);
            } else {
                let raw = render_styled_container_inline(children, css, ctx, depth + 1);
                let cleaned = trim_block_inline(&raw);
                if !cleaned.is_empty() {
                    blocks.push(cleaned);
                }
            }
        }
    }
}

/// 渲染带内联 CSS 样式的容器内容（用于 `p`/`div` 无子块时保留粗体/斜体/删除线）。
fn render_styled_container_inline(
    children: &[HtmlNode],
    css: InlineCssStyle,
    ctx: ConvertCtx,
    depth: usize,
) -> String {
    let next_mono = ctx.in_monospace || css.monospace;
    let add_bold = !ctx.in_bold && !next_mono && css.bold == Some(true);
    let add_italic = !ctx.in_italic && !next_mono && css.italic == Some(true);
    let add_strike = !ctx.in_strike && !next_mono && css.strikethrough == Some(true);

    let inner_ctx = ConvertCtx {
        in_monospace: next_mono,
        in_bold: ctx.in_bold || add_bold,
        in_italic: ctx.in_italic || add_italic,
        in_strike: ctx.in_strike || add_strike,
        ..ctx
    };

    let inner = render_inline_nodes(children, inner_ctx, depth);
    apply_inline_wrappers(&inner, add_bold, add_italic, add_strike, false)
}

/// 统计字符串中最长连续反引号 `` ` `` 的长度。
fn max_consecutive_backticks(s: &str) -> usize {
    let mut best = 0usize;
    let mut cur = 0usize;
    for b in s.bytes() {
        if b == b'`' {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

/// 从节点属性（`data-language` / `data-lang` / `class`）提取代码语言标识。
fn extract_lang_from_node(node: &HtmlNode) -> Option<String> {
    for attr_name in ["data-language", "data-lang"] {
        if let Some(raw) = node.attr(attr_name)
            && let Some(lang) = sanitize_code_lang(raw)
        {
            return Some(lang);
        }
    }
    if let Some(classes) = node.attr("class") {
        for token in classes.split_whitespace() {
            let lower = token.to_ascii_lowercase();
            let candidate = lower
                .strip_prefix("language-")
                .or_else(|| lower.strip_prefix("lang-"));
            if let Some(raw_lang) = candidate
                && let Some(lang) = sanitize_code_lang(raw_lang)
            {
                return Some(lang);
            }
        }
    }
    None
}

/// 清理语言名称中的非法字符，防止破坏围栏头行。
fn sanitize_code_lang(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '#' | '.'))
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// 渲染 `<pre>`（及 `<pre><code>`）为动态长度围栏代码块，保留原始缩进与换行。
fn render_pre_block(pre_node: &HtmlNode, depth: usize) -> String {
    let HtmlNode::Element { children, .. } = pre_node else {
        return String::new();
    };

    // 若 `<pre>` 仅包含一个有效 `<code>` 子元素，直接以其作为代码源避免夹杂外层换行。
    let non_empty_children: Vec<&HtmlNode> = children
        .iter()
        .filter(|n| match n {
            HtmlNode::Comment => false,
            HtmlNode::Text(t) => !t.trim().is_empty(),
            HtmlNode::Element { tag, .. } => !is_ignored_tag(tag),
        })
        .collect();

    let single_code = if non_empty_children.len() == 1 {
        match non_empty_children[0] {
            node @ HtmlNode::Element { tag, .. } if tag == "code" => Some(node),
            _ => None,
        }
    } else {
        None
    };

    let lang = single_code
        .and_then(extract_lang_from_node)
        .or_else(|| {
            children.iter().find_map(|c| match c {
                HtmlNode::Element { tag, .. } if tag == "code" => extract_lang_from_node(c),
                _ => None,
            })
        })
        .or_else(|| extract_lang_from_node(pre_node))
        .unwrap_or_default();

    let mut raw_code = String::new();
    if let Some(HtmlNode::Element {
        children: code_children,
        ..
    }) = single_code
    {
        collect_pre_text(code_children, &mut raw_code, depth + 1);
    } else {
        collect_pre_text(children, &mut raw_code, depth + 1);
    }

    let normalized = raw_code.replace("\r\n", "\n").replace('\r', "\n");
    // 按 HTML 规范剥离紧邻 `<pre>` 开标签后的单个前导换行，同时去掉闭合标签前的一个尾随换行。
    let without_leading = normalized.strip_prefix('\n').unwrap_or(&normalized);
    let code = without_leading.strip_suffix('\n').unwrap_or(without_leading);
    let fence_len = max_consecutive_backticks(code).max(2) + 1;
    let fence = "`".repeat(fence_len);

    if code.is_empty() {
        format!("{fence}{lang}\n{fence}")
    } else {
        format!("{fence}{lang}\n{code}\n{fence}")
    }
}

/// 判断节点列表中是否由 `div`/`p`/`li` 行容器按行组织且不含额外非空白兄弟文本。
fn is_line_wrapper_list(nodes: &[HtmlNode]) -> bool {
    let mut has_wrapper = false;
    for node in nodes {
        match node {
            HtmlNode::Comment => {}
            HtmlNode::Text(t) => {
                if !t.trim().is_empty() {
                    return false;
                }
            }
            HtmlNode::Element { tag, .. } => {
                if is_ignored_tag(tag) {
                    continue;
                }
                if matches!(tag.as_str(), "div" | "p" | "li") {
                    has_wrapper = true;
                } else {
                    return false;
                }
            }
        }
    }
    has_wrapper
}

/// 递归收集 `<pre>` 内部原始文本，保留缩进、空行与换行，并正确处理按行包裹的 `<div>` 结构。
fn collect_pre_text(nodes: &[HtmlNode], out: &mut String, depth: usize) {
    if depth > MAX_DOM_DEPTH {
        return;
    }

    // 针对 `<pre><div>a</div><div></div><div>b</div></pre>`（含格式化缩进空文本节点）：
    // 忽略行容器之间的格式化空白文本，将每个行容器精确渲染为一行，避免空行丢失或额外叠加。
    if is_line_wrapper_list(nodes) {
        let mut first = true;
        for node in nodes {
            let HtmlNode::Element { tag, children, .. } = node else {
                continue;
            };
            if is_ignored_tag(tag) {
                continue;
            }
            if !first {
                out.push('\n');
            }
            first = false;
            let mut line_buf = String::new();
            collect_pre_text(children, &mut line_buf, depth + 1);
            // 兼容空行占位写法 `<div><br></div>`：单占位换行视为一个空行本身。
            if line_buf == "\n" || line_buf == "\r\n" {
                line_buf.clear();
            }
            out.push_str(&line_buf);
        }
        return;
    }

    for (idx, node) in nodes.iter().enumerate() {
        match node {
            HtmlNode::Comment => {}
            HtmlNode::Text(t) => out.push_str(t),
            HtmlNode::Element { tag, children, .. } => {
                if is_ignored_tag(tag) {
                    continue;
                }
                if tag == "br" {
                    out.push('\n');
                    continue;
                }
                let is_line_wrapper = matches!(tag.as_str(), "div" | "p" | "li");
                if is_line_wrapper && !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                let before_len = out.len();
                collect_pre_text(children, out, depth + 1);
                if is_line_wrapper
                    && idx + 1 < nodes.len()
                    && (out.len() == before_len || !out.ends_with('\n'))
                {
                    out.push('\n');
                }
            }
        }
    }
}

/// 渲染 `<ul>` 或 `<ol>` 列表，支持多层嵌套、`ol[start]` 与任务列表复选框。
fn render_list(
    nodes: &[HtmlNode],
    ordered: bool,
    start: usize,
    ctx: ConvertCtx,
    depth: usize,
) -> String {
    if depth > MAX_DOM_DEPTH {
        return String::new();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut index = start;

    for node in nodes {
        let HtmlNode::Element { tag, children, .. } = node else {
            continue;
        };
        if is_ignored_tag(tag) {
            continue;
        }
        match tag.as_str() {
            "li" => {
                let marker = if ordered {
                    let current = index;
                    index += 1;
                    format!("{current}. ")
                } else {
                    "- ".to_string()
                };
                let rendered = render_list_item(children, &marker, ctx, depth + 1);
                if !rendered.is_empty() {
                    lines.push(rendered);
                }
            }
            // 容错：某些非规范 HTML 直接在 `ul`/`ol` 内嵌套子 `ul`/`ol`。
            "ul" => {
                let nested_ctx = ConvertCtx {
                    list_depth: ctx.list_depth + 1,
                    ..ctx
                };
                let nested = render_list(children, false, 1, nested_ctx, depth + 1);
                if !nested.is_empty() {
                    lines.push(nested);
                }
            }
            "ol" => {
                let nested_start = node
                    .attr("start")
                    .and_then(|s| s.trim().parse::<usize>().ok())
                    .unwrap_or(1);
                let nested_ctx = ConvertCtx {
                    list_depth: ctx.list_depth + 1,
                    ..ctx
                };
                let nested = render_list(children, true, nested_start, nested_ctx, depth + 1);
                if !nested.is_empty() {
                    lines.push(nested);
                }
            }
            _ => {}
        }
    }

    lines.join("\n")
}

/// 检测节点列表中开头的 `<input type="checkbox">` 并返回 `(是否勾选, 剔除该复选框后的节点)`。
fn strip_leading_checkbox(nodes: &[HtmlNode], depth: usize) -> Option<(bool, Vec<HtmlNode>)> {
    if depth > MAX_DOM_DEPTH {
        return None;
    }
    let first_ix = nodes.iter().position(|n| match n {
        HtmlNode::Comment => false,
        HtmlNode::Text(t) => !t.trim().is_empty(),
        HtmlNode::Element { tag, .. } => !is_ignored_tag(tag),
    })?;

    if let Some(checked) = checkbox_state(&nodes[first_ix]) {
        let mut rest = Vec::with_capacity(nodes.len().saturating_sub(1));
        rest.extend_from_slice(&nodes[..first_ix]);
        rest.extend_from_slice(&nodes[first_ix + 1..]);
        return Some((checked, rest));
    }

    // 兼容 `<p><input type="checkbox"> 文本</p>` / `<label><input type="checkbox"> 文本</label>`。
    if let HtmlNode::Element {
        tag,
        attrs,
        children,
    } = &nodes[first_ix]
        && matches!(tag.as_str(), "p" | "div" | "label" | "span")
        && let Some((checked, inner_rest)) = strip_leading_checkbox(children, depth + 1)
    {
        let mut rest = Vec::with_capacity(nodes.len());
        rest.extend_from_slice(&nodes[..first_ix]);
        rest.push(HtmlNode::Element {
            tag: tag.clone(),
            attrs: attrs.clone(),
            children: inner_rest,
        });
        rest.extend_from_slice(&nodes[first_ix + 1..]);
        return Some((checked, rest));
    }

    None
}

/// 若节点为 `<input type="checkbox">`，返回其是否勾选。
fn checkbox_state(node: &HtmlNode) -> Option<bool> {
    let HtmlNode::Element { tag, .. } = node else {
        return None;
    };
    if tag != "input" {
        return None;
    }
    if !node
        .attr("type")
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("checkbox"))
    {
        return None;
    }
    let checked = matches!(
        node.attr("checked"),
        Some(v) if !v.trim().eq_ignore_ascii_case("false")
    );
    Some(checked)
}

/// 渲染单个 `<li>` 列表项，支持任务复选框、多块正文与任意层嵌套子列表（借用子节点零深拷贝）。
fn render_list_item(
    children: &[HtmlNode],
    default_marker: &str,
    ctx: ConvertCtx,
    depth: usize,
) -> String {
    if depth > MAX_DOM_DEPTH {
        return String::new();
    }
    let (marker, owned_children);
    let effective_children: &[HtmlNode] =
        if let Some((checked, stripped)) = strip_leading_checkbox(children, depth) {
            marker = if checked { "- [x] " } else { "- [ ] " };
            owned_children = stripped;
            &owned_children
        } else {
            marker = default_marker;
            children
        };

    let indent = "  ".repeat(ctx.list_depth);
    let cont_indent = format!("{indent}  ");

    enum ItemPart {
        Content(String),
        NestedList(String),
    }

    let mut parts: Vec<ItemPart> = Vec::new();
    let mut pending: Vec<&HtmlNode> = Vec::new();

    let flush_pending = |pending: &mut Vec<&HtmlNode>, parts: &mut Vec<ItemPart>| {
        if pending.is_empty() {
            return;
        }
        let blocks = render_block_sequence(pending, ctx, depth + 1);
        pending.clear();
        for blk in blocks {
            if !blk.is_empty() {
                parts.push(ItemPart::Content(blk));
            }
        }
    };

    for child in effective_children {
        match child {
            HtmlNode::Element {
                tag,
                children: sub_children,
                ..
            } if tag == "ul" || tag == "ol" => {
                flush_pending(&mut pending, &mut parts);
                let nested_ctx = ConvertCtx {
                    list_depth: ctx.list_depth + 1,
                    ..ctx
                };
                let nested = if tag == "ol" {
                    let start = child
                        .attr("start")
                        .and_then(|s| s.trim().parse::<usize>().ok())
                        .unwrap_or(1);
                    render_list(sub_children, true, start, nested_ctx, depth + 1)
                } else {
                    render_list(sub_children, false, 1, nested_ctx, depth + 1)
                };
                if !nested.is_empty() {
                    parts.push(ItemPart::NestedList(nested));
                }
            }
            HtmlNode::Element { tag, .. } if is_ignored_tag(tag) => {}
            HtmlNode::Comment => {}
            _ => pending.push(child),
        }
    }
    flush_pending(&mut pending, &mut parts);

    if parts.is_empty() {
        return String::new();
    }

    let mut out = String::new();
    let mut emitted_header = false;

    for part in parts {
        match part {
            ItemPart::Content(blk) => {
                if !emitted_header {
                    emitted_header = true;
                    for (line_ix, line) in blk.split('\n').enumerate() {
                        if line_ix == 0 {
                            out.push_str(&indent);
                            out.push_str(marker);
                            out.push_str(line);
                        } else {
                            out.push('\n');
                            if !line.is_empty() {
                                out.push_str(&cont_indent);
                                out.push_str(line);
                            }
                        }
                    }
                } else {
                    out.push_str("\n\n");
                    for (line_ix, line) in blk.split('\n').enumerate() {
                        if line_ix > 0 {
                            out.push('\n');
                        }
                        if !line.is_empty() {
                            out.push_str(&cont_indent);
                            out.push_str(line);
                        }
                    }
                }
            }
            ItemPart::NestedList(nested) => {
                if !emitted_header {
                    // 仅含嵌套子列表且无自身文本的异常列表项：直接输出子列表。
                    emitted_header = true;
                    out.push_str(&nested);
                } else {
                    out.push('\n');
                    out.push_str(&nested);
                }
            }
        }
    }

    out
}

/// 渲染 HTML `<table>` 为标准 GFM Markdown 表格。
fn render_table(children: &[HtmlNode], ctx: ConvertCtx, depth: usize) -> Option<String> {
    if depth > MAX_DOM_DEPTH {
        return None;
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    collect_table_rows(children, ctx, depth, &mut rows);

    let col_count = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || col_count == 0 {
        return None;
    }

    for row in &mut rows {
        row.resize(col_count, String::new());
    }

    let mut out_lines = Vec::with_capacity(rows.len() + 1);
    out_lines.push(format_table_row(&rows[0]));
    let sep_cells: Vec<&str> = vec!["---"; col_count];
    out_lines.push(format!("| {} |", sep_cells.join(" | ")));
    for row in &rows[1..] {
        out_lines.push(format_table_row(row));
    }
    Some(out_lines.join("\n"))
}

fn format_table_row(cells: &[String]) -> String {
    format!("| {} |", cells.join(" | "))
}

/// 收集 `thead` / `tbody` / `tfoot` 与直接子 `tr` 中的所有单元格行。
fn collect_table_rows(
    nodes: &[HtmlNode],
    ctx: ConvertCtx,
    depth: usize,
    rows: &mut Vec<Vec<String>>,
) {
    if depth > MAX_DOM_DEPTH {
        return;
    }
    for node in nodes {
        let HtmlNode::Element { tag, children, .. } = node else {
            continue;
        };
        if is_ignored_tag(tag) {
            continue;
        }
        match tag.as_str() {
            "thead" | "tbody" | "tfoot" => collect_table_rows(children, ctx, depth + 1, rows),
            "tr" => {
                let mut cells = Vec::new();
                for cell in children {
                    if let HtmlNode::Element {
                        tag: cell_tag,
                        children: cell_children,
                        ..
                    } = cell
                        && (cell_tag == "th" || cell_tag == "td")
                    {
                        cells.push(render_table_cell(cell_children, ctx, depth + 1));
                    }
                }
                if !cells.is_empty() {
                    rows.push(cells);
                }
            }
            _ => {}
        }
    }
}

/// 渲染表格单元格内容：保留 `<br>`、将普通换行折为空格、并转义 `|` 为 `\|`。
fn render_table_cell(children: &[HtmlNode], ctx: ConvertCtx, depth: usize) -> String {
    let cell_ctx = ConvertCtx {
        in_table_cell: true,
        ..ctx
    };
    let raw = if contains_block_descendant(children, depth + 1) {
        render_block_sequence_owned(children, cell_ctx, depth + 1).join("<br>")
    } else {
        render_inline_nodes(children, cell_ctx, depth + 1)
    };
    finalize_table_cell(&raw)
}

fn finalize_table_cell(raw: &str) -> String {
    let mut collapsed = String::with_capacity(raw.len());
    let mut last_was_space = false;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            if !last_was_space {
                collapsed.push(' ');
                last_was_space = true;
            }
        } else {
            collapsed.push(ch);
            last_was_space = false;
        }
    }
    collapsed.trim().replace('|', "\\|")
}

/// 渲染切片形式的行内节点。
fn render_inline_nodes(nodes: &[HtmlNode], ctx: ConvertCtx, depth: usize) -> String {
    if depth > MAX_DOM_DEPTH || nodes.is_empty() {
        return String::new();
    }
    let refs: Vec<&HtmlNode> = nodes.iter().collect();
    render_inline_slice(&refs, ctx, depth)
}

fn render_inline_slice(nodes: &[&HtmlNode], ctx: ConvertCtx, depth: usize) -> String {
    if depth > MAX_DOM_DEPTH {
        return String::new();
    }
    let mut out = String::new();
    for node in nodes {
        let piece = render_inline_node(node, ctx, depth);
        push_inline_piece(&mut out, &piece);
    }
    out
}

/// 将行内渲染片段安全拼接到缓冲区：
/// - 对硬换行前缀 `"  \n"` 特判：剥离此前多余的普通空格（不触碰 `\n`），再无条件写入 `"  \n"`；
/// - 其他片段消除相邻重复空格与 `<br>` 后的行首空格，同时保留子树首部空格以便外层标记外移。
fn push_inline_piece(out: &mut String, piece: &str) {
    if piece.is_empty() {
        return;
    }
    if let Some(rest) = piece.strip_prefix("  \n") {
        while out.ends_with(' ') {
            out.pop();
        }
        out.push_str("  \n");
        if !rest.is_empty() {
            push_inline_piece(out, rest);
        }
        return;
    }
    let mut slice = piece;
    if out.ends_with('\n') || out.ends_with(' ') {
        slice = slice.trim_start_matches(' ');
    }
    out.push_str(slice);
}

/// 渲染单个行内节点。
fn render_inline_node(node: &HtmlNode, ctx: ConvertCtx, depth: usize) -> String {
    if depth > MAX_DOM_DEPTH {
        return String::new();
    }
    match node {
        HtmlNode::Comment => String::new(),
        HtmlNode::Text(t) => {
            let collapsed = collapse_html_whitespace(t);
            if ctx.in_link_label {
                escape_markdown_link_label(&collapsed)
            } else {
                collapsed
            }
        }
        HtmlNode::Element { tag, children, .. } => {
            if is_ignored_tag(tag) {
                return String::new();
            }
            match tag.as_str() {
                "br" => {
                    if ctx.in_table_cell {
                        "<br>".to_string()
                    } else {
                        "  \n".to_string()
                    }
                }
                "code" => render_inline_code(children, depth + 1),
                "img" => render_image(node),
                "a" => render_link(node, children, ctx, depth + 1),
                "input" => String::new(),
                _ => {
                    let css = parse_inline_css(node.attr("style"));
                    let next_mono = ctx.in_monospace || css.monospace;
                    let tag_bold = matches!(tag.as_str(), "strong" | "b") && css.bold != Some(false);
                    let tag_italic =
                        matches!(tag.as_str(), "em" | "i") && css.italic != Some(false);
                    let tag_strike = matches!(tag.as_str(), "del" | "s" | "strike")
                        && css.strikethrough != Some(false);

                    let add_bold =
                        !ctx.in_bold && (tag_bold || (!next_mono && css.bold == Some(true)));
                    let add_italic =
                        !ctx.in_italic && (tag_italic || (!next_mono && css.italic == Some(true)));
                    let add_strike = !ctx.in_strike
                        && (tag_strike || (!next_mono && css.strikethrough == Some(true)));
                    let add_mark = !ctx.in_mark && tag == "mark";

                    let child_ctx = ConvertCtx {
                        in_monospace: next_mono,
                        in_bold: ctx.in_bold || add_bold,
                        in_italic: ctx.in_italic || add_italic,
                        in_strike: ctx.in_strike || add_strike,
                        in_mark: ctx.in_mark || add_mark,
                        ..ctx
                    };

                    let inner = render_inline_nodes(children, child_ctx, depth + 1);
                    apply_inline_wrappers(&inner, add_bold, add_italic, add_strike, add_mark)
                }
            }
        }
    }
}

/// 按由内到外顺序为行内文本包裹 Markdown 装饰符，并自动将首尾空白外移。
fn apply_inline_wrappers(
    inner: &str,
    bold: bool,
    italic: bool,
    strike: bool,
    mark: bool,
) -> String {
    let mut text = inner.to_string();
    if mark {
        text = wrap_inline_marker(&text, "==");
    }
    if strike {
        text = wrap_inline_marker(&text, "~~");
    }
    if italic {
        text = wrap_inline_marker(&text, "*");
    }
    if bold {
        text = wrap_inline_marker(&text, "**");
    }
    text
}

/// 用指定 Markdown 标记包裹非空正文，并将首尾 ASCII 空白移到标记外侧，避免产出 `** text **`。
fn wrap_inline_marker(inner: &str, marker: &str) -> String {
    let trimmed_start = inner.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let has_leading_ws = trimmed_start.len() < inner.len();
    let trimmed = trimmed_start.trim_end_matches(|c: char| c.is_ascii_whitespace());
    let has_trailing_ws = trimmed.len() < trimmed_start.len();

    if trimmed.is_empty() {
        return if inner.is_empty() {
            String::new()
        } else {
            " ".to_string()
        };
    }

    let leading = if has_leading_ws { " " } else { "" };
    let trailing = if has_trailing_ws { " " } else { "" };
    format!("{leading}{marker}{trimmed}{marker}{trailing}")
}

/// 渲染行内 `<code>`，动态选择比内文最长连续反引号多 1 个的围栏，并在首尾防粘连时补空格。
fn render_inline_code(children: &[HtmlNode], depth: usize) -> String {
    let mut raw = String::new();
    collect_inline_code_text(children, &mut raw, depth);
    let single_line = raw.replace("\r\n", " ").replace(['\r', '\n'], " ");
    if single_line.is_empty() {
        return String::new();
    }

    let k = max_consecutive_backticks(&single_line);
    let ticks = "`".repeat(k + 1);
    let needs_pad = single_line.starts_with('`')
        || single_line.ends_with('`')
        || (single_line.starts_with(' ')
            && single_line.ends_with(' ')
            && single_line.chars().any(|c| c != ' '));

    if needs_pad {
        format!("{ticks} {single_line} {ticks}")
    } else {
        format!("{ticks}{single_line}{ticks}")
    }
}

fn collect_inline_code_text(nodes: &[HtmlNode], out: &mut String, depth: usize) {
    if depth > MAX_DOM_DEPTH {
        return;
    }
    for node in nodes {
        match node {
            HtmlNode::Comment => {}
            HtmlNode::Text(t) => out.push_str(t),
            HtmlNode::Element { tag, children, .. } => {
                if is_ignored_tag(tag) {
                    continue;
                }
                if tag == "br" {
                    out.push(' ');
                } else {
                    collect_inline_code_text(children, out, depth + 1);
                }
            }
        }
    }
}

/// 渲染 `<img>`，自动忽略空/危险 `src` 与 1×1 追踪像素。
fn render_image(node: &HtmlNode) -> String {
    if is_ignored_image(node) {
        return String::new();
    }
    let src = escape_markdown_link_url(node.attr("src").unwrap_or("").trim());
    let alt = node
        .attr("alt")
        .unwrap_or("")
        .replace(['\r', '\n'], " ")
        .trim()
        .replace('[', "\\[")
        .replace(']', "\\]");
    format!("![{alt}]({src})")
}

/// 渲染 `<a>`，过滤空/危险协议 `href`，文本为空或与 `href` 相等时直接输出 `href`。
///
/// 在合法链接内开启 `in_link_label` 仅对纯文本节点转义 `]`，不破坏 `<a><img></a>` 等嵌套语法。
fn render_link(node: &HtmlNode, children: &[HtmlNode], ctx: ConvertCtx, depth: usize) -> String {
    let Some(href) = valid_href(node.attr("href")) else {
        return render_inline_nodes(children, ctx, depth);
    };

    let link_ctx = ConvertCtx {
        in_link_label: true,
        ..ctx
    };
    let raw_text = render_inline_nodes(children, link_ctx, depth);
    let escaped_href = escape_markdown_link_url(href);

    let trimmed_start = raw_text.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let has_leading_ws = trimmed_start.len() < raw_text.len();
    let trimmed = trimmed_start.trim_end_matches(|c: char| c.is_ascii_whitespace());
    let has_trailing_ws = trimmed.len() < trimmed_start.len();

    let leading = if has_leading_ws { " " } else { "" };
    let trailing = if has_trailing_ws { " " } else { "" };

    if trimmed.is_empty() {
        return format!("{leading}{href}{trailing}");
    }
    if trimmed == href || trimmed == escaped_href || trimmed == escape_markdown_link_label(href) {
        return format!("{leading}{href}{trailing}");
    }
    format!("{leading}[{trimmed}]({escaped_href}){trailing}")
}

/// 将普通 HTML 文本中的连续 ASCII 空白与换行符折叠为单个空格（保留排版实体空白字符）。
fn collapse_html_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_ws = false;
    for ch in text.chars() {
        if ch.is_ascii_whitespace() {
            if !last_was_ws {
                out.push(' ');
                last_was_ws = true;
            }
        } else {
            out.push(ch);
            last_was_ws = false;
        }
    }
    out
}

/// 清理标题等必须保持单行的文本，将换行与连续空白折叠为单空格。
fn clean_single_line(text: &str) -> String {
    collapse_html_whitespace(text).trim().to_string()
}

/// 去除单段落首尾空行与空白，采用索引切片避免 O(N²) 头删，并保留段落内部 `<br>` 硬换行双空格。
fn trim_block_inline(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut start = 0usize;
    let mut end = lines.len();
    while start < end && lines[start].trim().is_empty() {
        start += 1;
    }
    while end > start && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    if start >= end {
        return String::new();
    }
    let slice = &lines[start..end];
    let last_ix = slice.len() - 1;
    let mut out = String::with_capacity(text.len());
    for (ix, line) in slice.iter().enumerate() {
        if ix > 0 {
            out.push('\n');
        }
        let cleaned = line.trim_start_matches(' ');
        if ix == last_ix {
            out.push_str(cleaned.trim_end_matches(' '));
        } else {
            out.push_str(cleaned);
        }
    }
    out
}

/// 剥离行首任意层级的 `blockquote` 引用前缀（`> ` / `>`）与缩进空格，供围栏开关状态检测使用。
fn strip_quote_and_indent(mut line: &str) -> &str {
    loop {
        let trimmed = line.trim_start_matches(' ');
        if let Some(after) = trimmed.strip_prefix('>') {
            line = after.strip_prefix(' ').unwrap_or(after);
        } else {
            return trimmed;
        }
    }
}

/// 检测某行是否为反引号围栏开启行，命中时返回围栏反引号长度（`>= 3`）。
fn parse_backtick_fence_open(line: &str) -> Option<usize> {
    let rest = strip_quote_and_indent(line);
    let ticks = rest.bytes().take_while(|&b| b == b'`').count();
    if ticks >= 3 && !rest[ticks..].contains('`') {
        Some(ticks)
    } else {
        None
    }
}

/// 检测某行是否为匹配指定长度的反引号围栏闭合行。
fn is_backtick_fence_close(line: &str, open_ticks: usize) -> bool {
    let rest = strip_quote_and_indent(line);
    let ticks = rest.bytes().take_while(|&b| b == b'`').count();
    ticks >= open_ticks && rest[ticks..].trim().is_empty()
}

/// 规范化最终 Markdown 文本：统一换行符、压缩正文连续空行至最多 1 行、剔除首尾空行，
/// 同时追踪围栏代码块开关状态，原样保留代码块内部所有空行与缩进空白行。
fn normalize_markdown_output(raw: &str) -> String {
    let unified = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = Vec::new();
    let mut prev_blank = false;
    let mut open_fence: Option<usize> = None;

    for line in unified.split('\n') {
        if let Some(ticks) = open_fence {
            lines.push(line);
            prev_blank = false;
            if is_backtick_fence_close(line, ticks) {
                open_fence = None;
            }
            continue;
        }

        if let Some(ticks) = parse_backtick_fence_open(line) {
            lines.push(line);
            prev_blank = false;
            open_fence = Some(ticks);
            continue;
        }

        if line.trim().is_empty() {
            if !lines.is_empty() && !prev_blank {
                lines.push("");
                prev_blank = true;
            }
        } else {
            lines.push(line);
            prev_blank = false;
        }
    }

    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }

    lines.join("\n")
}

/// 判断待粘贴字符串是否为单个合法 URL（支持 `http://`、`https://`、`mailto:`、`ftp://`，大小写不敏感）。
///
/// 要求去首尾空白后非空、不含空白或控制字符，且具备有效主机段（IPv6 闭合 `]` 后仅允许为空或 `:<digits>`，
/// `mailto:` 具备有效 `user@host` 地址）。
pub fn detect_paste_url(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }

    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .or_else(|| lower.strip_prefix("ftp://"))
    {
        if rest.is_empty() || rest.starts_with('/') {
            return None;
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() {
            return None;
        }
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = if let Some(after_bracket) = host_port.strip_prefix('[') {
            let (ipv6_host, after_close) = after_bracket.split_once(']')?;
            if ipv6_host.is_empty()
                || !ipv6_host.contains(':')
                || !ipv6_host
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
            {
                return None;
            }
            if !after_close.is_empty() {
                let port = after_close.strip_prefix(':')?;
                if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
            }
            ipv6_host
        } else if let Some((h, port)) = host_port.split_once(':') {
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            h
        } else {
            host_port
        };
        if host.is_empty() || host.chars().all(|c| c == '.') {
            return None;
        }
        return Some(trimmed);
    }

    if let Some(rest) = lower.strip_prefix("mailto:") {
        let addr = rest.split('?').next().unwrap_or("");
        let (local, domain) = addr.split_once('@')?;
        if local.is_empty() || domain.is_empty() || domain.starts_with('.') || domain.ends_with('.')
        {
            return None;
        }
        return Some(trimmed);
    }

    None
}

/// 判断选中文本自身是否完整构成一个 Markdown 链接或图片（`[...](...)` / `![...](...)`，含 `[](url)`）。
///
/// 严格配对 `[...]` 与 `(...)` 括号层级并要求最终 `)` 恰好闭合在文本末尾，避免误判 `[a](b) 正文 (c)`。
fn is_already_markdown_link(text: &str) -> bool {
    let trimmed = text.trim();
    let inner = trimmed.strip_prefix('!').unwrap_or(trimmed);
    if !inner.starts_with('[') || !inner.ends_with(')') {
        return false;
    }

    let bytes = inner.as_bytes();
    let mut bracket_depth = 0usize;
    let mut close_bracket = None;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'[' => bracket_depth += 1,
            b']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                if bracket_depth == 0 {
                    close_bracket = Some(i);
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }

    let Some(cb) = close_bracket else {
        return false;
    };
    if cb < 1 || bytes.get(cb + 1) != Some(&b'(') {
        return false;
    }

    let mut paren_depth = 0usize;
    let mut close_paren = None;
    let mut j = cb + 1;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => {
                j += 2;
                continue;
            }
            b'(' => paren_depth += 1,
            b')' => {
                paren_depth = paren_depth.saturating_sub(1);
                if paren_depth == 0 {
                    close_paren = Some(j);
                    break;
                }
            }
            _ => {}
        }
        j += 1;
    }

    if close_paren != Some(bytes.len() - 1) {
        return false;
    }
    let url_part = &inner[cb + 2..bytes.len() - 1];
    !url_part.trim().is_empty()
}

impl Document {
    /// 当存在单行非空选区且粘贴内容为合法 URL 时，自动将选区包裹为 `[选区](URL)` 并落标于链接末尾。
    ///
    /// 若选区折叠、包含换行符、光标位于代码块内、选区自身已是 Markdown 链接、或 `raw` 非合法 URL，则不改动文档并返回 `false`。
    pub fn try_paste_url_on_selection(&mut self, raw: &str) -> bool {
        if self.is_loading_full || self.selection.is_collapsed() {
            return false;
        }
        let Some(url) = detect_paste_url(raw) else {
            return false;
        };
        if matches!(
            self.active_block_index().and_then(|ix| self.blocks.get(ix)),
            Some(b) if matches!(b.kind, BlockKind::CodeBlock { .. })
        ) {
            return false;
        }

        let range = self
            .buffer
            .clamp_range_to_char_boundary(self.selection.range());
        if range.is_empty() {
            return false;
        }
        let selected = self.buffer.slice_string(range.clone());
        if selected.is_empty() || selected.contains('\n') || selected.contains('\r') {
            return false;
        }
        if is_already_markdown_link(&selected) {
            return false;
        }

        let escaped_label = escape_markdown_link_label(&selected);
        let escaped_url = escape_markdown_link_url(url);
        let replacement = format!("[{escaped_label}]({escaped_url})");
        let end_pos = range.start + replacement.len();
        self.replace_range_with_selection(range, &replacement, Selection::collapsed(end_pos));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::{MAX_HTML_NESTING_DEPTH, decode_html_entities};

    #[test]
    fn html_typography_entities_decode_completely() {
        let decoded = decode_html_entities(
            "&lsquo;a&rsquo; &ldquo;b&rdquo; &bull; &middot; &trade; A&ensp;B&emsp;C&thinsp;D",
        );
        assert_eq!(decoded, "‘a’ “b” • · ™ A\u{2002}B\u{2003}C\u{2009}D");

        let md = html_to_markdown(
            "<p>&lsquo;单&rsquo;&ldquo;双&rdquo;&bull;&middot;&trade;A&ensp;B&emsp;C&thinsp;D</p>",
        );
        assert_eq!(md, "‘单’“双”•·™A\u{2002}B\u{2003}C\u{2009}D");
    }

    #[test]
    fn semantic_rich_detection_handles_css_styles_and_ide_monospace_containers() {
        // 飞书 / Notion / Word 常用内联 CSS 样式在非等宽容器中视为语义富文本
        let feishu = r#"<p>普通 <span style="font-weight: 700">加粗</span> 与 <span style="font-style: italic">斜体</span> 与 <span style="text-decoration: line-through">删除</span></p>"#;
        let nodes = parse_html_nodes(feishu);
        assert!(is_semantic_rich_html(&nodes));
        let md = html_to_markdown_if_rich(feishu).expect("非等宽 CSS 富文本应成功转换");
        assert_eq!(md, "普通 **加粗** 与 *斜体* 与 ~~删除~~");

        // 600..=900 且带 !important 命中，500 与空 span 不命中
        assert_eq!(
            html_to_markdown_if_rich(r#"<span style="font-weight:600 !important">半粗</span>"#)
                .as_deref(),
            Some("**半粗**")
        );
        assert_eq!(
            html_to_markdown_if_rich(r#"<span style="font-weight:500">中等</span>"#),
            None
        );
        assert_eq!(
            html_to_markdown_if_rich(r#"<span style="font-weight:bold">   </span>"#),
            None
        );

        // VS Code / JetBrains 等宽容器（含无空格变体与精确 Hack 字体）即便带粗体/斜体 span 也退回纯文本
        for family in [
            "'JetBrains Mono', monospace",
            "SFMono, sans-serif",
            "FiraCode",
            "Inconsolata",
            "'IBM Plex Mono'",
            "'Ubuntu Mono'",
            "Hack, sans-serif",
        ] {
            let ide_html = format!(
                r#"<div style="font-family: {family};"><div><span style="font-weight:bold;">pub</span> <span style="font-style:italic;">// note</span></div></div>"#
            );
            assert!(
                !is_semantic_rich_html(&parse_html_nodes(&ide_html)),
                "等宽字体 {family} 不应误判为富文本"
            );
            assert_eq!(html_to_markdown_if_rich(&ide_html), None);
        }

        // 非等宽字体名含 "hack" 子串（如 "LifeHack Sans"）不应误判为等宽代码容器
        let non_mono_hack =
            r#"<div style="font-family: 'LifeHack Sans', sans-serif;"><span style="font-weight:bold;">重点</span></div>"#;
        assert_eq!(
            html_to_markdown_if_rich(non_mono_hack).as_deref(),
            Some("**重点**")
        );

        // 仅含危险链接、追踪像素（含 style 1px×1px 与 javascript: src）或被忽略子树中的标签不应判定为富文本
        let fake_rich = r#"<html><head><title>T</title></head><body><!-- comment --><noscript><strong>no</strong></noscript><template><h1>tpl</h1></template><svg><text>svg</text></svg><a href="JavaScript:alert(1)">click</a><img src="t.gif" width="1" height="1" /><img src="t2.gif" style="width: 1px; height: 1px;" /><img src="javascript:alert(1)" /><img src="" alt="empty" /><div>plain</div></body></html>"#;
        assert!(!is_semantic_rich_html(&parse_html_nodes(fake_rich)));
        assert_eq!(html_to_markdown_if_rich(fake_rich), None);
    }

    #[test]
    fn explicit_normal_styles_and_empty_format_tags_do_not_trigger_rich_formatting() {
        // Google Docs 外层 `<b style="font-weight:normal">` 不应被当成加粗，也不应单独触发富文本判定
        let gdocs_plain = r#"<b style="font-weight:normal;">普通正文</b>"#;
        assert!(!is_semantic_rich_html(&parse_html_nodes(gdocs_plain)));
        assert_eq!(html_to_markdown_if_rich(gdocs_plain), None);
        assert_eq!(html_to_markdown(gdocs_plain), "普通正文");

        let normal_italic = r#"<i style="font-style: normal;">常规文字</i>"#;
        assert!(!is_semantic_rich_html(&parse_html_nodes(normal_italic)));
        assert_eq!(html_to_markdown(normal_italic), "常规文字");

        let normal_weight_num = r#"<strong style="font-weight: 400;">非粗体</strong>"#;
        assert!(!is_semantic_rich_html(&parse_html_nodes(normal_weight_num)));
        assert_eq!(html_to_markdown(normal_weight_num), "非粗体");

        // 空图标标签 `<i class="icon"></i>`、空 `<strong></strong>`、空 `<h1> </h1>` 不触发富文本误判
        let icon_only = r#"<div><i class="fa fa-star"></i><span>普通文字</span><strong> </strong><h1>  </h1></div>"#;
        assert!(!is_semantic_rich_html(&parse_html_nodes(icon_only)));
        assert_eq!(html_to_markdown_if_rich(icon_only), None);
    }

    #[test]
    fn html_without_body_and_non_block_wrappers_preserve_block_structure() {
        // C1: 无 `<body>` 的 `<html>` 保留完整标题/代码块/段落结构
        let no_body =
            "<html><h1>标题</h1><pre><code>let x = 1;</code></pre><p>正文</p></html>";
        assert_eq!(
            html_to_markdown_if_rich(no_body).as_deref(),
            Some("# 标题\n\n```\nlet x = 1;\n```\n\n正文")
        );

        // C1: Google Docs `<b style="font-weight:normal">` 包裹多个 `<p>` 透明展开且不套 `**`
        let gdocs_blocks = r#"<b style="font-weight:normal"><p>段1</p><p>段2</p></b>"#;
        assert_eq!(html_to_markdown(gdocs_blocks), "段1\n\n段2");

        // C1: `<div><span><h1>标题</h1><p>正文</p></span></div>` 展开非块容器保留子块
        let span_wrapped = "<div><span><h1>标题</h1><p>正文</p></span></div>";
        assert_eq!(
            html_to_markdown_if_rich(span_wrapped).as_deref(),
            Some("# 标题\n\n正文")
        );
    }

    #[test]
    fn br_after_whitespace_or_newline_preserves_markdown_hard_break() {
        // I1: `<br>` 前有换行或空格时仍输出规范的双空格硬换行 `"  \n"`
        assert_eq!(
            html_to_markdown("<p>第一行\n<br/>第二行</p>"),
            "第一行  \n第二行"
        );
        assert_eq!(
            html_to_markdown("<p>第一行 <br>第二行</p>"),
            "第一行  \n第二行"
        );
        assert_eq!(
            html_to_markdown("<p>第一行   <br />   第二行</p>"),
            "第一行  \n第二行"
        );
        assert_eq!(
            html_to_markdown("<p>第一行 <span><br>第二行</span></p>"),
            "第一行  \n第二行"
        );
    }

    #[test]
    fn deeply_nested_and_malformed_html_never_overflows_stack_or_panics() {
        // I2: 1500 层深嵌套 HTML 解析深度受 `MAX_HTML_NESTING_DEPTH` 限制，零 panic、无栈溢出
        let deep = format!(
            "{}核心文本{}",
            "<div>".repeat(1500),
            "</div>".repeat(1500)
        );
        let nodes = parse_html_nodes(&deep);
        fn measure_depth(nodes: &[HtmlNode]) -> usize {
            nodes
                .iter()
                .map(|n| match n {
                    HtmlNode::Element { children, .. } => 1 + measure_depth(children),
                    _ => 0,
                })
                .max()
                .unwrap_or(0)
        }
        assert!(measure_depth(&nodes) <= MAX_HTML_NESTING_DEPTH);
        assert_eq!(html_to_markdown(&deep), "核心文本");

        // 外层含语义标签且内层 1500 层嵌套同样安全转换并保留正文
        let deep_rich = format!(
            "<h1>标题</h1>{}<p>正文</p>{}",
            "<div>".repeat(1500),
            "</div>".repeat(1500)
        );
        let md = html_to_markdown_if_rich(&deep_rich).expect("深嵌套富文本应安全转换");
        assert!(md.contains("# 标题"));
        assert!(md.contains("正文"));

        // 未闭合与交叉错配 HTML 零 panic
        let malformed = format!(
            "{}<b><i>交叉</b><p>未闭合<span>内容{}",
            "<div>".repeat(1200),
            "</unknown>".repeat(50)
        );
        let out = html_to_markdown(&malformed);
        assert!(out.contains("交叉"));
        assert!(out.contains("内容"));

        // 外部直接构造超出 `MAX_DOM_DEPTH` 的深树传给 `is_semantic_rich_html` 也被深度守卫安全截断
        let mut manual = HtmlNode::Element {
            tag: "strong".to_string(),
            attrs: Vec::new(),
            children: vec![HtmlNode::Text("深层".to_string())],
        };
        for _ in 0..400 {
            manual = HtmlNode::Element {
                tag: "div".to_string(),
                attrs: Vec::new(),
                children: vec![manual],
            };
        }
        assert!(!is_semantic_rich_html(&[manual]));
    }

    #[test]
    fn inline_formatting_moves_boundary_whitespace_and_handles_code_backticks() {
        let md = html_to_markdown(
            "<p>前<strong> 加粗 </strong>中<em>   </em><strong><b>不重复</b></strong><span style=\"font-weight:bold;font-style:italic\">粗斜</span></p>",
        );
        assert_eq!(md, "前 **加粗** 中 **不重复*****粗斜***");

        assert_eq!(
            html_to_markdown("<p>A<strong> B </strong>C</p>"),
            "A **B** C"
        );
        assert_eq!(
            html_to_markdown("<p><strong><b>嵌套</b></strong></p>"),
            "**嵌套**"
        );
        assert_eq!(html_to_markdown("<p><em>  </em></p>"), "");

        // 行内 code 动态反引号及首尾防粘连空格
        assert_eq!(html_to_markdown("<p><code>foo</code></p>"), "`foo`");
        assert_eq!(html_to_markdown("<p><code>`a`</code></p>"), "`` `a` ``");
        assert_eq!(
            html_to_markdown("<p><code>a ``b`` c</code></p>"),
            "```a ``b`` c```"
        );
        assert_eq!(html_to_markdown("<p><code> a </code></p>"), "`  a  `");
    }

    #[test]
    fn links_images_and_tracking_pixels_convert_safely() {
        let html = r#"<p>
            <a href="javascript:alert(1)">危险</a>
            <a href="  JaVa\tScRiPt:void(0)">绕过</a>
            <a href="">空链</a>
            <a href="https://empty.test"></a>
            <a href="https://same.test">https://same.test</a>
            <a href="https://wiki.test/Rust_(lang)">Rust</a>
            <a href="https://escape.test/a&#10;b">foo]bar</a>
            <a href="https://imglink.test"><img src="logo.png" alt="Logo" /></a>
            <img src="pixel.gif" width="1" height="1" alt="track" />
            <img src="pixel2.gif" style="width:1px;height:1px" alt="track2" />
            <img src="javascript:alert(1)" alt="bad" />
            <img src="" alt="missing" />
            <img src="dir/img(1).png" alt="配图" />
        </p>"#;
        let md = html_to_markdown(html);
        assert!(md.contains("危险"));
        assert!(!md.contains("javascript:"));
        assert!(md.contains("绕过"));
        assert!(md.contains("空链"));
        assert!(md.contains("https://empty.test"));
        assert!(md.contains("https://same.test"));
        assert!(!md.contains("[https://same.test]"));
        assert!(md.contains("[Rust](https://wiki.test/Rust_%28lang%29)"));
        assert!(md.contains(r"[foo\]bar](https://escape.test/ab)"));
        assert!(md.contains("[![Logo](logo.png)](https://imglink.test)"));
        assert!(!md.contains("pixel.gif"));
        assert!(!md.contains("pixel2.gif"));
        assert!(!md.contains("missing"));
        assert!(md.contains("![配图](dir/img%281%29.png)"));
    }

    #[test]
    fn code_fences_lists_blockquotes_tables_and_hr_edge_cases() {
        // 动态围栏长度（代码内含 ``` -> 使用 ````）与 data-lang 语言提取
        let pre_html = "<pre data-lang=\"md\">```rust\nlet a = 1;\n```</pre>";
        assert_eq!(
            html_to_markdown(pre_html),
            "````md\n```rust\nlet a = 1;\n```\n````"
        );

        let lang_class_html = "<pre><code class=\"hljs lang-ts\">const n = 1;</code></pre>";
        assert_eq!(html_to_markdown(lang_class_html), "```ts\nconst n = 1;\n```");

        // I4: 围栏代码块内部的双空行必须完整保留，不得被 normalize_markdown_output 压缩
        let py_double_blank =
            "<pre><code class=\"language-python\">def a():\n    pass\n\n\ndef b():\n    pass</code></pre>";
        assert_eq!(
            html_to_markdown(py_double_blank),
            "```python\ndef a():\n    pass\n\n\ndef b():\n    pass\n```"
        );

        // blockquote 内的代码块同样保留双空行
        let quoted_py =
            "<blockquote><pre><code>def a():\n    pass\n\n\ndef b():\n    pass</code></pre></blockquote>";
        assert_eq!(
            html_to_markdown(quoted_py),
            "> ```\n> def a():\n>     pass\n>\n>\n> def b():\n>     pass\n> ```"
        );

        // 小项: `<pre>` 紧邻开标签的单个前导 `\n` 剥离 & `<div>` 行容器空行保留且不叠加多余空行
        let leading_nl_pre = "<pre><code>\nfn main() {}\n</code></pre>";
        assert_eq!(html_to_markdown(leading_nl_pre), "```\nfn main() {}\n```");

        let div_lines_pre = "<pre><div>a</div><div></div><div>b</div></pre>";
        assert_eq!(html_to_markdown(div_lines_pre), "```\na\n\nb\n```");

        let formatted_div_lines_pre =
            "<pre>\n  <div>a</div>\n  <div></div>\n  <div>b</div>\n</pre>";
        assert_eq!(
            html_to_markdown(formatted_div_lines_pre),
            "```\na\n\nb\n```"
        );

        // 有序列表 start 属性、三层嵌套与任务列表（含 <p> 包裹）
        let list_html = r#"
            <ol start="5">
                <li>五</li>
                <li>六<ul><li>子项<ul><li>孙项</li></ul></li></ul></li>
            </ol>
            <ul>
                <li><input type="checkbox" /> 待办</li>
                <li><p><input type="checkbox" checked /> 已办</p></li>
            </ul>
        "#;
        let list_md = html_to_markdown(list_html);
        assert!(list_md.contains("5. 五\n6. 六\n  - 子项\n    - 孙项"));
        assert!(list_md.contains("- [ ] 待办\n- [x] 已办"));

        // 多段引用与嵌套引用
        let quote_html =
            "<blockquote><p>段一</p><p>段二</p><blockquote><p>内层</p></blockquote></blockquote>";
        assert_eq!(
            html_to_markdown(quote_html),
            "> 段一\n>\n> 段二\n>\n> > 内层"
        );

        // 不等列表格补齐、tfoot 支持与 <hr> 及正文空行压缩
        let table_html = r#"
            <table>
                <thead><tr><th>H1</th></tr></thead>
                <tbody><tr><td>A|B</td><td>C</td><td>D</td></tr></tbody>
                <tfoot><tr><td>末行</td></tr></tfoot>
            </table>
            <hr />
            <p></p>
            <p>尾段</p>
        "#;
        let table_md = html_to_markdown(table_html);
        assert!(
            table_md
                .contains("| H1 |  |  |\n| --- | --- | --- |\n| A\\|B | C | D |\n| 末行 |  |  |")
        );
        assert!(table_md.contains("\n\n---\n\n尾段"));
        assert!(!table_md.contains("\n\n\n"));
    }

    #[test]
    fn detect_paste_url_and_selection_wrapping_edge_cases() {
        // 合法 URL
        assert_eq!(
            detect_paste_url("  HTTP://LOCALHOST:8080/api?x=1  "),
            Some("HTTP://LOCALHOST:8080/api?x=1")
        );
        assert_eq!(
            detect_paste_url("ftp://files.example.org/pub.tar.gz"),
            Some("ftp://files.example.org/pub.tar.gz")
        );
        assert_eq!(
            detect_paste_url("mailto:dev@zeroview.dev?subject=hi"),
            Some("mailto:dev@zeroview.dev?subject=hi")
        );
        assert_eq!(
            detect_paste_url("https://[::1]:8443/path"),
            Some("https://[::1]:8443/path")
        );
        assert_eq!(
            detect_paste_url("https://[::1]/path"),
            Some("https://[::1]/path")
        );

        // 非法 URL（含 IPv6 尾随垃圾与非法端口）
        for bad in [
            "",
            "   ",
            "https://",
            "https:///only-path",
            "http://...",
            "http://localhost:abc/path",
            "https://[::1]garbage/path",
            "https://[::1]:abc/path",
            "https://[::1]:/path",
            "ftp://",
            "mailto:no-at-sign",
            "mailto:@example.com",
            "mailto:user@",
            "javascript:alert(1)",
            "https://a.com/foo bar",
            "https://a.com/foo\tbar",
            "https://a.com\x07",
        ] {
            assert_eq!(detect_paste_url(bad), None, "不应判定为合法 URL: {bad:?}");
        }

        // 折叠选区不触发
        let mut doc = Document::new(1, "hello world", None);
        doc.set_cursor(5, false);
        assert!(!doc.try_paste_url_on_selection("https://zeroview.dev"));

        // 多行选区不触发
        let mut multi = Document::new(2, "line1\nline2", None);
        multi.selection = Selection::new(0, multi.buffer.len_bytes());
        assert!(!multi.try_paste_url_on_selection("https://zeroview.dev"));

        // 选区本身已是 Markdown 链接（含空文本 `[](https://old.dev)`）时不嵌套包裹
        let mut linked = Document::new(3, "看 [官网](https://old.dev) 吧", None);
        let l_start = linked.buffer.text().find('[').unwrap();
        let l_end = linked.buffer.text().find(')').unwrap() + 1;
        linked.selection = Selection::new(l_start, l_end);
        assert!(!linked.try_paste_url_on_selection("https://new.dev"));
        assert_eq!(linked.buffer.text(), "看 [官网](https://old.dev) 吧");

        let mut empty_label_link = Document::new(31, "[](https://old.dev)", None);
        empty_label_link.selection = Selection::new(0, empty_label_link.buffer.len_bytes());
        assert!(!empty_label_link.try_paste_url_on_selection("https://new.dev"));
        assert_eq!(empty_label_link.buffer.text(), "[](https://old.dev)");

        // I3: `[a](b) 正文 (c)` 不是单个完整链接，不应被 `is_already_markdown_link` 误判
        assert!(!is_already_markdown_link("[a](b) 正文 (c)"));
        assert!(is_already_markdown_link("[](https://old.dev)"));
        assert!(is_already_markdown_link(
            "[Rust](https://en.wikipedia.org/wiki/Rust_(lang))"
        ));

        // I3: 选区含未转义 `]` 与已转义 `\]`，仅转义未转义 `]` 防止破损且不二次转义
        let mut bracket_doc = Document::new(32, "foo]bar 与 baz\\]qux", None);
        bracket_doc.selection = Selection::new(0, bracket_doc.buffer.len_bytes());
        assert!(bracket_doc.try_paste_url_on_selection("https://zeroview.dev"));
        assert_eq!(
            bracket_doc.buffer.text(),
            r"[foo\]bar 与 baz\]qux](https://zeroview.dev)"
        );
        assert_eq!(bracket_doc.cursor_byte(), bracket_doc.buffer.len_bytes());

        // I3: 选区含多字节中文/Emoji 及非 UTF-8 字符边界的脏偏移也能安全钳位成链
        let mut utf8_doc = Document::new(33, "前缀 中文🚀文档 后缀", None);
        let raw_start = utf8_doc.buffer.text().find("中文").unwrap();
        let raw_end = raw_start + "中文🚀文档".len();
        // 故意将偏移落在多字节字符内部，校验 clamp_range_to_char_boundary 与落标一致性
        utf8_doc.selection = Selection::new(raw_start + 1, raw_end - 1);
        assert!(utf8_doc.try_paste_url_on_selection("https://zeroview.dev"));
        let text = utf8_doc.buffer.text();
        assert!(text.contains("](https://zeroview.dev)"));
        assert!(utf8_doc.selection.is_collapsed());
        let after_link = text.find("](https://zeroview.dev)").unwrap()
            + "](https://zeroview.dev)".len();
        assert_eq!(utf8_doc.cursor_byte(), after_link);

        // 反向选区 + URL 含括号自动转义 + 光标落至末尾 + 可单步撤销
        let mut rev = Document::new(4, "学习 Rust 指南", None);
        let r_start = rev.buffer.text().find("Rust").unwrap();
        let r_end = r_start + "Rust".len();
        rev.selection = Selection::new(r_end, r_start);
        assert!(rev.try_paste_url_on_selection(
            "  https://en.wikipedia.org/wiki/Rust_(programming_language)  "
        ));
        let expected =
            "学习 [Rust](https://en.wikipedia.org/wiki/Rust_%28programming_language%29) 指南";
        assert_eq!(rev.buffer.text(), expected);
        assert!(rev.selection.is_collapsed());
        let expected_cursor = expected.find(" 指南").unwrap();
        assert_eq!(rev.cursor_byte(), expected_cursor);

        assert!(rev.undo());
        assert_eq!(rev.buffer.text(), "学习 Rust 指南");
    }
}
