//! 搜索匹配、正则替换、快速打开模糊匹配与异步统计相关公共 API 集成测试。

use zeroview_core::*;

#[test]
fn binary_search_match_and_outline_navigation_match_boundaries() {
    let matches = vec![
        FindMatch { range: 10..14 },
        FindMatch { range: 25..29 },
        FindMatch { range: 50..54 },
    ];
    assert_eq!(search::next_match_index(&matches, 0), Some(0));
    assert_eq!(search::next_match_index(&matches, 10), Some(0));
    assert_eq!(search::next_match_index(&matches, 11), Some(1));
    assert_eq!(search::next_match_index(&matches, 51), Some(0));

    assert_eq!(search::prev_match_index(&matches, 0), Some(2));
    assert_eq!(search::prev_match_index(&matches, 10), Some(2));
    assert_eq!(search::prev_match_index(&matches, 11), Some(0));
    assert_eq!(search::prev_match_index(&matches, 51), Some(2));

    let items = vec![
        OutlineItem {
            block_index: 0,
            level: 1,
            title: "A".into(),
            byte_offset: 10,
            line: 1,
        },
        OutlineItem {
            block_index: 2,
            level: 2,
            title: "B".into(),
            byte_offset: 40,
            line: 3,
        },
    ];
    assert_eq!(active_outline_index(&items, 5), None);
    assert_eq!(active_outline_index(&items, 10), Some(0));
    assert_eq!(active_outline_index(&items, 39), Some(0));
    assert_eq!(active_outline_index(&items, 40), Some(1));
    assert_eq!(active_outline_index(&items, 200), Some(1));
}

#[test]
fn find_matches_rope_supports_literal_case_whole_word_and_regex() {
    let rope = ropey::Rope::from_str("Alpha alpha alpha1 _alpha ALPHA\n");
    let literal = find_matches_rope(
        &rope,
        &FindOptions {
            query: "alpha".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: false,
        },
    )
    .unwrap();
    assert_eq!(literal.len(), 3);

    let whole_ci = find_matches_rope(
        &rope,
        &FindOptions {
            query: "alpha".into(),
            case_sensitive: false,
            whole_word: true,
            use_regex: false,
        },
    )
    .unwrap();
    assert_eq!(whole_ci.len(), 3);

    let regex = find_matches_rope(
        &rope,
        &FindOptions {
            query: r"alpha\d+".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: true,
        },
    )
    .unwrap();
    assert_eq!(regex.len(), 1);
}

#[test]
fn async_stats_ignores_stale_revision_and_applies_current() {
    let big = "word ".repeat((STATS_ASYNC_THRESHOLD_BYTES / 5) + 16);
    let mut doc = Document::new(1, &big, None);
    assert!(!doc.should_compute_stats_async());

    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text(" tail");
    assert!(doc.should_compute_stats_async());
    let (rev1, rope1) = doc.prepare_async_stats().expect("should prepare rev1");
    let stats1 = compute_stats_rope(&rope1);

    // 后台统计期间发生第二次编辑：旧版本号必须被拒绝
    doc.insert_text(" more");
    assert!(!doc.apply_async_stats(rev1, stats1));
    assert!(doc.stats_are_stale());

    let (rev2, rope2) = doc.prepare_async_stats().expect("should prepare rev2");
    let stats2 = compute_stats_rope(&rope2);
    assert!(doc.apply_async_stats(rev2, stats2));
    assert!(!doc.stats_are_stale());
    assert_eq!(doc.stats, stats2);
}

#[test]
fn linear_replace_all_handles_many_matches_and_preserves_undo() {
    let mut doc = Document::new(1, &"foo bar foo baz\n".repeat(200), None);
    let opts = FindOptions {
        query: "foo".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: false,
    };
    let (count, replaced) = replace_all_in_rope(&doc.buffer.rope_snapshot(), &opts, "quux")
        .unwrap()
        .unwrap();
    assert_eq!(count, 400);
    assert!(replaced.starts_with("quux bar quux baz\n"));

    let rev = doc.edit_revision;
    assert!(!doc.apply_replaced_full_text(rev + 1, &replaced));
    assert!(doc.apply_replaced_full_text(rev, &replaced));
    assert!(!doc.buffer.text().contains("foo"));
    assert!(doc.undo());
    assert!(doc.buffer.text().starts_with("foo bar foo baz\n"));
}

#[test]
fn incremental_formatting_and_in_place_match_replace_work() {
    let mut doc = Document::new(1, "# Head\n\n- [ ] task item\n\nhello world hello\n", None);
    // 切换任务复选框走增量解析
    let task_ix = doc
        .blocks
        .iter()
        .position(|b| matches!(b.kind, BlockKind::ListItem { task: Some(_), .. }))
        .unwrap();
    assert!(doc.toggle_task_block(task_ix));
    assert!(doc.last_block_edit.is_some());
    assert!(doc.buffer.text().contains("- [x] task item"));

    // 选中 "world" 加粗并再取消加粗，均走增量解析
    let w_pos = doc.buffer.text().find("world").unwrap();
    doc.selection = Selection::new(w_pos, w_pos + 5);
    doc.toggle_inline_wrap("**");
    assert!(doc.last_block_edit.is_some());
    assert!(doc.buffer.text().contains("**world**"));
    doc.toggle_inline_wrap("**");
    assert!(!doc.buffer.text().contains("**world**"));

    // 插入链接走增量解析
    doc.insert_link();
    assert!(doc.last_block_edit.is_some());
    assert!(doc.buffer.text().contains("[world](https://)"));

    // 基于已有匹配列表原地单处替换
    let opts = FindOptions {
        query: "hello".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: false,
    };
    let matches = doc.find_all(&opts).unwrap();
    assert_eq!(matches.len(), 2);
    doc.selection = Selection::new(matches[0].range.start, matches[0].range.end);
    let (idx, delta) = doc
        .replace_current_in_matches(&matches, &opts, "greetings")
        .unwrap()
        .unwrap();
    assert_eq!(idx, 0);
    assert_eq!(delta, "greetings".len() as isize - "hello".len() as isize);
    assert!(doc.buffer.text().contains("greetings"));
}

#[test]
fn whole_word_search_handles_symbols_and_validates_regex() {
    let text = "use C++ and myC++ and foo() and bar_foo()";
    let cpp = FindOptions {
        query: "C++".into(),
        case_sensitive: true,
        whole_word: true,
        use_regex: false,
    };
    let m = find_matches(text, &cpp).unwrap();
    assert_eq!(m.len(), 1);
    assert_eq!(&text[m[0].range.clone()], "C++");
    assert_eq!(m[0].range.start, 4);

    let call = FindOptions {
        query: "foo()".into(),
        case_sensitive: true,
        whole_word: true,
        use_regex: false,
    };
    let m2 = find_matches(text, &call).unwrap();
    assert_eq!(m2.len(), 1);
    assert_eq!(m2[0].range.start, 22);

    let bad = FindOptions {
        query: "[unclosed".into(),
        use_regex: true,
        ..FindOptions::default()
    };
    assert!(validate_find_options(&bad).is_err());
}

#[test]
fn regex_replacement_expands_capture_groups_for_single_and_all() {
    let opts = FindOptions {
        query: r"(\w+)-(\d+)".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: true,
    };
    let text = "item-12 and box-34";
    let (count, replaced) = replace_all_with_options(text, &opts, "$2:$1")
        .unwrap()
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(replaced, "12:item and 34:box");

    let mut doc = Document::new(1, text, None);
    let matches = doc.find_all(&opts).unwrap();
    doc.jump_next_match(&matches);
    let (ix, delta) = doc
        .replace_current_in_matches(&matches, &opts, "$2:$1")
        .unwrap()
        .unwrap();
    assert_eq!(ix, 0);
    assert_eq!(delta, 0);
    assert_eq!(doc.buffer.text(), "12:item and box-34");
}

#[test]
fn fuzzy_match_and_quick_open_ranking_prioritize_filename_and_recency() {
    let m = fuzzy_match_subsequence("zvd", "ZeroViewDoc.md").unwrap();
    assert_eq!(m.matched_char_indices, vec![0, 4, 8]);
    assert!(fuzzy_match_subsequence("xyz", "ZeroViewDoc.md").is_none());

    let cn = fuzzy_match_subsequence("笔记", "工作笔记摘要.md").unwrap();
    assert_eq!(cn.matched_char_indices, vec![2, 3]);

    let root = std::path::Path::new("/ws");
    let paths = vec![
        std::path::PathBuf::from("/ws/arch/notes.md"),
        std::path::PathBuf::from("/ws/docs/architecture.md"),
        std::path::PathBuf::from("/ws/docs/arch.md"),
    ];
    let recents = vec![std::path::PathBuf::from("/ws/docs/architecture.md")];
    let ranked = rank_quick_open_paths("arch", &paths, Some(root), &recents, 10);
    assert_eq!(ranked.len(), 3);
    // 文件名命中（docs/arch.md、docs/architecture.md）必须排在仅目录命中（arch/notes.md）之前
    assert_ne!(ranked[0].path, paths[0]);
    assert_eq!(ranked[2].path, paths[0]);
    assert!(!ranked[0].name_highlights.is_empty());
}

#[test]
fn find_and_replace_edge_cases_handle_symbols_named_groups_and_zero_width_regex() {
    // 纯符号全词匹配 `->` 与正则非法校验
    let arrow_opts = FindOptions {
        query: "->".into(),
        case_sensitive: true,
        whole_word: true,
        use_regex: false,
    };
    assert!(validate_find_options(&arrow_opts).is_ok());
    let arrow_matches = find_matches("a->b and -> end", &arrow_opts).unwrap();
    assert_eq!(arrow_matches.len(), 2);

    let empty_opts = FindOptions::default();
    assert!(validate_find_options(&empty_opts).is_ok());
    assert!(compile_find_regex(&empty_opts).is_err());

    // 非正则模式不得展开 `$1`
    let literal_opts = FindOptions {
        query: "foo".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: false,
    };
    assert_eq!(
        expand_replacement_for_match("foo", 0..3, &literal_opts, "$1$$").unwrap(),
        "$1$$"
    );

    // 命名捕获组 `${key}` 与 `$$` 字面美元符展开，以及 Rope 批量替换
    let named_opts = FindOptions {
        query: r"(?P<k>[a-z]+)=(?P<v>\d+)".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: true,
    };
    let rope = ropey::Rope::from_str("x=10, y=20");
    let (cnt, replaced) = replace_all_in_rope(&rope, &named_opts, "${v}->$$${k}")
        .unwrap()
        .unwrap();
    assert_eq!(cnt, 2);
    assert_eq!(replaced, "10->$x, 20->$y");

    // 零宽正则（如 `^`）不应死循环或产生空区间替换
    let zero_opts = FindOptions {
        query: "^".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: true,
    };
    assert!(
        replace_all_with_options("abc", &zero_opts, "X")
            .unwrap()
            .is_none()
    );

    // 非法区间（反向或越界）报错，使用 Range { start, end } 避开 clippy::reversed_empty_ranges
    let rev_range = std::ops::Range { start: 3, end: 1 };
    assert!(expand_replacement_for_match("abcd", rev_range, &named_opts, "$1").is_err());

    // 非正则模式入口同样校验反转、越界与非 UTF-8 字符边界
    assert!(expand_replacement_for_match("中文", 0..1, &literal_opts, "x").is_err());
    assert!(expand_replacement_for_match("中文", 0..99, &literal_opts, "x").is_err());
    let rev_cn = std::ops::Range { start: 3, end: 0 };
    assert!(expand_replacement_for_match("中文", rev_cn, &literal_opts, "x").is_err());
}

#[test]
fn multiline_regex_single_replace_handles_anchors_word_boundaries_and_multiline_captures() {
    let md = "prefix line\nkey_1 = val_a\nkey_2 = val_b\nsuffix line\n";
    let mut doc = Document::new(1, md, None);
    let line_opts = FindOptions {
        query: r"^(\bkey_\d+\b)\s*=\s*(\w+)$".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: true,
    };
    let matches = doc.find_all(&line_opts).unwrap();
    assert_eq!(matches.len(), 2);
    doc.selection = Selection::new(matches[1].range.start, matches[1].range.end);
    let (ix, _) = doc
        .replace_current_in_matches(&matches, &line_opts, "$2 <- $1")
        .unwrap()
        .unwrap();
    assert_eq!(ix, 1);
    assert_eq!(
        doc.buffer.text(),
        "prefix line\nkey_1 = val_a\nval_b <- key_2\nsuffix line\n"
    );

    let multi_md = "header\n## Alpha\nBody 1\n## Beta\nBody 2\nfooter\n";
    let mut doc2 = Document::new(2, multi_md, None);
    let cross_opts = FindOptions {
        query: r"(?m)^## (\w+)\n(Body \d+)$".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: true,
    };
    let m2 = doc2.find_all(&cross_opts).unwrap();
    assert_eq!(m2.len(), 2);
    doc2.selection = Selection::new(m2[0].range.start, m2[0].range.end);
    let (ix2, _) = doc2
        .replace_current_in_matches(&m2, &cross_opts, "### $1: $2")
        .unwrap()
        .unwrap();
    assert_eq!(ix2, 0);
    assert_eq!(
        doc2.buffer.text(),
        "header\n### Alpha: Body 1\n## Beta\nBody 2\nfooter\n"
    );

    let anchor_md = "alpha\nbeta\ngamma";
    let mut doc3 = Document::new(3, anchor_md, None);
    let z_opts = FindOptions {
        query: r"(gamma)\z".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: true,
    };
    let mz = doc3.find_all(&z_opts).unwrap();
    assert_eq!(mz.len(), 1);
    doc3.selection = Selection::new(mz[0].range.start, mz[0].range.end);
    doc3.replace_current_in_matches(&mz, &z_opts, "[$1]")
        .unwrap()
        .unwrap();
    assert_eq!(doc3.buffer.text(), "alpha\nbeta\n[gamma]");
}

#[test]
fn fuzzy_match_and_quick_open_handle_consecutive_empty_cross_dir_and_long_paths() {
    // 连续命中优先于分散词首命中
    let m = fuzzy_match_subsequence("doc", "d_o_c_doc.md").unwrap();
    assert_eq!(m.matched_char_indices, vec![6, 7, 8]);

    // 空查询返回 0 分与空索引
    let empty = fuzzy_match_subsequence("", "anything.md").unwrap();
    assert_eq!(empty.score, 0);
    assert!(empty.matched_char_indices.is_empty());

    // 超长路径触发贪心退化路径 (> 512 字符)
    let long_target = format!("{}ZeroView.md", "a/".repeat(270));
    let long_hit = fuzzy_match_subsequence("zv", &long_target).unwrap();
    assert_eq!(long_hit.matched_char_indices.len(), 2);

    // 跨目录 + 文件名混合模糊命中："darch" 命中 "docs/arch.md"
    let root = std::path::Path::new("/ws");
    let paths = vec![
        std::path::PathBuf::from("/ws/zeta.md"),
        std::path::PathBuf::from("/ws/docs/arch.md"),
        std::path::PathBuf::from("/ws/alpha.md"),
    ];
    let cross = rank_quick_open_paths("darch", &paths, Some(root), &[], 10);
    assert_eq!(cross.len(), 1);
    assert_eq!(cross[0].display_name, "arch.md");
    assert_eq!(cross[0].rel_dir, "docs");
    assert_eq!(cross[0].dir_highlights, vec![0]);
    assert_eq!(cross[0].name_highlights, vec![0, 1, 2, 3]);

    // 空查询优先最近打开，再按相对路径字典序，并遵守 limit 截断
    let recents = vec![std::path::PathBuf::from("/ws/zeta.md")];
    let empty_ranked = rank_quick_open_paths("", &paths, Some(root), &recents, 2);
    assert_eq!(empty_ranked.len(), 2);
    assert_eq!(empty_ranked[0].path, paths[0]); // zeta.md 在 recents 中排第一
    assert_eq!(empty_ranked[1].path, paths[2]); // alpha.md 字典序排在 docs/arch.md 之前
}

#[test]
fn replace_current_in_matches_rejects_stale_or_invalid_ranges_and_validates_options() {
    // 1. 过期/错位区间（内容不匹配、反向区间、越界区间、非 UTF-8 字符边界）必须返回 None 且缓冲不变
    let original = "中文 alpha foobar foo\n";
    let mut doc = Document::new(1, original, None);
    let literal_opts = FindOptions {
        query: "foo".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: false,
    };
    let wrong_text_matches = vec![FindMatch { range: 7..10 }]; // "alp"
    assert_eq!(
        doc.replace_current_in_matches(&wrong_text_matches, &literal_opts, "BAR"),
        Ok(None)
    );
    assert_eq!(doc.buffer.text(), original);

    let rev_range = std::ops::Range { start: 10, end: 7 };
    assert_eq!(
        doc.replace_current_in_matches(&[FindMatch { range: rev_range }], &literal_opts, "BAR"),
        Ok(None)
    );
    assert_eq!(doc.buffer.text(), original);

    assert_eq!(
        doc.replace_current_in_matches(&[FindMatch { range: 0..999 }], &literal_opts, "BAR"),
        Ok(None)
    );
    assert_eq!(doc.buffer.text(), original);

    // "中" 为 3 字节 (0..3)，1..4 落在 UTF-8 字符内部，必须拒绝
    assert_eq!(
        doc.replace_current_in_matches(&[FindMatch { range: 1..4 }], &literal_opts, "BAR"),
        Ok(None)
    );
    assert_eq!(doc.buffer.text(), original);

    // 2. 区分大小写与全词边界校验：即使区间内容字面相同，不符合大小写或全词边界也必须拒绝
    let whole_opts = FindOptions {
        query: "foo".into(),
        case_sensitive: true,
        whole_word: true,
        use_regex: false,
    };
    let foobar_pos = original.find("foobar").unwrap();
    let stale_non_word = vec![FindMatch {
        range: foobar_pos..(foobar_pos + 3),
    }];
    assert_eq!(
        doc.replace_current_in_matches(&stale_non_word, &whole_opts, "qux"),
        Ok(None)
    );
    assert_eq!(doc.buffer.text(), original);

    // 正常全词匹配应成功替换
    let word_pos = original.rfind("foo").unwrap();
    let valid_word = vec![FindMatch {
        range: word_pos..(word_pos + 3),
    }];
    doc.selection = Selection::new(word_pos, word_pos + 3);
    let res = doc
        .replace_current_in_matches(&valid_word, &whole_opts, "qux")
        .unwrap();
    assert_eq!(res, Some((0, 0)));
    assert_eq!(doc.buffer.text(), "中文 alpha foobar qux\n");

    // 3. 大小写不敏感匹配校验：敏感模式拒绝 "Foo"，不敏感模式正常替换
    let mut doc_ci = Document::new(2, "prefix Foo suffix", None);
    let foo_range = 7..10;
    let ci_matches = vec![FindMatch {
        range: foo_range.clone(),
    }];
    doc_ci.selection = Selection::new(foo_range.start, foo_range.end);
    assert_eq!(
        doc_ci.replace_current_in_matches(&ci_matches, &literal_opts, "baz"),
        Ok(None)
    );
    assert_eq!(doc_ci.buffer.text(), "prefix Foo suffix");

    let ci_opts = FindOptions {
        query: "foo".into(),
        case_sensitive: false,
        whole_word: true,
        use_regex: false,
    };
    let ci_res = doc_ci
        .replace_current_in_matches(&ci_matches, &ci_opts, "baz")
        .unwrap();
    assert_eq!(ci_res, Some((0, 0)));
    assert_eq!(doc_ci.buffer.text(), "prefix baz suffix");

    // 4. 正则模式传入过期区间同样拒绝改写
    let mut doc_re = Document::new(3, "item-xx", None);
    let re_opts = FindOptions {
        query: r"item-\d+".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: true,
    };
    assert_eq!(
        doc_re.replace_current_in_matches(&[FindMatch { range: 0..7 }], &re_opts, "ok"),
        Ok(None)
    );
    assert_eq!(doc_re.buffer.text(), "item-xx");
}
