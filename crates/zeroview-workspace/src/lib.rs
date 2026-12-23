pub mod config;
pub mod draft;
pub mod file_tree;
pub mod watcher;
pub mod workspace_search;

pub use config::{AppConfig, ImageUploadMode, SidebarTab};
#[cfg(windows)]
pub use file_tree::is_cloud_offline_attributes;
pub use file_tree::{
    DeleteError, FileTreeNode, WorkspaceScanSnapshot, WorkspaceTree, can_move_entry,
    collect_markdown_files_bounded, collect_markdown_files_cancellable, create_folder,
    create_markdown_file, delete_entry, is_cloud_placeholder, is_markdown_file,
    is_remote_filesystem, is_unc_path_str, move_entry, next_available_folder_name,
    next_available_markdown_name, normalize_workspace_root, permanently_delete_entry, rename_entry,
    scan_visible_tree, search_markdown_files, should_ignore_entry, trash_entry,
    validate_entry_name,
};
pub use watcher::{WatchMode, WatchSignal, WorkspaceWatcher};
pub use workspace_search::{
    SearchLineHit, WorkspaceSearchConfig, WorkspaceSearchFileResult, WorkspaceSearchOutcome,
    build_line_snippet, search_workspace_files,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn recognizes_markdown_extensions() {
        assert!(is_markdown_file(Path::new("notes.md")));
        assert!(is_markdown_file(Path::new("readme.MARKDOWN")));
        assert!(!is_markdown_file(Path::new("image.png")));
    }

    #[test]
    fn default_config_records_recent_files_with_dedup() {
        let mut cfg = AppConfig::default();
        assert!(!cfg.welcome_shown);
        cfg.record_recent_file(Path::new("a.md"));
        cfg.record_recent_file(Path::new("b.md"));
        cfg.record_recent_file(Path::new("a.md"));
        assert_eq!(cfg.recent_files.len(), 2);
        assert_eq!(cfg.recent_files[0], Path::new("a.md"));
    }

    #[test]
    fn old_config_without_welcome_shown_defaults_to_false() {
        let cfg: AppConfig = toml::from_str("theme_id = \"github\"\n").unwrap();
        assert!(!cfg.welcome_shown);
    }

    #[test]
    fn font_overrides_default_to_follow_theme_and_round_trip() {
        // 旧配置没有字体字段时默认跟随主题，不能因反序列化失败而丢配置。
        let cfg: AppConfig = toml::from_str("theme_id = \"github\"\n").unwrap();
        assert!(cfg.body_font.is_none());
        assert!(cfg.code_font.is_none());

        let cfg = AppConfig {
            body_font: Some("Georgia".to_string()),
            code_font: Some("Menlo".to_string()),
            ..AppConfig::default()
        };
        let serialized = toml::to_string_pretty(&cfg).unwrap();
        let restored: AppConfig = toml::from_str(&serialized).unwrap();
        assert_eq!(restored.body_font.as_deref(), Some("Georgia"));
        assert_eq!(restored.code_font.as_deref(), Some("Menlo"));
    }

    #[test]
    fn detects_cloud_placeholder_attributes() {
        assert!(!is_cloud_placeholder(Path::new("Cargo.toml")));
        #[cfg(windows)]
        {
            assert!(!is_cloud_offline_attributes(0x20)); // ARCHIVE only
            assert!(is_cloud_offline_attributes(0x0040_1620)); // OFFLINE + RECALL_ON_DATA_ACCESS
            assert!(is_cloud_offline_attributes(0x0050_1620));
        }
    }

    #[test]
    fn creates_renames_and_deletes_workspace_documents_and_folders() {
        let base = std::env::temp_dir().join(format!("zeroview_ws_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let sub = create_folder(&base, "docs").unwrap();
        assert!(sub.is_dir());

        let f1 = create_markdown_file(&sub, "guide").unwrap();
        assert_eq!(f1.file_name().unwrap().to_str().unwrap(), "guide.md");
        assert!(create_markdown_file(&sub, "guide").is_err());

        let f2 = create_markdown_file(&sub, "notes.markdown").unwrap();
        assert_eq!(f2.file_name().unwrap().to_str().unwrap(), "notes.markdown");
        assert_eq!(next_available_markdown_name(&sub, "guide"), "guide-2.md");

        let renamed = rename_entry(&f1, "intro").unwrap();
        assert_eq!(renamed.file_name().unwrap().to_str().unwrap(), "intro.md");
        assert!(!f1.exists());
        assert!(renamed.exists());
        assert!(rename_entry(&renamed, "notes.markdown").is_err());
        assert!(rename_entry(&renamed, "bad/name").is_err());

        delete_entry(&renamed).unwrap();
        assert!(!renamed.exists());

        let renamed_dir = rename_entry(&sub, "guides").unwrap();
        assert!(renamed_dir.is_dir());
        assert!(renamed_dir.join("notes.markdown").is_file());

        let dest_dir = create_folder(&base, "archive").unwrap();
        let moved_note = move_entry(&renamed_dir.join("notes.markdown"), &dest_dir).unwrap();
        assert!(moved_note.is_file());
        assert!(!can_move_entry(&renamed_dir, true, &renamed_dir));
        assert!(can_move_entry(&renamed_dir, true, &dest_dir));
        let moved_dir = move_entry(&renamed_dir, &dest_dir).unwrap();
        assert!(moved_dir.is_dir());

        delete_entry(&dest_dir).unwrap();
        assert!(!dest_dir.exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn tree_refresh_if_changed_dedups_and_prunes_missing_expanded_dirs() {
        use std::time::{Duration, Instant};

        let base = std::env::temp_dir().join(format!("zeroview_tree_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("a.md"), "# A").unwrap();

        let mut tree = WorkspaceTree::default();
        tree.set_root(base.clone());
        assert!(!tree.refresh_if_changed());

        // 展开 sub 并新增文件后，refresh_if_changed 应返回 true，再次刷新无变动返回 false。
        tree.toggle_dir(&base.join("sub"));
        assert!(!tree.refresh_if_changed());
        std::fs::write(base.join("sub").join("b.md"), "# B").unwrap();
        assert!(tree.refresh_if_changed());
        assert!(tree.visible_nodes.iter().any(|n| n.name == "b.md"));
        assert!(!tree.refresh_if_changed());

        // 验证 visible_watch_dirs 包含 root 与已展开目录。
        let watch_dirs = tree.visible_watch_dirs();
        assert!(watch_dirs.contains(&base));
        assert!(watch_dirs.contains(&base.join("sub")));

        // 外部删除 sub：宽限期内保留展开记录；超过宽限期后自动清理 expanded_dirs。
        std::fs::remove_dir_all(base.join("sub")).unwrap();
        let t0 = Instant::now();
        assert!(tree.refresh_with_grace(t0, Duration::from_millis(1500)));
        assert!(tree.expanded_dirs.contains(&base.join("sub")));
        assert!(!tree.refresh_with_grace(
            t0 + Duration::from_millis(1600),
            Duration::from_millis(1500)
        ));
        assert!(!tree.expanded_dirs.contains(&base.join("sub")));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn normalizes_relative_workspace_root_and_preserves_dot_parent_segments() {
        let cwd = std::env::current_dir().unwrap();
        let norm = normalize_workspace_root(PathBuf::from("."));
        assert!(norm.is_absolute());
        assert_eq!(norm, cwd);
        assert!(norm.file_name().is_some());

        let normalized_parent = normalize_workspace_root(PathBuf::from("sub/../target_dir"));
        assert_eq!(normalized_parent, cwd.join("target_dir"));
        assert!(should_ignore_entry(".git"));
        assert!(should_ignore_entry("target"));
        assert!(!should_ignore_entry("docs"));
    }

    #[cfg(unix)]
    #[test]
    fn traverses_and_refreshes_symlinked_subdirectories() {
        let base =
            std::env::temp_dir().join(format!("zeroview_symlink_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        let external = base.join("external_notes");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&external).unwrap();
        std::fs::write(external.join("linked.md"), "# Linked").unwrap();

        let link_path = root.join("linked_dir");
        std::os::unix::fs::symlink(&external, &link_path).unwrap();

        let mut tree = WorkspaceTree::default();
        tree.set_root(root.clone());
        assert!(
            tree.visible_nodes
                .iter()
                .any(|n| n.is_dir && n.path == link_path)
        );

        tree.toggle_dir(&link_path);
        assert!(tree.visible_nodes.iter().any(|n| n.name == "linked.md"));
        assert!(tree.visible_watch_dirs().contains(&link_path));
        assert!(!tree.refresh_if_changed());

        std::fs::write(external.join("added.md"), "# Added").unwrap();
        assert!(tree.refresh_if_changed());
        assert!(tree.visible_nodes.iter().any(|n| n.name == "added.md"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn classifies_watcher_events_and_filters_ignored_relative_paths() {
        use notify::event::{CreateKind, DataChange, ModifyKind, RemoveKind, RenameMode};
        use notify::{Event, EventKind};

        // 即使工作区自身处于带 `.` 的祖先目录下，工作区内部正常文件也不应被过滤。
        let root = PathBuf::from("/tmp/.hidden-parent/notes");
        let canonical_root = PathBuf::from("/private/tmp/.hidden-parent/notes");
        let extra = Vec::new();

        let create_md = Event::new(EventKind::Create(CreateKind::File))
            .add_path(canonical_root.join("sub/hello.md"));
        assert_eq!(
            watcher::classify_notify_event(&create_md, &root, &canonical_root, &extra),
            vec![WatchSignal::TreeChanged]
        );

        let create_git = Event::new(EventKind::Create(CreateKind::File))
            .add_path(canonical_root.join(".git/index.lock"));
        assert!(
            watcher::classify_notify_event(&create_git, &root, &canonical_root, &extra).is_empty()
        );

        let create_target =
            Event::new(EventKind::Create(CreateKind::File)).add_path(root.join("target/debug/out"));
        assert!(
            watcher::classify_notify_event(&create_target, &root, &canonical_root, &extra)
                .is_empty()
        );

        let modify_md = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
            .add_path(canonical_root.join("readme.md"));
        assert_eq!(
            watcher::classify_notify_event(&modify_md, &root, &canonical_root, &extra),
            vec![WatchSignal::ContentChanged(
                canonical_root.join("readme.md")
            )]
        );

        let rename_md = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Any)))
            .add_path(canonical_root.join("renamed.md"));
        assert_eq!(
            watcher::classify_notify_event(&rename_md, &root, &canonical_root, &extra),
            vec![WatchSignal::TreeChanged]
        );

        let remove_md = Event::new(EventKind::Remove(RemoveKind::File))
            .add_path(canonical_root.join("gone.md"));
        assert_eq!(
            watcher::classify_notify_event(&remove_md, &root, &canonical_root, &extra),
            vec![WatchSignal::TreeChanged]
        );

        // 空路径的 Rescan / Other 事件必须放行。
        let rescan = Event::new(EventKind::Other);
        assert_eq!(
            watcher::classify_notify_event(&rescan, &root, &canonical_root, &extra),
            vec![WatchSignal::Rescan]
        );
    }

    #[test]
    fn watcher_falls_back_cleanly_for_missing_dir_and_emits_signals_for_real_dir() {
        let missing =
            std::env::temp_dir().join(format!("zeroview_missing_ws_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&missing);
        let fallback = WorkspaceWatcher::watch(&missing);
        assert_eq!(fallback.mode(), WatchMode::PollingOnly);

        let dir = std::env::temp_dir().join(format!("zeroview_watch_live_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut watcher = WorkspaceWatcher::watch(&dir);
        assert_eq!(watcher.mode(), WatchMode::VisibleDirsOnly);
        let rx = watcher.receiver();

        std::fs::write(dir.join("added.md"), "# added").unwrap();
        let sig = smol::block_on(async {
            smol::future::race(async { rx.recv().await.ok() }, async {
                smol::Timer::after(std::time::Duration::from_secs(3)).await;
                None
            })
            .await
        });
        assert!(sig.is_some());

        watcher.sync_visible_dirs(std::slice::from_ref(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifies_rescan_metadata_access_extra_roots_and_fallback_paths() {
        use notify::event::{AccessKind, CreateKind, DataChange, MetadataKind, ModifyKind};
        use notify::{Event, EventKind};

        let root = PathBuf::from("/tmp/.hidden-parent/notes");
        let canonical_root = PathBuf::from("/private/tmp/.hidden-parent/notes");
        let extra = vec![(
            root.join("linked_dir"),
            PathBuf::from("/private/tmp/.hidden-ext/shared"),
        )];

        // EventKind::Any 与带路径的 EventKind::Other 均应放行 Rescan，不被相对路径过滤吞掉。
        let any_ev = Event::new(EventKind::Any);
        assert_eq!(
            watcher::classify_notify_event(&any_ev, &root, &canonical_root, &extra),
            vec![WatchSignal::Rescan]
        );
        let rescan_with_ignored =
            Event::new(EventKind::Other).add_path(canonical_root.join(".git/index"));
        assert_eq!(
            watcher::classify_notify_event(&rescan_with_ignored, &root, &canonical_root, &extra),
            vec![WatchSignal::Rescan]
        );

        // 空路径的 Create / ModifyKind::Other 应触发 TreeChanged；Metadata 应被过滤以免网络盘刷新风暴。
        let empty_create = Event::new(EventKind::Create(CreateKind::File));
        assert_eq!(
            watcher::classify_notify_event(&empty_create, &root, &canonical_root, &extra),
            vec![WatchSignal::TreeChanged]
        );

        let meta_ignored = Event::new(EventKind::Modify(ModifyKind::Metadata(
            MetadataKind::WriteTime,
        )))
        .add_path(canonical_root.join("doc.md"));
        assert!(
            watcher::classify_notify_event(&meta_ignored, &root, &canonical_root, &extra)
                .is_empty()
        );

        let modify_other_ignored = Event::new(EventKind::Modify(ModifyKind::Other))
            .add_path(canonical_root.join("node_modules/pkg/index.js"));
        assert!(
            watcher::classify_notify_event(&modify_other_ignored, &root, &canonical_root, &extra)
                .is_empty()
        );

        // 纯访问事件与被忽略目录的内容修改应被过滤。
        let access_ev =
            Event::new(EventKind::Access(AccessKind::Read)).add_path(canonical_root.join("doc.md"));
        assert!(
            watcher::classify_notify_event(&access_ev, &root, &canonical_root, &extra).is_empty()
        );
        let ignored_data = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
            .add_path(canonical_root.join(".git/COMMIT_EDITMSG"));
        assert!(
            watcher::classify_notify_event(&ignored_data, &root, &canonical_root, &extra)
                .is_empty()
        );

        // 附加监听软链接目标即便处于带 `.` 祖先目录下，内部正常文件也应放行，内部 `.git` 仍需过滤。
        let ext_ok = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
            .add_path(PathBuf::from("/private/tmp/.hidden-ext/shared/note.md"));
        assert_eq!(
            watcher::classify_notify_event(&ext_ok, &root, &canonical_root, &extra),
            vec![WatchSignal::ContentChanged(PathBuf::from(
                "/private/tmp/.hidden-ext/shared/note.md"
            ))]
        );
        let ext_git = Event::new(EventKind::Create(CreateKind::File))
            .add_path(PathBuf::from("/private/tmp/.hidden-ext/shared/.git/HEAD"));
        assert!(
            watcher::classify_notify_event(&ext_git, &root, &canonical_root, &extra).is_empty()
        );

        // 根目录自身事件与未命中前缀路径的兜底过滤。
        assert!(!watcher::should_ignore_event_path(
            &canonical_root,
            &root,
            &canonical_root,
            &extra
        ));
        assert!(watcher::should_ignore_event_path(
            Path::new("/elsewhere/.DS_Store"),
            &root,
            &canonical_root,
            &extra
        ));
    }

    #[cfg(unix)]
    #[test]
    fn watcher_syncs_external_symlink_subdir_and_handles_non_dir_fallback() {
        let base = std::env::temp_dir().join(format!(
            "zeroview_watch_symlink_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        let external = base.join(".hidden_external").join("shared");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&external).unwrap();
        let regular_file = base.join("single.md");
        std::fs::write(&regular_file, "# file").unwrap();

        // 非目录路径应安全降级为 PollingOnly。
        assert_eq!(
            WorkspaceWatcher::watch(&regular_file).mode(),
            WatchMode::PollingOnly
        );

        let link_path = root.join("linked_dir");
        std::os::unix::fs::symlink(&external, &link_path).unwrap();

        let mut watcher = WorkspaceWatcher::watch(&root);
        assert_eq!(watcher.mode(), WatchMode::VisibleDirsOnly);
        watcher.sync_visible_dirs(&[root.clone(), link_path.clone()]);
        let rx = watcher.receiver();
        while rx.try_recv().is_ok() {}

        std::fs::write(external.join("linked.md"), "# linked").unwrap();
        let sig = smol::block_on(async {
            smol::future::race(async { rx.recv().await.ok() }, async {
                smol::Timer::after(std::time::Duration::from_secs(3)).await;
                None
            })
            .await
        });
        assert!(sig.is_some());

        // 折叠软链接目录后同步移除附加监听不应报错。
        watcher.sync_visible_dirs(std::slice::from_ref(&root));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn plans_visible_watches_across_modes_and_handles_rescan_flag() {
        use notify::event::{Flag, MetadataKind, ModifyKind};
        use notify::{Event, EventKind};

        let base =
            std::env::temp_dir().join(format!("zeroview_plan_watches_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // 先规范化 base，使普通子目录的原始路径与 canonical 路径一致（避免 macOS /var -> /private/var 干扰断言）。
        let base_canon = std::fs::canonicalize(&base).unwrap();
        let root = base_canon.join("root");
        let sub = root.join("sub");
        let external = base_canon.join("external");
        let regular_file = root.join("note.md");
        let missing_dir = root.join("missing");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&external).unwrap();
        std::fs::write(&regular_file, "# note").unwrap();

        #[cfg(unix)]
        let link_dir = {
            let link = root.join("linked_dir");
            std::os::unix::fs::symlink(&external, &link).unwrap();
            link
        };

        // PollingOnly 始终返回空集合与空映射。
        let (polling_dirs, polling_extra) = watcher::plan_visible_watches(
            WatchMode::PollingOnly,
            &root,
            &root,
            std::slice::from_ref(&sub),
        );
        assert!(polling_dirs.is_empty());
        assert!(polling_extra.is_empty());

        // VisibleDirsOnly：仅保留有效目录（root + 显式传入的可见目录），过滤非目录；记录软链接映射。
        #[allow(unused_mut)]
        let mut visible_input = vec![sub.clone(), regular_file.clone(), missing_dir.clone()];
        #[cfg(unix)]
        visible_input.push(link_dir.clone());

        let (visible_dirs, visible_extra) =
            watcher::plan_visible_watches(WatchMode::VisibleDirsOnly, &root, &root, &visible_input);
        assert!(visible_dirs.contains(&root));
        assert!(visible_dirs.contains(&sub));
        assert!(!visible_dirs.contains(&regular_file));
        assert!(!visible_dirs.contains(&missing_dir));
        #[cfg(unix)]
        {
            assert!(visible_dirs.contains(&link_dir));
            assert_eq!(visible_extra, vec![(link_dir.clone(), external.clone())]);
        }
        #[cfg(not(unix))]
        assert!(visible_extra.is_empty());

        // 若 root 已不存在，VisibleDirsOnly 不再保留失效的 root。
        let (ghost_dirs, _) = watcher::plan_visible_watches(
            WatchMode::VisibleDirsOnly,
            &missing_dir,
            &missing_dir,
            &[],
        );
        assert!(ghost_dirs.is_empty());

        // Flag::Rescan 无论 EventKind 与路径是否被忽略，都应直接触发 WatchSignal::Rescan。
        let flag_rescan = Event::new(EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)))
            .set_flag(Flag::Rescan);
        assert_eq!(
            watcher::classify_notify_event(&flag_rescan, &root, &root, &[]),
            vec![WatchSignal::Rescan]
        );
        let flag_rescan_ignored =
            Event::new(EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)))
                .set_flag(Flag::Rescan)
                .add_path(root.join(".git/index"));
        assert_eq!(
            watcher::classify_notify_event(&flag_rescan_ignored, &root, &root, &[]),
            vec![WatchSignal::Rescan]
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn watcher_ignores_unexpanded_subdirectories_until_synced() {
        let base = std::env::temp_dir().join(format!(
            "zeroview_non_recursive_watch_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let sub = base.join("unexpanded");
        std::fs::create_dir_all(&sub).unwrap();

        let mut watcher = WorkspaceWatcher::watch(&base);
        assert_eq!(watcher.mode(), WatchMode::VisibleDirsOnly);
        let rx = watcher.receiver();
        while rx.try_recv().is_ok() {}

        // 未展开子目录内创建文件不应收到事件。
        std::fs::write(sub.join("hidden.md"), "# hidden").unwrap();
        let early = smol::block_on(async {
            smol::future::race(async { rx.recv().await.ok() }, async {
                smol::Timer::after(std::time::Duration::from_millis(250)).await;
                None
            })
            .await
        });
        assert!(early.is_none());

        // 展开并同步后，再修改该子目录应收到事件。
        watcher.sync_watched_dirs(&[base.clone(), sub.clone()]);
        while rx.try_recv().is_ok() {}
        std::fs::write(sub.join("visible.md"), "# visible").unwrap();
        let later = smol::block_on(async {
            smol::future::race(async { rx.recv().await.ok() }, async {
                smol::Timer::after(std::time::Duration::from_secs(3)).await;
                None
            })
            .await
        });
        assert!(later.is_some());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_visible_tree_skips_collapsed_subdirs_and_optimistic_toggle_works() {
        let base =
            std::env::temp_dir().join(format!("zeroview_scan_visible_only_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let sub = base.join("folder");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(base.join("top.md"), "# top").unwrap();
        std::fs::write(sub.join("inner.md"), "# inner").unwrap();

        let mut tree = WorkspaceTree::default();
        tree.set_root(base.clone());
        assert!(tree.visible_nodes.iter().any(|n| n.name == "folder"));
        assert!(!tree.visible_nodes.iter().any(|n| n.name == "inner.md"));

        assert!(tree.toggle_dir_optimistic(&sub));
        tree.refresh();
        assert!(tree.visible_nodes.iter().any(|n| n.name == "inner.md"));

        // 乐观折叠应立即在内存中移除子节点而不扫盘。
        assert!(!tree.toggle_dir_optimistic(&sub));
        assert!(!tree.visible_nodes.iter().any(|n| n.name == "inner.md"));
        assert!(
            tree.visible_nodes
                .iter()
                .any(|n| n.name == "folder" && !n.expanded)
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn detects_unc_paths_and_local_temp_dir_correctly() {
        assert!(is_unc_path_str(r"\\nas\notes"));
        assert!(is_unc_path_str(r"\\?\UNC\nas\notes"));
        assert!(!is_unc_path_str(r"\\?\C:\notes"));
        assert!(!is_remote_filesystem(&std::env::temp_dir()));
    }

    #[test]
    fn collect_markdown_files_cancellable_stops_immediately_when_cancelled() {
        use std::sync::atomic::AtomicBool;

        let base =
            std::env::temp_dir().join(format!("zeroview_cancel_collect_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("a.md"), "# a").unwrap();
        std::fs::write(base.join("sub/b.md"), "# b").unwrap();

        let cancelled = AtomicBool::new(true);
        let aborted = collect_markdown_files_cancellable(&base, 100, 8, &cancelled);
        assert!(
            aborted.is_empty(),
            "已取消状态应立即中止目录遍历并返回空列表"
        );

        let active = AtomicBool::new(false);
        let found = collect_markdown_files_cancellable(&base, 100, 8, &active);
        assert_eq!(found.len(), 2);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn trash_entry_rejects_missing_and_root_paths_and_classifies_errors() {
        let missing = std::env::temp_dir().join("zeroview-definitely-missing-file.md");
        let _ = std::fs::remove_file(&missing);
        match trash_entry(&missing) {
            Err(DeleteError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
            other => panic!("expected Io(NotFound), got {other:?}"),
        }

        #[cfg(unix)]
        match trash_entry(Path::new("/")) {
            Err(DeleteError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput),
            other => panic!("expected Io(InvalidInput) for root, got {other:?}"),
        }

        let dir = std::env::temp_dir().join(format!("zeroview-perm-del-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("temp.md");
        std::fs::write(&file, "x").unwrap();
        permanently_delete_entry(&file).unwrap();
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unc_path_trash_error_maps_to_unsupported() {
        use std::error::Error as _;

        let unsupported = file_tree::classify_trash_error(trash::Error::CouldNotAccess {
            target: "smb://share".into(),
        });
        assert!(matches!(unsupported, DeleteError::TrashUnsupported(_)));
        assert!(unsupported.source().is_none());

        let io_err = DeleteError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "denied",
        ));
        assert!(io_err.source().is_some());

        #[cfg(all(
            unix,
            not(target_os = "macos"),
            not(target_os = "ios"),
            not(target_os = "android"),
        ))]
        {
            for kind in [
                std::io::ErrorKind::PermissionDenied,
                std::io::ErrorKind::ReadOnlyFilesystem,
                std::io::ErrorKind::Unsupported,
                std::io::ErrorKind::NotFound,
            ] {
                let err = file_tree::classify_trash_error(trash::Error::FileSystem {
                    path: PathBuf::from("/mnt/share/.Trash-1000"),
                    source: std::io::Error::from(kind),
                });
                assert!(
                    matches!(err, DeleteError::TrashUnsupported(_)),
                    "expected TrashUnsupported for {kind:?}, got {err:?}"
                );
            }

            let other = file_tree::classify_trash_error(trash::Error::FileSystem {
                path: PathBuf::from("/mnt/share/file.md"),
                source: std::io::Error::from(std::io::ErrorKind::AlreadyExists),
            });
            assert!(matches!(other, DeleteError::Io(_)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn permanently_delete_entry_unlinks_dangling_and_directory_symlinks_safely() {
        let base =
            std::env::temp_dir().join(format!("zeroview_del_symlink_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        // 1. 悬空软链接：exists() 为 false，但 symlink_metadata 存在，必须可被永久删除
        let dangling = base.join("dangling_link");
        std::os::unix::fs::symlink(base.join("does_not_exist"), &dangling).unwrap();
        assert!(!dangling.exists());
        assert!(std::fs::symlink_metadata(&dangling).is_ok());
        permanently_delete_entry(&dangling).unwrap();
        assert!(
            matches!(
                std::fs::symlink_metadata(&dangling),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound
            ),
            "悬空软链接删除后应不再存在"
        );

        // 2. 目录软链接：仅解除链接本身，绝不递归删除目标目录及其文件
        let target_dir = base.join("real_target_dir");
        std::fs::create_dir_all(&target_dir).unwrap();
        let protected_file = target_dir.join("keep.md");
        std::fs::write(&protected_file, "# keep me").unwrap();

        let dir_link = base.join("dir_link");
        std::os::unix::fs::symlink(&target_dir, &dir_link).unwrap();
        assert!(dir_link.is_dir());
        permanently_delete_entry(&dir_link).unwrap();
        assert!(
            matches!(
                std::fs::symlink_metadata(&dir_link),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound
            ),
            "目录软链接自身应已被移除"
        );
        assert!(target_dir.is_dir(), "目标目录不能被删除");
        assert!(protected_file.is_file(), "目标目录中的文件必须完好保留");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn workspace_search_prioritizes_unsaved_open_docs_and_ignores_excluded_dirs() {
        let dir = std::env::temp_dir().join(format!("zeroview-ws-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("notes")).unwrap();

        let disk_only = dir.join("notes/alpha.md");
        let opened = dir.join("notes/beta.md");
        let ignored = dir.join(".git/ignored.md");
        std::fs::write(&disk_only, "第一行\n包含目标关键字的中文长句测试\n").unwrap();
        std::fs::write(&opened, "磁盘旧内容\n").unwrap();
        std::fs::write(&ignored, "目标关键字不应被扫到\n").unwrap();

        let open_docs = vec![(
            opened.clone(),
            ropey::Rope::from_str("第一行\n内存中未保存的目标关键字\n"),
        )];
        let opts = zeroview_core::FindOptions {
            query: "目标关键字".into(),
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
        };
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let outcome = search_workspace_files(
            Some(&dir),
            &open_docs,
            &opts,
            &WorkspaceSearchConfig::for_local(),
            &cancelled,
        )
        .unwrap();

        assert!(!outcome.cancelled);
        assert!(!outcome.truncated);
        assert_eq!(outcome.files.len(), 2);
        assert_eq!(outcome.total_matches, 2);
        for file in &outcome.files {
            assert_ne!(file.path, ignored);
            for hit in &file.matches {
                assert_eq!(&hit.preview_text[hit.highlight_range.clone()], "目标关键字");
                assert_eq!(hit.line_number, 2);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_search_respects_size_limit_truncation_and_cancel_token() {
        let dir = std::env::temp_dir().join(format!("zeroview-ws-limits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let big = dir.join("big.md");
        let small = dir.join("small.md");
        std::fs::write(&big, "needle\n".repeat(400)).unwrap();
        std::fs::write(&small, "needle one\nneedle two\nneedle three\n").unwrap();

        let opts = zeroview_core::FindOptions {
            query: "needle".into(),
            ..zeroview_core::FindOptions::default()
        };
        let mut cfg = WorkspaceSearchConfig::for_local();
        cfg.max_file_bytes = 256;
        cfg.max_total_matches = 2;

        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let outcome = search_workspace_files(Some(&dir), &[], &opts, &cfg, &cancelled).unwrap();
        assert_eq!(outcome.skipped_large_files, 1);
        assert_eq!(outcome.total_matches, 2);
        assert!(outcome.truncated);

        // 预先置位取消令牌应立即中止
        cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
        let cancelled_out =
            search_workspace_files(Some(&dir), &[], &opts, &cfg, &cancelled).unwrap();
        assert!(cancelled_out.cancelled);
        assert_eq!(cancelled_out.total_matches, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_search_dedups_canonical_paths_handles_multiline_and_cjk_snippets() {
        let dir = std::env::temp_dir().join(format!("zeroview-ws-edge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();

        let file_a = dir.join("sub/doc.md");
        std::fs::write(&file_a, "disk old needle\n").unwrap();

        // 通过规范化路径（如 macOS /private/var）及相对点路径与磁盘路径去重，内存 Rope 必须胜出
        let canon_file_a = std::fs::canonicalize(&file_a).unwrap();
        let outside =
            std::env::temp_dir().join(format!("zeroview-ws-outside-{}.md", std::process::id()));
        let _ = std::fs::remove_file(&outside);

        let long_prefix = "🚀".repeat(60);
        let long_suffix = "中文".repeat(60);
        let rope_a_text = format!("第一行\n{long_prefix} needle {long_suffix}\nalpha\nbeta\n");
        let open_docs = vec![
            (canon_file_a.clone(), ropey::Rope::from_str(&rope_a_text)),
            (
                outside.clone(),
                ropey::Rope::from_str("first\r\nalpha\r\nbeta\r\n"),
            ),
        ];

        // 1. 仅匹配内存版 "needle"，且同一文件不得重复出现；长行按字符安全截断并保留两侧省略号
        let opts_needle = zeroview_core::FindOptions {
            query: "needle".into(),
            case_sensitive: true,
            whole_word: true,
            use_regex: false,
        };
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let out_needle = search_workspace_files(
            Some(&dir),
            &open_docs,
            &opts_needle,
            &WorkspaceSearchConfig::for_local(),
            &cancelled,
        )
        .unwrap();
        assert_eq!(out_needle.files.len(), 1);
        assert_eq!(out_needle.total_matches, 1);
        let hit = &out_needle.files[0].matches[0];
        assert_eq!(hit.line_number, 2);
        assert!(hit.preview_text.starts_with('…'));
        assert!(hit.preview_text.ends_with('…'));
        assert_eq!(&hit.preview_text[hit.highlight_range.clone()], "needle");

        // 2. 跨行正则匹配（含 \n 与 \r\n）与无工作区仅搜 open_docs：高亮钳位到首行，绝不越界崩溃
        let opts_multiline = zeroview_core::FindOptions {
            query: r"alpha\r?\nbeta".into(),
            case_sensitive: false,
            whole_word: false,
            use_regex: true,
        };
        let out_no_root = search_workspace_files(
            None,
            &open_docs,
            &opts_multiline,
            &WorkspaceSearchConfig::for_remote(),
            &cancelled,
        )
        .unwrap();
        assert_eq!(out_no_root.files.len(), 2);
        for f in &out_no_root.files {
            for h in &f.matches {
                assert_eq!(&h.preview_text[h.highlight_range.clone()], "alpha");
            }
        }

        // 3. 非法正则直接报错；空查询返回空结果
        let bad_regex = zeroview_core::FindOptions {
            query: "[unclosed".into(),
            use_regex: true,
            ..Default::default()
        };
        assert!(
            search_workspace_files(
                Some(&dir),
                &[],
                &bad_regex,
                &WorkspaceSearchConfig::for_local(),
                &cancelled
            )
            .is_err()
        );
        let empty_opts = zeroview_core::FindOptions::default();
        let empty_out = search_workspace_files(
            Some(&dir),
            &open_docs,
            &empty_opts,
            &WorkspaceSearchConfig::for_local(),
            &cancelled,
        )
        .unwrap();
        assert_eq!(empty_out.total_matches, 0);
        assert!(empty_out.files.is_empty());

        // 4. 远端配置与 SidebarTab::Search 序列化
        let remote = WorkspaceSearchConfig::for_remote();
        assert_eq!(remote.max_files, 800);
        assert_eq!(remote.max_depth, 6);
        assert_eq!(remote.max_file_bytes, 1024 * 1024);
        let cfg = AppConfig {
            sidebar_tab: SidebarTab::Search,
            ..AppConfig::default()
        };
        let toml_str = toml::to_string_pretty(&cfg).unwrap();
        let parsed: AppConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed.sidebar_tab, SidebarTab::Search);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_search_respects_per_file_cap_and_max_files_and_gb18030() {
        let dir = std::env::temp_dir().join(format!("zeroview-ws-caps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let multi = dir.join("multi.md");
        std::fs::write(&multi, "hit\n".repeat(5)).unwrap();

        let mut cfg = WorkspaceSearchConfig::for_local();
        cfg.max_matches_per_file = 2;
        cfg.max_total_matches = 100;
        let opts = zeroview_core::FindOptions {
            query: "hit".into(),
            ..Default::default()
        };
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let out = search_workspace_files(Some(&dir), &[], &opts, &cfg, &cancelled).unwrap();
        assert_eq!(out.files.len(), 1);
        assert_eq!(out.files[0].matches.len(), 2);
        assert_eq!(out.files[0].total_in_file, 5);
        assert_eq!(out.total_matches, 2);
        assert!(out.truncated);

        // 再写一个文件，验证 max_files 边界：1 个文件上限命中 2 个文件时置 truncated
        let extra = dir.join("gbk.md");
        // "第一行\n中文 hit\n" 中的 "中文" GB18030 编码为 [0xD6, 0xD0, 0xCE, 0xC4]
        let mut gbk_bytes = b"line1\n".to_vec();
        gbk_bytes.extend_from_slice(&[0xD6, 0xD0, 0xCE, 0xC4]);
        gbk_bytes.extend_from_slice(b" hit\n");
        std::fs::write(&extra, gbk_bytes).unwrap();
        let mut file_cap_cfg = WorkspaceSearchConfig::for_local();
        file_cap_cfg.max_files = 1;
        let capped =
            search_workspace_files(Some(&dir), &[], &opts, &file_cap_cfg, &cancelled).unwrap();
        assert_eq!(capped.scanned_files, 1);
        assert!(capped.truncated);

        // 验证非 UTF-8（GB18030）与 UTF-16LE BOM 磁盘文件均可正确解码检索
        let utf16 = dir.join("utf16.md");
        let mut utf16_bytes = vec![0xFFu8, 0xFE];
        for unit in "第一行\n中文编码测试\n".encode_utf16() {
            utf16_bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(&utf16, utf16_bytes).unwrap();

        let full = search_workspace_files(
            Some(&dir),
            &[],
            &zeroview_core::FindOptions {
                query: "中文".into(),
                ..Default::default()
            },
            &WorkspaceSearchConfig::for_local(),
            &cancelled,
        )
        .unwrap();
        assert_eq!(full.files.len(), 2);
        for f in &full.files {
            assert_eq!(
                &f.matches[0].preview_text[f.matches[0].highlight_range.clone()],
                "中文"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_line_snippet_handles_utf8_boundaries_exact_window_and_huge_match() {
        // 1. 恰好 50 字符前后缀：不拼接省略号
        let exact_prefix = "中".repeat(50);
        let exact_suffix = "文".repeat(50);
        let exact_line = format!("{exact_prefix}HIT{exact_suffix}");
        let start = exact_prefix.len();
        let end = start + 3;
        let (preview, hl) = build_line_snippet(&exact_line, start, end);
        assert_eq!(preview, exact_line);
        assert_eq!(&preview[hl], "HIT");

        // 2. 52 字符前后缀 + 故意传入多字节字符中间的字节下标：对齐边界后仍有 51 字符，拼接 '…'
        let over_prefix = "😀".repeat(52);
        let over_suffix = "🎉".repeat(52);
        let over_line = format!("{over_prefix}HIT{over_suffix}");
        let o_start = over_prefix.len();
        let o_end = o_start + 3;
        let (over_preview, over_hl) = build_line_snippet(&over_line, o_start - 2, o_end + 2);
        assert!(over_preview.starts_with('…'));
        assert!(over_preview.ends_with('…'));
        assert_eq!(&over_preview[over_hl], "😀HIT🎉");

        // 3. 超长单行匹配（> 256 字符）：安全截断并保留合法 highlight_range
        let huge_line = "a".repeat(400);
        let (huge_preview, huge_hl) = build_line_snippet(&huge_line, 0, huge_line.len());
        assert!(huge_preview.ends_with('…'));
        assert_eq!(huge_preview[huge_hl].chars().count(), 256);
    }
}
