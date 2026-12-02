pub mod config;
pub mod file_tree;
pub mod watcher;

pub use config::{AppConfig, SidebarTab};
#[cfg(windows)]
pub use file_tree::is_cloud_offline_attributes;
pub use file_tree::{
    FileTreeNode, WorkspaceTree, can_move_entry, create_folder, create_markdown_file, delete_entry,
    is_cloud_placeholder, is_markdown_file, move_entry, next_available_folder_name,
    next_available_markdown_name, normalize_workspace_root, rename_entry, search_markdown_files,
    should_ignore_entry, validate_entry_name,
};
pub use watcher::WorkspaceWatcher;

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
        assert!(!tree.refresh_with_grace(t0 + Duration::from_millis(1600), Duration::from_millis(1500)));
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
        assert!(tree.visible_nodes.iter().any(|n| n.is_dir && n.path == link_path));

        tree.toggle_dir(&link_path);
        assert!(tree.visible_nodes.iter().any(|n| n.name == "linked.md"));
        assert!(tree.visible_watch_dirs().contains(&link_path));
        assert!(!tree.refresh_if_changed());

        std::fs::write(external.join("added.md"), "# Added").unwrap();
        assert!(tree.refresh_if_changed());
        assert!(tree.visible_nodes.iter().any(|n| n.name == "added.md"));

        let _ = std::fs::remove_dir_all(&base);
    }
}
