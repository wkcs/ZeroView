use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::fmt;
use std::fs;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ThemeError {
    #[error("failed to read theme file: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse theme TOML: {0}")]
    Parse(#[from] toml::de::Error),
}

/// RGBA color encoded as `0xRRGGBBAA` in memory and `#RRGGBB` / `#RRGGBBAA` in TOML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbaColor(pub u32);

impl RgbaColor {
    pub const fn hex(rgb: u32) -> Self {
        Self((rgb << 8) | 0xFF)
    }

    pub const fn rgba(rgba: u32) -> Self {
        Self(rgba)
    }

    pub fn from_hex_str(s: &str) -> Result<Self, String> {
        let trimmed = s.trim().trim_start_matches('#');
        match trimmed.len() {
            6 => {
                let rgb = u32::from_str_radix(trimmed, 16)
                    .map_err(|e| format!("invalid hex color '{s}': {e}"))?;
                Ok(Self::hex(rgb))
            }
            8 => {
                let rgba = u32::from_str_radix(trimmed, 16)
                    .map_err(|e| format!("invalid hex color '{s}': {e}"))?;
                Ok(Self::rgba(rgba))
            }
            _ => Err(format!(
                "invalid hex color '{s}': expected #RRGGBB or #RRGGBBAA"
            )),
        }
    }

    pub fn r(self) -> u8 {
        ((self.0 >> 24) & 0xFF) as u8
    }

    pub fn g(self) -> u8 {
        ((self.0 >> 16) & 0xFF) as u8
    }

    pub fn b(self) -> u8 {
        ((self.0 >> 8) & 0xFF) as u8
    }

    pub fn a(self) -> u8 {
        (self.0 & 0xFF) as u8
    }

    pub fn with_alpha(self, alpha: u8) -> Self {
        Self((self.0 & 0xFFFF_FF00) | (alpha as u32))
    }

    pub fn to_u32_rgba(self) -> u32 {
        self.0
    }

    pub fn to_hex_string(self) -> String {
        if self.a() == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r(), self.g(), self.b())
        } else {
            format!(
                "#{:02X}{:02X}{:02X}{:02X}",
                self.r(),
                self.g(),
                self.b(),
                self.a()
            )
        }
    }

    pub fn to_css_color(self) -> String {
        if self.a() == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r(), self.g(), self.b())
        } else {
            format!(
                "rgba({}, {}, {}, {:.3})",
                self.r(),
                self.g(),
                self.b(),
                self.a() as f32 / 255.0
            )
        }
    }
}

impl Serialize for RgbaColor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex_string())
    }
}

impl<'de> Deserialize<'de> for RgbaColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct HexVisitor;
        impl<'de> de::Visitor<'de> for HexVisitor {
            type Value = RgbaColor;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a hex color string like #RRGGBB or #RRGGBBAA")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                RgbaColor::from_hex_str(v).map_err(de::Error::custom)
            }
        }
        deserializer.deserialize_str(HexVisitor)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeColors {
    pub window_bg: RgbaColor,
    pub editor_bg: RgbaColor,
    pub sidebar_bg: RgbaColor,
    pub titlebar_bg: RgbaColor,
    pub statusbar_bg: RgbaColor,
    pub popup_bg: RgbaColor,
    pub text_primary: RgbaColor,
    pub text_secondary: RgbaColor,
    pub text_muted: RgbaColor,
    pub accent: RgbaColor,
    pub accent_soft: RgbaColor,
    pub link: RgbaColor,
    pub border: RgbaColor,
    pub border_subtle: RgbaColor,
    pub code_bg: RgbaColor,
    pub code_inline_bg: RgbaColor,
    pub quote_border: RgbaColor,
    pub quote_text: RgbaColor,
    pub selection_bg: RgbaColor,
    pub active_line_bg: RgbaColor,
    pub table_header_bg: RgbaColor,
    pub table_stripe_bg: RgbaColor,
    pub syntax_marker: RgbaColor,
    pub highlight_bg: RgbaColor,
    pub danger: RgbaColor,
    pub success: RgbaColor,
    pub syntax_theme: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub is_dark: bool,
    pub sans_font: String,
    pub mono_font: String,
    pub base_font_size: f32,
    pub line_height: f32,
    pub max_content_width: f32,
    pub colors: ThemeColors,
}

impl Theme {
    pub fn from_toml_str(input: &str) -> Result<Self, ThemeError> {
        Ok(toml::from_str(input)?)
    }

    pub fn from_file(path: &Path) -> Result<Self, ThemeError> {
        let raw = fs::read_to_string(path)?;
        Self::from_toml_str(&raw)
    }

    pub fn to_toml_string(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }
}
