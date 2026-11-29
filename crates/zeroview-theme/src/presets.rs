use crate::schema::Theme;
use std::fs;
use std::path::Path;

const GITHUB_TOML: &str = include_str!("../../../assets/themes/github.toml");
const NIGHT_TOML: &str = include_str!("../../../assets/themes/night.toml");
const NEWSPRINT_TOML: &str = include_str!("../../../assets/themes/newsprint.toml");
const VUE_TOML: &str = include_str!("../../../assets/themes/vue.toml");
const GOTHIC_TOML: &str = include_str!("../../../assets/themes/gothic.toml");

/// Returns all built-in Typora-inspired themes shipped inside the binary.
pub fn builtin_themes() -> Vec<Theme> {
    [
        GITHUB_TOML,
        VUE_TOML,
        NEWSPRINT_TOML,
        NIGHT_TOML,
        GOTHIC_TOML,
    ]
    .iter()
    .map(|raw| Theme::from_toml_str(raw).expect("built-in theme TOML must be valid"))
    .collect()
}

/// Lists all available themes (built-in plus valid `.toml` files in `custom_dir`).
pub fn all_themes(custom_dir: Option<&Path>) -> Vec<Theme> {
    let mut themes = builtin_themes();
    if let Some(dir) = custom_dir
        && let Ok(entries) = fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("toml")
                && let Ok(custom) = Theme::from_file(&path)
            {
                if let Some(existing) = themes.iter_mut().find(|t| t.id == custom.id) {
                    *existing = custom;
                } else {
                    themes.push(custom);
                }
            }
        }
    }
    themes
}

/// Finds a built-in or custom theme by id, falling back to `github`.
pub fn find_theme(id: &str, custom_dir: Option<&Path>) -> Theme {
    all_themes(custom_dir)
        .into_iter()
        .find(|t| t.id.eq_ignore_ascii_case(id))
        .unwrap_or_else(|| Theme::from_toml_str(GITHUB_TOML).expect("github theme valid"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_themes_parse_cleanly() {
        let themes = builtin_themes();
        assert_eq!(themes.len(), 5);
        assert_eq!(themes[0].id, "github");
        assert!(themes.iter().any(|t| t.id == "night" && t.is_dark));
        assert!(themes.iter().any(|t| t.id == "vue" && !t.is_dark));
        assert!(themes.iter().any(|t| t.id == "newsprint" && !t.is_dark));
        assert!(themes.iter().any(|t| t.id == "gothic" && !t.is_dark));
    }
}
