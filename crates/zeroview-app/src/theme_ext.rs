use gpui::{Hsla, rgba};
use zeroview_theme::RgbaColor;

pub trait RgbaExt {
    fn gpui(self) -> Hsla;
    #[allow(dead_code)]
    fn gpui_alpha(self, alpha: u8) -> Hsla;
}

impl RgbaExt for RgbaColor {
    fn gpui(self) -> Hsla {
        rgba(self.to_u32_rgba()).into()
    }

    fn gpui_alpha(self, alpha: u8) -> Hsla {
        rgba(self.with_alpha(alpha).to_u32_rgba()).into()
    }
}
