//! `app_state` 模块单元测试。

use super::normalize_image_save_folder;
use super::outline_drag::should_commit_outline_drag;
use super::overlays::{
    should_apply_code_lang_picker_choice, should_apply_heading_level_picker_choice,
};
use super::search::{
    find_match_index_for_selection, is_valid_find_seed, should_refresh_find_on_doc_change,
};
use super::state::{DeleteConfirmMode, SidebarInlineEdit, step_cyclic_selection};
use super::workspace_sync::{
    adaptive_doc_sync_interval, adaptive_tree_reconcile_interval,
    delete_success_toast_for_platform, should_skip_auto_save, stale_inline_edit_notice,
};
use crate::editor_view::DocumentChangeMeta;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;
use zeroview_core::{CoalesceKind, Document, FindMatch};
use zeroview_workspace::{WatchMode, WorkspaceTree};

#[test]
fn selects_adaptive_reconcile_and_doc_sync_intervals() {
    assert_eq!(
        adaptive_tree_reconcile_interval(
            WatchMode::VisibleDirsOnly,
            false,
            Duration::from_millis(5)
        ),
        Duration::from_secs(12)
    );
    assert_eq!(
        adaptive_tree_reconcile_interval(WatchMode::PollingOnly, false, Duration::from_millis(5)),
        Duration::from_secs(3)
    );
    assert_eq!(
        adaptive_tree_reconcile_interval(WatchMode::PollingOnly, true, Duration::from_secs(2)),
        Duration::from_secs(24)
    );
    assert_eq!(
        adaptive_tree_reconcile_interval(WatchMode::PollingOnly, true, Duration::from_secs(10)),
        Duration::from_secs(60)
    );

    assert_eq!(
        adaptive_doc_sync_interval(WatchMode::VisibleDirsOnly, false, Duration::from_millis(2)),
        Duration::from_secs(5)
    );
    assert_eq!(
        adaptive_doc_sync_interval(WatchMode::PollingOnly, true, Duration::from_secs(2)),
        Duration::from_secs(20)
    );
}

#[test]
fn detects_stale_sidebar_inline_edits_from_tree_memory() {
    let base = std::env::temp_dir().join(format!(
        "zeroview_app_inline_edit_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let file = base.join("note.md");
    std::fs::write(&file, "# hi").unwrap();

    let mut tree = WorkspaceTree::default();
    tree.set_root(base.clone());

    assert_eq!(
        stale_inline_edit_notice(
            &SidebarInlineEdit::CreateFile {
                parent_dir: base.clone()
            },
            &tree
        ),
        None
    );
    assert_eq!(
        stale_inline_edit_notice(
            &SidebarInlineEdit::Rename {
                target: file.clone(),
                is_dir: false
            },
            &tree
        ),
        None
    );

    std::fs::remove_file(&file).unwrap();
    tree.refresh();
    assert_eq!(
        stale_inline_edit_notice(
            &SidebarInlineEdit::Rename {
                target: file,
                is_dir: false
            },
            &tree
        ),
        Some("目标项目已不存在")
    );

    let missing_sub = base.join("missing_sub");
    assert_eq!(
        stale_inline_edit_notice(
            &SidebarInlineEdit::CreateFolder {
                parent_dir: missing_sub
            },
            &tree
        ),
        Some("目标文件夹已不存在")
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn external_path_helper_smoke_check() {
    let p = PathBuf::from("/tmp/example.md");
    assert_eq!(p.file_name().and_then(|s| s.to_str()), Some("example.md"));
}

#[test]
fn auto_save_skips_conflict_composing_missing_saving_and_pending_reload() {
    let mut doc = Document::new(7, "hello", Some(PathBuf::from("/tmp/doc.md")));
    let mut saving = HashSet::new();

    // 干净文档跳过。
    assert!(should_skip_auto_save(&doc, &saving, None, false));

    // 存在本地修改时允许自动保存。
    doc.replace_range(5..5, "!", CoalesceKind::None);
    assert!(!should_skip_auto_save(&doc, &saving, None, false));

    // 正在写盘中、确认重载中或重载进行中时跳过，防止并发竞态反写放弃的本地改动。
    saving.insert(doc.id);
    assert!(should_skip_auto_save(&doc, &saving, None, false));
    saving.clear();
    assert!(should_skip_auto_save(&doc, &saving, Some(doc.id), false));
    assert!(should_skip_auto_save(&doc, &saving, None, true));

    // 磁盘文件缺失或存在外部冲突时必须跳过，防止静默覆盖外部改动。
    doc.disk_missing = true;
    assert!(should_skip_auto_save(&doc, &saving, None, false));
    doc.disk_missing = false;
    doc.external_conflict = true;
    assert!(should_skip_auto_save(&doc, &saving, None, false));
    doc.external_conflict = false;

    // 输入法处于活跃预编辑组合态时必须跳过，避免写盘打断或写入半成品。
    doc.update_composition(None, "nihao");
    assert!(doc.is_composing());
    assert!(should_skip_auto_save(&doc, &saving, None, false));
    doc.commit_current_preedit();
    assert!(!doc.is_composing());
    assert!(!should_skip_auto_save(&doc, &saving, None, false));
}

#[test]
fn delete_success_toast_adapts_to_platform_and_mode() {
    assert_eq!(
        delete_success_toast_for_platform("demo.md", &DeleteConfirmMode::Trash, true),
        "已移至废纸篓 demo.md"
    );
    assert_eq!(
        delete_success_toast_for_platform("demo.md", &DeleteConfirmMode::Trash, false),
        "已移至回收站 demo.md"
    );
    assert_eq!(
        delete_success_toast_for_platform(
            "demo.md",
            &DeleteConfirmMode::PermanentFallback {
                reason: "unsupported".to_string()
            },
            true,
        ),
        "已永久删除 demo.md"
    );
}

#[test]
fn find_seed_and_cyclic_selection_helpers_enforce_bounds() {
    assert!(!is_valid_find_seed(""));
    assert!(is_valid_find_seed("中文词条"));
    assert!(!is_valid_find_seed("line1\nline2"));
    assert!(!is_valid_find_seed("line1\rline2"));
    assert!(is_valid_find_seed(&"a".repeat(256)));
    assert!(!is_valid_find_seed(&"a".repeat(257)));

    assert_eq!(step_cyclic_selection(0, 0, true), None);
    assert_eq!(step_cyclic_selection(0, 3, true), Some((1, false)));
    assert_eq!(step_cyclic_selection(2, 3, true), Some((0, true)));
    assert_eq!(step_cyclic_selection(0, 3, false), Some((2, true)));
    assert_eq!(step_cyclic_selection(2, 3, false), Some((1, false)));
}

#[test]
fn find_match_anchor_keeps_current_hit_on_seed_and_typing_while_find_next_advances() {
    let matches = vec![FindMatch { range: 0..3 }, FindMatch { range: 10..13 }];
    // 选中 "foo" (0..3) 按 Cmd+F 回填或增量键入 "f"->"fo"->"foo" 时，以 start=0 为锚点应稳停第 0 项
    assert_eq!(
        find_match_index_for_selection(&matches, 0..3, false),
        Some(0)
    );
    assert_eq!(
        find_match_index_for_selection(&matches, 0..2, false),
        Some(0)
    );
    // 显式「查找下一个」以 end=3 为锚点应推进到第 1 项 (10..13)
    assert_eq!(
        find_match_index_for_selection(&matches, 0..3, true),
        Some(1)
    );
    // 单次替换后选区折叠在替换末尾 (3..3)，refresh_find 仍能前进至后续匹配
    let after_replace = vec![FindMatch { range: 10..13 }];
    assert_eq!(
        find_match_index_for_selection(&after_replace, 3..3, false),
        Some(0)
    );
}

#[test]
fn normalize_image_save_folder_trims_and_falls_back_to_default() {
    assert_eq!(normalize_image_save_folder(""), "./assets");
    assert_eq!(normalize_image_save_folder("   \t "), "./assets");
    assert_eq!(normalize_image_save_folder("  ./images  "), "./images");
    assert_eq!(
        normalize_image_save_folder(" ${filename}.assets "),
        "${filename}.assets"
    );
}

#[test]
fn code_lang_picker_choice_guard_rejects_stale_doc_revision_or_readonly() {
    assert!(should_apply_code_lang_picker_choice(7, 42, 7, 42, false));
    // 切换文档后拒绝误写新文档
    assert!(!should_apply_code_lang_picker_choice(7, 42, 8, 42, false));
    // 文档经后台重载或编辑后 edit_revision 变化 -> 拒绝陈旧块索引写入
    assert!(!should_apply_code_lang_picker_choice(7, 42, 7, 43, false));
    // 大文件只读加载态 -> 拒绝写入
    assert!(!should_apply_code_lang_picker_choice(7, 42, 7, 42, true));
}

#[test]
fn heading_level_picker_apply_guard_rejects_stale_doc_revision_or_loading() {
    assert!(should_apply_heading_level_picker_choice(
        42, 7, 42, 7, false
    ));
    // 切换标签页（doc_id 变化）必须拒绝
    assert!(!should_apply_heading_level_picker_choice(
        42, 7, 43, 7, false
    ));
    // 文档已被后台编辑或重载（edit_revision 变化）必须拒绝
    assert!(!should_apply_heading_level_picker_choice(
        42, 7, 42, 8, false
    ));
    // 大文件首屏只读加载态必须拒绝
    assert!(!should_apply_heading_level_picker_choice(
        42, 7, 42, 7, true
    ));
}

#[test]
fn outline_drag_commit_guard_rejects_stale_doc_revision_loading_or_filtering() {
    assert!(should_commit_outline_drag(42, 7, 42, 7, false, false));
    // 切换文档后拒绝提交
    assert!(!should_commit_outline_drag(42, 7, 43, 7, false, false));
    // 文档修订号漂移（外部重载或编辑）后拒绝提交
    assert!(!should_commit_outline_drag(42, 7, 42, 8, false, false));
    // 大文件首屏只读加载态拒绝提交
    assert!(!should_commit_outline_drag(42, 7, 42, 7, true, false));
    // 大纲处于搜索过滤态拒绝提交
    assert!(!should_commit_outline_drag(42, 7, 42, 7, false, true));
}

#[test]
fn find_refresh_suppression_skips_matching_replace_meta_once() {
    let replace_meta = DocumentChangeMeta {
        doc_id: 7,
        edit_revision: 12,
        dirty: true,
    };
    let other_meta = DocumentChangeMeta {
        doc_id: 7,
        edit_revision: 13,
        dirty: true,
    };

    // 匹配当次查找替换的元数据：跳过重复全量重搜并一次性消费抑制标记
    let mut suppressed = Some(replace_meta);
    assert!(!should_refresh_find_on_doc_change(
        true,
        &mut suppressed,
        replace_meta
    ));
    assert_eq!(suppressed, None);

    // 后续普通编辑即使同 doc_id 也不再被误抑制
    assert!(should_refresh_find_on_doc_change(
        true,
        &mut suppressed,
        other_meta
    ));

    // 修订号不一致的抑制标记会被清空且放行正常刷新
    let mut stale_suppressed = Some(replace_meta);
    assert!(should_refresh_find_on_doc_change(
        true,
        &mut stale_suppressed,
        other_meta
    ));
    assert_eq!(stale_suppressed, None);

    // 查找栏关闭时不刷新，并清理抑制标记避免残留
    let mut hidden_suppressed = Some(replace_meta);
    assert!(!should_refresh_find_on_doc_change(
        false,
        &mut hidden_suppressed,
        other_meta
    ));
    assert_eq!(hidden_suppressed, None);
}
