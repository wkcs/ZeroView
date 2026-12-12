use crate::syntax_bundle::{find_syntax_for_lang, shared_syntax_set, shared_theme_set};
use pulldown_cmark::{BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd, html};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use syntect::html::highlighted_html_for_string;
use zeroview_core::{expand_emoji_shortcodes_in_text, parse_latex_math, render_math_to_html};
use zeroview_theme::Theme;

fn html_heading_slug(title: &str) -> String {
    let mut slug = String::with_capacity(title.len());
    let mut prev_dash = false;
    for ch in title.trim().chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                slug.push(lc);
            }
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_') && !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "section".to_string()
    } else {
        slug
    }
}

fn next_unique_slug(counts: &mut HashMap<String, usize>, title: &str) -> String {
    let base = html_heading_slug(title);
    let count = counts.entry(base.clone()).or_insert(0);
    let idx = *count;
    *count += 1;
    if idx == 0 {
        base
    } else {
        format!("{base}-{idx}")
    }
}

fn build_html_toc(markdown: &str) -> String {
    let buf = zeroview_core::TextBuffer::from_text(markdown);
    let blocks = zeroview_core::parse_blocks(&buf);
    let outline = zeroview_core::extract_outline(&blocks);
    if outline.is_empty() {
        return String::new();
    }
    let min_level = outline.iter().map(|i| i.level).min().unwrap_or(1);
    let mut slug_counts = HashMap::new();
    let mut out =
        String::from("<nav class=\"zv-toc\"><div class=\"zv-toc-title\">目录</div><ul>\n");
    for item in &outline {
        let slug = next_unique_slug(&mut slug_counts, &item.title);
        let indent = (item.level.saturating_sub(min_level) as usize) * 16;
        out.push_str(&format!(
            "<li style=\"margin-left: {indent}px\"><a href=\"#{slug}\">{}</a></li>\n",
            escape_html(&item.title)
        ));
    }
    out.push_str("</ul></nav>\n");
    out
}

fn callout_meta(kind: BlockQuoteKind) -> (&'static str, &'static str) {
    match kind {
        BlockQuoteKind::Note => ("note", "Note"),
        BlockQuoteKind::Tip => ("tip", "Tip"),
        BlockQuoteKind::Important => ("important", "Important"),
        BlockQuoteKind::Warning => ("warning", "Warning"),
        BlockQuoteKind::Caution => ("caution", "Caution"),
    }
}

/// 将 Markdown 源码渲染为干净的 HTML 正文片段（不含 `<!DOCTYPE>`、`<html>` 与 `<body>` 壳）。
///
/// 供富文本剪贴板「复制为 HTML」与完整 HTML5 文档导出共同复用。
pub fn markdown_to_html_fragment(markdown: &str, syntax_theme_name: &str) -> String {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_HEADING_ATTRIBUTES);
    opts.insert(Options::ENABLE_GFM);
    opts.insert(Options::ENABLE_MATH);

    let ss = shared_syntax_set();
    let ts = shared_theme_set();
    let syn_theme = ts
        .themes
        .get(syntax_theme_name)
        .or_else(|| ts.themes.get("InspiredGitHub"))
        .unwrap_or_else(|| ts.themes.values().next().unwrap());

    let raw_events: Vec<Event<'_>> = Parser::new_ext(markdown, opts).collect();
    let has_toc_marker = markdown
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("[toc]"));
    let needs_heading_ids = has_toc_marker || markdown.contains("](#");
    let toc_html = if has_toc_marker {
        build_html_toc(markdown)
    } else {
        String::new()
    };

    let mut processed: Vec<Event<'_>> = Vec::with_capacity(raw_events.len());
    let mut in_code_lang: Option<String> = None;
    let mut code_buf = String::new();
    let mut quote_is_callout: Vec<bool> = Vec::new();
    let mut slug_counts: HashMap<String, usize> = HashMap::new();

    let mut idx = 0usize;
    while idx < raw_events.len() {
        // 识别独占段落 `[TOC]` / `[toc]`（pulldown-cmark 可能拆成 `[` / `TOC` / `]` 多个 Text 事件）并替换为 `<nav class="zv-toc">`
        if in_code_lang.is_none()
            && has_toc_marker
            && matches!(raw_events[idx], Event::Start(Tag::Paragraph))
        {
            let mut scan = idx + 1;
            let mut para_text = String::new();
            let mut only_text = true;
            while scan < raw_events.len() {
                match &raw_events[scan] {
                    Event::End(TagEnd::Paragraph) => break,
                    Event::Text(t) => para_text.push_str(t),
                    _ => {
                        only_text = false;
                        break;
                    }
                }
                scan += 1;
            }
            if only_text
                && scan < raw_events.len()
                && matches!(raw_events[scan], Event::End(TagEnd::Paragraph))
                && para_text.trim().eq_ignore_ascii_case("[toc]")
            {
                if !toc_html.is_empty() {
                    processed.push(Event::Html(toc_html.clone().into()));
                }
                idx = scan + 1;
                continue;
            }
        }

        // 仅在包含 `[TOC]` 或文内 `#anchor` 链接时为未自带 `id` 的标题注入稳定锚点，保持常规 HTML 片段清爽
        if in_code_lang.is_none()
            && needs_heading_ids
            && let Event::Start(Tag::Heading {
                level,
                id: None,
                classes,
                attrs,
            }) = &raw_events[idx]
        {
            let mut heading_text = String::new();
            let mut scan = idx + 1;
            while scan < raw_events.len() {
                match &raw_events[scan] {
                    Event::End(TagEnd::Heading(_)) => break,
                    Event::Text(t) | Event::Code(t) => heading_text.push_str(t),
                    _ => {}
                }
                scan += 1;
            }
            let expanded = expand_emoji_shortcodes_in_text(&heading_text);
            let slug = next_unique_slug(&mut slug_counts, expanded.as_ref());
            let mut tag_html = format!("<{level} id=\"{slug}\"");
            if !classes.is_empty() {
                tag_html.push_str(" class=\"");
                tag_html.push_str(&escape_html(&classes.join(" ")));
                tag_html.push('"');
            }
            for (k, v) in attrs {
                tag_html.push(' ');
                tag_html.push_str(&escape_html(k));
                if let Some(val) = v {
                    tag_html.push_str("=\"");
                    tag_html.push_str(&escape_html(val));
                    tag_html.push('"');
                }
            }
            tag_html.push('>');
            processed.push(Event::Html(tag_html.into()));
            idx += 1;
            while idx < raw_events.len() {
                match &raw_events[idx] {
                    Event::End(TagEnd::Heading(end_level)) => {
                        processed.push(Event::Html(format!("</{end_level}>\n").into()));
                        idx += 1;
                        break;
                    }
                    Event::InlineMath(latex) => {
                        let ast = parse_latex_math(latex.trim());
                        let math_html = render_math_to_html(&ast, false);
                        processed.push(Event::Html(
                            format!("<span class=\"zv-math-inline\">{math_html}</span>").into(),
                        ));
                    }
                    Event::DisplayMath(latex) => {
                        let ast = parse_latex_math(latex.trim());
                        let math_html = render_math_to_html(&ast, true);
                        processed.push(Event::Html(
                            format!("<div class=\"zv-math-block\">{math_html}</div>\n").into(),
                        ));
                    }
                    Event::Text(t) => {
                        let replaced = expand_emoji_shortcodes_in_text(t);
                        processed.push(Event::Text(replaced.into_owned().into()));
                        idx += 1;
                    }
                    other => {
                        processed.push(other.clone());
                        idx += 1;
                    }
                }
            }
            continue;
        }

        let event = raw_events[idx].clone();
        idx += 1;
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                in_code_lang = Some(lang);
                code_buf.clear();
            }
            Event::Text(t) if in_code_lang.is_some() => {
                code_buf.push_str(&t);
            }
            Event::End(TagEnd::CodeBlock) => {
                let lang = in_code_lang.take().unwrap_or_default();
                let rendered = if lang.eq_ignore_ascii_case("mermaid") {
                    format!("<pre class=\"mermaid\">{}</pre>\n", escape_html(&code_buf))
                } else if let Some(syntax) = find_syntax_for_lang(ss, &lang)
                    && let Ok(html_block) =
                        highlighted_html_for_string(&code_buf, ss, syntax, syn_theme)
                {
                    format!("<div class=\"zv-code-block\">{html_block}</div>\n")
                } else {
                    format!(
                        "<pre class=\"zv-code-block\"><code>{}</code></pre>\n",
                        escape_html(&code_buf)
                    )
                };
                processed.push(Event::Html(rendered.into()));
                code_buf.clear();
            }
            Event::Start(Tag::BlockQuote(Some(bq_kind))) => {
                let (slug, title) = callout_meta(bq_kind);
                quote_is_callout.push(true);
                processed.push(Event::Html(
                    format!(
                        "<div class=\"zv-callout zv-callout-{slug}\"><div class=\"zv-callout-title\">{title}</div>\n"
                    )
                    .into(),
                ));
            }
            Event::Start(Tag::BlockQuote(None)) => {
                quote_is_callout.push(false);
                processed.push(Event::Start(Tag::BlockQuote(None)));
            }
            Event::End(TagEnd::BlockQuote(bq_kind)) => {
                if quote_is_callout.pop().unwrap_or(false) {
                    processed.push(Event::Html("</div>\n".into()));
                } else {
                    processed.push(Event::End(TagEnd::BlockQuote(bq_kind)));
                }
            }
            Event::InlineMath(latex) => {
                let ast = parse_latex_math(latex.trim());
                let math_html = render_math_to_html(&ast, false);
                processed.push(Event::Html(
                    format!("<span class=\"zv-math-inline\">{math_html}</span>").into(),
                ));
            }
            Event::DisplayMath(latex) => {
                let ast = parse_latex_math(latex.trim());
                let math_html = render_math_to_html(&ast, true);
                processed.push(Event::Html(
                    format!("<div class=\"zv-math-block\">{math_html}</div>\n").into(),
                ));
            }
            Event::Text(t) => {
                let replaced = expand_emoji_shortcodes_in_text(&t);
                processed.push(Event::Text(replaced.into_owned().into()));
            }
            other => processed.push(other),
        }
    }

    let mut body_html = String::new();
    html::push_html(&mut body_html, processed.into_iter());
    body_html
}

/// 将 Markdown 源码导出为带 Typora 风格样式的独立 HTML5 文档。
pub fn export_html_string(title: &str, markdown: &str, theme: &Theme) -> String {
    let body_html = markdown_to_html_fragment(markdown, &theme.colors.syntax_theme);

    let c = &theme.colors;
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{escaped_title}</title>
<style>
  :root {{
    color-scheme: {scheme};
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    padding: 40px 24px 72px;
    background: {bg};
    color: {text};
    font-family: "{sans}", -apple-system, BlinkMacSystemFont, "Segoe UI", "Microsoft YaHei UI", sans-serif;
    font-size: {font_size}px;
    line-height: {line_height};
  }}
  #write {{
    max-width: {max_width}px;
    margin: 0 auto;
  }}
  h1, h2, h3, h4, h5, h6 {{
    margin-top: 1.4em;
    margin-bottom: 0.65em;
    font-weight: 700;
    line-height: 1.3;
  }}
  h1 {{ font-size: 2.0em; border-bottom: 1px solid {border}; padding-bottom: 0.25em; }}
  h2 {{ font-size: 1.55em; border-bottom: 1px solid {border_subtle}; padding-bottom: 0.2em; }}
  h3 {{ font-size: 1.25em; }}
  p, ul, ol, blockquote, table, pre {{ margin: 0 0 1em; }}
  a {{ color: {link}; text-decoration: none; }}
  a:hover {{ text-decoration: underline; }}
  code {{
    font-family: "{mono}", ui-monospace, SFMono-Regular, Consolas, monospace;
    background: {code_inline};
    padding: 0.15em 0.4em;
    border-radius: 4px;
    font-size: 0.9em;
  }}
  .zv-code-block pre, pre.zv-code-block {{
    background: {code_bg} !important;
    border: 1px solid {border};
    border-radius: 8px;
    padding: 14px 16px;
    overflow-x: auto;
    font-family: "{mono}", ui-monospace, SFMono-Regular, Consolas, monospace;
    font-size: 0.88em;
    line-height: 1.55;
  }}
  .zv-code-block pre code, pre.zv-code-block code {{
    background: transparent;
    padding: 0;
  }}
  blockquote {{
    border-left: 4px solid {quote_border};
    color: {quote_text};
    padding: 4px 16px;
    margin-left: 0;
  }}
  .zv-callout {{
    border-left: 4px solid #0969da;
    background: rgba(9, 105, 218, 0.06);
    border-radius: 6px;
    padding: 10px 16px;
    margin: 0 0 1em;
  }}
  .zv-callout-title {{
    font-weight: 600;
    margin-bottom: 4px;
    color: #0969da;
  }}
  .zv-callout p:last-child {{ margin-bottom: 0; }}
  .zv-callout-tip {{ border-left-color: #1a7f37; background: rgba(26, 127, 55, 0.06); }}
  .zv-callout-tip .zv-callout-title {{ color: #1a7f37; }}
  .zv-callout-important {{ border-left-color: #8250df; background: rgba(130, 80, 223, 0.06); }}
  .zv-callout-important .zv-callout-title {{ color: #8250df; }}
  .zv-callout-warning {{ border-left-color: #9a6700; background: rgba(154, 103, 0, 0.07); }}
  .zv-callout-warning .zv-callout-title {{ color: #9a6700; }}
  .zv-callout-caution {{ border-left-color: #cf222e; background: rgba(207, 34, 46, 0.06); }}
  .zv-callout-caution .zv-callout-title {{ color: #cf222e; }}
  .zv-toc {{
    background: {code_bg};
    border: 1px solid {border_subtle};
    border-radius: 6px;
    padding: 12px 16px;
    margin: 0 0 1.2em;
  }}
  .zv-toc-title {{
    font-size: 0.85em;
    font-weight: 600;
    color: {quote_text};
    margin-bottom: 6px;
  }}
  .zv-toc ul {{ list-style: none; padding-left: 0; margin: 0; }}
  .zv-toc li {{ margin: 2px 0; }}
  .footnote-definition {{
    font-size: 0.9em;
    color: {quote_text};
    margin: 4px 0;
  }}
  .footnote-definition-label {{
    font-weight: 600;
    margin-right: 6px;
  }}
  .footnote-definition p {{ display: inline; }}
  .zv-math-inline, .zv-math-block {{
    font-family: "Cambria Math", "STIXGeneral", "Times New Roman", serif;
  }}
  .zv-math-block {{
    display: flex;
    justify-content: center;
    align-items: center;
    margin: 1em 0;
    padding: 8px 12px;
    overflow-x: auto;
    font-size: 1.12em;
  }}
  .zv-math-inline var, .zv-math-block var {{ font-style: italic; }}
  .zv-math-space {{ display: inline-block; }}
  .zv-math-rel {{ margin: 0 0.25em; }}
  .zv-math-bin {{ margin: 0 0.18em; }}
  .zv-math-op {{ font-style: normal; margin-right: 0.14em; }}
  .zv-math-frac {{
    display: inline-flex;
    flex-direction: column;
    align-items: center;
    vertical-align: middle;
    margin: 0 0.14em;
    font-size: 0.88em;
    line-height: 1.15;
  }}
  .zv-math-num {{
    padding: 0 0.2em 0.08em;
    border-bottom: 1px solid currentColor;
  }}
  .zv-math-binom .zv-math-num {{ border-bottom: none; }}
  .zv-math-den {{ padding: 0.08em 0.2em 0; }}
  .zv-math-sqrt {{ display: inline-flex; align-items: baseline; }}
  .zv-math-root {{ font-size: 0.68em; margin-right: -0.15em; }}
  .zv-math-radicand {{
    border-top: 1px solid currentColor;
    padding: 0.06em 0.16em 0;
  }}
  .zv-math-limits {{
    display: inline-flex;
    flex-direction: column;
    align-items: center;
    vertical-align: middle;
    line-height: 1.05;
    margin: 0 0.14em;
  }}
  .zv-math-lim-sup, .zv-math-lim-sub {{ font-size: 0.72em; }}
  .zv-math-subsup {{
    display: inline-flex;
    flex-direction: column;
    vertical-align: middle;
    font-size: 0.72em;
    line-height: 1.05;
    margin-left: 0.05em;
  }}
  .zv-math-matrix {{
    display: inline-flex;
    align-items: center;
    vertical-align: middle;
  }}
  .zv-math-fence {{ font-size: 1.35em; line-height: 1; margin: 0 0.1em; }}
  .zv-math-grid {{ display: inline-table; border-collapse: separate; border-spacing: 0.45em 0.2em; }}
  .zv-math-row {{ display: table-row; }}
  .zv-math-cell {{ display: table-cell; vertical-align: middle; }}
  .zv-mc {{ text-align: center; }}
  .zv-ml {{ text-align: left; }}
  .zv-mr {{ text-align: right; }}
  .zv-math-overline {{ border-top: 1px solid currentColor; padding-top: 0.06em; }}
  .zv-math-underline {{ border-bottom: 1px solid currentColor; padding-bottom: 0.06em; }}
  .zv-math-boxed {{
    display: inline-block;
    border: 1px solid currentColor;
    padding: 0.12em 0.32em;
  }}
  table {{
    width: 100%;
    border-collapse: collapse;
  }}
  th, td {{
    border: 1px solid {border};
    padding: 8px 12px;
    text-align: left;
  }}
  th {{ background: {table_header}; font-weight: 600; }}
  tr:nth-child(even) td {{ background: {table_stripe}; }}
  hr {{ border: none; border-top: 1px solid {border}; margin: 24px 0; }}
  img {{ max-width: 100%; border-radius: 6px; }}
  input[type="checkbox"] {{ margin-right: 6px; }}
  @media print {{
    body {{ padding: 0; background: #fff; color: #111; }}
    #write {{ max-width: 100%; }}
  }}
</style>
</head>
<body>
<article id="write">
{body_html}
</article>
</body>
</html>"#,
        escaped_title = escape_html(title),
        scheme = if theme.is_dark { "dark" } else { "light" },
        bg = c.editor_bg.to_css_color(),
        text = c.text_primary.to_css_color(),
        sans = escape_html(&theme.sans_font),
        mono = escape_html(&theme.mono_font),
        font_size = theme.base_font_size,
        line_height = theme.line_height,
        max_width = theme.max_content_width,
        border = c.border.to_css_color(),
        border_subtle = c.border_subtle.to_css_color(),
        link = c.link.to_css_color(),
        code_inline = c.code_inline_bg.to_css_color(),
        code_bg = c.code_bg.to_css_color(),
        quote_border = c.quote_border.to_css_color(),
        quote_text = c.quote_text.to_css_color(),
        table_header = c.table_header_bg.to_css_color(),
        table_stripe = c.table_stripe_bg.to_css_color(),
    )
}

pub fn export_html_file(
    dest: &Path,
    title: &str,
    markdown: &str,
    theme: &Theme,
) -> std::io::Result<()> {
    let content = export_html_string(title, markdown, theme);
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest, content)
}

fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
