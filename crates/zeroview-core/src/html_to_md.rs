//! 无头 HTML→Markdown 富文本转换器、IDE 纯代码剪贴板启发式识别与选字贴 URL 自动成链。

use crate::buffer::Selection;
use crate::document::Document;
use crate::html::{HtmlNode, parse_html_nodes};
use crate::markdown::BlockKind;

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
        "h1" | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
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
    bold: bool,
    italic: bool,
    strikethrough: bool,
    monospace: bool,
}

/// 解析 HTML 节点的 `style` 属性，提取加粗、斜体、删除线与等宽字体信息。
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
            "font-family" => {
                if is_monospace_font_family(val_clean) {
                    parsed.monospace = true;
                }
            }
            "font-weight" => {
                if val_clean == "bold" || val_clean == "bolder" {
                    parsed.bold = true;
                } else if let Ok(weight) = val_clean.parse::<u32>()
                    && (600..=900).contains(&weight)
                {
                    parsed.bold = true;
                }
            }
            "font-style" => {
                if val_clean == "italic"
                    || val_clean == "oblique"
                    || val_clean.starts_with("oblique ")
                {
                    parsed.italic = true;
                }
            }
            "text-decoration" | "text-decoration-line"
                if val_clean.split_whitespace().any(|t| t == "line-through") =>
            {
                parsed.strikethrough = true;
            }
            _ => {}
        }
    }

    parsed
}

/// 判断 CSS `font-family` 值是否指向等宽代码字体。
fn is_monospace_font_family(val_lower: &str) -> bool {
    const MONO_HINTS: &[&str] = &[
        "monospace",
        "ui-monospace",
        "menlo",
        "monaco",
        "consolas",
        "courier",
        "fira code",
        "jetbrains mono",
        "source code pro",
        "sf mono",
        "cascadia",
        "hack",
        "dejavu sans mono",
    ];
    MONO_HINTS.iter().any(|hint| val_lower.contains(hint))
}

/// 若文档中存在 `<body>` 节点则优先提取其子树，否则直接返回原始节点切片。
fn extract_body_nodes(nodes: &[HtmlNode]) -> &[HtmlNode] {
    find_body_children(nodes).unwrap_or(nodes)
}

fn find_body_children(nodes: &[HtmlNode]) -> Option<&[HtmlNode]> {
    for node in nodes {
        if let HtmlNode::Element { tag, children, .. } = node {
            if tag == "body" {
                return Some(children.as_slice());
            }
            if !is_ignored_tag(tag)
                && let Some(found) = find_body_children(children)
            {
                return Some(found);
            }
        }
    }
    None
}

/// 过滤无效或危险的 `href`（空值或 `javascript:` 伪协议）。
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

/// 将 Markdown 链接目标中的 `(` `)` 转义为 `%28` / `%29`（并编码意外空白）。
fn escape_markdown_link_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            ' ' => out.push_str("%20"),
            _ => out.push(ch),
        }
    }
    out
}

/// 解析类似 `"1"`、`"1px"` 的 HTML 尺寸属性值。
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

/// 判断图片是否为空 `src` 或 `1x1` / `0` 尺寸追踪像素。
fn is_ignored_image(node: &HtmlNode) -> bool {
    let Some(src) = node.attr("src").map(str::trim) else {
        return true;
    };
    if src.is_empty() {
        return true;
    }
    let width = node.attr("width").and_then(parse_px_dimension);
    let height = node.attr("height").and_then(parse_px_dimension);
    matches!(
        (width, height),
        (Some(0), _) | (_, Some(0)) | (Some(1), Some(1))
    )
}

/// 检查子树中是否存在任意非空白可见文本（用于过滤空样式 `<span>` 误判）。
fn has_non_whitespace_text(nodes: &[HtmlNode]) -> bool {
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
                if has_non_whitespace_text(children) {
                    return true;
                }
            }
        }
    }
    false
}

/// 判断解析后的 HTML DOM 树是否包含真正的富文本语义结构。
///
/// - 命中标题、强调、链接、图片、列表、引用、代码块、表格、分割线等语义标签返回 `true`；
/// - 飞书/Notion/Word 常用的内联 `font-weight: bold/600..900`、`font-style: italic` 或
///   `text-decoration: line-through` 仅在非等宽代码容器内返回 `true`；
/// - 典型 IDE（VS Code / JetBrains / 终端）复制的扁平 `div` + 等宽字体 + 纯着色 `span` 返回 `false`。
pub fn is_semantic_rich_html(nodes: &[HtmlNode]) -> bool {
    let root = extract_body_nodes(nodes);
    has_semantic_rich_node(root, false)
}

fn has_semantic_rich_node(nodes: &[HtmlNode], in_monospace: bool) -> bool {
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
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "strong" | "b" | "em" | "i" | "del" | "s"
            | "strike" | "mark" | "ul" | "ol" | "li" | "blockquote" | "pre" | "code" | "table"
            | "hr" => return true,
            "a" if valid_href(node.attr("href")).is_some() => return true,
            "img" if !is_ignored_image(node) => return true,
            _ => {}
        }

        if !next_mono
            && (css.bold || css.italic || css.strikethrough)
            && has_non_whitespace_text(children)
        {
            return true;
        }

        if has_semantic_rich_node(children, next_mono) {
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
    let blocks = render_block_sequence(root, ConvertCtx::default());
    normalize_markdown_output(&blocks.join("\n\n"))
}

/// 按块级流渲染节点序列，自动合并相邻行内节点为段落并展开嵌套通用容器。
fn render_block_sequence(nodes: &[HtmlNode], ctx: ConvertCtx) -> Vec<String> {
    let mut blocks: Vec<String> = Vec::new();
    let mut inline_buf: Vec<&HtmlNode> = Vec::new();

    for node in nodes {
        match node {
            HtmlNode::Comment => {}
            HtmlNode::Text(_) => inline_buf.push(node),
            HtmlNode::Element { tag, .. } => {
                if is_ignored_tag(tag) {
                    continue;
                }
                if is_block_tag(tag) {
                    flush_inline_block(&mut inline_buf, ctx, &mut blocks);
                    render_block_element(node, ctx, &mut blocks);
                } else {
                    inline_buf.push(node);
                }
            }
        }
    }

    flush_inline_block(&mut inline_buf, ctx, &mut blocks);
    blocks
}

/// 将累积的连续行内节点冲刷为一个独立的 Markdown 段落块。
fn flush_inline_block(inline_buf: &mut Vec<&HtmlNode>, ctx: ConvertCtx, blocks: &mut Vec<String>) {
    if inline_buf.is_empty() {
        return;
    }
    let rendered = render_inline_slice(inline_buf, ctx);
    inline_buf.clear();
    let cleaned = trim_block_inline(&rendered);
    if !cleaned.is_empty() {
        blocks.push(cleaned);
    }
}

/// 渲染单个块级 HTML 元素，并把产生的 Markdown 块追加到 `blocks`。
fn render_block_element(node: &HtmlNode, ctx: ConvertCtx, blocks: &mut Vec<String>) {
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
            let raw = render_inline_nodes(children, child_ctx);
            let title = clean_single_line(&raw);
            if !title.is_empty() {
                blocks.push(format!("{} {title}", "#".repeat(level)));
            }
        }
        "hr" => {
            blocks.push("---".to_string());
        }
        "pre" => {
            blocks.push(render_pre_block(node));
        }
        "blockquote" => {
            let inner = render_block_sequence(children, child_ctx).join("\n\n");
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
            let list_md = render_list(children, false, 1, child_ctx);
            if !list_md.is_empty() {
                blocks.push(list_md);
            }
        }
        "ol" => {
            let start = node
                .attr("start")
                .and_then(|s| s.trim().parse::<usize>().ok())
                .unwrap_or(1);
            let list_md = render_list(children, true, start, child_ctx);
            if !list_md.is_empty() {
                blocks.push(list_md);
            }
        }
        "li" => {
            // 孤立 `<li>` 兜底按无序列表单项处理。
            let item = render_list_item(children, "- ", child_ctx);
            if !item.is_empty() {
                blocks.push(item);
            }
        }
        "table" => {
            if let Some(table_md) = render_table(children, child_ctx) {
                blocks.push(table_md);
            }
        }
        // 段落与通用块容器：如果内部嵌套了块级元素则平铺子块，否则按单段渲染并尊重块级 CSS 内联样式。
        _ => {
            if contains_block_child(children) {
                let nested = render_block_sequence(children, child_ctx);
                blocks.extend(nested);
            } else {
                let raw = render_styled_container_inline(children, css, ctx);
                let cleaned = trim_block_inline(&raw);
                if !cleaned.is_empty() {
                    blocks.push(cleaned);
                }
            }
        }
    }
}

/// 判断直接子节点中是否包含任意块级元素。
fn contains_block_child(nodes: &[HtmlNode]) -> bool {
    nodes.iter().any(|n| match n {
        HtmlNode::Element { tag, .. } if !is_ignored_tag(tag) => is_block_tag(tag),
        _ => false,
    })
}

/// 渲染带内联 CSS 样式的容器内容（用于 `p`/`div` 无子块时保留粗体/斜体/删除线）。
fn render_styled_container_inline(
    children: &[HtmlNode],
    css: InlineCssStyle,
    ctx: ConvertCtx,
) -> String {
    let next_mono = ctx.in_monospace || css.monospace;
    let add_bold = !ctx.in_bold && !next_mono && css.bold;
    let add_italic = !ctx.in_italic && !next_mono && css.italic;
    let add_strike = !ctx.in_strike && !next_mono && css.strikethrough;

    let inner_ctx = ConvertCtx {
        in_monospace: next_mono,
        in_bold: ctx.in_bold || add_bold,
        in_italic: ctx.in_italic || add_italic,
        in_strike: ctx.in_strike || add_strike,
        ..ctx
    };

    let inner = render_inline_nodes(children, inner_ctx);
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
fn render_pre_block(pre_node: &HtmlNode) -> String {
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
        collect_pre_text(code_children, &mut raw_code);
    } else {
        collect_pre_text(children, &mut raw_code);
    }

    let normalized = raw_code.replace("\r\n", "\n").replace('\r', "\n");
    let code = normalized.strip_suffix('\n').unwrap_or(&normalized);
    let fence_len = max_consecutive_backticks(code).max(2) + 1;
    let fence = "`".repeat(fence_len);

    if code.is_empty() {
        format!("{fence}{lang}\n{fence}")
    } else {
        format!("{fence}{lang}\n{code}\n{fence}")
    }
}

/// 递归收集 `<pre>` 内部原始文本，保留缩进与换行并将 `<br>` 转为 `\n`。
fn collect_pre_text(nodes: &[HtmlNode], out: &mut String) {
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
                let before_len = out.len();
                collect_pre_text(children, out);
                if is_line_wrapper
                    && idx + 1 < nodes.len()
                    && out.len() > before_len
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
            }
        }
    }
}

/// 渲染 `<ul>` 或 `<ol>` 列表，支持多层嵌套、`ol[start]` 与任务列表复选框。
fn render_list(nodes: &[HtmlNode], ordered: bool, start: usize, ctx: ConvertCtx) -> String {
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
                let rendered = render_list_item(children, &marker, ctx);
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
                let nested = render_list(children, false, 1, nested_ctx);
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
                let nested = render_list(children, true, nested_start, nested_ctx);
                if !nested.is_empty() {
                    lines.push(nested);
                }
            }
            _ => {}
        }
    }

    lines.join("\n")
}

/// 检测节点列表中开头的 `<input type="checkbox">` 并返回 `(是否勾选, 剔除该复选框后的克隆节点)`。
fn strip_leading_checkbox(nodes: &[HtmlNode]) -> Option<(bool, Vec<HtmlNode>)> {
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
        && let Some((checked, inner_rest)) = strip_leading_checkbox(children)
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

/// 渲染单个 `<li>` 列表项，支持任务复选框、多块正文与任意层嵌套子列表。
fn render_list_item(children: &[HtmlNode], default_marker: &str, ctx: ConvertCtx) -> String {
    let (marker, owned_children);
    let effective_children: &[HtmlNode] =
        if let Some((checked, stripped)) = strip_leading_checkbox(children) {
            marker = if checked { "- [x] " } else { "- [ ] " };
            owned_children = stripped;
            &owned_children
        } else {
            marker = default_marker;
            children
        };

    let indent = "  ".repeat(ctx.list_depth);
    let cont_indent = format!("{indent}  ");

    // 按顺序切分普通内容块与嵌套子列表，以保持原文段落与子列表顺序。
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
        let cloned: Vec<HtmlNode> = pending.iter().map(|n| (*n).clone()).collect();
        pending.clear();
        for blk in render_block_sequence(&cloned, ctx) {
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
                    render_list(sub_children, true, start, nested_ctx)
                } else {
                    render_list(sub_children, false, 1, nested_ctx)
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
fn render_table(children: &[HtmlNode], ctx: ConvertCtx) -> Option<String> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    collect_table_rows(children, ctx, &mut rows);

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
fn collect_table_rows(nodes: &[HtmlNode], ctx: ConvertCtx, rows: &mut Vec<Vec<String>>) {
    for node in nodes {
        let HtmlNode::Element { tag, children, .. } = node else {
            continue;
        };
        if is_ignored_tag(tag) {
            continue;
        }
        match tag.as_str() {
            "thead" | "tbody" | "tfoot" => collect_table_rows(children, ctx, rows),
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
                        cells.push(render_table_cell(cell_children, ctx));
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
fn render_table_cell(children: &[HtmlNode], ctx: ConvertCtx) -> String {
    let cell_ctx = ConvertCtx {
        in_table_cell: true,
        ..ctx
    };
    let raw = if contains_block_child(children) {
        render_block_sequence(children, cell_ctx).join("<br>")
    } else {
        render_inline_nodes(children, cell_ctx)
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
fn render_inline_nodes(nodes: &[HtmlNode], ctx: ConvertCtx) -> String {
    let refs: Vec<&HtmlNode> = nodes.iter().collect();
    render_inline_slice(&refs, ctx)
}

fn render_inline_slice(nodes: &[&HtmlNode], ctx: ConvertCtx) -> String {
    let mut out = String::new();
    for node in nodes {
        let piece = render_inline_node(node, ctx);
        push_inline_piece(&mut out, &piece);
    }
    out
}

/// 将行内渲染片段安全拼接到缓冲区，消除相邻重复空格与 `<br>` 后的行首空格，
/// 同时保留子树首部空格以便外层标记（如 `<strong> text </strong>`）将其移至标记外侧。
fn push_inline_piece(out: &mut String, piece: &str) {
    if piece.is_empty() {
        return;
    }
    let mut slice = piece;
    if out.ends_with('\n') || out.ends_with(' ') {
        slice = slice.trim_start_matches(' ');
    }
    out.push_str(slice);
}

/// 渲染单个行内节点。
fn render_inline_node(node: &HtmlNode, ctx: ConvertCtx) -> String {
    match node {
        HtmlNode::Comment => String::new(),
        HtmlNode::Text(t) => collapse_html_whitespace(t),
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
                "code" => render_inline_code(children),
                "img" => render_image(node),
                "a" => render_link(node, children, ctx),
                "input" => String::new(),
                _ => {
                    let css = parse_inline_css(node.attr("style"));
                    let next_mono = ctx.in_monospace || css.monospace;
                    let add_bold = !ctx.in_bold
                        && (matches!(tag.as_str(), "strong" | "b") || (!next_mono && css.bold));
                    let add_italic = !ctx.in_italic
                        && (matches!(tag.as_str(), "em" | "i") || (!next_mono && css.italic));
                    let add_strike = !ctx.in_strike
                        && (matches!(tag.as_str(), "del" | "s" | "strike")
                            || (!next_mono && css.strikethrough));
                    let add_mark = !ctx.in_mark && tag == "mark";

                    let child_ctx = ConvertCtx {
                        in_monospace: next_mono,
                        in_bold: ctx.in_bold || add_bold,
                        in_italic: ctx.in_italic || add_italic,
                        in_strike: ctx.in_strike || add_strike,
                        in_mark: ctx.in_mark || add_mark,
                        ..ctx
                    };

                    let inner = render_inline_nodes(children, child_ctx);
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
fn render_inline_code(children: &[HtmlNode]) -> String {
    let mut raw = String::new();
    collect_inline_code_text(children, &mut raw);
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

fn collect_inline_code_text(nodes: &[HtmlNode], out: &mut String) {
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
                    collect_inline_code_text(children, out);
                }
            }
        }
    }
}

/// 渲染 `<img>`，自动忽略空 `src` 与 1×1 追踪像素。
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
fn render_link(node: &HtmlNode, children: &[HtmlNode], ctx: ConvertCtx) -> String {
    let raw_text = render_inline_nodes(children, ctx);
    let Some(href) = valid_href(node.attr("href")) else {
        return raw_text;
    };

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
    if trimmed == href || trimmed == escaped_href {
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

/// 去除单段落首尾空白，但保留段落内部 `<br>` 产生的行末双空格硬换行。
fn trim_block_inline(text: &str) -> String {
    let mut lines: Vec<&str> = text.split('\n').collect();
    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return String::new();
    }
    let last_ix = lines.len() - 1;
    let mut out = String::with_capacity(text.len());
    for (ix, line) in lines.into_iter().enumerate() {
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

/// 规范化最终 Markdown 文本：统一换行符、压缩连续空行至最多 1 行、剔除首尾空行。
fn normalize_markdown_output(raw: &str) -> String {
    let unified = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = Vec::new();
    let mut prev_blank = false;

    for line in unified.split('\n') {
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
/// 要求去首尾空白后非空、不含空白或控制字符，且具备有效主机段（或 `mailto:` 的有效 `user@host` 地址）。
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
            after_bracket.split_once(']')?.0
        } else {
            host_port.split_once(':').map_or(host_port, |(h, _)| h)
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

/// 判断选中文本自身是否已经是一个 Markdown 链接（`[...](...)` 或 `![...](...)`）。
fn is_already_markdown_link(text: &str) -> bool {
    let trimmed = text.trim();
    let inner = trimmed.strip_prefix('!').unwrap_or(trimmed);
    if !inner.starts_with('[') || !inner.ends_with(')') {
        return false;
    }
    // 扫描首个匹配的外层 `[...]` 之后是否紧接 `(...)` 且闭合在末尾。
    let bytes = inner.as_bytes();
    let mut bracket_depth = 0usize;
    let mut close_bracket = None;
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'[' => bracket_depth += 1,
            b']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                if bracket_depth == 0 {
                    close_bracket = Some(idx);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(cb) = close_bracket else {
        return false;
    };
    if cb <= 1 || bytes.get(cb + 1) != Some(&b'(') {
        return false;
    }
    let url_part = &inner[cb + 2..inner.len() - 1];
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

        let range = self.selection.range();
        let selected = self.buffer.slice_string(range.clone());
        if selected.is_empty() || selected.contains('\n') || selected.contains('\r') {
            return false;
        }
        if is_already_markdown_link(&selected) {
            return false;
        }

        let escaped_url = escape_markdown_link_url(url);
        let replacement = format!("[{selected}]({escaped_url})");
        let end_pos = range.start + replacement.len();
        self.replace_range_with_selection(range, &replacement, Selection::collapsed(end_pos));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::decode_html_entities;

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
        assert!(html_to_markdown_if_rich(r#"<span style="font-weight:600 !important">半粗</span>"#).as_deref() == Some("**半粗**"));
        assert_eq!(
            html_to_markdown_if_rich(r#"<span style="font-weight:500">中等</span>"#),
            None
        );
        assert_eq!(
            html_to_markdown_if_rich(r#"<span style="font-weight:bold">   </span>"#),
            None
        );

        // VS Code / JetBrains 等宽容器即便带粗体/斜体着色 span，仍判定为非富文本退回纯文本
        let vscode_styled = r#"<div style="font-family: 'JetBrains Mono', monospace; color: #abb2bf;"><div><span style="color:#c678dd;font-weight:bold;">pub</span> <span style="font-style:italic;color:#5c6370;">// note</span></div></div>"#;
        assert!(!is_semantic_rich_html(&parse_html_nodes(vscode_styled)));
        assert_eq!(html_to_markdown_if_rich(vscode_styled), None);

        // 仅含危险链接、追踪像素或被忽略子树中的标签不应判定为语义富文本
        let fake_rich = r#"<html><head><title>T</title></head><body><!-- comment --><noscript><strong>no</strong></noscript><template><h1>tpl</h1></template><svg><text>svg</text></svg><a href="JavaScript:alert(1)">click</a><img src="t.gif" width="1" height="1" /><img src="" alt="empty" /><div>plain</div></body></html>"#;
        assert!(!is_semantic_rich_html(&parse_html_nodes(fake_rich)));
        assert_eq!(html_to_markdown_if_rich(fake_rich), None);
    }

    #[test]
    fn inline_formatting_moves_boundary_whitespace_and_handles_code_backticks() {
        let md = html_to_markdown(
            "<p>前<strong> 加粗 </strong>中<em>   </em><strong><b>不重复</b></strong><span style=\"font-weight:bold;font-style:italic\">粗斜</span></p>",
        );
        assert_eq!(md, "前 **加粗** 中 **不重复*****粗斜***");

        // 单独验证嵌套不重复和首尾空白外移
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
            <img src="pixel.gif" width="1" height="1" alt="track" />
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
        assert!(!md.contains("pixel.gif"));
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

        // 不等列表格补齐、tfoot 支持与 <hr> 及空行压缩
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
        assert!(table_md.contains("| H1 |  |  |\n| --- | --- | --- |\n| A\\|B | C | D |\n| 末行 |  |  |"));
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

        // 非法 URL
        for bad in [
            "",
            "   ",
            "https://",
            "https:///only-path",
            "http://...",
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

        // 选区本身已是 Markdown 链接或图片时不嵌套包裹
        let mut linked = Document::new(3, "看 [官网](https://old.dev) 吧", None);
        let l_start = linked.buffer.text().find('[').unwrap();
        let l_end = linked.buffer.text().find(')').unwrap() + 1;
        linked.selection = Selection::new(l_start, l_end);
        assert!(!linked.try_paste_url_on_selection("https://new.dev"));
        assert_eq!(linked.buffer.text(), "看 [官网](https://old.dev) 吧");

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
