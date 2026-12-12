//! HTML 渲染器、行内标记拆分、图片尺寸样式与富行内混排单元测试。

use super::split_table_cell_br_lines;

#[test]
fn split_table_cell_br_lines_splits_case_insensitively_and_preserves_inline_code() {
    assert_eq!(
        split_table_cell_br_lines("第一行<br>第二行<BR />第三行<br/>第四行<Br  /  >第五行"),
        vec!["第一行", "第二行", "第三行", "第四行", "第五行"]
    );
    assert_eq!(
        split_table_cell_br_lines("代码 `<br>` 不拆<br>下一行"),
        vec!["代码 `<br>` 不拆", "下一行"]
    );
    assert_eq!(
        split_table_cell_br_lines("多反引号 ``a `<br>` b``<br>c"),
        vec!["多反引号 ``a `<br>` b``", "c"]
    );
    assert_eq!(split_table_cell_br_lines("单行文本"), vec!["单行文本"]);
    assert_eq!(split_table_cell_br_lines(""), vec![""]);
}

#[test]
fn split_table_cell_br_lines_handles_trailing_empty_unclosed_backtick_and_non_br_tags() {
    // 尾随/前导/连续 <br> 保留空行片段
    assert_eq!(
        split_table_cell_br_lines("末尾换行<br>"),
        vec!["末尾换行", ""]
    );
    assert_eq!(split_table_cell_br_lines("<br>首行空"), vec!["", "首行空"]);
    assert_eq!(split_table_cell_br_lines("a<br><br>b"), vec!["a", "", "b"]);
    // 未闭合反引号视为普通文本，不应吞掉后续 <br>
    assert_eq!(
        split_table_cell_br_lines("未闭合 `foo<br>bar"),
        vec!["未闭合 `foo", "bar"]
    );
    // 转义反引号不开启行内代码跨度
    assert_eq!(
        split_table_cell_br_lines("\\`a<br>b\\`"),
        vec!["\\`a", "b\\`"]
    );
    // 非 <br> 标签不被误拆
    assert_eq!(
        split_table_cell_br_lines("保留 <break>、<brand> 与 <br class=\"x\"> 文本"),
        vec!["保留 <break>、<brand> 与 <br class=\"x\"> 文本"]
    );
}

#[test]
fn split_table_cell_br_lines_handles_trailing_backslash_before_br_and_escaped_backslash_before_code()
 {
    // 行末反斜杠（如 Windows 路径）紧邻 <br> 必须正常拆行，不得误将 \< 视为转义
    assert_eq!(
        split_table_cell_br_lines("C:\\Users\\<br>docs"),
        vec!["C:\\Users\\", "docs"]
    );
    // 双反斜杠转义自身后紧跟反引号应正常开启代码跨度，保护其中的 <br>
    assert_eq!(split_table_cell_br_lines("\\\\`<br>`"), vec!["\\\\`<br>`"]);
    // 双反斜杠后的代码跨度结束后再遇 <br> 应正常拆分
    assert_eq!(
        split_table_cell_br_lines("\\\\`<br>`<br>after"),
        vec!["\\\\`<br>`", "after"]
    );
}

#[test]
fn html_img_zoom_and_height_only_proportional_scaling_work_accurately() {
    use super::{
        DimHint, ImgStyleHints, compute_html_img_display_size, parse_img_style_hints,
        parse_shields_badge_fallback,
    };

    let attrs_zoom = vec![(
        "style".to_string(),
        "zoom: 50%; max-width: 600px;".to_string(),
    )];
    let hints = parse_img_style_hints(&attrs_zoom);
    assert!((hints.zoom.unwrap() - 0.5).abs() < 0.001);
    assert_eq!(hints.max_width, Some(DimHint::Px(600.0)));

    // 仅 zoom: 50%
    let (w, h) = compute_html_img_display_size((800.0, 400.0), &hints, 1000.0);
    assert!((w - 400.0).abs() < 0.5);
    assert!((h - 200.0).abs() < 0.5);

    // 仅指定 height（修复原拉伸变形 Bug）
    let attrs_h = vec![("height".to_string(), "100".to_string())];
    let hints_h = parse_img_style_hints(&attrs_h);
    let (w2, h2) = compute_html_img_display_size((800.0, 400.0), &hints_h, 1000.0);
    assert!((w2 - 200.0).abs() < 0.5);
    assert!((h2 - 100.0).abs() < 0.5);

    // zoom 小数形式 + 超出容器宽度等比收缩
    let attrs_dec = vec![("style".to_string(), "zoom: 1.5".to_string())];
    let hints_dec = parse_img_style_hints(&attrs_dec);
    let (w3, h3) = compute_html_img_display_size((800.0, 400.0), &hints_dec, 600.0);
    assert!((w3 - 600.0).abs() < 0.5);
    assert!((h3 - 300.0).abs() < 0.5);

    // 非法 / 非正 / NaN zoom 忽略；超界 zoom 钳位至 0.05..=4.0
    for bad in [
        "zoom: 0",
        "zoom: -50%",
        "zoom: NaN",
        "zoom: inf",
        "zoom: normal",
    ] {
        let attrs = vec![("style".to_string(), bad.to_string())];
        assert_eq!(
            parse_img_style_hints(&attrs).zoom,
            None,
            "非法 zoom 声明 `{bad}` 应被忽略"
        );
    }
    let attrs_min = vec![("style".to_string(), "zoom: 1%".to_string())];
    assert!((parse_img_style_hints(&attrs_min).zoom.unwrap() - 0.05).abs() < 0.0001);
    let attrs_max = vec![("style".to_string(), "zoom: 12.5".to_string())];
    assert!((parse_img_style_hints(&attrs_max).zoom.unwrap() - 4.0).abs() < 0.0001);

    // 同时指定 width 与 height 直接采用（不强行按原图比例）
    let attrs_both = vec![
        ("width".to_string(), "300".to_string()),
        ("height".to_string(), "120".to_string()),
    ];
    let hints_both = parse_img_style_hints(&attrs_both);
    let (wb, hb) = compute_html_img_display_size((800.0, 400.0), &hints_both, 1000.0);
    assert!((wb - 300.0).abs() < 0.5);
    assert!((hb - 120.0).abs() < 0.5);

    // 百分比 width: 50% 按容器宽度折算，再按原图比例推高
    let attrs_pct = vec![("style".to_string(), "width: 50%".to_string())];
    let hints_pct = parse_img_style_hints(&attrs_pct);
    let (wp, hp) = compute_html_img_display_size((800.0, 400.0), &hints_pct, 1000.0);
    assert!((wp - 500.0).abs() < 0.5);
    assert!((hp - 250.0).abs() < 0.5);

    // max-width 低于容器宽度时按 max-width 收缩
    let hints_mw = ImgStyleHints {
        width: Some(DimHint::Px(900.0)),
        height: None,
        zoom: None,
        max_width: Some(DimHint::Px(450.0)),
    };
    let (wm, hm) = compute_html_img_display_size((900.0, 300.0), &hints_mw, 1000.0);
    assert!((wm - 450.0).abs() < 0.5);
    assert!((hm - 150.0).abs() < 0.5);

    // 非法固有尺寸 (0, 0) / 负值 / NaN 应安全回退不产出 NaN 或 0
    for bad_sz in [(0.0, 0.0), (-10.0, 20.0), (f32::NAN, 100.0)] {
        let (wf, hf) = compute_html_img_display_size(bad_sz, &ImgStyleHints::default(), 800.0);
        assert!(wf.is_finite() && wf > 0.0);
        assert!(hf.is_finite() && hf > 0.0);
    }

    // shields.io 徽章降级识别：命中 shields.io，绝不误判普通外链图片
    let badge =
        parse_shields_badge_fallback("https://img.shields.io/badge/Rust-1.85-orange", "Rust 版本")
            .expect("shields.io 徽章应命中离线降级解析");
    assert_eq!(badge.label, "Rust");
    assert_eq!(badge.message.as_deref(), Some("1.85"));
    assert!(badge.color.is_some());

    let dyn_badge =
        parse_shields_badge_fallback("https://img.shields.io/github/stars/foo/bar", "Stars")
            .expect("img.shields.io 动态徽章应命中离线降级");
    assert_eq!(dyn_badge.label, "Stars");

    assert!(
        parse_shields_badge_fallback("https://example.com/photo.png", "照片").is_none(),
        "普通外链图片不应误判为 shields.io 徽章"
    );
    assert!(
        parse_shields_badge_fallback("https://evil-shields.io/badge/a-b-red", "伪造").is_none(),
        "非 shields.io 域名后缀不应误判"
    );
    // 多字节 UTF-8 中文路径绝不因字节切分 panic，且返回 None
    for utf8_path in ["中文图片地址.png", "中文.png", "图", "图片/测试.svg"] {
        assert!(
            parse_shields_badge_fallback(utf8_path, "alt").is_none(),
            "非 ASCII 路径 `{utf8_path}` 不应 panic 且应返回 None"
        );
    }
}

#[test]
fn html_img_style_hints_and_rich_inline_helpers_handle_edge_cases() {
    use super::media_table::clamp_html_img_render_size;
    use super::rich_inline::{
        RichInlineItem, ScriptKind, inspect_standalone_img, nodes_need_rich_inline_flow,
        trim_rich_row_whitespace, trim_text_segment_edges,
    };
    use super::{DimHint, compute_html_img_display_size, parse_img_style_hints};
    use gpui::{IntoElement, TextRun, div, font};
    use zeroview_core::{HtmlAlign, parse_html_nodes};

    // inline style 优先级高于 HTML width/height 属性，兼容 !important 与大小写混合
    let attrs = vec![
        ("WIDTH".to_string(), "400".to_string()),
        ("HEIGHT".to_string(), "200".to_string()),
        (
            "Style".to_string(),
            "width: 240px !important; ZOOM: 60% !important; max-width: 80%".to_string(),
        ),
    ];
    let hints = parse_img_style_hints(&attrs);
    assert_eq!(hints.width, Some(DimHint::Px(240.0)));
    assert_eq!(hints.height, Some(DimHint::Px(200.0)));
    assert!((hints.zoom.unwrap() - 0.6).abs() < 0.001);
    assert_eq!(hints.max_width, Some(DimHint::Percent(80.0)));

    // style="height: auto" / "width: auto" 显式清空 HTML 属性回退，防止响应式图片拉伸变形
    let attrs_h_auto = vec![
        ("width".to_string(), "800".to_string()),
        ("height".to_string(), "400".to_string()),
        (
            "style".to_string(),
            "width: 300px; height: auto;".to_string(),
        ),
    ];
    let hints_h_auto = parse_img_style_hints(&attrs_h_auto);
    assert_eq!(hints_h_auto.width, Some(DimHint::Px(300.0)));
    assert_eq!(hints_h_auto.height, None);
    let (wa, ha) = compute_html_img_display_size((800.0, 400.0), &hints_h_auto, 1000.0);
    assert!((wa - 300.0).abs() < 0.5);
    assert!((ha - 150.0).abs() < 0.5);

    let attrs_w_auto = vec![
        ("width".to_string(), "800".to_string()),
        ("height".to_string(), "400".to_string()),
        (
            "style".to_string(),
            "width: auto !important; height: 100px;".to_string(),
        ),
    ];
    let hints_w_auto = parse_img_style_hints(&attrs_w_auto);
    assert_eq!(hints_w_auto.width, None);
    assert_eq!(hints_w_auto.height, Some(DimHint::Px(100.0)));
    let (wb, hb) = compute_html_img_display_size((800.0, 400.0), &hints_w_auto, 1000.0);
    assert!((wb - 200.0).abs() < 0.5);
    assert!((hb - 100.0).abs() < 0.5);

    // 超长竖图按 2400px 高度上限等比同步缩宽，绝不压扁变形
    let (cw, ch) = clamp_html_img_render_size(600.0, 4800.0);
    assert!((cw - 300.0).abs() < 0.5);
    assert!((ch - 2400.0).abs() < 0.5);

    // 检测富行内流触发条件：仅含普通标签保持纯文本快路径，含 img / a>img / sub / sup 触发富混排
    let plain = parse_html_nodes("<b>粗体</b> <a href=\"https://a.test\">链接</a>");
    let plain_refs: Vec<_> = plain.iter().collect();
    assert!(!nodes_need_rich_inline_flow(&plain_refs));

    for html in [
        "文字 <img src=\"a.png\" /> 文字",
        "<a href=\"https://a.test\"><img src=\"b.png\"></a>",
        "H<sub>2</sub>O",
        "x<sup>2</sup>",
    ] {
        let nodes = parse_html_nodes(html);
        let refs: Vec<_> = nodes.iter().collect();
        assert!(
            nodes_need_rich_inline_flow(&refs),
            "HTML `{html}` 应触发富行内混排路径"
        );
    }

    // 单张独立 <img> 与单层 <a><img align="..."></a> 均识别为独立图片且穿透对齐
    let single_center = parse_html_nodes("  <img src=\"logo.png\" align=\"center\" />  ");
    let sc_refs: Vec<_> = single_center.iter().collect();
    assert_eq!(inspect_standalone_img(&sc_refs), Some(HtmlAlign::Center));

    let linked_single = parse_html_nodes(
        "  <a href=\"https://example.com\"><img src=\"logo.png\" align=\"right\" /></a>  ",
    );
    let ls_refs: Vec<_> = linked_single.iter().collect();
    assert_eq!(inspect_standalone_img(&ls_refs), Some(HtmlAlign::Right));

    let multi_imgs = parse_html_nodes("<img src=\"a.png\" /><img src=\"b.png\" />");
    let mi_refs: Vec<_> = multi_imgs.iter().collect();
    assert_eq!(inspect_standalone_img(&mi_refs), None);

    let mixed = parse_html_nodes("说明 <img src=\"a.png\" />");
    let mx_refs: Vec<_> = mixed.iter().collect();
    assert_eq!(inspect_standalone_img(&mx_refs), None);

    // trim_text_segment_edges 精确维护 runs 总长 == text.len() 与 clickable 偏移同步
    let mut text = "  hello world  ".to_string();
    let mk_run = |len: usize| TextRun {
        len,
        font: font("sans-serif"),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = vec![mk_run(2), mk_run(5), mk_run(1), mk_run(5), mk_run(2)];
    let mut clickable = vec![2..7, 8..13];
    let mut urls = vec!["https://a.test".to_string(), "https://b.test".to_string()];
    trim_text_segment_edges(&mut text, &mut runs, &mut clickable, &mut urls, true, true);
    assert_eq!(text, "hello world");
    assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
    assert_eq!(clickable, vec![0..5, 6..11]);
    assert_eq!(urls.len(), 2);

    // trim_rich_row_whitespace：`<img/> H<sub>2</sub>O` 仅裁邻接图片侧空格，保留段间空格与上下标紧贴
    let mk_seg = |s: &str, script: ScriptKind| RichInlineItem::TextSegment {
        text: s.to_string(),
        runs: vec![mk_run(s.len())],
        clickable_ranges: Vec::new(),
        urls: Vec::new(),
        script,
    };
    let mut row = vec![
        RichInlineItem::Image(div().into_any_element()),
        mk_seg(" Hello ", ScriptKind::Normal),
        mk_seg("2", ScriptKind::Sub),
        mk_seg("O ", ScriptKind::Normal),
    ];
    trim_rich_row_whitespace(&mut row);
    let texts: Vec<&str> = row
        .iter()
        .filter_map(|it| match it {
            RichInlineItem::TextSegment { text, .. } => Some(text.as_str()),
            RichInlineItem::Image(_) => None,
        })
        .collect();
    assert_eq!(texts, vec!["Hello ", "2", "O"]);
}

#[test]
fn inline_markup_runs_sync_degraded_subsup_and_inline_image_chip() {
    use super::inline_markup::build_inline_markup_runs;
    use crate::theme_ext::RgbaExt;
    use gpui::font;
    use zeroview_core::{LineProjectionOpts, ProjectedLine, Selection};

    let theme = zeroview_theme::builtin_themes()
        .into_iter()
        .next()
        .expect("至少应存在一个内置主题");
    let base_font = font("sans-serif");
    let italic_font = font("sans-serif");
    let mono_font = font("monospace");
    let text_color = theme.colors.text_primary.gpui();
    let link_col = theme.colors.link.gpui();
    let subsup_col = theme.colors.quote_text.gpui();
    let inline_bg = theme.colors.code_inline_bg.gpui();
    let hl_bg = theme.colors.highlight_bg.gpui();

    let project = |raw: &str| {
        ProjectedLine::project_with_options(
            raw,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts {
                hide_prefix_when_inactive: true,
                ..Default::default()
            },
        )
    };

    // 1. 降级上下标附加 sups/subs OpenType 特性并使用柔和主题色，可替换数字上下标不受影响
    let p_subsup = project("x<sup>2</sup> 词<sup>注</sup> 词<sub>说明</sub>");
    let (runs_subsup, _, _) = build_inline_markup_runs(
        &p_subsup,
        &base_font,
        &italic_font,
        &mono_font,
        text_color,
        &theme,
    );
    let sup_degraded = runs_subsup
        .iter()
        .find(|r| {
            r.font
                .features
                .0
                .iter()
                .any(|(t, v)| t == "sups" && *v == 1)
        })
        .expect("中文降级上标应附加 OpenType sups 特性");
    assert_eq!(sup_degraded.color, subsup_col);

    let sub_degraded = runs_subsup
        .iter()
        .find(|r| {
            r.font
                .features
                .0
                .iter()
                .any(|(t, v)| t == "subs" && *v == 1)
        })
        .expect("中文降级下标应附加 OpenType subs 特性");
    assert_eq!(sub_degraded.color, subsup_col);

    let replaced_count = runs_subsup
        .iter()
        .filter(|r| {
            r.font
                .features
                .0
                .iter()
                .any(|(t, _)| t == "sups" || t == "subs")
        })
        .count();
    assert_eq!(
        replaced_count, 2,
        "已 Unicode 替换的 `2` 不应再附加 sups/subs"
    );

    // 2. 链接内降级上标：保留链接色优先，同时仍附加 sups 特性
    let p_link_sup = project("[<sup>注</sup>](https://example.com)");
    let (runs_link_sup, clickable, urls) = build_inline_markup_runs(
        &p_link_sup,
        &base_font,
        &italic_font,
        &mono_font,
        text_color,
        &theme,
    );
    assert_eq!(clickable.len(), 1);
    assert_eq!(urls, vec!["https://example.com".to_string()]);
    let link_sup_run = runs_link_sup
        .iter()
        .find(|r| {
            r.font
                .features
                .0
                .iter()
                .any(|(t, v)| t == "sups" && *v == 1)
        })
        .expect("链接内降级上标应保留 sups 特性");
    assert_eq!(link_sup_run.color, link_col);

    // 3. 行内图片芯片：附加浅底色与链接色；外层高亮仍优先于图片芯片底色
    let p_img = project("前缀 ![徽章](badge.png) ==![高亮图](hl.png)==");
    let (runs_img, _, _) = build_inline_markup_runs(
        &p_img,
        &base_font,
        &italic_font,
        &mono_font,
        text_color,
        &theme,
    );
    assert!(
        runs_img.iter().any(|r| {
            r.color == link_col && r.background_color == Some(inline_bg.opacity(0.75))
        }),
        "行内图片芯片应带链接色和 0.75 不透明度的浅底色"
    );
    assert!(
        runs_img
            .iter()
            .any(|r| r.color == link_col && r.background_color == Some(hl_bg)),
        "高亮包裹行内图片芯片时高亮底色应优先于图片芯片底色"
    );
}

#[test]
fn base64_picture_srcset_and_css_background_image_helpers() {
    use super::media_table::{
        extract_css_background_image_url, extract_picture_source_url, parse_srcset_first_url,
    };
    use zeroview_core::{HtmlNode, parse_html_nodes};

    // 1. srcset 含 Base64 逗号时不应被逗号截断
    let b64_srcset = "data:image/png;base64,iVBORw0KGgo= 1x, data:image/png;base64,AAAA 2x";
    assert_eq!(
        parse_srcset_first_url(b64_srcset).as_deref(),
        Some("data:image/png;base64,iVBORw0KGgo=")
    );
    assert_eq!(
        parse_srcset_first_url("hero.png 1x, hero@2x.png 2x").as_deref(),
        Some("hero.png")
    );

    // 2. <picture> 根据深/浅色主题自动匹配 <source media="(prefers-color-scheme: ...)">
    let pic_html = r#"<picture>
      <source media="(prefers-color-scheme: dark)" srcset="data:image/png;base64,DARKDATA 1x">
      <source media="(prefers-color-scheme: light)" srcset="data:image/png;base64,LIGHTDATA 1x">
      <img src="fallback.png" alt="theme-logo">
    </picture>"#;
    let nodes = parse_html_nodes(pic_html);
    let HtmlNode::Element { children, .. } = &nodes[0] else {
        panic!("expected picture element");
    };
    assert_eq!(
        extract_picture_source_url(children, true).as_deref(),
        Some("data:image/png;base64,DARKDATA")
    );
    assert_eq!(
        extract_picture_source_url(children, false).as_deref(),
        Some("data:image/png;base64,LIGHTDATA")
    );

    // 3. CSS background-image: url(data:image/...;base64,...) 正确保留内嵌分号与引号
    assert_eq!(
        extract_css_background_image_url(
            "width: 120px; background-image: url('data:image/png;base64,iVBORw0KGgo='); height: 80px"
        )
        .as_deref(),
        Some("data:image/png;base64,iVBORw0KGgo=")
    );
    assert_eq!(
        extract_css_background_image_url(
            "background: #fff url(data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=) no-repeat"
        )
        .as_deref(),
        Some("data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=")
    );
    assert_eq!(
        extract_css_background_image_url("color: red; width: 40px"),
        None
    );
}
