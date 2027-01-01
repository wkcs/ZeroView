use crate::schema::Theme;
use std::fs;
use std::path::Path;

const ZEROVIEW_LIGHT_TOML: &str = include_str!("../../../assets/themes/zeroview-light.toml");
const ZEROVIEW_DARK_TOML: &str = include_str!("../../../assets/themes/zeroview-dark.toml");
const GITHUB_TOML: &str = include_str!("../../../assets/themes/github.toml");
const NIGHT_TOML: &str = include_str!("../../../assets/themes/night.toml");
const NEWSPRINT_TOML: &str = include_str!("../../../assets/themes/newsprint.toml");
const VUE_TOML: &str = include_str!("../../../assets/themes/vue.toml");
const GOTHIC_TOML: &str = include_str!("../../../assets/themes/gothic.toml");
const PIXYLL_TOML: &str = include_str!("../../../assets/themes/pixyll.toml");
const WHITEY_TOML: &str = include_str!("../../../assets/themes/whitey.toml");
const SOLARIZED_LIGHT_TOML: &str = include_str!("../../../assets/themes/solarized-light.toml");
const SOLARIZED_DARK_TOML: &str = include_str!("../../../assets/themes/solarized-dark.toml");
const NORD_TOML: &str = include_str!("../../../assets/themes/nord.toml");
const COBALT_TOML: &str = include_str!("../../../assets/themes/cobalt.toml");

/// Returns all built-in themes shipped inside the binary.
///
/// Flagship ZeroView Light & Dark themes lead their respective light/dark groups,
/// keeping a stable, scannable order in all theme pickers.
pub fn builtin_themes() -> Vec<Theme> {
    [
        ZEROVIEW_LIGHT_TOML,
        GITHUB_TOML,
        VUE_TOML,
        NEWSPRINT_TOML,
        GOTHIC_TOML,
        PIXYLL_TOML,
        WHITEY_TOML,
        SOLARIZED_LIGHT_TOML,
        ZEROVIEW_DARK_TOML,
        NIGHT_TOML,
        SOLARIZED_DARK_TOML,
        NORD_TOML,
        COBALT_TOML,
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

/// Finds a built-in or custom theme by id, falling back to `zeroview-light`.
pub fn find_theme(id: &str, custom_dir: Option<&Path>) -> Theme {
    all_themes(custom_dir)
        .into_iter()
        .find(|t| t.id.eq_ignore_ascii_case(id))
        .unwrap_or_else(|| {
            Theme::from_toml_str(ZEROVIEW_LIGHT_TOML).expect("zeroview-light theme valid")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_themes_parse_cleanly() {
        let themes = builtin_themes();
        assert_eq!(themes[0].id, "zeroview-light");
        for id in [
            "zeroview-light",
            "github",
            "vue",
            "newsprint",
            "gothic",
            "pixyll",
            "whitey",
            "solarized-light",
            "zeroview-dark",
            "night",
            "solarized-dark",
            "nord",
            "cobalt",
        ] {
            assert!(
                themes.iter().any(|t| t.id == id),
                "missing built-in theme `{id}`"
            );
        }
        assert!(themes.iter().any(|t| t.id == "zeroview-dark" && t.is_dark));
        assert!(themes.iter().any(|t| t.id == "night" && t.is_dark));
        assert!(themes.iter().any(|t| t.id == "vue" && !t.is_dark));
        assert!(themes.iter().any(|t| t.id == "newsprint" && !t.is_dark));
        assert!(themes.iter().any(|t| t.id == "gothic" && !t.is_dark));
    }

    #[test]
    fn builtin_theme_ids_and_names_are_unique() {
        let themes = builtin_themes();
        let mut ids: Vec<_> = themes.iter().map(|t| t.id.to_lowercase()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), themes.len(), "built-in theme ids must be unique");

        let mut names: Vec<_> = themes.iter().map(|t| t.name.clone()).collect();
        names.sort();
        names.dedup();
        assert_eq!(
            names.len(),
            themes.len(),
            "built-in theme names must be unique"
        );
    }

    #[test]
    fn builtin_themes_have_light_and_dark_variants() {
        let themes = builtin_themes();
        assert!(themes.iter().filter(|t| t.is_dark).count() >= 3);
        assert!(themes.iter().filter(|t| !t.is_dark).count() >= 4);
    }
}
