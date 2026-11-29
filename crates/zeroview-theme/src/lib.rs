pub mod presets;
pub mod schema;

pub use presets::{all_themes, builtin_themes, find_theme};
pub use schema::{RgbaColor, Theme, ThemeColors, ThemeError};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_themes_roundtrip_toml() {
        let themes = builtin_themes();
        assert_eq!(themes.len(), 11);
        for theme in themes {
            let serialized = theme.to_toml_string().unwrap();
            let parsed = Theme::from_toml_str(&serialized).unwrap();
            assert_eq!(parsed.id, theme.id);
            assert_eq!(parsed.colors.editor_bg, theme.colors.editor_bg);
            assert_eq!(parsed.colors.syntax_theme, theme.colors.syntax_theme);
            assert_eq!(parsed.is_dark, theme.is_dark);
        }
    }
}
