//! 即时渲染、Markdown/HTML/LaTeX 解析与行投影相关公共 API 集成测试。

use std::ops::Range;
use zeroview_core::*;

#[test]
fn instant_render_hides_and_reveals_markers_losslessly() {
    let line = "Hello **世界** and [ZeroView](https://zeroview.dev)!";
    // Caret outside spans (offset 1) -> markers collapsed
    let inactive = ProjectedLine::project(line, 0, 0, false, &Selection::collapsed(1), false, 0);
    assert_eq!(inactive.display_text, "Hello 世界 and ZeroView!");
    // Clicking 'Z' in ZeroView (display offset 15) maps back to buffer offset 20 (`[ZeroView...` -> index 20 is 'Z')
    let z_disp = inactive.display_text.find("ZeroView").unwrap();
    let z_buf = inactive.display_to_buffer(z_disp);
    assert_eq!(&line[z_buf..z_buf + 8], "ZeroView");
    assert_eq!(inactive.buffer_to_display(z_buf), z_disp);

    // Caret inside `**世界**` (offset 9) -> bold markers revealed, link stays collapsed
    let active_bold = ProjectedLine::project(line, 0, 0, false, &Selection::collapsed(9), false, 0);
    assert_eq!(active_bold.display_text, "Hello **世界** and ZeroView!");
    assert!(active_bold.markers_revealed);
}

#[test]
fn heading_prefix_collapses_when_inactive_and_reveals_on_caret() {
    let line = "## Architecture Overview";
    let inactive = ProjectedLine::project(line, 0, 3, true, &Selection::collapsed(100), false, 3);
    assert_eq!(inactive.display_text, "Architecture Overview");

    let active = ProjectedLine::project(line, 0, 3, true, &Selection::collapsed(5), false, 3);
    assert_eq!(active.display_text, "## Architecture Overview");
}

#[test]
fn markdown_blocks_and_outline_extract_correctly() {
    let sample = "---\ntitle: ZeroView\n---\n\n# Intro\n\n- [ ] Task one\n- [x] Done\n\n| A | B |\n| :--- | ---: |\n| 1 | 2 |\n\n```rust\nfn main() {}\n```\n";
    let doc = Document::new(1, sample, None);
    assert!(matches!(doc.blocks[0].kind, BlockKind::Frontmatter { .. }));
    assert_eq!(doc.outline.len(), 1);
    assert_eq!(doc.outline[0].title, "Intro");
    assert!(
        doc.blocks
            .iter()
            .any(|b| matches!(b.kind, BlockKind::Table { .. }))
    );
    assert!(
        doc.blocks.iter().any(
            |b| matches!(b.kind, BlockKind::CodeBlock { lang: Some(ref l), .. } if l == "rust")
        )
    );
}

#[test]
fn parses_html_blocks_and_inline_html_cleanly() {
    let md = "<div align=\"center\">\n  <h1>ZeroView</h1>\n  <p>Hello <b>World</b> &amp; <code>Rust</code></p>\n</div>\n\nNormal line with <kbd>Ctrl+B</kbd> and <a href=\"https://rust-lang.org\">link</a>.\n";
    let doc = Document::new(1, md, None);
    assert!(matches!(doc.blocks[0].kind, BlockKind::HtmlBlock { .. }));
    assert_eq!(doc.outline.len(), 1);
    assert_eq!(doc.outline[0].title, "ZeroView");

    if let BlockKind::HtmlBlock { raw } = &doc.blocks[0].kind {
        let nodes = parse_html_nodes(raw);
        assert_eq!(nodes.len(), 1);
        if let HtmlNode::Element { tag, .. } = &nodes[0] {
            assert_eq!(tag, "div");
            assert_eq!(nodes[0].align(), HtmlAlign::Center);
        } else {
            panic!("expected div element");
        }
    }

    let line = "Press <kbd>Ctrl+B</kbd> and <a href=\"https://rust-lang.org\">link</a>!";
    let wysiwyg = ProjectedLine::project_with_options(
        line,
        0,
        &Selection::collapsed(10),
        LineProjectionOpts {
            hide_prefix_when_inactive: true,
            ..Default::default()
        },
    );
    assert_eq!(wysiwyg.display_text, "Press Ctrl+B and link!");
    assert!(!wysiwyg.markers_revealed);
    assert!(wysiwyg.runs.iter().any(|r| r.style.code));
    assert!(
        wysiwyg
            .runs
            .iter()
            .any(|r| r.style.link_url.as_deref() == Some("https://rust-lang.org"))
    );

    let cjk_html = parse_html_nodes("<p>中文文本与 <kbd>Ctrl+B</kbd> 和 3 &lt; 5 混排</p>");
    assert_eq!(cjk_html.len(), 1);
    assert_eq!(cjk_html[0].plain_text(), "中文文本与 Ctrl+B 和 3 < 5 混排");
}

#[test]
fn parses_picture_div_center_and_nested_badge_links() {
    let md = "<div align=\"center\">\n\n<picture>\n  <img src=\"assets/logo.png\" width=\"320px\" alt=\"OpenSpace Logo\">\n</picture>\n\n## Title\n\n[![Agents](https://img.shields.io/badge/Agents-Claude-99C9BF.svg)](https://modelcontextprotocol.io/)\n\n</div>\n";
    let doc = Document::new(1, md, None);
    assert!(matches!(doc.blocks[0].kind, BlockKind::HtmlBlock { .. }));
    if let BlockKind::HtmlBlock { raw } = &doc.blocks[0].kind {
        let nodes = parse_html_nodes(raw);
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].align(), HtmlAlign::Center);
        if let HtmlNode::Element { children, .. } = &nodes[0] {
            assert!(
                children
                    .iter()
                    .any(|c| matches!(c, HtmlNode::Element { tag, .. } if tag == "picture"))
            );
        } else {
            panic!("expected root div");
        }
    }

    let badge = "[![Agents](https://img.shields.io/badge/Agents-Claude-99C9BF.svg)](https://modelcontextprotocol.io/)";
    let wysiwyg = ProjectedLine::project_with_options(
        badge,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts {
            hide_prefix_when_inactive: true,
            ..Default::default()
        },
    );
    assert_eq!(wysiwyg.display_text, "Agents");
    assert_eq!(
        wysiwyg.runs[0].style.link_url.as_deref(),
        Some("https://modelcontextprotocol.io/")
    );
}

#[test]
fn parses_and_formats_latex_math() {
    let eq =
        r"E = mc^2 \quad \Longrightarrow \quad \int_{-\infty}^{\infty} e^{-x^2}\,dx = \sqrt{\pi}";
    let ast = parse_latex_math(eq);
    assert!(matches!(ast, MathNode::Row(ref items) if items.len() > 8));

    let frac_ast = parse_latex_math(r"\frac{a+b}{c_1} + \sqrt[3]{x}");
    assert!(matches!(frac_ast, MathNode::Row(_)));

    let mat_ast = parse_latex_math(r"\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}");
    assert!(
        matches!(mat_ast, MathNode::Matrix { ref rows, .. } if rows.len() == 2 && rows[0].len() == 2)
    );

    let inline_pretty = format_inline_math_unicode(r"\alpha^2 + \beta_i \leq \sqrt{\pi}");
    assert!(inline_pretty.contains('α'));
    assert!(inline_pretty.contains('²'));
    assert!(inline_pretty.contains('ᵢ'));
    assert!(inline_pretty.contains('≤'));
    assert!(inline_pretty.contains("√π"));
}

#[test]
fn inline_math_projects_unicode_and_maps_offsets() {
    let line = r"Area is $A = \pi r^2$ end";
    let inactive = ProjectedLine::project(line, 0, 0, false, &Selection::collapsed(1), false, 0);
    assert_eq!(inactive.display_text, "Area is A = πr² end");
    let end_disp = inactive.display_text.find("end").unwrap();
    let end_buf = inactive.display_to_buffer(end_disp);
    assert_eq!(&line[end_buf..end_buf + 3], "end");
    assert_eq!(inactive.buffer_to_display(end_buf), end_disp);

    // Moving caret inside `$...$` reveals editable LaTeX
    let math_pos = line.find(r"\pi").unwrap();
    let active =
        ProjectedLine::project(line, 0, 0, false, &Selection::collapsed(math_pos), false, 0);
    assert_eq!(active.display_text, line);
}

#[test]
fn cursor_and_selection_reveal_inline_and_heading_markdown() {
    let heading = "## Title **bold**";
    let heading_opts = LineProjectionOpts {
        prefix_marker_len: 3,
        hide_prefix_when_inactive: true,
        source_mode: false,
        inline_parse_start_rel: 3,
        reveal_prefix_on_cursor: true,
        reveal_inline_on_cursor: true,
    };
    let off_line = Selection::collapsed(heading.len() + 5);
    let h_inactive = ProjectedLine::project_with_options(heading, 0, &off_line, heading_opts);
    assert_eq!(h_inactive.display_text, "Title bold");

    let caret_on_title = Selection::collapsed(5);
    let h_line_active =
        ProjectedLine::project_with_options(heading, 0, &caret_on_title, heading_opts);
    assert_eq!(h_line_active.display_text, "## Title bold");

    let caret_on_bold = Selection::collapsed(heading.find("bold").unwrap() + 1);
    let h_span_active =
        ProjectedLine::project_with_options(heading, 0, &caret_on_bold, heading_opts);
    assert_eq!(h_span_active.display_text, "## Title **bold**");

    let list_line = "- item [link](https://example.com) and **strong**";
    let list_opts = LineProjectionOpts {
        prefix_marker_len: 2,
        hide_prefix_when_inactive: true,
        source_mode: false,
        inline_parse_start_rel: 2,
        reveal_prefix_on_cursor: false,
        reveal_inline_on_cursor: true,
    };
    let caret_in_link = Selection::collapsed(list_line.find("link").unwrap() + 1);
    let l_active = ProjectedLine::project_with_options(list_line, 0, &caret_in_link, list_opts);
    assert_eq!(
        l_active.display_text,
        "item [link](https://example.com) and strong"
    );

    // 拖选从链接内部起拖并扫过后面的加粗跨度：仅起拖锚点所在的链接保持展开，
    // 被选区扫过的后续 `**strong**` 保持折叠不连锁跳动（与 Typora 行为一致）。
    let sel_both = Selection {
        anchor: list_line.find("link").unwrap(),
        head: list_line.len(),
    };
    let l_sel = ProjectedLine::project_with_options(list_line, 0, &sel_both, list_opts);
    assert_eq!(
        l_sel.display_text,
        "item [link](https://example.com) and strong"
    );

    // 从普通正文起拖扫过链接与加粗：两者均保持折叠，避免长 URL 撑开折行。
    let sel_from_plain = Selection {
        anchor: 2,
        head: list_line.len(),
    };
    let l_plain_sel = ProjectedLine::project_with_options(list_line, 0, &sel_from_plain, list_opts);
    assert_eq!(l_plain_sel.display_text, "item link and strong");
}

#[test]
fn ultra_long_line_skips_inline_parse_and_clips_display_window() {
    // 构造 40KB 超长单行（含 Markdown 标记与多字节汉字），验证：
    // 1) parse_inline_spans 在超过 8KB 时自动跳过复杂行内嵌套解析；
    // 2) ProjectedLine 在超过 16KB 时自动按光标邻域开窗裁剪且双向映射精准。
    let chunk = "数据**加粗**`code`[link](https://example.com) ";
    let repeat_n = (40 * 1024) / chunk.len() + 2;
    let long_line = chunk.repeat(repeat_n);
    assert!(long_line.len() > DISPLAY_LINE_MAX_BYTES * 2);
    assert!(parse_inline_spans(&long_line, 0).is_empty());

    // 光标在行中段（约 20KB 处），应围绕光标开窗且两侧均有省略提示
    let mut mid = long_line.len() / 2;
    while !long_line.is_char_boundary(mid) {
        mid += 1;
    }
    let proj = ProjectedLine::project(&long_line, 0, 0, false, &Selection::collapsed(mid), true, 0);
    assert!(proj.is_long_line_clipped);
    assert!(proj.display_text.len() <= DISPLAY_LINE_MAX_BYTES + 256);
    assert!(proj.display_text.starts_with("… "));
    assert!(proj.display_text.contains("行过长，已折叠剩余"));

    // 校验光标位置的双向映射精确无偏移（按完整 UTF-8 字符比较）
    let disp_at_mid = proj.buffer_to_display(mid);
    assert_eq!(proj.display_to_buffer(disp_at_mid), mid);
    let ch_len = long_line[mid..].chars().next().unwrap().len_utf8();
    assert_eq!(
        &long_line[mid..mid + ch_len],
        &proj.display_text[disp_at_mid..disp_at_mid + ch_len]
    );
}

#[test]
fn split_styled_runs_precisely_slices_by_overlay_ranges() {
    let line = "Hello **world** test";
    let sel = Selection::collapsed(0);
    let live_opts = LineProjectionOpts {
        reveal_prefix_on_cursor: true,
        reveal_inline_on_cursor: true,
        ..Default::default()
    };
    let proj = ProjectedLine::project_with_options(line, 100, &sel, live_opts);
    // 原始 runs: "Hello " (100..106), "world" (108..113, bold), " test" (115..120)
    // 用跨越第 1 个和第 2 个 run 的 overlay [102..111] 切分
    let split = split_styled_runs(&proj.runs, std::slice::from_ref(&(102..111)));
    let slices: Vec<(Range<usize>, &str, bool)> = split
        .iter()
        .map(|r| {
            (
                r.buffer_range.clone(),
                &proj.display_text[r.display_range.clone()],
                r.style.bold,
            )
        })
        .collect();
    assert_eq!(
        slices,
        vec![
            (100..102, "He", false),
            (102..106, "llo ", false),
            (108..111, "wor", true),
            (111..113, "ld", true),
            (115..120, " test", false),
        ]
    );
    for r in &split {
        assert_eq!(r.display_range.len(), r.buffer_range.len());
    }

    // 空 overlay 切片或空字节区间（如 102..102）应保持原 runs 不变
    assert_eq!(split_styled_runs(&proj.runs, &[]), proj.runs);
    assert_eq!(
        split_styled_runs(&proj.runs, std::slice::from_ref(&(102..102))),
        proj.runs
    );

    // 重叠多区间 [101..104, 102..111, 109..112] 应正确去重排序切分
    let multi = split_styled_runs(&proj.runs, &[101..104, 102..111, 109..112]);
    let multi_slices: Vec<(Range<usize>, &str, bool)> = multi
        .iter()
        .map(|r| {
            (
                r.buffer_range.clone(),
                &proj.display_text[r.display_range.clone()],
                r.style.bold,
            )
        })
        .collect();
    assert_eq!(
        multi_slices,
        vec![
            (100..101, "H", false),
            (101..102, "e", false),
            (102..104, "ll", false),
            (104..106, "o ", false),
            (108..109, "w", true),
            (109..111, "or", true),
            (111..112, "l", true),
            (112..113, "d", true),
            (115..120, " test", false),
        ]
    );
}

#[test]
fn split_styled_runs_preserves_collapsed_math_runs() {
    let sel = Selection::collapsed(0);
    let live_opts = LineProjectionOpts {
        reveal_prefix_on_cursor: true,
        reveal_inline_on_cursor: true,
        ..Default::default()
    };

    // 等长替换型折叠公式：`a^2` (3 字节) -> `a²` (3 字节)，不得按字节切入 `'²'` 中间
    let line = "x $a^2$ y";
    let proj = ProjectedLine::project_with_options(line, 0, &sel, live_opts);
    let split = split_styled_runs(&proj.runs, std::slice::from_ref(&(3..5)));
    let math_slices: Vec<&str> = split
        .iter()
        .filter_map(|r| {
            // 所有返回 Run 的 display_range 必须为合法 UTF-8 切片（不会 panic）
            let s = &proj.display_text[r.display_range.clone()];
            r.style.math.then_some(s)
        })
        .collect();
    assert_eq!(math_slices, vec!["a²"]);

    // 不等长替换型折叠公式：`\pi` (3 字节) -> `π` (2 字节)，保持整体不切分
    let pi_line = r"x $\pi$ y";
    let pi_proj = ProjectedLine::project_with_options(pi_line, 0, &sel, live_opts);
    let pi_split = split_styled_runs(&pi_proj.runs, std::slice::from_ref(&(4..5)));
    let pi_math_runs: Vec<&StyledRun> = pi_split.iter().filter(|r| r.style.math).collect();
    assert_eq!(pi_math_runs.len(), 1);
    assert_eq!(pi_math_runs[0].buffer_range, 3..6);
    assert_eq!(
        &pi_proj.display_text[pi_math_runs[0].display_range.clone()],
        "π"
    );
    for r in &pi_split {
        let _ = &pi_proj.display_text[r.display_range.clone()];
    }
}

#[test]
fn standalone_and_inline_image_parsing_strips_titles_angle_brackets_and_multi_image_lines() {
    // 1. 独立图剥离可选标题与尖括号空格路径
    let doc1 = Document::new(
        1,
        "![封面](pic.png \"示例标题\")\n![架构](<my dir/a b.png> '说明')\n![括号](pic(1).png (含括号标题))\n![引号含括号](a.png \"图 (1)\")\n",
        None,
    );
    match &doc1.blocks[0].kind {
        BlockKind::ImageBlock { alt, url, .. } => {
            assert_eq!(alt, "封面");
            assert_eq!(url, "pic.png");
        }
        other => panic!("期望 ImageBlock，实际: {other:?}"),
    }
    match &doc1.blocks[1].kind {
        BlockKind::ImageBlock { alt, url, .. } => {
            assert_eq!(alt, "架构");
            assert_eq!(url, "my dir/a b.png");
        }
        other => panic!("期望 ImageBlock，实际: {other:?}"),
    }
    match &doc1.blocks[2].kind {
        BlockKind::ImageBlock { alt, url, .. } => {
            assert_eq!(alt, "括号");
            assert_eq!(url, "pic(1).png");
        }
        other => panic!("期望 ImageBlock，实际: {other:?}"),
    }
    match &doc1.blocks[3].kind {
        BlockKind::ImageBlock { alt, url, .. } => {
            assert_eq!(alt, "引号含括号");
            assert_eq!(url, "a.png");
        }
        other => panic!("期望 ImageBlock，实际: {other:?}"),
    }

    // 2. 同行多图与图后带文本必须回归 Paragraph，不可误判为单个 ImageBlock
    let doc2 = Document::new(2, "![a](1.png) ![b](2.png)\n![a](1.png) 后续文本\n", None);
    assert!(matches!(doc2.blocks[0].kind, BlockKind::Paragraph { .. }));
    assert!(matches!(doc2.blocks[1].kind, BlockKind::Paragraph { .. }));

    // 3. 行内图片与行内链接复用 parse_markdown_link_dest（修复尖括号空格截断与可选标题剥离）
    let line = "![a](1.png) ![b](<two pic.png> \"t\") [文档](<my docs/guide v2.md> '说明')";
    let spans = parse_inline_spans(line, 0);
    let imgs: Vec<_> = spans
        .iter()
        .filter(|s| s.kind == InlineSpanKind::Image)
        .collect();
    assert_eq!(imgs.len(), 2);
    assert_eq!(imgs[0].url.as_deref(), Some("1.png"));
    assert_eq!(imgs[1].url.as_deref(), Some("two pic.png"));
    let links: Vec<_> = spans
        .iter()
        .filter(|s| s.kind == InlineSpanKind::Link)
        .collect();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].url.as_deref(), Some("my docs/guide v2.md"));

    // 4. parse_markdown_link_dest 边界行为
    assert_eq!(parse_markdown_link_dest(""), None);
    assert_eq!(parse_markdown_link_dest("   "), None);
    assert_eq!(parse_markdown_link_dest("<a\nb.png>"), None);
    assert_eq!(parse_markdown_link_dest("a.png extra_word"), None);
    assert_eq!(parse_markdown_link_dest("a.png \"t\" extra"), None);
    assert_eq!(parse_markdown_link_dest("a(b.png"), None);
    assert_eq!(
        parse_markdown_link_dest("<C:\\Users\\nick\\my pic.png> \"win\""),
        Some((
            "C:\\Users\\nick\\my pic.png".to_string(),
            Some("win".to_string())
        ))
    );
}

#[test]
fn inline_br_html_img_sub_sup_and_conflicts_parse_and_project_cleanly() {
    // 1. <br> 投影为真实 '\n'，光标移入展开对应 <br> 原文，另一处保持换行
    let line = "第一行<br>第二行<BR />第三行";
    let reveal_opts = LineProjectionOpts {
        reveal_prefix_on_cursor: true,
        reveal_inline_on_cursor: true,
        ..Default::default()
    };
    let collapsed =
        ProjectedLine::project_with_options(line, 0, &Selection::collapsed(0), reveal_opts);
    assert_eq!(collapsed.display_text, "第一行\n第二行\n第三行");
    let br_pos = line.find("<br>").unwrap() + 1;
    let expanded =
        ProjectedLine::project_with_options(line, 0, &Selection::collapsed(br_pos), reveal_opts);
    assert_eq!(expanded.display_text, "第一行<br>第二行\n第三行");
    // 嵌套加粗内 <br> 替换成 '\n' 且继承加粗样式，无重叠区间
    let bold_br = "**粗体<br>续行**";
    let bold_proj = ProjectedLine::project_with_options(
        bold_br,
        0,
        &Selection::collapsed(bold_br.len() + 5),
        reveal_opts,
    );
    assert_eq!(bold_proj.display_text, "粗体\n续行");
    assert!(bold_proj.runs.iter().all(|r| r.style.bold));
    assert!(bold_proj.runs.iter().any(|r| {
        &bold_proj.display_text[r.display_range.clone()] == "\n"
            && r.style.bold
            && r.style.is_replaced
    }));

    // 2. 段落内 <img ... />、HTML5 <img ...>、大小写与无引号属性归入 Image 且投影为可见芯片；无 src 不误吞
    let html_img_line = "前 <img src=\"a.png\" alt=\"图标\" /> 中 <IMG SRC='b.png'> 与 <img src=c.png alt=无引号> 空 <img alt=\"无源\" /> 后";
    let spans = parse_inline_spans(html_img_line, 0);
    let imgs: Vec<_> = spans
        .iter()
        .filter(|s| s.kind == InlineSpanKind::Image)
        .collect();
    assert_eq!(imgs.len(), 3);
    assert_eq!(imgs[0].url.as_deref(), Some("a.png"));
    assert_eq!(imgs[1].url.as_deref(), Some("b.png"));
    assert_eq!(imgs[2].url.as_deref(), Some("c.png"));
    // 无 src 的 <img> 不能被吞为 HtmlHidden
    assert!(!spans.iter().any(|s| s.kind == InlineSpanKind::HtmlHidden));

    let proj_img = ProjectedLine::project_with_options(
        html_img_line,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
    );
    assert!(proj_img.display_text.contains("[图标]"));
    assert!(proj_img.display_text.contains("[图片]"));
    assert!(proj_img.display_text.contains("[无引号]"));
    assert!(proj_img.display_text.contains("<img alt=\"无源\" />"));
    assert!(
        proj_img
            .runs
            .iter()
            .any(|r| r.style.inline_image && r.style.is_replaced)
    );

    // Markdown 行内图片：有 alt 保留 alt 并置 inline_image，无 alt 替换为 [图片]
    let md_img_line = "看 ![封面](cover.png) 和 ![](empty.png)";
    let proj_md_img = ProjectedLine::project_with_options(
        md_img_line,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
    );
    assert_eq!(proj_md_img.display_text, "看 封面 和 [图片]");
    assert!(proj_md_img.runs.iter().any(|r| {
        &proj_md_img.display_text[r.display_range.clone()] == "封面"
            && r.style.inline_image
            && !r.style.is_replaced
    }));
    assert!(proj_md_img.runs.iter().any(|r| {
        &proj_md_img.display_text[r.display_range.clone()] == "[图片]"
            && r.style.inline_image
            && r.style.is_replaced
    }));

    // 3. ~下标~ / ^上标^ / <sub> / <sup> Unicode 替换、中文降级与光标展开
    assert_eq!(
        try_to_unicode_subscript("0123456789+-=()aehijklmnoprstuvx").as_deref(),
        Some("₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₐₑₕᵢⱼₖₗₘₙₒₚᵣₛₜᵤᵥₓ")
    );
    assert_eq!(try_to_unicode_subscript("q"), None);
    assert_eq!(try_to_unicode_subscript(""), None);
    assert_eq!(
        try_to_unicode_superscript("0123456789+-=()abcdefghijklmnoprstuvwxyzABDEGHIJKLMNOPRTUVW")
            .as_deref(),
        Some("⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ᵃᵇᶜᵈᵉᶠᵍʰⁱʲᵏˡᵐⁿᵒᵖʳˢᵗᵘᵛʷˣʸᶻᴬᴮᴰᴱᴳᴴᴵᴶᴷᴸᴹᴺᴼᴾᴿᵀᵁⱽᵂ")
    );
    assert_eq!(try_to_unicode_superscript("q"), None);
    assert_eq!(try_to_unicode_superscript("注"), None);
    assert_eq!(try_to_unicode_superscript(""), None);

    let sub_sup = "H~2~O 与 x^2^ 与 <sub>n</sub> 与 <sup>注</sup>";
    let proj =
        ProjectedLine::project_with_options(sub_sup, 0, &Selection::collapsed(0), reveal_opts);
    assert!(proj.display_text.contains("H₂O"));
    assert!(proj.display_text.contains("x²"));
    assert!(proj.display_text.contains("ₙ"));
    assert!(proj.display_text.contains("注"));
    assert!(
        proj.runs
            .iter()
            .any(|r| r.style.superscript && !r.style.is_replaced)
    );
    assert!(
        proj.runs
            .iter()
            .any(|r| r.style.subscript && r.style.is_replaced)
    );

    // 校验任意 buffer 偏移映射到 display 均落在合法 UTF-8 字符边界
    for b in 0..=sub_sup.len() {
        if sub_sup.is_char_boundary(b) {
            let d = proj.buffer_to_display(b);
            assert!(proj.display_text.is_char_boundary(d));
        }
    }
    // 光标移入 H~2~O 展开原文
    let sub_pos = sub_sup.find('2').unwrap();
    let proj_sub_active = ProjectedLine::project_with_options(
        sub_sup,
        0,
        &Selection::collapsed(sub_pos),
        reveal_opts,
    );
    assert!(proj_sub_active.display_text.contains("H~2~O"));

    // 4. 冲突隔离验证（~~删除线~~、未闭合 ~~、[^1] 脚注、$x^2$ 公式、空白、转义、行内代码）
    let conflict = "~~删除~~ 未闭~~a~ 见[^1]和[^2] 区间 ~10 ~ 20 公式 $a^2+b^2$ 转义 \\~1~ \\^2^ 代码 `~x~ ^y^` 括号 x^a[1]^";
    let c_spans = parse_inline_spans(conflict, 0);
    assert!(
        c_spans
            .iter()
            .any(|s| s.kind == InlineSpanKind::Strikethrough)
    );
    assert!(c_spans.iter().any(|s| s.kind == InlineSpanKind::InlineMath));
    assert!(c_spans.iter().any(|s| s.kind == InlineSpanKind::InlineCode));
    assert!(
        !c_spans
            .iter()
            .any(|s| s.kind == InlineSpanKind::Superscript)
    );
    assert!(!c_spans.iter().any(|s| s.kind == InlineSpanKind::Subscript));

    // 5. 大纲剥离在 <br>/上下标/<img> 下保持整洁
    assert_eq!(strip_inline_markdown("Hello<br>World"), "Hello World");
    assert_eq!(
        strip_inline_markdown("H~2~O 与 x^2^ 与 <sup>注</sup>"),
        "H2O 与 x2 与 注"
    );
    assert_eq!(
        strip_inline_markdown("标题 <img src=\"a.png\" alt=\"图标\" />"),
        "标题 图标"
    );
}

#[test]
fn equal_length_replaced_segments_keep_utf8_boundaries_and_monotonic_mapping() {
    // 1. `"![](a.g)"` (8 字节) -> `"[图片]"` (8 字节) 等长替换
    // 2. `"$a_1中\\pi$"` 中内容 `"a_1中\\pi"` (9 字节) -> `"a₁中π"` (9 字节) 等长替换
    for line in ["前 ![](a.g) 后", "值 $a_1中\\pi$ 尾"] {
        let proj = ProjectedLine::project_with_options(
            line,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts::default(),
        );
        assert!(
            proj.segments.iter().any(|s| s.is_replaced),
            "行 `{line}` 应产生替换型 OffsetSegment"
        );

        // 全 buffer 字符边界遍历：映射到 display 均须合法且单调非递减
        let mut prev_disp = 0usize;
        for b in 0..=line.len() {
            if line.is_char_boundary(b) {
                let d = proj.buffer_to_display(b);
                assert!(
                    proj.display_text.is_char_boundary(d),
                    "buffer_to_display({b})={d} 非法 UTF-8 边界，display=`{}`",
                    proj.display_text
                );
                assert!(
                    d >= prev_disp,
                    "buffer_to_display 发生非单调倒退：{prev_disp} -> {d} (b={b})"
                );
                prev_disp = d;
            }
        }

        // 全 display 字符边界遍历：映射回 buffer 均须合法且单调非递减
        let mut prev_buf = 0usize;
        for d in 0..=proj.display_text.len() {
            if proj.display_text.is_char_boundary(d) {
                let b = proj.display_to_buffer(d);
                assert!(
                    line.is_char_boundary(b),
                    "display_to_buffer({d})={b} 非法 UTF-8 边界，line=`{line}`"
                );
                assert!(
                    b >= prev_buf,
                    "display_to_buffer 发生非单调倒退：{prev_buf} -> {b} (d={d})"
                );
                prev_buf = b;
            }
        }
    }
}

#[test]
fn nested_badge_links_html_img_trailing_slash_sub_br_and_angle_dest_guards() {
    // 1. 徽章链接 `[![alt](img.png)](https://x.test)` 保留内层 Image 且链接优先指向外层
    let b1 = "[![alt](img.png)](https://x.test)";
    let s1 = parse_inline_spans(b1, 0);
    assert!(
        s1.iter()
            .any(|s| s.kind == InlineSpanKind::Link && s.url.as_deref() == Some("https://x.test"))
    );
    assert!(
        s1.iter()
            .any(|s| s.kind == InlineSpanKind::Image && s.url.as_deref() == Some("img.png"))
    );
    let p1 = ProjectedLine::project_with_options(
        b1,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
    );
    assert_eq!(p1.display_text, "alt");
    assert_eq!(p1.runs[0].style.link_url.as_deref(), Some("https://x.test"));
    assert!(p1.runs[0].style.inline_image);

    // 2. 空 alt 徽章链接 `[![](img.png)](https://x.test)`
    let b2 = "[![](img.png)](https://x.test)";
    let s2 = parse_inline_spans(b2, 0);
    assert!(
        s2.iter()
            .any(|s| s.kind == InlineSpanKind::Image && s.url.as_deref() == Some("img.png"))
    );
    let p2 = ProjectedLine::project_with_options(
        b2,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
    );
    assert_eq!(p2.display_text, "[图片]");
    assert_eq!(p2.runs[0].style.link_url.as_deref(), Some("https://x.test"));
    assert!(p2.runs[0].style.inline_image && p2.runs[0].style.is_replaced);

    // 3. 加粗包裹图片的链接 `[**![icon](a.png)**](https://x.test)`
    let b3 = "[**![icon](a.png)**](https://x.test)";
    let s3 = parse_inline_spans(b3, 0);
    assert!(
        s3.iter()
            .any(|s| s.kind == InlineSpanKind::Image && s.url.as_deref() == Some("a.png"))
    );
    let p3 = ProjectedLine::project_with_options(
        b3,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
    );
    assert_eq!(p3.display_text, "icon");
    assert!(p3.runs[0].style.bold && p3.runs[0].style.inline_image);
    assert_eq!(p3.runs[0].style.link_url.as_deref(), Some("https://x.test"));

    // 4. HTML `<a href="https://x.test"><img src="a.png" alt="图标"></a>` 外层链接不被内层图片覆盖
    let h4 = "<a href=\"https://x.test\"><img src=\"a.png\" alt=\"图标\"></a>";
    let s4 = parse_inline_spans(h4, 0);
    assert!(
        s4.iter()
            .any(|s| s.kind == InlineSpanKind::Image && s.url.as_deref() == Some("a.png"))
    );
    let p4 = ProjectedLine::project_with_options(
        h4,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
    );
    assert_eq!(p4.display_text, "[图标]");
    assert_eq!(p4.runs[0].style.link_url.as_deref(), Some("https://x.test"));
    assert!(p4.runs[0].style.inline_image && p4.runs[0].style.is_replaced);

    // 5. HTML `<img>` 无引号属性末尾斜杠不被误删
    let h5 = "图 <img src=https://example.com/ > 与 <img src=\"a.png\" alt=foo/ > 尾";
    let s5 = parse_inline_spans(h5, 0);
    let imgs5: Vec<_> = s5
        .iter()
        .filter(|s| s.kind == InlineSpanKind::Image)
        .collect();
    assert_eq!(imgs5.len(), 2);
    assert_eq!(imgs5[0].url.as_deref(), Some("https://example.com/"));
    let p5 = ProjectedLine::project_with_options(
        h5,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
    );
    assert!(p5.display_text.contains("[foo/]"));

    // 6. `<sub>a<br>b</sub>` 内含子 `<br>` 不误整体替换，保留真实换行并继承 subscript
    let sub_br = "<sub>a<br>b</sub>";
    let p_sub_br = ProjectedLine::project_with_options(
        sub_br,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
    );
    assert_eq!(p_sub_br.display_text, "a\nb");
    assert!(p_sub_br.runs.iter().all(|r| r.style.subscript));
    assert!(p_sub_br.runs.iter().any(|r| {
        &p_sub_br.display_text[r.display_range.clone()] == "\n" && r.style.is_replaced
    }));

    // 7. 尖括号目标拒绝控制字符与未转义 `<`
    assert_eq!(parse_markdown_link_dest("<a<b.png>"), None);
    assert_eq!(parse_markdown_link_dest("<a\x00b.png>"), None);
    assert_eq!(parse_markdown_link_dest("<a\tb.png>"), None);
}

#[test]
fn projected_line_with_options_matches_live_and_source_modes() {
    let opts_live = LineProjectionOpts {
        prefix_marker_len: 2,
        hide_prefix_when_inactive: true,
        source_mode: false,
        inline_parse_start_rel: 2,
        reveal_prefix_on_cursor: false,
        reveal_inline_on_cursor: true,
    };
    // `"# **标题**"` 共 12 字节，使用 100 表示光标不在本行内以验证折叠投影
    let live =
        ProjectedLine::project_with_options("# **标题**", 0, &Selection::collapsed(100), opts_live);
    assert_eq!(live.display_text, "标题");

    let opts_source = LineProjectionOpts {
        source_mode: true,
        ..opts_live
    };
    let src = ProjectedLine::project_with_options(
        "# **标题**",
        0,
        &Selection::collapsed(100),
        opts_source,
    );
    assert_eq!(src.display_text, "# **标题**");
}

#[test]
fn selection_inline_reveal_only_expands_anchor_span_and_not_swept_spans() {
    let line = "- **70.8% Average Quality** — +30pp above **ClawWork**";
    let opts = LineProjectionOpts {
        prefix_marker_len: 2,
        hide_prefix_when_inactive: true,
        source_mode: false,
        inline_parse_start_rel: 2,
        reveal_prefix_on_cursor: false,
        reveal_inline_on_cursor: true,
    };

    // 1. 从第 1 个粗体内部起拖到行尾（跨过第 2 个粗体）：仅第 1 个粗体展开，第 2 个粗体保持折叠
    let anchor_in_first = line.find("70.8%").unwrap();
    let sel_across = Selection::new(anchor_in_first, line.len());
    let proj = ProjectedLine::project_with_options(line, 0, &sel_across, opts);
    assert_eq!(
        proj.display_text,
        "**70.8% Average Quality** — +30pp above ClawWork"
    );

    // 2. 全选文档（从行首 0 到末尾）：行内粗体均不误展开
    let sel_all = Selection::new(0, line.len());
    let proj_all = ProjectedLine::project_with_options(line, 0, &sel_all, opts);
    assert_eq!(
        proj_all.display_text,
        "70.8% Average Quality — +30pp above ClawWork"
    );

    // 3. 折叠光标落入第 2 个粗体内部：立即展开该粗体
    let caret_second = Selection::collapsed(line.find("ClawWork").unwrap() + 2);
    let proj_second = ProjectedLine::project_with_options(line, 0, &caret_second, opts);
    assert_eq!(
        proj_second.display_text,
        "70.8% Average Quality — +30pp above **ClawWork**"
    );
}

#[test]
fn split_table_row_ranges_maps_exact_trimmed_cell_bytes_with_utf8_and_escapes() {
    let base = 120usize;
    let line = "| **指标** | a \\| b |   | 右对齐 |";
    let ranges = zeroview_core::split_table_row_ranges(line, base).expect("有效表格行");
    assert_eq!(ranges.len(), 4);
    assert_eq!(
        &line[ranges[0].start - base..ranges[0].end - base],
        "**指标**"
    );
    assert_eq!(
        &line[ranges[1].start - base..ranges[1].end - base],
        "a \\| b"
    );
    assert!(ranges[2].is_empty());
    assert_eq!(
        &line[ranges[3].start - base..ranges[3].end - base],
        "右对齐"
    );

    // 无首尾管道符表格行同样准确映射
    let bare = "Alpha | Beta";
    let bare_ranges = zeroview_core::split_table_row_ranges(bare, 10).expect("无首尾竖线表格行");
    assert_eq!(bare_ranges.len(), 2);
    assert_eq!(
        &bare[bare_ranges[0].start - 10..bare_ranges[0].end - 10],
        "Alpha"
    );
    assert_eq!(
        &bare[bare_ranges[1].start - 10..bare_ranges[1].end - 10],
        "Beta"
    );
}

#[test]
fn map_html_display_to_projected_line_tracks_tags_entities_and_br_monotonically() {
    let raw = "<div align=\"center\">\n  <!-- note -->\n  <h1>ZeroView</h1>\n  <p>Fast &amp; <b>中文</b><br/>Next</p>\n</div>";
    let base = 50usize;
    let mut cursor = 0usize;

    let p1 = zeroview_core::map_html_display_to_projected_line(raw, base, &mut cursor, "ZeroView");
    assert_eq!(
        &raw[p1.buffer_range.start - base..p1.buffer_range.end - base],
        "ZeroView"
    );
    assert_eq!(p1.display_to_buffer(0), p1.buffer_range.start);
    assert_eq!(p1.display_to_buffer("ZeroView".len()), p1.buffer_range.end);

    let text2 = "Fast & 中文\nNext";
    let p2 = zeroview_core::map_html_display_to_projected_line(raw, base, &mut cursor, text2);
    assert_eq!(
        &raw[p2.buffer_range.start - base..p2.buffer_range.end - base],
        "Fast &amp; <b>中文</b><br/>Next"
    );
    // 验证全串单调递增且所有返回偏移均落于合法 UTF-8 字符边界
    let mut prev = 0usize;
    for (idx, _) in text2.char_indices() {
        let b = p2.display_to_buffer(idx);
        assert!(b >= prev, "display_to_buffer 必须单调非递减: {b} < {prev}");
        assert!(raw.is_char_boundary(b - base));
        prev = b;
    }
    let zh_disp = text2.find("中文").unwrap();
    let zh_buf = p2.display_to_buffer(zh_disp);
    assert!(raw[zh_buf - base..].starts_with("中文"));
}

#[test]
fn callout_parsing_incremental_reparse_smart_enter_and_plain_text() {
    let md = "> [!NOTE]\n> 第一行 **加粗**\n> 第二行\n\n> [!WARNING] 注意事项\n> 切勿误删\n";
    let mut doc = Document::new(1, md, None);
    assert!(matches!(
        doc.blocks[0].kind,
        BlockKind::Callout {
            kind: CalloutKind::Note,
            title: None,
            ..
        }
    ));
    assert_eq!(doc.blocks[0].line_range, 0..3);
    assert!(matches!(
        doc.blocks[2].kind,
        BlockKind::Callout {
            kind: CalloutKind::Warning,
            title: Some(ref t),
            ..
        } if t == "注意事项"
    ));

    // 在 Callout 标题行末尾回车自动续写 `> `
    let header_end = doc.buffer.line_byte_range(0).end;
    doc.set_cursor(header_end, false);
    doc.smart_enter();
    assert!(doc.buffer.text().starts_with("> [!NOTE]\n> \n> 第一行"));
    assert_eq!(doc.blocks[0].line_range, 0..4);

    // 把普通引用首行改成 `> [!TIP]`，增量重解析应合并整组连续引用为单个 Callout
    let mut inc = Document::new(2, "> 原文1\n> 原文2", None);
    assert_eq!(inc.blocks.len(), 2);
    inc.replace_range(2..2, "[!TIP] ", CoalesceKind::None);
    assert_eq!(inc.blocks.len(), 1);
    assert_eq!(inc.blocks[0].line_range, 0..2);
    assert!(matches!(
        inc.blocks[0].kind,
        BlockKind::Callout {
            kind: CalloutKind::Tip,
            ..
        }
    ));

    // 纯文本复制应输出可读标题与去标记正文
    let plain = strip_markdown_to_plain_text(md);
    assert!(plain.contains("Note\n第一行 加粗\n第二行"));
    assert!(plain.contains("注意事项\n切勿误删"));
}

#[test]
fn footnotes_toc_emoji_and_indented_list_code_blocks_work_end_to_end() {
    let md = "[TOC]\n\n# 发布说明 :rocket:\n\n正文引用[^note]与第二个[^2]，还有 :white_check_mark:。\n\n- 步骤一：\n    ```rust\n    fn main() {}\n    ```\n\n[^note]: 第一条脚注\n  续行说明\n[^2]: 第二条脚注\n";
    let mut doc = Document::new(1, md, None);

    assert!(matches!(doc.blocks[0].kind, BlockKind::Toc));
    // 大纲标题中的 Emoji 短码应自动展开
    assert_eq!(doc.outline.len(), 1);
    assert_eq!(doc.outline[0].title, "发布说明 🚀");

    // 列表下 4 空格缩进围栏代码块应解析为 CodeBlock
    assert!(doc.blocks.iter().any(|b| matches!(
        &b.kind,
        BlockKind::CodeBlock {
            lang: Some(lang),
            closed: true,
            ..
        } if lang == "rust"
    )));

    // 脚注定义索引与序号映射
    assert_eq!(doc.footnote_defs.len(), 2);
    assert_eq!(doc.footnote_ordinals.get("note"), Some(&1));
    assert_eq!(doc.footnote_ordinals.get("2"), Some(&2));
    assert!(doc.footnote_defs["note"].preview.contains("续行说明"));

    // 行内投影：脚注引用折叠为上标带 `zeroview-footnote:` 目标，Emoji 短码折叠为真实 Emoji
    let body_line_idx = 4;
    let body_range = doc.buffer.line_byte_range(body_line_idx);
    let body_text = doc.buffer.line_text(body_line_idx);
    let proj = ProjectedLine::project_with_context(
        &body_text,
        body_range.start,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
        Some(&doc.link_defs),
        Some(&doc.footnote_ordinals),
    );
    assert!(proj.display_text.contains("⁽¹⁾"));
    assert!(proj.display_text.contains("⁽²⁾"));
    assert!(proj.display_text.contains("✅"));
    assert!(proj.runs.iter().any(|r| r.style.link_url.as_deref()
        == Some("zeroview-footnote:note")
        && r.style.superscript));

    // 光标进入 `:white_check_mark:` 时展开原短码
    let emoji_pos = body_range.start + body_text.find("white_check_mark").unwrap() + 2;
    let proj_revealed = ProjectedLine::project_with_context(
        &body_text,
        body_range.start,
        &Selection::collapsed(emoji_pos),
        LineProjectionOpts {
            reveal_inline_on_cursor: true,
            ..LineProjectionOpts::default()
        },
        Some(&doc.link_defs),
        Some(&doc.footnote_ordinals),
    );
    assert!(proj_revealed.display_text.contains(":white_check_mark:"));

    // 增量编辑正文上方不会让脚注定义索引失步
    let old_fn_off = doc.footnote_defs["note"].byte_offset;
    doc.replace_range(0..0, "前置\n", CoalesceKind::None);
    assert_eq!(
        doc.footnote_defs["note"].byte_offset,
        old_fn_off + "前置\n".len()
    );
}

#[test]
fn inline_math_box_classification_placeholder_remapping_and_html_render() {
    use zeroview_core::{
        MathNode, MatrixAlign, math_needs_box_layout, parse_latex_math, render_math_to_html,
    };

    // 1. 简单线性公式走原生文本快路径，复杂二维公式（分式/根号/上下限/同时上下标/重音/矩阵）走盒模型排版
    assert!(!math_needs_box_layout("x"));
    assert!(!math_needs_box_layout("a + b = c"));
    assert!(!math_needs_box_layout(r"\alpha + \beta \le \gamma"));
    assert!(!math_needs_box_layout("x^2 + y^2 = r^2"));
    assert!(!math_needs_box_layout("a_1"));

    assert!(math_needs_box_layout(r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}"));
    assert!(math_needs_box_layout(r"\sqrt{x+1}"));
    assert!(math_needs_box_layout(r"\sum_{i=1}^n i"));
    assert!(math_needs_box_layout("x_i^2"));
    assert!(math_needs_box_layout("A_{i,j}"));
    assert!(math_needs_box_layout(r"\vec{v}"));
    assert!(math_needs_box_layout(r"\boxed{E = mc^2}"));

    // 2. `aligned` 环境使用成对右/左对齐；顶层 `\\` 自动拆分为多行堆叠
    let aligned_ast = parse_latex_math(r"\begin{aligned} a + b &= c \\ x &= y + z \end{aligned}");
    assert!(matches!(
        aligned_ast,
        MathNode::Matrix {
            align: MatrixAlign::AlignedPairs,
            ref rows,
            ..
        } if rows.len() == 2 && rows[0].len() == 2
    ));
    let multiline_ast = parse_latex_math(r"a = 1 \\ b = 2");
    assert!(matches!(
        multiline_ast,
        MathNode::Matrix { ref rows, .. } if rows.len() == 2
    ));

    // 3. 行内投影设置 `math_latex`，且 `replace_display_ranges` 替换占位空格后双向映射严格单调合法
    let line = r"求解 $\frac{a}{b}$ 与 $x$ 以及 $\sqrt{x+1}$ 结束";
    let mut proj = ProjectedLine::project_with_options(
        line,
        10,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
    );
    let math_runs: Vec<(std::ops::Range<usize>, String)> = proj
        .runs
        .iter()
        .filter_map(|r| {
            r.style
                .math_latex
                .as_ref()
                .map(|lx| (r.display_range.clone(), lx.clone()))
        })
        .collect();
    assert_eq!(math_runs.len(), 2, "仅两个复杂公式应启用二维盒模型");
    assert_eq!(math_runs[0].1, r"\frac{a}{b}");
    assert_eq!(math_runs[1].1, r"\sqrt{x+1}");

    let reps = vec![
        (math_runs[0].0.clone(), "\u{00A0}".repeat(8)),
        (math_runs[1].0.clone(), "\u{00A0}".repeat(10)),
    ];
    let new_ranges = proj.replace_display_ranges(&reps);
    assert_eq!(new_ranges.len(), 2);
    assert_eq!(
        &proj.display_text[new_ranges[0].clone()],
        "\u{00A0}".repeat(8)
    );
    assert_eq!(
        &proj.display_text[new_ranges[1].clone()],
        "\u{00A0}".repeat(10)
    );
    assert!(proj.display_text.starts_with("求解 "));
    assert!(proj.display_text.ends_with(" 结束"));

    let mut prev_disp = 0usize;
    for rel in 0..=line.len() {
        if line.is_char_boundary(rel) {
            let d = proj.buffer_to_display(10 + rel);
            assert!(proj.display_text.is_char_boundary(d));
            assert!(d >= prev_disp);
            prev_disp = d;
        }
    }
    let mut prev_buf = 10usize;
    for d in 0..=proj.display_text.len() {
        if proj.display_text.is_char_boundary(d) {
            let b = proj.display_to_buffer(d);
            assert!(line.is_char_boundary(b - 10));
            assert!(b >= prev_buf);
            prev_buf = b;
        }
    }

    // 4. 离线 HTML 数学渲染生成分式与根号 DOM
    let html = render_math_to_html(&parse_latex_math(r"\frac{a}{b} + \sqrt{x}"), false);
    assert!(html.contains("zv-math-frac"));
    assert!(html.contains("zv-math-sqrt"));
}

#[test]
fn p0_utf8_emoji_nested_inline_footnote_and_math_regressions() {
    use std::collections::HashMap;
    use zeroview_core::{
        InlineSpanKind, LineProjectionOpts, MathNode, MathTextStyle, ProjectedLine, Selection,
        expand_emoji_shortcodes_in_text, parse_inline_spans, parse_latex_math, render_math_to_html,
    };

    // 1. UTF-8 非字符边界前缀切片安全：中文 <embed>/<object>/<svg> 绝不 panic
    let utf8_html = r#"<embed src="中文.png" type="image/png"> <object data="图片.svg" type="image/svg+xml"></object> <a中>"#;
    let html_spans = parse_inline_spans(utf8_html, 0);
    assert_eq!(
        html_spans
            .iter()
            .filter(|s| s.kind == InlineSpanKind::Image)
            .count(),
        2
    );
    let _ = ProjectedLine::project_with_options(
        utf8_html,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
    );

    // 2. Rust / C++ 双冒号路径不被 Emoji 误伤，同时保留合法连续短码
    assert_eq!(
        expand_emoji_shortcodes_in_text(
            "std::x::y crate::link::open A::key::B ::std::v::init a:x:b :x::y"
        ),
        "std::x::y crate::link::open A::key::B ::std::v::init a:x:b :x::y"
    );
    assert_eq!(
        expand_emoji_shortcodes_in_text("好评:smile::rocket:赞 :white_check_mark:"),
        "好评😄🚀赞 ✅"
    );

    // 3. 嵌套行内粗体/斜体/代码/公式/链接与双下划线词内保护
    let nested_italic = "*this is **very** important*";
    let p_ni = ProjectedLine::project_with_options(
        nested_italic,
        0,
        &Selection::collapsed(100),
        LineProjectionOpts::default(),
    );
    assert_eq!(p_ni.display_text, "this is very important");
    assert!(p_ni.runs.iter().any(|r| {
        &p_ni.display_text[r.display_range.clone()] == "very" && r.style.bold && r.style.italic
    }));

    for (src, expected_text) in [
        ("*a **b***", "a b"),
        ("**bold *italic***", "bold italic"),
        ("***bold** italic*", "bold italic"),
        ("***italic* bold**", "italic bold"),
        ("**bold `a**b` end**", "bold a**b end"),
        ("*math $a*b$ end*", "math a ∗ b end"),
        ("**see [x](https://a/b**c)**", "see x"),
    ] {
        let p = ProjectedLine::project_with_options(
            src,
            0,
            &Selection::collapsed(1000),
            LineProjectionOpts::default(),
        );
        assert_eq!(p.display_text, expected_text, "nested inline failed: {src}");
    }

    // 含 `]` 的代码链接 `` [`a]b`](url) ``
    let code_link = "[`a]b`](https://x.test)";
    let p_cl = ProjectedLine::project_with_options(
        code_link,
        0,
        &Selection::collapsed(100),
        LineProjectionOpts::default(),
    );
    assert_eq!(p_cl.display_text, "a]b");
    assert!(
        p_cl.runs
            .iter()
            .any(|r| r.style.code && r.style.link_url.as_deref() == Some("https://x.test"))
    );

    // 词内下划线 `foo__bar__`、`a___b___c` 与 `my_var_name` 不误加粗或斜体
    let py_dunder = "foo__bar__ and a___b___c and my_var_name";
    let p_py = ProjectedLine::project_with_options(
        py_dunder,
        0,
        &Selection::collapsed(100),
        LineProjectionOpts::default(),
    );
    assert_eq!(p_py.display_text, py_dunder);
    assert!(p_py.runs.iter().all(|r| !r.style.bold && !r.style.italic));

    // 4. 未定义脚注正则字符类 `[^0-9]` / `[^a-z]` 不被劫持，已定义脚注正常渲染
    let mut fn_map = HashMap::new();
    fn_map.insert("1".to_string(), 1usize);
    let regex_line = "正则 [^0-9] 与 [^a-z]，真脚注[^1]";
    let p_fn = ProjectedLine::project_with_context(
        regex_line,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
        None,
        Some(&fn_map),
    );
    assert!(p_fn.display_text.contains("[^0-9]"));
    assert!(p_fn.display_text.contains("[^a-z]"));
    assert!(p_fn.display_text.contains("⁽¹⁾"));

    // 5. 普通行内图片与内联 <svg> 不污染 link_url；外包链接的徽章保留外层 URL
    let plain_img = r#"看 ![图](pic.png) 与 <svg viewBox="0 0 10 10"></svg>"#;
    let p_img = ProjectedLine::project_with_options(
        plain_img,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts::default(),
    );
    assert!(p_img.runs.iter().all(|r| r.style.link_url.is_none()));

    // 6. LaTeX 数学解析 P0 修复校验
    let text_ast = parse_latex_math(r"\text{if and only if}");
    assert!(matches!(
        text_ast,
        MathNode::Text { ref text, style: MathTextStyle::Text } if text == "if and only if"
    ));
    let spaced_text = parse_latex_math(r"a \text{ if } x > 0");
    assert!(render_math_to_html(&spaced_text, false).contains(" if "));

    // 中缀 \choose / \over / \atop
    assert!(matches!(
        parse_latex_math(r"{n \choose k}"),
        MathNode::Delimited { ref left, ref right, ref body }
            if left == "(" && right == ")"
            && matches!(body.as_ref(), MathNode::Frac { has_bar: false, .. })
    ));
    assert!(matches!(
        parse_latex_math(r"{a + b \over c}"),
        MathNode::Frac { has_bar: true, .. }
    ));

    // \bmod 输出 "mod" 而非 "bmod"
    assert!(matches!(
        parse_latex_math(r"\bmod"),
        MathNode::Text { ref text, style: MathTextStyle::UprightOp } if text == "mod"
    ));

    // 二元 \oplus/\otimes 与大算子 \bigoplus/\bigotimes 严格区分
    assert!(matches!(
        parse_latex_math(r"\oplus"),
        MathNode::Text { ref text, style: MathTextStyle::BinaryOp } if text == "⊕"
    ));
    assert!(matches!(
        parse_latex_math(r"\bigoplus"),
        MathNode::Text { ref text, style: MathTextStyle::Symbol } if text == "⨁"
    ));

    // 小写希腊字母斜体、\bm/\boldsymbol 加粗斜体、\mathbf{\nabla} 加粗、\mathbb{E}\mathbb{1}
    assert!(matches!(
        parse_latex_math(r"\alpha"),
        MathNode::Text { ref text, style: MathTextStyle::ItalicVar } if text == "α"
    ));
    assert!(matches!(
        parse_latex_math(r"\bm{\alpha}"),
        MathNode::Text { ref text, style: MathTextStyle::BoldItalic } if text == "α"
    ));
    assert!(matches!(
        parse_latex_math(r"\mathbf{\nabla}"),
        MathNode::Text { ref text, style: MathTextStyle::Bold } if text == "∇"
    ));
    assert!(matches!(
        parse_latex_math(r"\mathbb{EF1}"),
        MathNode::Text { ref text, style: MathTextStyle::Blackboard } if text == "𝔼𝔽𝟙"
    ));

    // 多余未配对 `}` 不截断后续公式
    let stray_html = render_math_to_html(&parse_latex_math("a + } b = c"), false);
    assert!(stray_html.contains('b') && stray_html.contains('c'));
}

#[test]
fn projection_clamps_misaligned_prefix_and_parse_offsets_on_cjk_lines() {
    use zeroview_core::{LineProjectionOpts, ProjectedLine, Selection, clamp_char_boundary};

    let line = "中文**加粗**标题";
    assert_eq!(clamp_char_boundary(line, 1), 0);
    assert_eq!(clamp_char_boundary(line, 2), 0);
    assert_eq!(clamp_char_boundary(line, 3), 3);
    assert_eq!(clamp_char_boundary(line, 999), line.len());

    // 即使调用方传入落在多字节中文内部或越界的 prefix/parse 偏移，投影也必须回退到合法字符边界且不 panic
    for offset in [1usize, 2, 4, 5, 999] {
        let proj = ProjectedLine::project_with_options(
            line,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts {
                prefix_marker_len: offset,
                hide_prefix_when_inactive: true,
                inline_parse_start_rel: offset,
                ..LineProjectionOpts::default()
            },
        );
        assert!(proj.display_text.is_char_boundary(proj.display_text.len()));
    }
}

#[test]
fn deeply_nested_latex_inputs_are_depth_bounded_without_stack_overflow() {
    use zeroview_core::math::MAX_MATH_PARSE_DEPTH;
    use zeroview_core::{MathNode, parse_latex_math, render_math_to_html};

    fn node_depth(node: &MathNode) -> usize {
        1 + match node {
            MathNode::Row(items) => items.iter().map(node_depth).max().unwrap_or(0),
            MathNode::Text { .. } | MathNode::Space(_) => 0,
            MathNode::Frac { num, den, .. } => node_depth(num).max(node_depth(den)),
            MathNode::Sqrt { index, body } => index
                .as_deref()
                .map_or(0, |idx| node_depth(idx).max(node_depth(body)))
                .max(node_depth(body)),
            MathNode::Scripts { base, sub, sup, .. } => node_depth(base)
                .max(sub.as_deref().map_or(0, node_depth))
                .max(sup.as_deref().map_or(0, node_depth)),
            MathNode::Delimited { body, .. } => node_depth(body),
            MathNode::Accent { body, .. } => node_depth(body),
            MathNode::Matrix { rows, .. } => rows
                .iter()
                .flat_map(|row| row.iter())
                .map(node_depth)
                .max()
                .unwrap_or(0),
            MathNode::Overset { over, base } | MathNode::Underset { under: over, base } => {
                node_depth(over).max(node_depth(base))
            }
            MathNode::Boxed(inner) => node_depth(inner),
        }
    }

    // 四类可导致递归无界展开的深嵌套输入，分别覆盖花括号、无花括号命令链、分式嵌套与中缀 \over
    let cases = [
        format!("{}x{}", "{".repeat(20_000), "}".repeat(20_000)),
        format!("{}x", "\\sqrt ".repeat(20_000)),
        format!("{}x{}", "\\frac{1}{".repeat(5_000), "}".repeat(5_000)),
        "a \\over ".repeat(5_000),
    ];

    // 使用 2 MiB 线程栈：无深度上限时数万层嵌套必然在此溢出，加上上限后应稳定通过
    std::thread::Builder::new()
        .name("math-depth-regression".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            for input in cases {
                let ast = parse_latex_math(&input);
                let depth = node_depth(&ast);
                assert!(
                    depth <= MAX_MATH_PARSE_DEPTH * 2 + 8,
                    "深层嵌套 LaTeX 解析结果深度失控: {depth}"
                );
                // 深度超限时部分输入会被整体跳过，渲染结果允许为空，但不得栈溢出或 panic
                drop(render_math_to_html(&ast, false));
            }
        })
        .expect("spawn math depth regression thread")
        .join()
        .expect("深层嵌套 LaTeX 解析/渲染不得栈溢出或 panic");
}
