use crate::html::export_html_string;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use zeroview_core::{BlockKind, Document};
use zeroview_theme::Theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfBackend {
    SystemBrowserPrint,
    PureRustPdf14,
}

#[derive(Debug, Clone)]
pub struct PdfExportResult {
    pub backend: PdfBackend,
    pub bytes_written: usize,
}

/// Exports a Markdown document to PDF.
///
/// Strategy:
/// 1. If a headless Chromium/Edge binary is installed on the host, renders the full Typora-themed
///    HTML (including CJK fonts, syntax highlighting, tables, and CSS pagination) directly to PDF.
/// 2. Otherwise falls back to our 100% pure-Rust, zero-dependency PDF 1.4 generator so offline
///    PDF export always succeeds without external tools.
pub fn export_pdf_file(
    dest: &Path,
    doc: &Document,
    theme: &Theme,
) -> std::io::Result<PdfExportResult> {
    let title = doc.title();
    let markdown = doc.buffer.text();

    if try_browser_print_pdf(dest, &title, &markdown, theme).is_ok() {
        let len = fs::metadata(dest).map(|m| m.len() as usize).unwrap_or(0);
        if len > 0 {
            return Ok(PdfExportResult {
                backend: PdfBackend::SystemBrowserPrint,
                bytes_written: len,
            });
        }
    }

    let bytes = render_pure_rust_pdf(doc);
    fs::write(dest, &bytes)?;
    Ok(PdfExportResult {
        backend: PdfBackend::PureRustPdf14,
        bytes_written: bytes.len(),
    })
}

fn try_browser_print_pdf(
    dest: &Path,
    title: &str,
    markdown: &str,
    theme: &Theme,
) -> std::io::Result<()> {
    let browser = find_headless_browser().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "no browser executable")
    })?;

    let tmp_html = std::env::temp_dir().join(format!("zeroview_print_{}.html", std::process::id()));
    let html_content = export_html_string(title, markdown, theme);
    fs::write(&tmp_html, html_content)?;

    let file_url = format!("file:///{}", tmp_html.to_string_lossy().replace('\\', "/"));
    let pdf_arg = format!("--print-to-pdf={}", dest.display());

    let output = Command::new(browser)
        .args([
            "--headless",
            "--disable-gpu",
            "--no-pdf-header-footer",
            &pdf_arg,
            &file_url,
        ])
        .output();

    let _ = fs::remove_file(&tmp_html);
    let output = output?;
    if output.status.success() && dest.exists() {
        Ok(())
    } else {
        Err(std::io::Error::other("browser print-to-pdf failed"))
    }
}

fn find_headless_browser() -> Option<&'static str> {
    #[cfg(target_os = "windows")]
    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
    ];
    #[cfg(target_os = "macos")]
    let candidates = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ];
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let candidates = [
        "google-chrome",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
    ];

    for c in candidates {
        let p = Path::new(c);
        if p.is_absolute() {
            if p.exists() {
                return Some(c);
            }
        } else if Command::new(c)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return Some(c);
        }
    }
    None
}

/// Pure-Rust zero-dependency PDF 1.4 paginated document generator (A4, 595 x 842 pt).
pub fn render_pure_rust_pdf(doc: &Document) -> Vec<u8> {
    const PAGE_W: f32 = 595.0;
    const PAGE_H: f32 = 842.0;
    const MARGIN_X: f32 = 56.0;
    const TOP_Y: f32 = 786.0;
    const BOTTOM_Y: f32 = 56.0;
    const CONTENT_W: f32 = PAGE_W - MARGIN_X * 2.0;

    let mut pages: Vec<String> = vec![String::new()];
    let mut y = TOP_Y;

    let ensure_space = |needed: f32, pages: &mut Vec<String>, y: &mut f32| {
        if *y - needed < BOTTOM_Y {
            pages.push(String::new());
            *y = TOP_Y;
        }
    };

    for block in &doc.blocks {
        match &block.kind {
            BlockKind::BlankLine => {
                y -= 8.0;
            }
            BlockKind::ThematicBreak => {
                ensure_space(18.0, &mut pages, &mut y);
                let page = pages.last_mut().unwrap();
                page.push_str(&format!(
                    "q 0.80 0.82 0.85 RG 0.8 w {MARGIN_X} {y:.1} m {} {y:.1} l S Q\n",
                    PAGE_W - MARGIN_X
                ));
                y -= 16.0;
            }
            BlockKind::Heading { level, text, .. } => {
                let (font_size, leading, gap_before) = match level {
                    1 => (22.0, 28.0, 14.0),
                    2 => (18.0, 24.0, 12.0),
                    3 => (15.0, 21.0, 10.0),
                    _ => (13.0, 18.0, 8.0),
                };
                y -= gap_before;
                let wrapped = wrap_ascii_words(text, (CONTENT_W / (font_size * 0.52)) as usize);
                for line in wrapped {
                    ensure_space(leading, &mut pages, &mut y);
                    let page = pages.last_mut().unwrap();
                    page.push_str(&pdf_text_line("F2", font_size, MARGIN_X, y, &line));
                    y -= leading;
                }
                y -= 4.0;
            }
            BlockKind::Paragraph { content_range } => {
                let text = doc.buffer.slice_string(content_range.clone());
                let wrapped = wrap_ascii_words(&text, 78);
                for line in wrapped {
                    ensure_space(16.0, &mut pages, &mut y);
                    let page = pages.last_mut().unwrap();
                    page.push_str(&pdf_text_line("F1", 11.0, MARGIN_X, y, &line));
                    y -= 16.0;
                }
                y -= 6.0;
            }
            BlockKind::Blockquote { content_range, .. } => {
                let text = doc.buffer.slice_string(content_range.clone());
                let wrapped = wrap_ascii_words(&text, 72);
                for line in wrapped {
                    ensure_space(16.0, &mut pages, &mut y);
                    let page = pages.last_mut().unwrap();
                    page.push_str(&format!(
                        "q 0.78 0.81 0.85 RG 2.0 w {MARGIN_X} {:.1} m {MARGIN_X} {:.1} l S Q\n",
                        y - 3.0,
                        y + 11.0
                    ));
                    page.push_str(&pdf_text_line("F1", 11.0, MARGIN_X + 12.0, y, &line));
                    y -= 16.0;
                }
                y -= 6.0;
            }
            BlockKind::Callout { kind, title, .. } => {
                let header = title.as_deref().unwrap_or_else(|| kind.default_title());
                ensure_space(18.0, &mut pages, &mut y);
                pages.last_mut().unwrap().push_str(&pdf_text_line(
                    "F2",
                    11.0,
                    MARGIN_X + 12.0,
                    y,
                    header,
                ));
                y -= 16.0;
                for li in (block.line_range.start + 1)..block.line_range.end {
                    let lt = doc.buffer.line_text(li);
                    let prefix_len = zeroview_core::parse_blockquote_prefix(&lt)
                        .map(|(_, len)| len)
                        .unwrap_or(0);
                    let body = &lt[prefix_len.min(lt.len())..];
                    for line in wrap_ascii_words(body, 72) {
                        ensure_space(16.0, &mut pages, &mut y);
                        pages.last_mut().unwrap().push_str(&pdf_text_line(
                            "F1",
                            10.5,
                            MARGIN_X + 12.0,
                            y,
                            &line,
                        ));
                        y -= 15.0;
                    }
                }
                y -= 6.0;
            }
            BlockKind::ListItem {
                ordered,
                number,
                task,
                content_range,
                indent,
                ..
            } => {
                let text = doc.buffer.slice_string(content_range.clone());
                let bullet = match task {
                    Some(true) => "[x] ".to_string(),
                    Some(false) => "[ ] ".to_string(),
                    None if *ordered => format!("{}. ", number.unwrap_or(1)),
                    None => "* ".to_string(),
                };
                let x = MARGIN_X + (*indent as f32 * 14.0);
                let full = format!("{bullet}{text}");
                let wrapped = wrap_ascii_words(&full, 72);
                for line in wrapped {
                    ensure_space(16.0, &mut pages, &mut y);
                    let page = pages.last_mut().unwrap();
                    page.push_str(&pdf_text_line("F1", 11.0, x, y, &line));
                    y -= 16.0;
                }
            }
            BlockKind::CodeBlock { code_range, .. } => {
                let code = doc.buffer.slice_string(code_range.clone());
                for line in code.lines() {
                    ensure_space(14.0, &mut pages, &mut y);
                    let page = pages.last_mut().unwrap();
                    page.push_str(&format!(
                        "q 0.96 0.97 0.98 rg {MARGIN_X} {:.1} {CONTENT_W} 14.0 re f Q\n",
                        y - 3.5
                    ));
                    page.push_str(&pdf_text_line("F3", 9.5, MARGIN_X + 6.0, y, line));
                    y -= 14.0;
                }
                y -= 8.0;
            }
            BlockKind::Table { model, .. } => {
                let header_line = model.headers.join(" | ");
                ensure_space(16.0, &mut pages, &mut y);
                pages.last_mut().unwrap().push_str(&pdf_text_line(
                    "F2",
                    10.0,
                    MARGIN_X,
                    y,
                    &header_line,
                ));
                y -= 16.0;
                for row in &model.rows {
                    ensure_space(15.0, &mut pages, &mut y);
                    let line = row.join(" | ");
                    pages
                        .last_mut()
                        .unwrap()
                        .push_str(&pdf_text_line("F1", 10.0, MARGIN_X, y, &line));
                    y -= 15.0;
                }
                y -= 8.0;
            }
            BlockKind::MathBlock { content_range, .. } => {
                let expr = doc.buffer.slice_string(content_range.clone());
                ensure_space(18.0, &mut pages, &mut y);
                pages.last_mut().unwrap().push_str(&pdf_text_line(
                    "F3",
                    10.5,
                    MARGIN_X + 12.0,
                    y,
                    expr.trim(),
                ));
                y -= 18.0;
            }
            BlockKind::ImageBlock { alt, url, .. } => {
                ensure_space(16.0, &mut pages, &mut y);
                let display_url = summarize_pdf_image_url(url);
                let label = format!("[Image: {} ({})]", alt, display_url);
                pages
                    .last_mut()
                    .unwrap()
                    .push_str(&pdf_text_line("F1", 10.0, MARGIN_X, y, &label));
                y -= 16.0;
            }
            BlockKind::LinkDef { .. } | BlockKind::Toc => {}
            BlockKind::FootnoteDef {
                display_label,
                content_range,
                ..
            } => {
                let text = doc.buffer.slice_string(content_range.clone());
                let full = format!("[{display_label}] {}", text.trim());
                for line in wrap_ascii_words(&full, 76) {
                    ensure_space(14.0, &mut pages, &mut y);
                    pages
                        .last_mut()
                        .unwrap()
                        .push_str(&pdf_text_line("F1", 9.5, MARGIN_X, y, &line));
                    y -= 14.0;
                }
                y -= 4.0;
            }
            BlockKind::Frontmatter { .. } => {}
            BlockKind::HtmlBlock { raw } => {
                let nodes = zeroview_core::parse_html_nodes(raw);
                for node in nodes {
                    let plain = node.plain_text();
                    for line in plain.lines().map(str::trim).filter(|s| !s.is_empty()) {
                        ensure_space(16.0, &mut pages, &mut y);
                        pages
                            .last_mut()
                            .unwrap()
                            .push_str(&pdf_text_line("F1", 10.5, MARGIN_X, y, line));
                        y -= 16.0;
                    }
                }
            }
        }
    }

    assemble_pdf_bytes(&pages, PAGE_W, PAGE_H)
}

fn summarize_pdf_image_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed
        .as_bytes()
        .get(..5)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"data:"))
    {
        let rest = &trimmed[5..];
        let header = rest.split(',').next().unwrap_or("");
        let mime = header.split(';').next().unwrap_or("").trim();
        if mime.is_empty() {
            return "data:embedded".to_string();
        }
        return format!("data:{mime}");
    }
    trimmed.to_string()
}

fn pdf_text_line(font: &str, size: f32, x: f32, y: f32, text: &str) -> String {
    let escaped = escape_pdf_string(text);
    format!("BT /{font} {size:.1} Tf 0 0 0 rg {x:.1} {y:.1} Td ({escaped}) Tj ET\n")
}

fn escape_pdf_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let safe = if ch.is_ascii() && !ch.is_control() {
            ch
        } else {
            '?'
        };
        match safe {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            _ => out.push(safe),
        }
    }
    out
}

fn wrap_ascii_words(text: &str, max_cols: usize) -> Vec<String> {
    let max_cols = max_cols.max(20);
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.is_empty() {
            current.push_str(word);
        } else if current.chars().count() + 1 + word.chars().count() <= max_cols {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(current);
            current = word.to_string();
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn assemble_pdf_bytes(pages: &[String], page_w: f32, page_h: f32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut offsets = vec![0usize];

    let write_obj = |out: &mut Vec<u8>, offsets: &mut Vec<usize>, id: usize, body: &str| {
        offsets.push(out.len());
        let _ = writeln!(out, "{id} 0 obj\n{body}\nendobj");
    };

    let _ = writeln!(out, "%PDF-1.4");
    // 1: Catalog, 2: Pages, 3: Helvetica, 4: Helvetica-Bold, 5: Courier
    let page_count = pages.len().max(1);
    let first_page_id = 6usize;
    let page_kids: String = (0..page_count)
        .map(|i| format!("{} 0 R", first_page_id + i * 2))
        .collect::<Vec<_>>()
        .join(" ");

    write_obj(
        &mut out,
        &mut offsets,
        1,
        "<< /Type /Catalog /Pages 2 0 R >>",
    );
    write_obj(
        &mut out,
        &mut offsets,
        2,
        &format!("<< /Type /Pages /Kids [{page_kids}] /Count {page_count} >>"),
    );
    write_obj(
        &mut out,
        &mut offsets,
        3,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    );
    write_obj(
        &mut out,
        &mut offsets,
        4,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>",
    );
    write_obj(
        &mut out,
        &mut offsets,
        5,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>",
    );

    for (idx, content) in pages.iter().enumerate() {
        let page_id = first_page_id + idx * 2;
        let stream_id = page_id + 1;
        write_obj(
            &mut out,
            &mut offsets,
            page_id,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_w:.0} {page_h:.0}] \
                 /Resources << /Font << /F1 3 0 R /F2 4 0 R /F3 5 0 R >> >> \
                 /Contents {stream_id} 0 R >>"
            ),
        );
        let stream_body = format!(
            "<< /Length {} >>\nstream\n{}endstream",
            content.len(),
            content
        );
        write_obj(&mut out, &mut offsets, stream_id, &stream_body);
    }

    let xref_offset = out.len();
    let _ = writeln!(out, "xref\n0 {}", offsets.len());
    let _ = writeln!(out, "0000000000 65535 f ");
    for off in offsets.iter().skip(1) {
        let _ = writeln!(out, "{off:010} 00000 n ");
    }
    let _ = writeln!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF",
        offsets.len()
    );
    out
}
