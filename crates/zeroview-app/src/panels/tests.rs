//! 面板子模块（外框、查找条、右键菜单、选择器与模态弹窗）单元测试。

use super::chrome::{format_tab_tooltip, shorten_recent_parent_dir, should_show_conflict_banner};
use super::context_menus::EditorContextMenuSections;
use super::find_bar::{FIND_BAR_RIGHT_INSET_PX, FIND_BAR_TOP_INSET_PX};
use super::modals::{
    about_shortcut_groups_for_platform, close_confirm_copy, delete_confirm_copy_for_platform,
};
use super::pickers::{
    HEADING_PICKER_ITEMS, HeadingPickerKeyAction, build_code_lang_picker_items,
    resolve_heading_picker_key, split_text_highlight_segments,
};
use crate::app_state::{CloseScope, DeleteConfirm, DeleteConfirmMode};
use std::path::{Path, PathBuf};
use zeroview_core::{
    CoalesceKind, DiskProbeResult, DiskStamp, Document, parse_disk_snapshot_bytes,
};

#[test]
fn formats_tab_tooltip_for_normal_missing_and_unnamed_tabs() {
    let path = Path::new("/tmp/notes/demo.md");
    assert_eq!(format_tab_tooltip(Some(path), false), "/tmp/notes/demo.md");
    assert_eq!(
        format_tab_tooltip(Some(path), true),
        "/tmp/notes/demo.md（磁盘文件已删除或移动）"
    );
    assert_eq!(format_tab_tooltip(None, false), "尚未保存到磁盘");
}

#[test]
fn shortens_long_recent_parent_dirs_preserving_prefix_and_tail() {
    let short = Path::new(r"E:\codes\ai\OpenSpace");
    assert_eq!(shorten_recent_parent_dir(short, 38), r"E:\codes\ai\OpenSpace");

    let long = Path::new(r"F:\projects\wk-os\.zeroflow\flows\20261206-1939\02-design\design");
    let shortened = shorten_recent_parent_dir(long, 38);
    assert!(shortened.chars().count() <= 38);
    assert!(shortened.starts_with(r"F:\…\"));
    assert!(shortened.ends_with(r"02-design\design"));
}

#[test]
fn conflict_banner_visibility_tracks_conflict_dismiss_and_resolution() {
    let mut doc = Document::new(1, "hello", Some(PathBuf::from("/tmp/conflict.md")));
    assert!(!should_show_conflict_banner(&doc));

    doc.replace_range(5..5, " local", CoalesceKind::None);
    let snapshot = parse_disk_snapshot_bytes(b"remote disk");
    let _ = doc.apply_disk_probe(DiskProbeResult::Changed {
        stamp: DiskStamp {
            mtime: None,
            len: snapshot.saved_len as u64,
        },
        snapshot: Box::new(snapshot),
    });
    assert!(should_show_conflict_banner(&doc));

    // 暂不处理仅收起当前横幅，但保留 external_conflict 标志。
    doc.conflict_banner_dismissed = true;
    assert!(!should_show_conflict_banner(&doc));
    assert!(doc.external_conflict);

    // 再次检测到外部改动会重新弹出横幅。
    let snapshot2 = parse_disk_snapshot_bytes(b"remote disk v2");
    let _ = doc.apply_disk_probe(DiskProbeResult::Changed {
        stamp: DiskStamp {
            mtime: None,
            len: snapshot2.saved_len as u64,
        },
        snapshot: Box::new(snapshot2),
    });
    assert!(should_show_conflict_banner(&doc));

    // 以本地覆盖保存成功后应自动关闭冲突横幅。
    let payload = doc.prepare_async_save().unwrap();
    doc.finish_async_save(
        payload.revision,
        payload.saved_len,
        payload.saved_hash,
        None,
    );
    assert!(!should_show_conflict_banner(&doc));
    assert!(!doc.external_conflict);

    // 再次进入冲突后强制从磁盘重载，同样应清掉冲突与横幅。
    doc.replace_range(0..0, "edit ", CoalesceKind::None);
    let snapshot3 = parse_disk_snapshot_bytes(b"remote disk v3");
    let _ = doc.apply_disk_probe(DiskProbeResult::Changed {
        stamp: DiskStamp {
            mtime: None,
            len: snapshot3.saved_len as u64,
        },
        snapshot: Box::new(snapshot3),
    });
    assert!(should_show_conflict_banner(&doc));

    let reload_snap = parse_disk_snapshot_bytes(b"remote disk v3");
    doc.force_replace_with_disk_snapshot(None, reload_snap);
    assert!(!should_show_conflict_banner(&doc));
    assert!(!doc.external_conflict);
}

#[test]
fn delete_confirm_copy_renders_trash_and_permanent_fallback_stages() {
    let trash_confirm = DeleteConfirm {
        path: PathBuf::from("/tmp/demo.md"),
        name: "demo.md".to_string(),
        is_dir: false,
        has_dirty_tab: false,
        mode: DeleteConfirmMode::Trash,
    };
    let (title_mac, sub_mac, btn_mac, perm_mac) =
        delete_confirm_copy_for_platform(&trash_confirm, true);
    assert_eq!(title_mac, "移至废纸篓");
    assert!(sub_mac.contains("demo.md"));
    assert!(sub_mac.contains("废纸篓"));
    assert_eq!(btn_mac, "移至废纸篓");
    assert!(!perm_mac);

    let (title_win, sub_win, btn_win, perm_win) =
        delete_confirm_copy_for_platform(&trash_confirm, false);
    assert_eq!(title_win, "移至回收站");
    assert!(sub_win.contains("回收站"));
    assert_eq!(btn_win, "移至回收站");
    assert!(!perm_win);

    let fallback_confirm = DeleteConfirm {
        mode: DeleteConfirmMode::PermanentFallback {
            reason: "网络磁盘不支持系统回收站".to_string(),
        },
        ..trash_confirm
    };
    let (title_fb, sub_fb, btn_fb, perm_fb) =
        delete_confirm_copy_for_platform(&fallback_confirm, true);
    assert_eq!(title_fb, "无法移至回收站");
    assert!(sub_fb.contains("网络磁盘不支持系统回收站"));
    assert!(sub_fb.contains("demo.md"));
    assert!(sub_fb.contains("无法撤销"));
    assert_eq!(btn_fb, "确认永久删除");
    assert!(perm_fb);
}

#[test]
fn about_shortcut_groups_cover_four_sections_and_adapt_to_platform() {
    let mac_groups = about_shortcut_groups_for_platform(true);
    let win_groups = about_shortcut_groups_for_platform(false);

    let mac_titles: Vec<&str> = mac_groups.iter().map(|(t, _)| *t).collect();
    let win_titles: Vec<&str> = win_groups.iter().map(|(t, _)| *t).collect();
    assert_eq!(
        mac_titles,
        vec!["文件与窗口", "编辑与导航", "段落与格式", "视图与模式"]
    );
    assert_eq!(win_titles, mac_titles);

    let mac_keys: Vec<&str> = mac_groups
        .iter()
        .flat_map(|(_, items)| items.iter().map(|(_, k)| k.as_str()))
        .collect();
    assert!(!mac_keys.iter().any(|k| k.contains("Ctrl+")));
    assert!(mac_keys.iter().any(|k| k.contains("⌘⌥F")));
    assert!(mac_keys.iter().any(|k| k.contains("⌘G")));
    assert!(mac_keys.iter().any(|k| k.contains("⌘⇧F")));
    assert!(mac_keys.iter().any(|k| k.contains("⌘⇧`")));
    assert!(mac_keys.iter().any(|k| k.contains("⌘M")));
    assert!(mac_keys.iter().any(|k| k.contains("⌘⌫")));

    let win_keys: Vec<&str> = win_groups
        .iter()
        .flat_map(|(_, items)| items.iter().map(|(_, k)| k.as_str()))
        .collect();
    assert!(!win_keys.iter().any(|k| k.contains('⌘')));
    assert!(win_keys.iter().any(|k| k.contains("Ctrl+H")));
    assert!(win_keys.iter().any(|k| k.contains("F3")));
    assert!(win_keys.iter().any(|k| k.contains("Ctrl+Shift+F")));
    assert!(win_keys.iter().any(|k| k.contains("Ctrl+`")));
    assert!(win_keys.iter().any(|k| k.contains("Ctrl+Y")));
    assert!(!win_groups[0].1.iter().any(|(d, _)| *d == "最小化窗口"));
}

#[test]
fn close_confirm_copy_distinguishes_window_and_quit_scopes() {
    let (lbl_win, sub_win) = close_confirm_copy(&CloseScope::Window, 1);
    assert_eq!(lbl_win, "关闭");
    assert!(sub_win.starts_with("关闭前"));

    let (lbl_quit, sub_quit) = close_confirm_copy(&CloseScope::Quit, 2);
    assert_eq!(lbl_quit, "退出");
    assert!(sub_quit.starts_with("退出前有 2 个文档"));
}

#[test]
fn find_bar_relative_insets_stay_positive_and_compact() {
    const {
        assert!(FIND_BAR_TOP_INSET_PX > 0.0 && FIND_BAR_TOP_INSET_PX <= 16.0);
        assert!(FIND_BAR_RIGHT_INSET_PX > 0.0 && FIND_BAR_RIGHT_INSET_PX <= 32.0);
    }
}

#[test]
fn highlight_segments_split_ascii_and_cjk_matched_indices() {
    let segs = split_text_highlight_segments("工作笔记.md", &[2, 3]);
    assert_eq!(
        segs,
        vec![
            ("工作".to_string(), false),
            ("笔记".to_string(), true),
            (".md".to_string(), false),
        ]
    );
    assert_eq!(
        split_text_highlight_segments("abc", &[2, 0, 2, 99]),
        vec![
            ("a".to_string(), true),
            ("b".to_string(), false),
            ("c".to_string(), true),
        ]
    );
    assert!(split_text_highlight_segments("", &[0]).is_empty());
    assert_eq!(
        split_text_highlight_segments("notes.md", &[]),
        vec![("notes.md".to_string(), false)]
    );
}

#[test]
fn editor_context_menu_sections_adapt_to_link_table_code_and_selection() {
    // 正文无选区：隐藏链接/表格区，显示格式/段落区，禁用复制剪切、允许粘贴
    let normal = EditorContextMenuSections::from_flags(false, false, false, false, 0, false, false);
    assert!(!normal.show_link_section);
    assert!(!normal.show_table_section);
    assert!(normal.show_format_section);
    assert!(normal.show_block_section);
    assert!(!normal.can_copy);
    assert!(!normal.can_cut);
    assert!(normal.can_paste);
    assert!(!normal.can_insert_table_row_above);
    assert!(!normal.can_insert_table_row_below);
    assert!(!normal.can_insert_table_col);
    assert!(!normal.can_delete_table_row);
    assert!(!normal.can_delete_table_col);

    // 代码块内有选区：隐藏行内格式区，保留段落区与剪贴板读写
    let in_code = EditorContextMenuSections::from_flags(true, true, false, false, 0, false, false);
    assert!(!in_code.show_link_section);
    assert!(!in_code.show_table_section);
    assert!(!in_code.show_format_section);
    assert!(in_code.show_block_section);
    assert!(in_code.can_copy);
    assert!(in_code.can_cut);
    assert!(in_code.can_paste);

    // 表格表头且仅 1 列：不可上方插行、不可删表头、不可删唯一列，且不放行会误改整表的正文剪贴板写操作
    let table_header =
        EditorContextMenuSections::from_flags(false, false, false, true, 1, true, false);
    assert!(!table_header.show_link_section);
    assert!(table_header.show_table_section);
    assert!(!table_header.can_insert_table_row_above);
    assert!(table_header.can_insert_table_row_below);
    assert!(table_header.can_insert_table_col);
    assert!(!table_header.can_delete_table_row);
    assert!(!table_header.can_delete_table_col);
    assert!(!table_header.show_format_section);
    assert!(!table_header.show_block_section);
    assert!(!table_header.can_copy);
    assert!(!table_header.can_cut);
    assert!(!table_header.can_paste);

    // 表格数据行 3 列 + 链接：同时显示链接区与表格区，全部表格增删操作可用
    let table_body =
        EditorContextMenuSections::from_flags(true, false, true, true, 3, false, false);
    assert!(table_body.show_link_section);
    assert!(table_body.show_table_section);
    assert!(table_body.can_insert_table_row_above);
    assert!(table_body.can_insert_table_row_below);
    assert!(table_body.can_insert_table_col);
    assert!(table_body.can_delete_table_row);
    assert!(table_body.can_delete_table_col);
    assert!(!table_body.show_format_section);
    assert!(!table_body.show_block_section);
    assert!(!table_body.can_copy);
    assert!(!table_body.can_cut);
    assert!(!table_body.can_paste);

    // 大文件只读加载态（正文有选区 + 链接）：仅保留链接操作与只读复制，禁用一切写操作
    let readonly_text =
        EditorContextMenuSections::from_flags(true, false, true, false, 0, false, true);
    assert!(readonly_text.show_link_section);
    assert!(!readonly_text.show_table_section);
    assert!(!readonly_text.show_format_section);
    assert!(!readonly_text.show_block_section);
    assert!(readonly_text.can_copy);
    assert!(!readonly_text.can_cut);
    assert!(!readonly_text.can_paste);

    // 大文件只读加载态（表格数据行 3 列 + 链接）：保留链接只读操作，隐藏并禁用全部表格写操作
    let readonly_table =
        EditorContextMenuSections::from_flags(false, false, true, true, 3, false, true);
    assert!(readonly_table.show_link_section);
    assert!(!readonly_table.show_table_section);
    assert!(!readonly_table.can_insert_table_row_above);
    assert!(!readonly_table.can_insert_table_row_below);
    assert!(!readonly_table.can_insert_table_col);
    assert!(!readonly_table.can_delete_table_row);
    assert!(!readonly_table.can_delete_table_col);
    assert!(!readonly_table.show_format_section);
    assert!(!readonly_table.show_block_section);
    assert!(!readonly_table.can_copy);
    assert!(!readonly_table.can_cut);
    assert!(!readonly_table.can_paste);

    // 验证 from_request 与 from_flags 完全一致
    let req_header = crate::editor_view::EditorContextMenuRequest {
        position: gpui::point(gpui::px(120.0), gpui::px(80.0)),
        has_selection: false,
        in_code_block: false,
        is_read_only: false,
        is_paragraph: false,
        link_url: None,
        table_cell: Some(crate::editor_view::ActiveTableCell {
            block_ix: 0,
            is_header: true,
            row_ix: 0,
            col_ix: 0,
        }),
        table_col_count: 1,
        heading_level: None,
        in_blockquote: false,
        in_list: false,
    };
    assert_eq!(
        EditorContextMenuSections::from_request(&req_header),
        table_header
    );

    let req_body = crate::editor_view::EditorContextMenuRequest {
        position: gpui::point(gpui::px(160.0), gpui::px(140.0)),
        has_selection: true,
        in_code_block: false,
        is_read_only: false,
        is_paragraph: false,
        link_url: Some("https://zeroview.dev".to_string()),
        table_cell: Some(crate::editor_view::ActiveTableCell {
            block_ix: 0,
            is_header: false,
            row_ix: 1,
            col_ix: 2,
        }),
        table_col_count: 3,
        heading_level: None,
        in_blockquote: false,
        in_list: false,
    };
    assert_eq!(
        EditorContextMenuSections::from_request(&req_body),
        table_body
    );

    let req_readonly = crate::editor_view::EditorContextMenuRequest {
        position: gpui::point(gpui::px(90.0), gpui::px(60.0)),
        has_selection: true,
        in_code_block: false,
        is_read_only: true,
        is_paragraph: true,
        link_url: Some("https://zeroview.dev".to_string()),
        table_cell: None,
        table_col_count: 0,
        heading_level: None,
        in_blockquote: false,
        in_list: false,
    };
    assert_eq!(
        EditorContextMenuSections::from_request(&req_readonly),
        readonly_text
    );
}

#[test]
fn code_lang_picker_items_fuzzy_filter_custom_entry_and_clear_option() {
    // 1. 空查询 + 当前有语言 -> 置顶提供清除项，并标注当前语言（大小写不敏感）
    let empty_with_cur = build_code_lang_picker_items("", "RUST");
    assert!(
        empty_with_cur
            .first()
            .is_some_and(|i| i.is_clear && i.lang_id.is_empty() && !i.is_custom)
    );
    assert!(
        empty_with_cur
            .iter()
            .any(|i| i.lang_id == "rust" && i.is_current && !i.is_clear && !i.is_custom)
    );
    assert!(empty_with_cur.iter().any(|i| i.lang_id == "typescript"));

    // 2. 空查询 + 当前无语言（或纯空白） -> 不显示多余清除项，且不生成自定义项
    let empty_no_cur = build_code_lang_picker_items("", "");
    assert!(!empty_no_cur.iter().any(|i| i.is_clear || i.is_custom));
    assert!(!empty_no_cur.is_empty());
    let ws_only = build_code_lang_picker_items("   \t ", "   ");
    assert!(!ws_only.iter().any(|i| i.is_clear || i.is_custom));
    assert_eq!(ws_only.len(), empty_no_cur.len());

    // 3. 模糊搜索 "ts" -> 命中 TypeScript 与 TSX，不含清除项
    let ts_items = build_code_lang_picker_items("ts", "rust");
    assert!(!ts_items.iter().any(|i| i.is_clear));
    assert!(ts_items.iter().any(|i| i.lang_id == "typescript"));
    assert!(ts_items.iter().any(|i| i.lang_id == "tsx"));

    // 4. 输入未知自定义语言 "wgsl" -> 追加自定义语言条目
    let custom = build_code_lang_picker_items("wgsl", "");
    assert!(
        custom
            .iter()
            .any(|i| i.is_custom && !i.is_clear && i.lang_id == "wgsl")
    );

    // 5. 含非法反引号或波浪线开头 -> 不生成非法自定义项
    let bad_tick = build_code_lang_picker_items("foo`bar", "rust");
    assert!(bad_tick.is_empty());
    let triple_tick = build_code_lang_picker_items("```", "rust");
    assert!(triple_tick.is_empty());
    let tilde_start = build_code_lang_picker_items("~~~lang", "rust");
    assert!(!tilde_start.iter().any(|i| i.is_custom));

    // 6. 精确匹配已有语言（含大小写变体） -> 不重复追加自定义项
    let exact_rust = build_code_lang_picker_items("rust", "");
    assert_eq!(exact_rust.first().map(|i| i.lang_id.as_str()), Some("rust"));
    assert!(!exact_rust.iter().any(|i| i.is_custom));
    let exact_upper = build_code_lang_picker_items("RUST", "rust");
    assert_eq!(
        exact_upper.first().map(|i| i.lang_id.as_str()),
        Some("rust")
    );
    assert!(!exact_upper.iter().any(|i| i.is_custom));

    // 7. 带尾随词且首 token 已属内置常用语言（如 "rust foo"）-> 不误产出自定义语言项
    let trailing_known = build_code_lang_picker_items("rust foo", "");
    assert!(!trailing_known.iter().any(|i| i.is_custom));
    let trailing_known_upper = build_code_lang_picker_items("RUST extra", "");
    assert!(!trailing_known_upper.iter().any(|i| i.is_custom));
}

#[test]
fn heading_picker_key_resolution_handles_digits_navigation_confirm_and_modifiers() {
    let count = HEADING_PICKER_ITEMS.len();
    assert_eq!(count, 7);

    // 数字 1..=6 与 0 无论单按还是配 Cmd/Ctrl 均直达对应级别
    assert_eq!(
        resolve_heading_picker_key("1", false, false, 0, count),
        HeadingPickerKeyAction::Apply(1)
    );
    assert_eq!(
        resolve_heading_picker_key("6", true, false, 0, count),
        HeadingPickerKeyAction::Apply(6)
    );
    assert_eq!(
        resolve_heading_picker_key("0", false, false, 2, count),
        HeadingPickerKeyAction::Apply(0)
    );
    assert_eq!(
        resolve_heading_picker_key("0", true, false, 2, count),
        HeadingPickerKeyAction::Apply(0)
    );

    // 带 Alt / Shift / Fn 修饰键一律忽略（避免误吃 Shift+1 等符号键）
    assert_eq!(
        resolve_heading_picker_key("1", false, true, 0, count),
        HeadingPickerKeyAction::Ignored
    );
    assert_eq!(
        resolve_heading_picker_key("up", false, true, 0, count),
        HeadingPickerKeyAction::Ignored
    );

    // 上下键支持首尾循环，但带 Cmd/Ctrl 时不劫持
    assert_eq!(
        resolve_heading_picker_key("up", false, false, 0, count),
        HeadingPickerKeyAction::Move(count - 1)
    );
    assert_eq!(
        resolve_heading_picker_key("down", false, false, count - 1, count),
        HeadingPickerKeyAction::Move(0)
    );
    assert_eq!(
        resolve_heading_picker_key("down", false, false, 2, count),
        HeadingPickerKeyAction::Move(3)
    );
    assert_eq!(
        resolve_heading_picker_key("up", true, false, 2, count),
        HeadingPickerKeyAction::Ignored
    );

    // Enter / Space 确认当前高亮项；带 Cmd/Ctrl 忽略
    assert_eq!(
        resolve_heading_picker_key("enter", false, false, 3, count),
        HeadingPickerKeyAction::ConfirmSelected
    );
    assert_eq!(
        resolve_heading_picker_key("space", false, false, 3, count),
        HeadingPickerKeyAction::ConfirmSelected
    );
    assert_eq!(
        resolve_heading_picker_key("enter", true, false, 3, count),
        HeadingPickerKeyAction::Ignored
    );

    // Escape 必须忽略，交由 ZeroViewApp::on_escape 关闭浮层并恢复编辑器焦点
    assert_eq!(
        resolve_heading_picker_key("escape", false, false, 1, count),
        HeadingPickerKeyAction::Ignored
    );
    assert_eq!(
        resolve_heading_picker_key("a", false, false, 1, count),
        HeadingPickerKeyAction::Ignored
    );
}
