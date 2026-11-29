pub mod config;
pub mod file_tree;
pub mod watcher;

pub use config::{AppConfig, SidebarTab};
pub use file_tree::{
    FileTreeNode, WorkspaceTree, create_folder, create_markdown_file, is_cloud_placeholder,
    is_markdown_file, rename_entry, search_markdown_files,
};
#[cfg(windows)]
pub use file_tree::is_cloud_offline_attributes;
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
    fn detects_cloud_placeholder_attributes() {
        assert!(!is_cloud_placeholder(Path::new("Cargo.toml")));
        #[cfg(windows)]
        {
            assert!(!is_cloud_offline_attributes(0x20)); // ARCHIVE only
            assert!(is_cloud_offline_attributes(0x0040_1620)); // OFFLINE + RECALL_ON_DATA_ACCESS
            assert!(is_cloud_offline_attributes(0x0050_1620));
        }
    }
}
