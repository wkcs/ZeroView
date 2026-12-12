use crate::buffer::TextBuffer;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HtmlAlign {
    #[default]
    Default,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HtmlNode {
    Element {
        tag: String,
        attrs: Vec<(String, String)>,
        children: Vec<HtmlNode>,
    },
    Text(String),
    Comment,
}

impl HtmlNode {
    pub fn attr(&self, name: &str) -> Option<&str> {
        let Self::Element { attrs, .. } = self else {
            return None;
        };
        attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// 若当前节点是保留了原始大小写 XML 的 `<svg>` 元素，返回其完整源码。
    pub fn raw_svg(&self) -> Option<&str> {
        let Self::Element { tag, .. } = self else {
            return None;
        };
        if tag == "svg" {
            self.attr("__zv_raw_svg")
        } else {
            None
        }
    }

    pub fn align(&self) -> HtmlAlign {
        let Self::Element { tag, .. } = self else {
            return HtmlAlign::Default;
        };
        if tag == "center" {
            return HtmlAlign::Center;
        }
        if let Some(a) = self.attr("align") {
            match a.trim().to_ascii_lowercase().as_str() {
                "center" => return HtmlAlign::Center,
                "right" => return HtmlAlign::Right,
                "left" => return HtmlAlign::Left,
                _ => {}
            }
        }
        if let Some(style) = self.attr("style") {
            let lower = style.to_ascii_lowercase();
            for decl in lower.split(';') {
                if let Some((prop, val)) = decl.split_once(':')
                    && prop.trim() == "text-align"
                {
                    match val.trim() {
                        "center" => return HtmlAlign::Center,
                        "right" => return HtmlAlign::Right,
                        "left" => return HtmlAlign::Left,
                        _ => {}
                    }
                }
            }
        }
        HtmlAlign::Default
    }

    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        collect_plain_text(self, &mut out);
        out
    }
}

fn collect_plain_text(node: &HtmlNode, out: &mut String) {
    match node {
        HtmlNode::Text(t) => out.push_str(t),
        HtmlNode::Comment => {}
        HtmlNode::Element { tag, children, .. } => {
            if tag == "br" {
                out.push('\n');
                return;
            }
            for child in children {
                collect_plain_text(child, out);
            }
        }
    }
}

pub fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

pub fn is_block_html_tag(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "audio"
            | "blockquote"
            | "br"
            | "center"
            | "dd"
            | "details"
            | "dialog"
            | "div"
            | "dl"
            | "dt"
            | "embed"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "iframe"
            | "img"
            | "li"
            | "main"
            | "nav"
            | "object"
            | "ol"
            | "p"
            | "picture"
            | "pre"
            | "script"
            | "section"
            | "style"
            | "summary"
            | "svg"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
            | "video"
    )
}

/// Parses a tag name right after `<` (e.g. `<div class="x">` -> `Some(("div", false, 4))`,
/// `</div>` -> `Some(("div", true, 6))` tag bounds).
pub fn peek_html_tag_name(s: &str) -> Option<(String, bool)> {
    let bytes = s.as_bytes();
    if *bytes.first()? != b'<' {
        return None;
    }
    let mut i = 1usize;
    let is_closing = if bytes.get(i) == Some(&b'/') {
        i += 1;
        true
    } else {
        false
    };
    let start = i;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
        if i == start && !bytes[i].is_ascii_alphabetic() {
            return None;
        }
        i += 1;
    }
    if i == start {
        return None;
    }
    let after = bytes.get(i).copied();
    if !matches!(
        after,
        Some(b' ' | b'\t' | b'>' | b'/' | b'\r' | b'\n') | None
    ) {
        return None;
    }
    Some((s[start..i].to_ascii_lowercase(), is_closing))
}

/// Detects whether a trimmed Markdown line starts an HTML block and returns the end line (exclusive).
pub fn detect_html_block_end(buffer: &TextBuffer, start_line: usize) -> Option<usize> {
    let first_line = buffer.line_text(start_line);
    detect_html_block_end_from_line(buffer, start_line, &first_line)
}

/// Same as [`detect_html_block_end`], but reuses the already-extracted line text
/// so block parsing does not allocate the first line twice.
pub fn detect_html_block_end_from_line(
    buffer: &TextBuffer,
    start_line: usize,
    first_line: &str,
) -> Option<usize> {
    let total_lines = buffer.len_lines();
    let trimmed = first_line.trim_start();
    if !trimmed.starts_with('<') {
        return None;
    }

    // HTML comment block `<!-- ... -->`
    if let Some(after_comment) = trimmed.strip_prefix("<!--") {
        if after_comment.contains("-->") {
            return Some(start_line + 1);
        }
        for li in (start_line + 1)..total_lines {
            if buffer.line_text(li).contains("-->") {
                return Some(li + 1);
            }
        }
        return Some(total_lines);
    }

    let (root_tag, is_closing) = peek_html_tag_name(trimmed)?;
    if is_closing || !is_block_html_tag(&root_tag) {
        return None;
    }

    // Ignore autolinks like `<https://...>` (already filtered because `:` is not allowed after tag)
    // Check balance starting from `start_line`, tracking multi-line opening tags
    // (e.g. wrapped Base64 `<img src="data:image/png;base64,\n...\n">` or multi-line `<svg>`).
    let mut depth = 0isize;
    let mut state = TagScanState::default();
    let base_scan_limit = if matches!(root_tag.as_str(), "svg" | "img" | "object" | "embed") {
        4000usize
    } else {
        400usize
    };
    let mut max_scan = (start_line + base_scan_limit).min(total_lines);
    let mut matched_close_line = None;

    let mut li = start_line;
    while li < max_scan {
        let line = buffer.line_text(li);
        update_tag_depth(&line, &root_tag, &mut depth, &mut state);
        // 若检测到未闭合的长标签（如折行的 Base64 属性值），动态放宽扫描上限避免截断。
        if state.open_tag.is_some() && max_scan < (start_line + 4000).min(total_lines) {
            max_scan = (start_line + 4000).min(total_lines);
        }
        if depth <= 0 && !state.in_comment && state.open_tag.is_none() && li >= start_line {
            matched_close_line = Some(li + 1);
            break;
        }
        li += 1;
    }

    if let Some(end) = matched_close_line {
        return Some(end);
    }

    // Unclosed fallback (CommonMark type 6): stop at next blank line
    for li in (start_line + 1)..total_lines {
        if buffer.line_text(li).trim().is_empty() {
            return Some(li);
        }
    }
    Some(total_lines)
}

#[derive(Default)]
struct OpenTagState {
    tag: String,
    is_closing: bool,
    quote: Option<u8>,
    last_non_ws: u8,
}

#[derive(Default)]
struct TagScanState {
    in_comment: bool,
    open_tag: Option<OpenTagState>,
}

fn update_tag_depth(line: &str, root_tag: &str, depth: &mut isize, state: &mut TagScanState) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if state.in_comment {
            if let Some(rel) = line[i..].find("-->") {
                i += rel + 3;
                state.in_comment = false;
                continue;
            }
            break;
        }
        if let Some(mut open) = state.open_tag.take() {
            let mut closed = false;
            while i < bytes.len() {
                let b = bytes[i];
                if let Some(q) = open.quote {
                    if b == q {
                        open.quote = None;
                    }
                    if !b.is_ascii_whitespace() {
                        open.last_non_ws = b;
                    }
                    i += 1;
                } else if b == b'"' || b == b'\'' {
                    open.quote = Some(b);
                    open.last_non_ws = b;
                    i += 1;
                } else if b == b'>' {
                    let self_closing = open.last_non_ws == b'/';
                    if open.tag == root_tag {
                        if open.is_closing {
                            *depth -= 1;
                        } else if !is_void_tag(&open.tag) && !self_closing {
                            *depth += 1;
                        }
                    }
                    i += 1;
                    closed = true;
                    break;
                } else {
                    if !b.is_ascii_whitespace() {
                        open.last_non_ws = b;
                    }
                    i += line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                }
            }
            if !closed {
                state.open_tag = Some(open);
            }
            continue;
        }

        if bytes[i] == b'<' {
            if bytes[i..].starts_with(b"<!--") {
                if let Some(rel) = line[i + 4..].find("-->") {
                    i = i + 4 + rel + 3;
                    continue;
                }
                state.in_comment = true;
                break;
            }
            if let Some((tag, is_closing)) = peek_html_tag_name(&line[i..]) {
                if let Some(gt_rel) = find_tag_close(&line[i..]) {
                    let tag_slice = &line[i..i + gt_rel + 1];
                    let self_closing = tag_slice.trim_end_matches('>').trim_end().ends_with('/');
                    if tag == root_tag {
                        if is_closing {
                            *depth -= 1;
                        } else if !is_void_tag(&tag) && !self_closing {
                            *depth += 1;
                        }
                    }
                    i += gt_rel + 1;
                    continue;
                } else {
                    // 跨行标签：记录未闭合标签状态并扫描本行剩余引号状态。
                    let tag_prefix_len = 1 + usize::from(is_closing) + tag.len();
                    i = (i + tag_prefix_len).min(bytes.len());
                    state.open_tag = Some(OpenTagState {
                        tag,
                        is_closing,
                        quote: None,
                        last_non_ws: 0,
                    });
                    continue;
                }
            }
        }
        i += line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
}

pub fn find_tag_close(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    for (idx, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(idx);
        }
    }
    None
}

pub fn parse_tag_attrs(tag_inner: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let mut i = 0usize;
    let bytes = tag_inner.as_bytes();
    let len = bytes.len();

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len || bytes[i] == b'/' {
            break;
        }
        let k_start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'/' {
            i += 1;
        }
        if i == k_start {
            i += 1;
            continue;
        }
        let key = tag_inner[k_start..i].to_ascii_lowercase();
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let val = if i < len && bytes[i] == b'=' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < len && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let v_start = i;
                while i < len && bytes[i] != q {
                    i += 1;
                }
                let raw = &tag_inner[v_start..i];
                if i < len && bytes[i] == q {
                    i += 1;
                }
                decode_html_entities(raw)
            } else {
                let v_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                decode_html_entities(&tag_inner[v_start..i])
            }
        } else {
            String::new()
        };
        attrs.push((key, val));
    }
    attrs
}

pub fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        if input.as_bytes()[i] == b'&'
            && let Some(semi_rel) = input[i + 1..].find(';')
            && semi_rel <= 12
        {
            let entity = &input[i + 1..i + 1 + semi_rel];
            if let Some(decoded) = decode_single_entity(entity) {
                out.push_str(&decoded);
                i += 2 + semi_rel;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_single_entity(entity: &str) -> Option<String> {
    match entity {
        "amp" => Some("&".into()),
        "lt" => Some("<".into()),
        "gt" => Some(">".into()),
        "quot" => Some("\"".into()),
        "apos" => Some("'".into()),
        "nbsp" => Some("\u{00A0}".into()),
        "ensp" => Some("\u{2002}".into()),
        "emsp" => Some("\u{2003}".into()),
        "thinsp" => Some("\u{2009}".into()),
        "lsquo" => Some("‘".into()),
        "rsquo" => Some("’".into()),
        "ldquo" => Some("“".into()),
        "rdquo" => Some("”".into()),
        "bull" => Some("•".into()),
        "middot" => Some("·".into()),
        "mdash" => Some("—".into()),
        "ndash" => Some("–".into()),
        "hellip" => Some("…".into()),
        "copy" => Some("©".into()),
        "reg" => Some("®".into()),
        "trade" => Some("™".into()),
        "times" => Some("×".into()),
        "divide" => Some("÷".into()),
        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
            u32::from_str_radix(&entity[2..], 16)
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
        }
        _ if entity.starts_with('#') => entity[1..]
            .parse::<u32>()
            .ok()
            .and_then(char::from_u32)
            .map(|c| c.to_string()),
        _ => None,
    }
}

/// HTML DOM 解析器允许的最大元素嵌套深度，防止极端深嵌套输入触发遍历或 `Drop` 栈溢出。
pub const MAX_HTML_NESTING_DEPTH: usize = 256;

/// 容错 HTML 节点树解析器，供 Markdown HTML 块渲染与富文本粘贴转换共同使用。
pub fn parse_html_nodes(input: &str) -> Vec<HtmlNode> {
    struct Frame {
        tag: String,
        attrs: Vec<(String, String)>,
        children: Vec<HtmlNode>,
    }

    let mut stack: Vec<Frame> = vec![Frame {
        tag: String::new(),
        attrs: Vec::new(),
        children: Vec::new(),
    }];
    // 超过最大嵌套深度后未压栈的开标签计数，用于按序吸收对应的超深闭标签。
    let mut overflow_depth = 0usize;

    let mut i = 0usize;
    let bytes = input.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<' {
            // Comment
            if bytes[i..].starts_with(b"<!--") {
                if let Some(rel) = input[i + 4..].find("-->") {
                    stack.last_mut().unwrap().children.push(HtmlNode::Comment);
                    i = i + 4 + rel + 3;
                    continue;
                } else {
                    stack.last_mut().unwrap().children.push(HtmlNode::Comment);
                    break;
                }
            }
            // Processing / doctype `<!...>` or `<?...>`
            if bytes.get(i + 1).is_some_and(|&b| b == b'!' || b == b'?')
                && let Some(gt) = find_tag_close(&input[i..])
            {
                i += gt + 1;
                continue;
            }
            if let Some((tag, is_closing)) = peek_html_tag_name(&input[i..])
                && let Some(gt_rel) = find_tag_close(&input[i..])
            {
                let close_pos = i + gt_rel;
                if is_closing {
                    if overflow_depth > 0 {
                        overflow_depth -= 1;
                    } else if let Some(match_ix) = stack.iter().rposition(|f| f.tag == tag)
                        && match_ix > 0
                    {
                        while stack.len() > match_ix {
                            let frame = stack.pop().unwrap();
                            let node = HtmlNode::Element {
                                tag: frame.tag,
                                attrs: frame.attrs,
                                children: frame.children,
                            };
                            stack.last_mut().unwrap().children.push(node);
                        }
                    }
                    i = close_pos + 1;
                    continue;
                } else {
                    let tag_start = i;
                    let raw_inner = &input[i + 1..close_pos];
                    let self_closing = raw_inner.trim_end().ends_with('/');
                    let after_name_start = tag.len().min(raw_inner.len());
                    let attr_slice = raw_inner[after_name_start..]
                        .trim_end()
                        .strip_suffix('/')
                        .unwrap_or(&raw_inner[after_name_start..]);
                    let mut attrs = parse_tag_attrs(attr_slice);
                    i = close_pos + 1;

                    // Raw text tags (`script`, `style`) consume until `</tag>`
                    if tag == "script" || tag == "style" {
                        if let Some(end_rel) = find_closing_tag_ci(&input[i..], &tag) {
                            i += end_rel.1;
                        }
                        continue;
                    }

                    // 保留 `<svg>...</svg>` 原始大小写 XML（`viewBox`、`linearGradient` 等对大小写敏感），
                    // 交由渲染层通过 `usvg`/`resvg` 离线安全栅格化。
                    if tag == "svg" {
                        let svg_end = if self_closing {
                            i
                        } else if let Some(end_abs) = find_svg_close_end(input, i) {
                            end_abs
                        } else {
                            input.len()
                        };
                        let raw_svg = input[tag_start..svg_end].to_string();
                        attrs.push(("__zv_raw_svg".to_string(), raw_svg));
                        stack.last_mut().unwrap().children.push(HtmlNode::Element {
                            tag,
                            attrs,
                            children: Vec::new(),
                        });
                        i = svg_end;
                        continue;
                    }

                    if self_closing || is_void_tag(&tag) {
                        stack.last_mut().unwrap().children.push(HtmlNode::Element {
                            tag,
                            attrs,
                            children: Vec::new(),
                        });
                    } else if stack.len() <= MAX_HTML_NESTING_DEPTH {
                        stack.push(Frame {
                            tag,
                            attrs,
                            children: Vec::new(),
                        });
                    } else {
                        // 达到最大嵌套深度上限后不再压新栈帧，避免构出超深树。
                        overflow_depth += 1;
                    }
                    continue;
                }
            }
        }

        // Collect text until next `<`
        let search_start = if bytes[i] == b'<' { i + 1 } else { i };
        let next_lt = input[search_start..]
            .find('<')
            .map(|rel| search_start + rel)
            .unwrap_or(input.len());
        let decoded = decode_html_entities(&input[i..next_lt]);
        if !decoded.is_empty() {
            let children = &mut stack.last_mut().unwrap().children;
            if let Some(HtmlNode::Text(prev)) = children.last_mut() {
                prev.push_str(&decoded);
            } else {
                children.push(HtmlNode::Text(decoded));
            }
        }
        i = next_lt;
    }

    while stack.len() > 1 {
        let frame = stack.pop().unwrap();
        let node = HtmlNode::Element {
            tag: frame.tag,
            attrs: frame.attrs,
            children: frame.children,
        };
        stack.last_mut().unwrap().children.push(node);
    }
    stack.pop().map(|f| f.children).unwrap_or_default()
}

pub fn find_closing_tag_ci(haystack: &str, tag: &str) -> Option<(usize, usize)> {
    let bytes = haystack.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && bytes.get(i + 1) == Some(&b'/')
            && let Some((found_tag, true)) = peek_html_tag_name(&haystack[i..])
            && found_tag == tag
            && let Some(gt_rel) = find_tag_close(&haystack[i..])
        {
            return Some((i, i + gt_rel + 1));
        }
        i += haystack[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
    }
    None
}

/// 从已打开的 `<svg ...>` 结束位置 `open_end` 向后扫描匹配的最外层 `</svg>` 结束字节偏移，
/// 正确跳过注释与嵌套 `<svg>`。
pub fn find_svg_close_end(input: &str, open_end: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    let mut i = open_end;
    let mut depth = 1usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if bytes[i..].starts_with(b"<!--") {
                if let Some(rel) = input[i + 4..].find("-->") {
                    i = i + 4 + rel + 3;
                    continue;
                }
                return None;
            }
            if let Some((found_tag, is_closing)) = peek_html_tag_name(&input[i..])
                && let Some(gt_rel) = find_tag_close(&input[i..])
            {
                let close_pos = i + gt_rel;
                if found_tag == "svg" {
                    if is_closing {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            return Some(close_pos + 1);
                        }
                    } else {
                        let raw_inner = &input[i + 1..close_pos];
                        let self_closing = raw_inner.trim_end().ends_with('/');
                        if !self_closing {
                            depth += 1;
                        }
                    }
                }
                i = close_pos + 1;
                continue;
            }
        }
        i += input[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::TextBuffer;

    #[test]
    fn parse_html_nodes_preserves_verbatim_svg_casing_and_nested_svg() {
        let raw = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 60" preserveAspectRatio="xMidYMid meet"><defs><linearGradient id="G1"><stop offset="0%" stop-color="#fff"/></linearGradient></defs><svg width="20" height="20"><rect width="10" height="10"/></svg><rect width="120" height="60" fill="url(#G1)"/></svg>"##;
        let nodes = parse_html_nodes(raw);
        assert_eq!(nodes.len(), 1);
        let svg_xml = nodes[0].raw_svg().expect("应捕获原始保大小写的 SVG XML");
        assert!(svg_xml.contains(r#"viewBox="0 0 120 60""#));
        assert!(svg_xml.contains("<linearGradient id=\"G1\">"));
        assert!(svg_xml.ends_with("</svg>"));
        assert_eq!(svg_xml, raw);
    }

    #[test]
    fn detect_html_block_end_handles_multiline_wrapped_base64_img_and_svg() {
        let multiline_img = "<img\n  alt=\"wrapped\"\n  src=\"data:image/png;base64,\nAAAABBBBCCCC\nDDDDEEEEFFFF\"\n/>\n\nafter";
        let buf = TextBuffer::from_text(multiline_img);
        assert_eq!(detect_html_block_end(&buf, 0), Some(6));

        let svg_block =
            "<svg viewBox=\"0 0 10 10\">\n  <circle cx=\"5\" cy=\"5\" r=\"4\"/>\n</svg>\nnext";
        let buf_svg = TextBuffer::from_text(svg_block);
        assert_eq!(detect_html_block_end(&buf_svg, 0), Some(3));
    }
}
