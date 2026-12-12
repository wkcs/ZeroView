pub mod assets;
pub mod html;
pub mod pandoc;
pub mod pdf;
pub mod syntax_bundle;

pub use assets::{
    ImageSourceKind, classify_image_source, format_image_ref, import_image_file, is_image_file,
    is_image_file as is_image_path, percent_decode_path, resolve_assets_dir, resolve_image_path,
    resolve_image_path_candidates, save_rgba_png,
};
pub use html::{
    ZEROVIEW_RICH_CLIPBOARD_MARKER, export_html_file, export_html_string,
    markdown_to_html_fragment, markdown_to_rich_clipboard_html,
};
pub use pandoc::{PandocFormat, export_with_pandoc, pandoc_available};
pub use pdf::{PdfBackend, PdfExportResult, export_pdf_file};
pub use syntax_bundle::{
    POPULAR_CODE_LANGUAGES, find_syntax_for_lang, normalize_syntax_lang, shared_syntax_set,
    shared_theme_set,
};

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
        let ts = shared_theme_set();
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

    #[test]
    fn html_and_pdf_export_support_callouts_toc_footnotes_and_emoji() {
        let md = "[TOC]\n\n# 概览 :rocket:\n\n> [!WARNING]\n> 小心操作[^1]\n\n[^1]: 详见手册\n";
        let theme = &builtin_themes()[0];
        let html = export_html_string("Spec", md, theme);
        assert!(html.contains("<nav class=\"zv-toc\">"));
        assert!(html.contains("🚀"));
        assert!(html.contains("zv-callout-warning"));
        assert!(html.contains("footnote-definition"));

        let doc = Document::new(1, md, None);
        let pdf_bytes = pdf::render_pure_rust_pdf(&doc);
        assert!(pdf_bytes.starts_with(b"%PDF-1.4"));
        assert!(pdf_bytes.ends_with(b"%%EOF\n") || pdf_bytes.ends_with(b"%%EOF\r\n"));

        // 行内与块级 LaTeX 公式应走离线 CSS 数学渲染且不把 `_` 误转为 `<em>`
        let math_md = "求 $x_1 + \\frac{a_2}{b_3}$ 满足：\n\n$$\n\\begin{aligned}\na &= b_1 \\\\\nc &= d_2\n\\end{aligned}\n$$\n";
        let math_html = export_html_string("Math", math_md, theme);
        assert!(math_html.contains("zv-math-inline"));
        assert!(math_html.contains("zv-math-frac"));
        assert!(math_html.contains("zv-math-block"));
        assert!(math_html.contains("zv-math-matrix"));
        assert!(!math_html.contains("<em>"));
    }

    #[test]
    fn rich_clipboard_html_inlines_styles_protects_dark_theme_and_handles_heading_math() {
        let themes = builtin_themes();
        let light = themes.iter().find(|t| !t.is_dark).expect("light theme");
        let dark = themes.iter().find(|t| t.is_dark).expect("dark theme");

        let md = "[TOC]\n\n# 标题 $x^2$\n\n> [!TIP]\n> 内联 `code` 与 **粗体**\n\n| 列A | 列B |\n|---|---:|\n| 1 | 2 |\n\n```rust\nlet x = 1;\n```\n";
        let with_marker = markdown_to_rich_clipboard_html(md, dark, true);
        assert!(with_marker.contains(ZEROVIEW_RICH_CLIPBOARD_MARKER));
        // 暗色主题复制富文本必须使用深色文字（#1f2328），防止贴入白底 Word / 飞书隐身
        assert!(with_marker.contains("color:#1f2328"));
        // 关键富文本元素均携带内联样式（兼容剥离 <style> 的编辑器）
        assert!(with_marker.contains("<table style=\"border-collapse:collapse;"));
        assert!(with_marker.contains("border:1px solid"));
        assert!(with_marker.contains("zv-callout-tip"));
        assert!(with_marker.contains("zv-math-inline"));

        let without_marker = markdown_to_rich_clipboard_html(md, light, false);
        assert!(!without_marker.contains(ZEROVIEW_RICH_CLIPBOARD_MARKER));
        assert!(without_marker.contains("border-collapse:collapse"));
    }

    #[test]
    fn two_face_shared_syntax_set_supports_modern_languages_and_aliases() {
        let ss = shared_syntax_set();
        let plain = ss.find_syntax_plain_text();
        for lang in [
            "ts",
            "typescript",
            "tsx",
            "jsx",
            "js",
            "mjs",
            "cjs",
            "javascript",
            "py",
            "python",
            "python3",
            "rs",
            "rust",
            "go",
            "golang",
            "java",
            "kt",
            "kts",
            "kotlin",
            "swift",
            "dart",
            "zig",
            "c",
            "cpp",
            "c++",
            "cc",
            "cxx",
            "cs",
            "csharp",
            "c#",
            "objc",
            "objective-c",
            "sh",
            "bash",
            "zsh",
            "fish",
            "shell",
            "ps1",
            "pwsh",
            "powershell",
            "sql",
            "postgres",
            "mysql",
            "sqlite",
            "json",
            "jsonc",
            "json5",
            "yml",
            "yaml",
            "toml",
            "xml",
            "html",
            "css",
            "scss",
            "sass",
            "vue",
            "svelte",
            "md",
            "markdown",
            "dockerfile",
            "docker",
            "proto",
            "protobuf",
            "graphql",
            "gql",
            "nix",
            "diff",
            "patch",
            "ini",
            "conf",
            "cfg",
            "tex",
            "latex",
            "makefile",
            "make",
            "cmake",
            "lua",
            "ruby",
            "rb",
            "php",
            "r",
            "scala",
            "haskell",
            "hs",
            "elixir",
            "ex",
            "erlang",
            "  TSX  ",
            "TypeScript",
        ] {
            let syn = find_syntax_for_lang(ss, lang)
                .unwrap_or_else(|| panic!("现代语言 `{lang}` 应命中 two-face 语法高亮"));
            assert_ne!(
                syn.name, plain.name,
                "语言 `{lang}` 不应降级命中 Plain Text"
            );
        }

        // 验证容易发生扩展名冲突的语言精准命中目标语法
        assert_eq!(find_syntax_for_lang(ss, "sass").unwrap().name, "Sass");
        assert_eq!(find_syntax_for_lang(ss, "c").unwrap().name, "C");
        assert_eq!(find_syntax_for_lang(ss, "cpp").unwrap().name, "C++");
        assert_eq!(
            find_syntax_for_lang(ss, "objc").unwrap().name,
            "Objective-C"
        );
        assert_eq!(
            find_syntax_for_lang(ss, "tsx").unwrap().name,
            "TypeScriptReact"
        );
        assert_eq!(
            find_syntax_for_lang(ss, "typescript").unwrap().name,
            "TypeScript"
        );
        assert_eq!(find_syntax_for_lang(ss, "toml").unwrap().name, "TOML");
        assert_eq!(
            find_syntax_for_lang(ss, "dockerfile").unwrap().name,
            "Dockerfile"
        );

        // 校验共享主题集合非空且包含默认内置主题
        let ts = shared_theme_set();
        assert!(ts.themes.contains_key("InspiredGitHub"));

        // 自定义未列入别名表的语言应清洗后透传并支持查找
        assert_eq!(normalize_syntax_lang("wgsl").as_deref(), Some("wgsl"));
        assert_eq!(normalize_syntax_lang("  WGSL ").as_deref(), Some("wgsl"));
        assert_eq!(
            find_syntax_for_lang(ss, "wgsl").map(|s| s.name.as_str()),
            Some("WGSL")
        );

        // 纯文本与空语言（含附加元信息与前导分隔符）必须返回 None
        for plain_lang in [
            "plain",
            "text",
            "txt",
            "plaintext",
            "Plain Text",
            "plain   text",
            "plain,no_run",
            "text title=a",
            " ,no_run",
            "",
            "   ",
        ] {
            assert!(
                find_syntax_for_lang(ss, plain_lang).is_none(),
                "纯文本标识 `{plain_lang}` 不应着色"
            );
            assert!(
                normalize_syntax_lang(plain_lang).is_none(),
                "normalize_syntax_lang(`{plain_lang}`) 应返回 None"
            );
        }

        // 附加元信息（Rustdoc / Markdown 代码围栏扩展属性）自动剥离并命中真实语法
        assert_eq!(normalize_syntax_lang("rust,no_run").as_deref(), Some("rs"));
        assert_eq!(normalize_syntax_lang("rust,ignore").as_deref(), Some("rs"));
        assert_eq!(normalize_syntax_lang("ts title=a").as_deref(), Some("ts"));
        assert_eq!(
            find_syntax_for_lang(ss, "rust,no_run").map(|s| s.name.as_str()),
            Some("Rust")
        );
        assert_eq!(
            find_syntax_for_lang(ss, "rust,ignore").map(|s| s.name.as_str()),
            Some("Rust")
        );
        assert_eq!(
            find_syntax_for_lang(ss, "ts title=a").map(|s| s.name.as_str()),
            Some("TypeScript")
        );

        // 常用语言列表应有 36+ 项、无重复 lang_id，且除 mermaid 外每项都能命中真实语法
        assert!(POPULAR_CODE_LANGUAGES.len() >= 36);
        assert!(
            POPULAR_CODE_LANGUAGES
                .iter()
                .any(|(id, _)| *id == "mermaid")
        );
        assert!(
            POPULAR_CODE_LANGUAGES
                .iter()
                .any(|(id, _)| *id == "typescript")
        );
        assert!(POPULAR_CODE_LANGUAGES.iter().any(|(id, _)| *id == "tsx"));
        let mut seen_lang_ids = std::collections::HashSet::new();
        for &(lang_id, label) in POPULAR_CODE_LANGUAGES {
            assert!(!lang_id.is_empty() && !label.is_empty());
            assert!(
                seen_lang_ids.insert(lang_id),
                "POPULAR_CODE_LANGUAGES 中出现重复 lang_id: `{lang_id}`"
            );
            if lang_id != "mermaid" {
                let syn = find_syntax_for_lang(ss, lang_id).unwrap_or_else(|| {
                    panic!("POPULAR_CODE_LANGUAGES 中的 `{lang_id}` 应命中真实语法")
                });
                assert_ne!(syn.name, plain.name);
            }
        }

        // HTML 片段渲染 tsx / toml / dockerfile / rust,no_run 均应输出语法高亮 <span>
        for (lang, code) in [
            ("tsx", "const App = (): JSX.Element => <div>{1 + 2}</div>;"),
            (
                "toml",
                "[package]\nname = \"zeroview\"\nversion = \"0.1.0\"",
            ),
            (
                "dockerfile",
                "FROM rust:1.85-slim\nWORKDIR /app\nRUN cargo build",
            ),
            ("rust,no_run", "fn f() { let n: usize = 42; }"),
        ] {
            let md = format!("```{lang}\n{code}\n```");
            let frag = markdown_to_html_fragment(&md, "InspiredGitHub");
            assert!(
                frag.contains("zv-code-block"),
                "语言 `{lang}` 缺少代码块容器"
            );
            assert!(
                frag.contains("<span"),
                "语言 `{lang}` 未输出高亮 <span>: {frag}"
            );
        }
    }

    #[test]
    fn assets_classify_percent_decode_candidates_and_format_image_ref() {
        // 1. 来源分类（含大小写、空白与尖括号）
        assert_eq!(
            classify_image_source("https://example.com/a.png"),
            ImageSourceKind::RemoteHttp("https://example.com/a.png".to_string())
        );
        assert_eq!(
            classify_image_source("  HTTP://a.test/x.svg  "),
            ImageSourceKind::RemoteHttp("HTTP://a.test/x.svg".to_string())
        );
        assert_eq!(
            classify_image_source(" <https://example.com/a b.png> "),
            ImageSourceKind::RemoteHttp("https://example.com/a b.png".to_string())
        );
        assert_eq!(
            classify_image_source("data:image/png;base64,AAA="),
            ImageSourceKind::DataUri("data:image/png;base64,AAA=".to_string())
        );
        assert_eq!(
            classify_image_source("DATA:image/svg+xml,<svg></svg>"),
            ImageSourceKind::DataUri("DATA:image/svg+xml,<svg></svg>".to_string())
        );
        assert_eq!(
            classify_image_source("assets/my%20pic.png"),
            ImageSourceKind::Local
        );

        // 2. 百分号解码（空格、中文 UTF-8、非法 %、截断、非法 UTF-8 字节）
        assert_eq!(
            percent_decode_path("my%20pic/%E4%B8%AD%E6%96%87.png"),
            "my pic/中文.png"
        );
        assert_eq!(percent_decode_path("100%_ok%ZZ.png"), "100%_ok%ZZ.png");
        assert_eq!(percent_decode_path("tail%2"), "tail%2");
        assert_eq!(percent_decode_path("tail%"), "tail%");
        assert_eq!(percent_decode_path("bad%FF.png"), "bad%FF.png");
        assert_eq!(
            percent_decode_path("mix%20%FF%20c++.png"),
            "mix %FF c++.png"
        );
        assert_eq!(percent_decode_path("%E4%B8%AD%FF%20"), "中%FF ");
        assert_eq!(percent_decode_path("%E4%B8%20"), "%E4%B8 ");

        // 3. 候选路径生成（非本地直接返回空、file:// 四种形态含 UNC、?query#frag 剥离与兜底、解码与原文双候选）
        assert!(resolve_image_path_candidates(None, "https://example.com/a.png").is_empty());
        assert!(resolve_image_path_candidates(None, "data:image/png;base64,AAA=").is_empty());
        assert!(resolve_image_path_candidates(None, "   ").is_empty());

        let win_cands = resolve_image_path_candidates(
            Some(std::path::Path::new("/docs/note.md")),
            "file:///C:/Users/me/my%20pic.png?v=1#top",
        );
        assert_eq!(
            win_cands.first().map(|p| p.as_path()),
            Some(std::path::Path::new("C:/Users/me/my pic.png"))
        );
        assert!(
            win_cands
                .iter()
                .any(|p| p == std::path::Path::new("C:/Users/me/my%20pic.png"))
        );
        assert!(
            win_cands.iter().all(|p| !p.starts_with("/docs")),
            "file:// URI 不应拼接 doc_dir: {win_cands:?}"
        );

        // Windows 百分号编码盘符冒号 file:///C%3A/... 同样归一且不拼 doc_dir
        let win_encoded_drive = resolve_image_path_candidates(
            Some(std::path::Path::new("/docs/note.md")),
            "file:///C%3A/Users/me/pic.png",
        );
        assert_eq!(
            win_encoded_drive.first().map(|p| p.as_path()),
            Some(std::path::Path::new("C:/Users/me/pic.png"))
        );
        assert!(win_encoded_drive.iter().all(|p| !p.starts_with("/docs")));

        // Windows UNC file://server/share/my%20pic.png 保留 // 前缀且不拼 doc_dir
        let unc_cands = resolve_image_path_candidates(
            Some(std::path::Path::new("/docs/note.md")),
            "file://server/share/my%20pic.png",
        );
        assert_eq!(
            unc_cands,
            vec![
                std::path::PathBuf::from("//server/share/my pic.png"),
                std::path::PathBuf::from("//server/share/my%20pic.png"),
            ]
        );

        let unix_cands = resolve_image_path_candidates(
            Some(std::path::Path::new("/docs/note.md")),
            "file://localhost/Users/me/pic.png?t=123#sec",
        );
        assert_eq!(
            unix_cands.first().map(|p| p.as_path()),
            Some(std::path::Path::new("/Users/me/pic.png"))
        );
        assert!(
            unix_cands
                .iter()
                .any(|p| p == std::path::Path::new("/Users/me/pic.png?t=123#sec"))
        );
        assert!(unix_cands.iter().all(|p| !p.starts_with("/docs")));

        // 使用真实临时目录验证 resolve_image_path 端到端命中：
        // %20 空格、中文 URL 编码、file://、?v=1#top、字面含 % 文件名，以及含 `#` 的路径（C#/、foo#1、#inbox/）
        let tmp_root = std::env::temp_dir().join(format!("zv_assets_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_root);
        let assets_sub = tmp_root.join("assets");
        let csharp_sub = tmp_root.join("C#");
        let inbox_sub = tmp_root.join("#inbox");
        std::fs::create_dir_all(&assets_sub).unwrap();
        std::fs::create_dir_all(&csharp_sub).unwrap();
        std::fs::create_dir_all(&inbox_sub).unwrap();
        let doc_file = tmp_root.join("note.md");

        let space_cn_img = assets_sub.join("my 中文图.png");
        std::fs::write(&space_cn_img, b"fake-png").unwrap();
        let literal_pct_img = assets_sub.join("ratio_100%20real.png");
        std::fs::write(&literal_pct_img, b"fake-png").unwrap();
        let csharp_img = csharp_sub.join("pic.png");
        std::fs::write(&csharp_img, b"fake-png").unwrap();
        let hash_file_img = assets_sub.join("foo#1.png");
        std::fs::write(&hash_file_img, b"fake-png").unwrap();
        let inbox_img = inbox_sub.join("pic.png");
        std::fs::write(&inbox_img, b"fake-png").unwrap();

        let resolved_cn = resolve_image_path(
            Some(&doc_file),
            "assets/my%20%E4%B8%AD%E6%96%87%E5%9B%BE.png?v=1#top",
        );
        assert_eq!(resolved_cn.as_deref(), Some(space_cn_img.as_path()));

        let file_uri = format!("file://{}?v=2#frag", space_cn_img.to_string_lossy());
        let resolved_file_uri = resolve_image_path(Some(&doc_file), &file_uri);
        assert_eq!(resolved_file_uri.as_deref(), Some(space_cn_img.as_path()));

        let resolved_literal = resolve_image_path(Some(&doc_file), "assets/ratio_100%20real.png");
        assert_eq!(resolved_literal.as_deref(), Some(literal_pct_img.as_path()));

        assert_eq!(
            resolve_image_path(Some(&doc_file), "C#/pic.png").as_deref(),
            Some(csharp_img.as_path())
        );
        assert_eq!(
            resolve_image_path(Some(&doc_file), "assets/foo#1.png").as_deref(),
            Some(hash_file_img.as_path())
        );
        assert_eq!(
            resolve_image_path(Some(&doc_file), "#inbox/pic.png").as_deref(),
            Some(inbox_img.as_path())
        );

        // import_image_file 复用 format_image_ref，含空格文件名自动 <...> 包裹
        let src_space = tmp_root.join("my diagram (v1).png");
        std::fs::write(&src_space, b"fake-png").unwrap();
        let (copied, md_ref) = import_image_file(&src_space, Some(&doc_file), "assets").unwrap();
        assert!(copied.exists());
        assert_eq!(md_ref, "![my diagram (v1)](<assets/my diagram (v1).png>)");

        let _ = std::fs::remove_dir_all(&tmp_root);

        // 4. format_image_ref（空格/括号/尖括号自动 <...>、对称转义 [ 与 ] 及尾随 \ 保护、同目录/近邻/跨盘符/纯 Windows 路径）
        let tmp = std::env::temp_dir().join("zv_assets_format_ref_doc");
        let doc_f = tmp.join("note.md");
        let img_space = tmp.join("assets").join("my chart.png");
        assert_eq!(
            format_image_ref(&img_space, Some(&doc_f), "图表"),
            "![图表](<assets/my chart.png>)"
        );
        let img_paren = tmp.join("assets").join("chart(1).png");
        assert_eq!(
            format_image_ref(&img_paren, Some(&doc_f), "图[1]"),
            "![图\\[1\\]](<assets/chart(1).png>)"
        );
        // 已转义的 \[ 与 \] 不重复转义
        assert_eq!(
            format_image_ref(&img_paren, Some(&doc_f), "图\\[1\\]"),
            "![图\\[1\\]](<assets/chart(1).png>)"
        );

        // 端到端喂给 zeroview_core::Document::new 确认全部特殊 alt 都能解析回 BlockKind::ImageBlock
        for tricky_alt in ["图[1]", "图\\[1\\]", "图[未闭合", "结尾\\", "双斜杠\\\\]"] {
            let md_line = format_image_ref(&img_paren, Some(&doc_f), tricky_alt);
            let doc = Document::new(1, &md_line, None);
            assert_eq!(
                doc.blocks.len(),
                1,
                "alt `{tricky_alt}` 生成 `{md_line}` 应为单块"
            );
            match &doc.blocks[0].kind {
                zeroview_core::BlockKind::ImageBlock { url, .. } => {
                    assert_eq!(url, "assets/chart(1).png");
                }
                other => panic!(
                    "alt `{tricky_alt}` 生成 `{md_line}` 应解析为 ImageBlock，实际: {other:?}"
                ),
            }
        }

        // 含 < > 的路径在 <...> 内正确转义，与 zeroview_core::parse_markdown_link_dest 无损往返
        let img_angle = tmp.join("assets").join("a<b>.png");
        let formatted_angle = format_image_ref(&img_angle, Some(&doc_f), "尖括号");
        assert_eq!(formatted_angle, "![尖括号](<assets/a\\<b\\>.png>)");
        let dest_inner = formatted_angle
            .strip_prefix("![尖括号](")
            .and_then(|s| s.strip_suffix(')'))
            .unwrap();
        assert_eq!(
            zeroview_core::parse_markdown_link_dest(dest_inner),
            Some(("assets/a<b>.png".to_string(), None))
        );
        let img_simple = tmp.join("assets").join("chart.png");
        assert_eq!(
            format_image_ref(&img_simple, Some(&doc_f), "图表"),
            "![图表](assets/chart.png)"
        );
        // 近邻共享祖先目录支持相对路径
        let sub_doc = tmp.join("docs").join("note.md");
        let sibling_img = tmp.join("images").join("arch.png");
        assert_eq!(
            format_image_ref(&sibling_img, Some(&sub_doc), "架构"),
            "![架构](../images/arch.png)"
        );
        let abs_other = std::path::PathBuf::from("/abs_root/img dir/a.png");
        assert_eq!(
            format_image_ref(&abs_other, None, "绝对图"),
            "![绝对图](</abs_root/img dir/a.png>)"
        );
        // 跨盘符与纯 Windows 反斜杠路径规范为 POSIX `/`（不生成错误相对路径）
        assert_eq!(
            format_image_ref(
                std::path::Path::new("D:/imgs/pic.png"),
                Some(std::path::Path::new("C:/docs/note.md")),
                "跨盘"
            ),
            "![跨盘](D:/imgs/pic.png)"
        );
        assert_eq!(
            format_image_ref(
                std::path::Path::new(r"D:\imgs\my pic.png"),
                Some(std::path::Path::new(r"C:\docs\note.md")),
                "反斜杠跨盘"
            ),
            "![反斜杠跨盘](<D:/imgs/my pic.png>)"
        );
        assert_eq!(
            format_image_ref(
                std::path::Path::new(r"C:\Users\me\my pic.png"),
                None,
                "纯Win"
            ),
            "![纯Win](<C:/Users/me/my pic.png>)"
        );
    }
}
