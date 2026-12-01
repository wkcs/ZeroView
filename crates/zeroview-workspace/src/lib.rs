pub mod config;
pub mod file_tree;
pub mod watcher;

pub use config::{AppConfig, SidebarTab};
#[cfg(windows)]
pub use file_tree::is_cloud_offline_attributes;
pub use file_tree::{
    FileTreeNode, WorkspaceTree, can_move_entry, create_folder, create_markdown_file, delete_entry,
    is_cloud_placeholder, is_markdown_file, move_entry, next_available_folder_name,
    next_available_markdown_name, rename_entry, search_markdown_files, validate_entry_name,
};
pub use watcher::WorkspaceWatcher;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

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
}
