//! `sidebar` 模块单元测试：大纲可视行/拖拽几何与工作区全局搜索辅助函数。

use super::outline::{
    OUTLINE_LIST_PAD_Y, OutlineDragSlot, OutlineRowHitZone, advance_outline_shifts,
    build_outline_drag_slots, build_visible_outline_rows, compute_outline_autoscroll_delta,
    compute_outline_gap_slot, fold_dragged_subtree_rows, hit_test_outline_drop_zone,
    update_outline_row_shifts_for_transition, visible_outline_row_for_index,
};
use super::search::{
    GlobalSearchRow, char_indices_for_byte_range, flatten_global_search_rows,
    format_global_search_status, split_rel_path_name_and_dir,
};
use std::collections::HashSet;
use std::path::PathBuf;
use zeroview_core::{OutlineDropPosition, OutlineItem};
use zeroview_workspace::{SearchLineHit, WorkspaceSearchFileResult, WorkspaceSearchOutcome};

#[test]
fn flatten_global_search_rows_respects_collapsed_files() {
    let p1 = PathBuf::from("/ws/a.md");
    let p2 = PathBuf::from("/ws/b.md");
    let outcome = WorkspaceSearchOutcome {
        files: vec![
            WorkspaceSearchFileResult {
                path: p1.clone(),
                rel_path: "a.md".into(),
                matches: vec![SearchLineHit {
                    line_number: 3,
                    byte_range: 10..15,
                    preview_text: "hello world".into(),
                    highlight_range: 0..5,
                }],
                total_in_file: 1,
            },
            WorkspaceSearchFileResult {
                path: p2.clone(),
                rel_path: "b.md".into(),
                matches: vec![SearchLineHit {
                    line_number: 7,
                    byte_range: 20..25,
                    preview_text: "hello again".into(),
                    highlight_range: 0..5,
                }],
                total_in_file: 1,
            },
        ],
        total_matches: 2,
        scanned_files: 2,
        skipped_large_files: 0,
        truncated: false,
        cancelled: false,
    };
    let mut collapsed = HashSet::new();
    collapsed.insert(p1.clone());
    let rows = flatten_global_search_rows(&outcome, &collapsed);
    // 文件 a 折叠（仅 1 行文件头），文件 b 展开（1 行文件头 + 1 行命中）
    assert_eq!(rows.len(), 3);
    assert!(matches!(
        rows[0],
        GlobalSearchRow::FileHeader {
            file_ix: 0,
            collapsed: true
        }
    ));
    assert!(matches!(
        rows[1],
        GlobalSearchRow::FileHeader {
            file_ix: 1,
            collapsed: false
        }
    ));
    assert!(matches!(
        rows[2],
        GlobalSearchRow::MatchLine {
            file_ix: 1,
            hit_ix: 0
        }
    ));
}

#[test]
fn visible_outline_row_for_index_accounts_for_collapsed_headings() {
    let outline = vec![
        OutlineItem {
            block_index: 0,
            level: 1,
            title: "第一章".into(),
            byte_offset: 0,
            line: 0,
        },
        OutlineItem {
            block_index: 1,
            level: 2,
            title: "1.1 小节".into(),
            byte_offset: 20,
            line: 2,
        },
        OutlineItem {
            block_index: 2,
            level: 1,
            title: "第二章".into(),
            byte_offset: 50,
            line: 4,
        },
    ];
    let mut collapsed = HashSet::new();
    let expanded_rows = build_visible_outline_rows(&outline, &collapsed);
    assert_eq!(expanded_rows.len(), 3);
    assert_eq!(visible_outline_row_for_index(&expanded_rows, 2), Some(2));

    collapsed.insert(0);
    let collapsed_rows = build_visible_outline_rows(&outline, &collapsed);
    assert_eq!(collapsed_rows.len(), 2);
    assert!(collapsed_rows[0].is_collapsed);
    assert!(collapsed_rows[0].show_toggle);
    // 1.1 小节被父级折叠隐藏，不应返回可视行号；第二章顺移至第 1 行
    assert_eq!(visible_outline_row_for_index(&collapsed_rows, 1), None);
    assert_eq!(visible_outline_row_for_index(&collapsed_rows, 2), Some(1));
}

#[test]
fn char_indices_for_byte_range_handles_multibyte_utf8() {
    let text = "…测试hello世界";
    // "…" (3 bytes, char 0), "测" (3 bytes, char 1), "试" (3 bytes, char 2),
    // "hello" (5 bytes, chars 3..8)
    let start = "…测试".len();
    let end = start + "hello".len();
    assert_eq!(
        char_indices_for_byte_range(text, start..end),
        vec![3, 4, 5, 6, 7]
    );
    // 空区间或越界字节区间安全处理
    assert!(char_indices_for_byte_range(text, 5..5).is_empty());
    assert_eq!(char_indices_for_byte_range("中文", 0..999), vec![0, 1]);
}

#[test]
fn format_global_search_status_reports_counts_and_limits() {
    let empty = WorkspaceSearchOutcome {
        scanned_files: 12,
        ..Default::default()
    };
    assert!(format_global_search_status(&empty).contains("未找到匹配"));

    let limited = WorkspaceSearchOutcome {
        files: vec![WorkspaceSearchFileResult {
            path: PathBuf::from("/ws/a.md"),
            rel_path: "a.md".into(),
            matches: Vec::new(),
            total_in_file: 3,
        }],
        total_matches: 3,
        scanned_files: 5,
        skipped_large_files: 2,
        truncated: true,
        cancelled: false,
    };
    let status = format_global_search_status(&limited);
    assert!(status.contains("1 个文件"));
    assert!(status.contains("3 处命中"));
    assert!(status.contains("2 个超大文件"));
    assert!(status.contains("上限") || status.contains("截断"));
}

#[test]
fn split_rel_path_name_and_dir_handles_nested_and_root_files() {
    assert_eq!(
        split_rel_path_name_and_dir("README.md"),
        ("README.md", None)
    );
    assert_eq!(
        split_rel_path_name_and_dir("docs/guide/intro.md"),
        ("intro.md", Some("docs/guide"))
    );
}

#[test]
fn hit_test_outline_drop_zone_splits_three_zones_clamps_h6_and_checks_bounds() {
    let levels = [1u8, 2, 6];
    let level_at = |ix: usize| levels[ix];
    // list_x: 0..240, list_y: 100..300, row_h = 25.0, pad_top = 0.0, scroll_y = 0.0
    // 第 0 行 (H1, y: 100..125)：上 28% (<107) -> Before，中 44% (107..118) -> Inside，下 28% (>118) -> After
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0, 103.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
        ),
        Some((0, OutlineRowHitZone::Before))
    );
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0, 112.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
        ),
        Some((0, OutlineRowHitZone::Inside))
    );
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0, 122.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
        ),
        Some((0, OutlineRowHitZone::After))
    );

    // 第 2 行 (H6, y: 150..175)：二分无 Inside
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0, 160.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
        ),
        Some((2, OutlineRowHitZone::Before))
    );
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0, 164.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
        ),
        Some((2, OutlineRowHitZone::After))
    );

    // 末尾空白区 (y = 220) 吸附至最后一行 After；顶部容差负偏移 (y = 90) 吸附至第 0 行 Before
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0, 220.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
        ),
        Some((2, OutlineRowHitZone::After))
    );
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0, 90.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
        ),
        Some((0, OutlineRowHitZone::Before))
    );

    // 向下滚动 25px (scroll_offset_y = -25.0) 后，y = 112 应命中第 1 行 (H2) 的 Inside
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0, 112.0, 0.0, 240.0, 100.0, 300.0, -25.0, 0.0, 25.0, 3, level_at
        ),
        Some((1, OutlineRowHitZone::Inside))
    );

    // 超出水平容差 (x < list_left - 24 或 x > list_right + 48) 或垂直容差 (y < list_top - 40 或 y > list_bottom + 40) -> 返回 None（松手取消）
    assert_eq!(
        hit_test_outline_drop_zone(
            -25.0, 112.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
        ),
        None
    );
    assert_eq!(
        hit_test_outline_drop_zone(
            300.0, 112.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
        ),
        None
    );
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0, 59.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
        ),
        None
    );
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0, 350.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
        ),
        None
    );

    // 空大纲列表 (visible_row_count == 0) 始终返回 None
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0, 112.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 0, level_at
        ),
        None
    );

    // 精确比例边界（0.28 / 0.72 / H6 0.5）
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0,
            100.0 + 25.0 * 0.28,
            0.0,
            240.0,
            100.0,
            300.0,
            0.0,
            0.0,
            25.0,
            3,
            level_at
        ),
        Some((0, OutlineRowHitZone::Inside))
    );
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0,
            100.0 + 25.0 * 0.72,
            0.0,
            240.0,
            100.0,
            300.0,
            0.0,
            0.0,
            25.0,
            3,
            level_at
        ),
        Some((0, OutlineRowHitZone::Inside))
    );
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0,
            150.0 + 25.0 * 0.5,
            0.0,
            240.0,
            100.0,
            300.0,
            0.0,
            0.0,
            25.0,
            3,
            level_at
        ),
        Some((2, OutlineRowHitZone::After))
    );

    // 非零外层上留白 pad_top = OUTLINE_LIST_PAD_Y (8.0)
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0,
            107.0,
            0.0,
            240.0,
            100.0,
            300.0,
            0.0,
            OUTLINE_LIST_PAD_Y,
            25.0,
            3,
            level_at,
        ),
        Some((0, OutlineRowHitZone::Before))
    );
    assert_eq!(
        hit_test_outline_drop_zone(
            60.0,
            120.0,
            0.0,
            240.0,
            100.0,
            300.0,
            0.0,
            OUTLINE_LIST_PAD_Y,
            25.0,
            3,
            level_at,
        ),
        Some((0, OutlineRowHitZone::Inside))
    );
}

#[test]
fn compute_outline_autoscroll_delta_scales_near_edges_and_stops_at_limits() {
    // list_y: 100..400, max_scroll_y = 200.0, 当前滚动位置 scroll_offset_y = -50.0
    // 顶部热区内 (y = 105) -> 正值（向 0 方向回滚）
    let up = compute_outline_autoscroll_delta(105.0, 100.0, 400.0, -50.0, 200.0);
    assert!(up > 3.0 && up <= 12.0);
    // 底部热区内 (y = 395) -> 负值（向 -max_scroll_y 方向下滚）
    let down = compute_outline_autoscroll_delta(395.0, 100.0, 400.0, -50.0, 200.0);
    assert!((-12.0..-3.0).contains(&down));
    // 中间静默区 -> 0.0
    assert_eq!(
        compute_outline_autoscroll_delta(250.0, 100.0, 400.0, -50.0, 200.0),
        0.0
    );
    // 已滚到顶 (scroll_offset_y = 0.0) 或已滚到底 (-200.0) -> 停止滚动
    assert_eq!(
        compute_outline_autoscroll_delta(102.0, 100.0, 400.0, 0.0, 200.0),
        0.0
    );
    assert_eq!(
        compute_outline_autoscroll_delta(398.0, 100.0, 400.0, -200.0, 200.0),
        0.0
    );
    // 垂直容差边沿以内（list_top - 40..list_top 与 list_bottom..list_bottom + 40）仍按极限速度滚动
    assert_eq!(
        compute_outline_autoscroll_delta(70.0, 100.0, 400.0, -50.0, 200.0),
        12.0
    );
    assert_eq!(
        compute_outline_autoscroll_delta(430.0, 100.0, 400.0, -50.0, 200.0),
        -12.0
    );
    // 越出纵向取消区（< list_top - 40.0 或 > list_bottom + 40.0）必须停止滚动
    assert_eq!(
        compute_outline_autoscroll_delta(59.0, 100.0, 400.0, -50.0, 200.0),
        0.0
    );
    assert_eq!(
        compute_outline_autoscroll_delta(441.0, 100.0, 400.0, -50.0, 200.0),
        0.0
    );
}

#[test]
fn outline_drag_slots_fold_subtree_compute_gap_and_ease_shifts_smoothly() {
    let outline = vec![
        OutlineItem {
            block_index: 0,
            level: 1,
            title: "A".into(),
            byte_offset: 0,
            line: 0,
        },
        OutlineItem {
            block_index: 1,
            level: 2,
            title: "A1".into(),
            byte_offset: 10,
            line: 2,
        },
        OutlineItem {
            block_index: 2,
            level: 2,
            title: "A2".into(),
            byte_offset: 20,
            line: 4,
        },
        OutlineItem {
            block_index: 3,
            level: 1,
            title: "B".into(),
            byte_offset: 30,
            line: 6,
        },
        OutlineItem {
            block_index: 4,
            level: 2,
            title: "B1".into(),
            byte_offset: 40,
            line: 8,
        },
        OutlineItem {
            block_index: 5,
            level: 1,
            title: "C".into(),
            byte_offset: 50,
            line: 10,
        },
    ];
    let visible = build_visible_outline_rows(&outline, &HashSet::new());
    assert_eq!(visible.len(), 6);

    // 1. 抓取 # A (outline 0..3)：自动收拢自身子项 A1/A2，剩余拖动列表为 [A, B, B1, C]
    let (drag_rows, src_row) = fold_dragged_subtree_rows(&visible, 0, 3);
    assert_eq!(src_row, Some(0));
    let ids: Vec<usize> = drag_rows.iter().map(|r| r.outline_index).collect();
    assert_eq!(ids, vec![0, 3, 4, 5]);

    // 2. 将 A (src_drag_row=0) 拖入 B (target_drag_row=1) 内部：空槽开在 B1 之后的 slot 2（B→0, B1→1, Gap→2, C→3）
    let gap_inside_b =
        compute_outline_gap_slot(&drag_rows, &outline, 0, 1, OutlineDropPosition::Inside(3));
    assert_eq!(gap_inside_b, 2);
    let slots_inside_b = build_outline_drag_slots(&drag_rows, 0, gap_inside_b);
    assert_eq!(
        slots_inside_b
            .iter()
            .map(|s| match s {
                OutlineDragSlot::Row(r) => Some(r.outline_index),
                OutlineDragSlot::Gap => None,
            })
            .collect::<Vec<_>>(),
        vec![Some(3), Some(4), None, Some(5)]
    );

    // 3. 将 A1 (src_drag_row=1) 拖入祖先 # A (target_drag_row=0) 内部：A2 上滑到 slot 1，空槽开在 slot 2
    let (drag_rows_a1, src_a1) = fold_dragged_subtree_rows(&visible, 1, 2);
    assert_eq!(src_a1, Some(1));
    let gap_a1_in_a = compute_outline_gap_slot(
        &drag_rows_a1,
        &outline,
        1,
        0,
        OutlineDropPosition::Inside(0),
    );
    assert_eq!(gap_a1_in_a, 2);

    // 4. 槽位切换过渡：由初始 [Gap(0), B(1), B1(2), C(3)] 切换到 [B(0), B1(1), Gap(2), C(3)]，
    // B 与 B1 瞬间获得 +25.0px 视觉补偿（原地不跳），随后逐帧缓动归零
    let initial_slots = build_outline_drag_slots(&drag_rows, 0, 0);
    let mut shifts = std::collections::HashMap::new();
    update_outline_row_shifts_for_transition(&initial_slots, &slots_inside_b, 25.0, &mut shifts);
    assert_eq!(shifts.get(&3).copied(), Some(25.0));
    assert_eq!(shifts.get(&4).copied(), Some(25.0));
    assert!(!shifts.contains_key(&5));

    // 推进缓动直到归零
    let mut steps = 0;
    while advance_outline_shifts(&mut shifts) {
        steps += 1;
        assert!(steps < 60, "缓动应在有限帧内收敛");
    }
    assert!(steps >= 5);
    assert!(shifts.is_empty());
}
