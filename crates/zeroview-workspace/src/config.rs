use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SidebarTab {
    #[default]
    Files,
    Outline,
    Search,
}

/// 图片图床上传后端模式（兼容 Typora 常用的 PicGo/PicList HTTP 服务与自定义 CLI 命令）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ImageUploadMode {
    #[default]
    None,
    /// PicGo / PicList 内置 HTTP 服务（默认 `http://127.0.0.1:36677/upload`）。
    PicGoServer,
    /// 自定义 CLI 命令（支持 `{path}` 占位符，兼容 `picgo upload`、`piclist upload`、`uPic` 或自定义脚本）。
    CustomCommand,
}

impl ImageUploadMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "关闭",
            Self::PicGoServer => "PicGo / PicList 服务",
            Self::CustomCommand => "自定义 CLI 命令",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub theme_id: String,
    /// 正文字族；`None` 表示跟随当前主题的 `sans_font`。
    pub body_font: Option<String>,
    /// 代码字族；`None` 表示跟随当前主题的 `mono_font`。
    pub code_font: Option<String>,
    pub font_size: f32,
    pub line_height: f32,
    pub content_max_width: f32,
    pub auto_save: bool,
    pub focus_mode: bool,
    pub typewriter_mode: bool,
    pub show_sidebar: bool,
    pub sidebar_tab: SidebarTab,
    pub sidebar_width: f32,
    pub image_save_folder: String,
    pub copy_image_on_drop: bool,
    pub image_upload_mode: ImageUploadMode,
    pub image_upload_endpoint: String,
    pub image_upload_command: String,
    pub auto_upload_images: bool,
    /// 在即时渲染模式复制正文时同步写入带内联样式的富文本 HTML（适配 Word / 飞书 / 公众号），
    /// 同时保留无损 Markdown 纯文本，贴回 ZeroView 或代码编辑器零损还原。
    pub copy_rich_html: bool,
    pub show_line_numbers_in_code: bool,
    pub spell_hint: bool,
    pub welcome_shown: bool,
    pub recent_files: Vec<PathBuf>,
    pub recent_folders: Vec<PathBuf>,
    pub last_workspace: Option<PathBuf>,
    pub open_tabs: Vec<PathBuf>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme_id: "zeroview-light".to_string(),
            body_font: None,
            code_font: None,
            font_size: 16.0,
            line_height: 1.68,
            content_max_width: 820.0,
            // 默认手动保存，以保证标签页能显示未保存标记并在关闭时提示保存。
            auto_save: false,
            focus_mode: false,
            typewriter_mode: false,
            show_sidebar: true,
            sidebar_tab: SidebarTab::Files,
            sidebar_width: 256.0,
            image_save_folder: "./assets".to_string(),
            copy_image_on_drop: true,
            image_upload_mode: ImageUploadMode::None,
            image_upload_endpoint: "http://127.0.0.1:36677/upload".to_string(),
            image_upload_command: "picgo upload {path}".to_string(),
            auto_upload_images: false,
            copy_rich_html: true,
            show_line_numbers_in_code: true,
            spell_hint: false,
            welcome_shown: false,
            recent_files: Vec::new(),
            recent_folders: Vec::new(),
            last_workspace: None,
            open_tabs: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn config_dir() -> PathBuf {
        ProjectDirs::from("io", "ZeroView", "ZeroView")
            .map(|dirs| dirs.config_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".zeroview"))
    }

    pub fn config_file_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    pub fn custom_themes_dir() -> PathBuf {
        Self::config_dir().join("themes")
    }

    pub fn load() -> Self {
        let path = Self::config_file_path();
        if let Ok(raw) = fs::read_to_string(&path)
            && let Ok(cfg) = toml::from_str::<Self>(&raw)
        {
            return cfg;
        }
        Self::default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::config_file_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let serialized = toml::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        fs::write(path, serialized)
    }

    pub fn record_recent_file(&mut self, path: &Path) {
        let pb = path.to_path_buf();
        self.recent_files.retain(|p| p != &pb);
        self.recent_files.insert(0, pb);
        self.recent_files.truncate(20);
    }

    pub fn record_recent_folder(&mut self, path: &Path) {
        let pb = path.to_path_buf();
        self.recent_folders.retain(|p| p != &pb);
        self.recent_folders.insert(0, pb.clone());
        self.recent_folders.truncate(12);
        self.last_workspace = Some(pb);
    }
}
