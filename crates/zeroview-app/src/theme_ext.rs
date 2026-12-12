use gpui::{Hsla, Styled, rgba};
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

/// 限制滚轮事件仅沿事件自身滚动轴生效（不把纵向滚轮自动折算为横向滚动，也不把横向 / `Shift+滚轮` 折算为纵向滚动），
/// 防止宽表、长公式等嵌套横向滚动容器与外层编辑器纵向视口被同一次滚轮事件同时滚动。
pub trait ScrollAxisExt: Styled {
    fn restrict_scroll_to_axis(mut self) -> Self {
        self.style().restrict_scroll_to_axis = Some(true);
        self
    }
}

impl<T: Styled> ScrollAxisExt for T {}

#[cfg(test)]
mod tests {
    use super::ScrollAxisExt;
    use gpui::{
        InteractiveElement, Overflow, Refineable, StatefulInteractiveElement, Style, Styled, div,
    };

    #[test]
    fn restrict_scroll_to_axis_marks_horizontal_and_vertical_containers() {
        let mut horiz = div()
            .id("test-table-scroll")
            .overflow_x_scroll()
            .restrict_scroll_to_axis();
        assert_eq!(horiz.style().overflow.x, Some(Overflow::Scroll));
        assert_eq!(horiz.style().overflow.y, None);
        assert_eq!(horiz.style().restrict_scroll_to_axis, Some(true));

        let mut horiz_style = Style::default();
        horiz_style.refine(horiz.style());
        assert_eq!(horiz_style.overflow.x, Overflow::Scroll);
        assert_eq!(horiz_style.overflow.y, Overflow::Visible);
        assert!(horiz_style.restrict_scroll_to_axis);

        let mut vert = div()
            .id("test-editor-scroll")
            .overflow_y_scroll()
            .overflow_x_hidden()
            .restrict_scroll_to_axis();
        assert_eq!(vert.style().overflow.x, Some(Overflow::Hidden));
        assert_eq!(vert.style().overflow.y, Some(Overflow::Scroll));
        assert_eq!(vert.style().restrict_scroll_to_axis, Some(true));

        let mut vert_style = Style::default();
        vert_style.refine(vert.style());
        assert_eq!(vert_style.overflow.x, Overflow::Hidden);
        assert_eq!(vert_style.overflow.y, Overflow::Scroll);
        assert!(vert_style.restrict_scroll_to_axis);
    }
}
