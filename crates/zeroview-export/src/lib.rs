pub mod assets;
pub mod html;
pub mod pandoc;
pub mod pdf;

pub use assets::{
    import_image_file, is_image_file, is_image_file as is_image_path, resolve_assets_dir,
    resolve_image_path, resolve_image_path_candidates, save_rgba_png,
};
pub use html::{export_html_file, export_html_string, markdown_to_html_fragment};
pub use pandoc::{PandocFormat, export_with_pandoc, pandoc_available};
pub use pdf::{PdfBackend, PdfExportResult, export_pdf_file};

#[cfg(test)]
mod tests {
    use super::*;
    use zeroview_core::Document;
    use zeroview_theme::builtin_themes;

    #[test]
    fn html_export_contains_themed_content_and_syntax() {
        let theme = &builtin_themes()[0];
        let html = export_html_string(
            "ZeroView Test",
            "# Heading\n\n```rust\nlet x = 1;\n```\n\n- [x] Done",
            theme,
        );
        assert!(html.contains("<title>ZeroView Test</title>"));
        assert!(html.contains("Heading"));
        assert!(html.contains("zv-code-block"));
    }

    #[test]
    fn builtin_themes_reference_known_syntect_themes() {
        let ts = syntect::highlighting::ThemeSet::load_defaults();
        for theme in builtin_themes() {
            assert!(
                ts.themes.contains_key(&theme.colors.syntax_theme),
                "theme `{}` references unknown syntect theme `{}`",
                theme.id,
                theme.colors.syntax_theme
            );
        }
    }

    #[test]
    fn pure_rust_pdf_produces_valid_pdf_header_and_eof() {
        let doc = Document::new(
            1,
            "# ZeroView\n\nParagraph text.\n\n- Bullet item\n\n| A | B |\n| - | - |\n| 1 | 2 |\n",
            None,
        );
        let bytes = pdf::render_pure_rust_pdf(&doc);
        assert!(bytes.starts_with(b"%PDF-1.4"));
        assert!(bytes.ends_with(b"%%EOF\n") || bytes.ends_with(b"%%EOF\r\n"));
    }

    #[test]
    fn html_fragment_omits_document_shell_and_renders_markdown() {
        let frag = markdown_to_html_fragment(
            "# 标题\n\n**加粗** 与 `code`\n\n```rust\nlet x = 1;\n```",
            "InspiredGitHub",
        );
        assert!(!frag.contains("<!DOCTYPE"));
        assert!(!frag.contains("<html"));
        assert!(!frag.contains("<body"));
        assert!(frag.contains("<h1>标题</h1>"));
        assert!(frag.contains("<strong>加粗</strong>"));
        assert!(frag.contains("zv-code-block"));

        // 多次调用复用静态缓存结果一致，且覆盖表格与任务列表与未知主题兜底
        let frag2 = markdown_to_html_fragment(
            "| A | B |\n| - | - |\n| 1 | 2 |\n\n- [x] ok",
            "NonExistentThemeName",
        );
        assert!(frag2.contains("<table>"));
        assert!(frag2.contains("<th>A</th>"));
        assert!(frag2.contains("checkbox"));

        // 完整 HTML 文档导出复用同一片段渲染管线
        let theme = &builtin_themes()[0];
        let sample = "## 子标题\n\n```mermaid\ngraph TD; A-->B;\n```";
        let expected_frag = markdown_to_html_fragment(sample, &theme.colors.syntax_theme);
        let expected_frag_repeat = markdown_to_html_fragment(sample, &theme.colors.syntax_theme);
        assert_eq!(expected_frag, expected_frag_repeat);
        let full = export_html_string("Doc", sample, theme);
        assert!(full.contains(&expected_frag));
    }
}
