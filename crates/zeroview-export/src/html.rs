use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd, html};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use syntect::highlighting::ThemeSet;
use syntect::html::highlighted_html_for_string;
use syntect::parsing::SyntaxSet;
use zeroview_theme::Theme;

/// 进程级静态缓存语法定义集，避免每次复制或导出 HTML 重复反序列化 syntect 内置资源。
static SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
/// 进程级静态缓存代码高亮主题集。
static THEME_SET: OnceLock<ThemeSet> = OnceLock::new();

fn cached_syntax_set() -> &'static SyntaxSet {
    SYNTAX_SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn cached_theme_set() -> &'static ThemeSet {
    THEME_SET.get_or_init(ThemeSet::load_defaults)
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

    let ss = cached_syntax_set();
    let ts = cached_theme_set();
    let syn_theme = ts
        .themes
        .get(syntax_theme_name)
        .or_else(|| ts.themes.get("InspiredGitHub"))
        .unwrap_or_else(|| ts.themes.values().next().unwrap());

    let parser = Parser::new_ext(markdown, opts);
    let mut processed: Vec<Event<'_>> = Vec::new();
    let mut in_code_lang: Option<String> = None;
    let mut code_buf = String::new();

    for event in parser {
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
                } else if let Some(syntax) = ss.find_syntax_by_token(&lang)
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
