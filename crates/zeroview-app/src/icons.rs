use gpui::{Bounds, Hsla, IntoElement, PathBuilder, Pixels, canvas, div, point, prelude::*, px};

/// Renders a crisp vector sidebar toggle icon:
/// - `open == true`: left sidebar region is subtly filled with an inward collapse chevron (`‹`).
/// - `open == false`: left sidebar region is outlined with an outward expand chevron (`›`).
pub fn sidebar_toggle_icon(open: bool, fg: Hsla) -> impl IntoElement {
    panel_sidebar_glyph(open, fg)
}

/// Renders the sidebar header's collapse icon (matching the bottom-left toggle icon family).
pub fn sidebar_collapse_icon(fg: Hsla) -> impl IntoElement {
    panel_sidebar_glyph(true, fg)
}

fn panel_sidebar_glyph(pointing_left: bool, fg: Hsla) -> impl IntoElement {
    let strip_fill = if pointing_left {
        Hsla {
            a: (fg.a * 0.85).min(1.0),
            ..fg
        }
    } else {
        Hsla {
            a: (fg.a * 0.14).min(1.0),
            ..fg
        }
    };
    let divider_col = Hsla {
        a: (fg.a * 0.72).min(1.0),
        ..fg
    };

    div()
        .w(px(16.0))
        .h(px(14.0))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(px(14.0))
                .h(px(11.0))
                .rounded(px(2.5))
                .border_1()
                .border_color(fg)
                .p(px(1.5))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(1.5))
                .child(
                    div()
                        .w(px(3.5))
                        .h_full()
                        .rounded(px(1.0))
                        .bg(strip_fill),
                )
                .child(div().w(px(1.0)).h_full().bg(divider_col))
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(chevron_glyph(pointing_left, fg)),
                ),
        )
}

fn chevron_glyph(pointing_left: bool, fg: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let cx = bounds.origin.x + bounds.size.width * 0.5;
            let cy = bounds.origin.y + bounds.size.height * 0.5;
            let dx = px(1.5);
            let dy = px(2.1);

            let mut pb = PathBuilder::stroke(px(1.25));
            if pointing_left {
                pb.move_to(point(cx + dx, cy - dy));
                pb.line_to(point(cx - dx, cy));
                pb.line_to(point(cx + dx, cy + dy));
            } else {
                pb.move_to(point(cx - dx, cy - dy));
                pb.line_to(point(cx + dx, cy));
                pb.line_to(point(cx - dx, cy + dy));
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, fg);
            }
        },
    )
    .w(px(5.0))
    .h(px(7.0))
}
