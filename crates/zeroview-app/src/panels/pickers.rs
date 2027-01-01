//! 选择器与快速打开浮层渲染：代码语言选择器、标题级别选择器、Quick Open 弹窗、字体选择器及模糊高亮辅助。

use crate::actions::{ShortcutHint, shortcut_label};
use crate::app_state::{FontPickTarget, ZeroViewApp};
use crate::design_tokens::{
    chrome, icon, modal_backdrop, modal_shadow, popover_shadow, radius, render_menu_shortcut,
    surface_hover, text_size,
};
use crate::editor_view::{CodeLangPickerRequest, HeadingLevelPickerRequest};
use crate::icons::{UiIcon, ui_icon};
use crate::theme_ext::RgbaExt;
use crate::ui_scale;
use gpui::{
    AnyElement, Context, Font, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, SharedString, StyledText, TextRun, anchored, deferred, div, prelude::*, px,
    uniform_list,
};
use std::rc::Rc;
use zeroview_core::fuzzy_match_subsequence;
use zeroview_export::POPULAR_CODE_LANGUAGES;

impl ZeroViewApp {
    /// 字体选择器一次最多列出的字族数：先用关键词缩小范围再浏览。
    const FONT_PICKER_LIMIT: usize = 80;

    /// 渲染代码块顶层可搜索语言下拉选择器（规避代码块卡片 `.overflow_hidden()` 裁切）。
    pub(super) fn render_code_lang_picker_popover(
        &self,
        req: CodeLangPickerRequest,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = &self.theme.colors;
        let query = self.overlays.code_lang_input.read(cx).text().to_string();
        let items = Rc::new(build_code_lang_picker_items(&query, &req.current_lang));
        let item_count = items.len();
        let selected_ix = self
            .overlays
            .code_lang_selected
            .min(item_count.saturating_sub(1));
        let position = req.position;
        let req_for_list = Rc::new(req);
        const ROW_H: f32 = chrome::MENU_ROW_H;
        let list_h = ((item_count as f32) * ROW_H).clamp(ROW_H, 280.0);

        let search_box = div()
            .h(px(28.0))
            .px_2()
            .mb(px(4.0))
            .rounded(px(radius::CONTROL))
            .bg(c.editor_bg.gpui())
            .border_1()
            .border_color(c.accent.gpui())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(ui_icon(UiIcon::Search, icon::SM, c.text_muted.gpui()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.overlays.code_lang_input.clone()),
            );

        let mut box_el = self
            .popup_menu_box("code-lang-picker", 248.0)
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(search_box);

        if item_count == 0 {
            box_el = box_el.child(
                div()
                    .w_full()
                    .h(px(ROW_H))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(c.text_muted.gpui())
                    .child("无匹配语言"),
            );
        } else {
            let items_for_list = Rc::clone(&items);
            box_el = box_el.child(
                div().w_full().h(px(list_h)).min_h_0().child(
                    uniform_list(
                        "code-lang-list",
                        item_count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                            let c = &this.theme.colors;
                            let accent = c.accent.gpui();
                            let accent_soft = c.accent_soft.gpui();
                            let hover_bg = surface_hover(&this.theme);
                            let border_subtle = c.border_subtle.gpui();
                            let text_primary = c.text_primary.gpui();
                            let text_muted = c.text_muted.gpui();
                            let mono_font = this.current_font_family(FontPickTarget::Code);

                            let mut rows: Vec<AnyElement> =
                                Vec::with_capacity(range.end.saturating_sub(range.start));
                            for ix in range {
                                let Some(item) = items_for_list.get(ix) else {
                                    continue;
                                };
                                let is_selected = ix == selected_ix;
                                let lang_id_click = item.lang_id.clone();
                                let req_click = req_for_list.as_ref().clone();
                                let label_color = if item.is_current || is_selected {
                                    accent
                                } else if item.is_clear {
                                    text_muted
                                } else {
                                    text_primary
                                };
                                let show_id =
                                    !item.is_clear && !item.is_custom && !item.lang_id.is_empty();

                                rows.push(
                                    div()
                                        .id(("code-lang-item", ix))
                                        .w_full()
                                        .h(px(ROW_H))
                                        .flex_shrink_0()
                                        .px_2()
                                        .rounded(px(radius::CONTROL))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .text_xs()
                                        .cursor_pointer()
                                        .when(item.is_clear, |d| {
                                            d.border_b_1().border_color(border_subtle)
                                        })
                                        .when(is_selected, |d| d.bg(accent_soft))
                                        .when(!is_selected, |d| d.hover(move |s| s.bg(hover_bg)))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.apply_code_lang_picker_choice(
                                                &req_click,
                                                &lang_id_click,
                                                Some(window),
                                                cx,
                                            );
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .when(item.is_current, |d| {
                                                    d.child(ui_icon(UiIcon::Check, icon::SM, accent))
                                                })
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_color(label_color)
                                                        .when(item.is_current || is_selected, |d| {
                                                            d.font_weight(FontWeight::MEDIUM)
                                                        })
                                                        .child(item.label.clone()),
                                                ),
                                        )
                                        .when(show_id, |d| {
                                            d.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .font_family(mono_font.clone())
                                                    .text_size(px(text_size::MICRO))
                                                    .text_color(text_muted)
                                                    .child(item.lang_id.clone()),
                                            )
                                        })
                                        .into_any_element(),
                                );
                            }
                            rows
                        }),
                    )
                    .w_full()
                    .h_full()
                    .track_scroll(self.overlays.code_lang_scroll.clone()),
                ),
            );
        }

        anchored()
            .position(position)
            .snap_to_window_with_margin(px(6.0))
            .child(box_el)
            .into_any_element()
    }

    /// 渲染标题左侧 `Hx` 触发的顶层纵向级别选择器（支持鼠标点选与 `1–6`/`0`/`↑`/`↓`/`Enter`/`Esc` 快选）。
    pub(super) fn render_heading_level_picker_popover(
        &self,
        req: HeadingLevelPickerRequest,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = &self.theme.colors;
        let accent = c.accent.gpui();
        let accent_soft = c.accent_soft.gpui();
        let hover_bg = surface_hover(&self.theme);
        let text_primary = c.text_primary.gpui();
        let text_muted = c.text_muted.gpui();
        let badge_idle_bg = c.code_inline_bg.gpui();
        let mono_font = self.current_font_family(FontPickTarget::Code);
        let item_count = HEADING_PICKER_ITEMS.len();
        let selected_ix = self
            .overlays
            .heading_picker_selected
            .min(item_count.saturating_sub(1));
        let position = req.position;
        let req_for_key = req.clone();

        let mut box_el = self
            .popup_menu_box("heading-level-picker", 224.0)
            .track_focus(&self.overlays.heading_picker_focus)
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                let m = &ev.keystroke.modifiers;
                let has_cmd_or_ctrl = m.platform || m.control;
                let has_alt_or_shift_or_fn = m.alt || m.shift || m.function;
                match resolve_heading_picker_key(
                    ev.keystroke.key.as_str(),
                    has_cmd_or_ctrl,
                    has_alt_or_shift_or_fn,
                    this.overlays.heading_picker_selected,
                    HEADING_PICKER_ITEMS.len(),
                ) {
                    HeadingPickerKeyAction::Move(next) => {
                        cx.stop_propagation();
                        this.overlays.heading_picker_selected = next;
                        cx.notify();
                    }
                    HeadingPickerKeyAction::Apply(level) => {
                        cx.stop_propagation();
                        this.apply_heading_level_picker_choice(
                            &req_for_key,
                            level,
                            Some(window),
                            cx,
                        );
                    }
                    HeadingPickerKeyAction::ConfirmSelected => {
                        cx.stop_propagation();
                        let ix = this
                            .overlays
                            .heading_picker_selected
                            .min(HEADING_PICKER_ITEMS.len().saturating_sub(1));
                        let level = HEADING_PICKER_ITEMS[ix].level;
                        this.apply_heading_level_picker_choice(
                            &req_for_key,
                            level,
                            Some(window),
                            cx,
                        );
                    }
                    HeadingPickerKeyAction::Ignored => {}
                }
            }));

        for (ix, item) in HEADING_PICKER_ITEMS.iter().enumerate() {
            // 在 H6 与「正文段落」之间放置视觉分割线
            if ix == 6 {
                box_el = box_el.child(self.menu_sep());
            }
            let is_current = item.level == req.current_level;
            let is_selected = ix == selected_ix;
            let req_click = req.clone();
            let target_level = item.level;

            box_el = box_el.child(
                div()
                    .id(("heading-picker-row", ix))
                    .w_full()
                    .h(px(chrome::MENU_ROW_H))
                    .flex_shrink_0()
                    .px_2()
                    .rounded(px(radius::CONTROL))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .when(is_selected, |d| d.bg(accent_soft))
                    .when(!is_selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.apply_heading_level_picker_choice(
                            &req_click,
                            target_level,
                            Some(window),
                            cx,
                        );
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(28.0))
                                    .h(px(20.0))
                                    .rounded(px(radius::KEYCAP))
                                    .bg(if is_current {
                                        accent_soft
                                    } else {
                                        badge_idle_bg
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(mono_font.clone())
                                    .text_size(px(text_size::MICRO))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if is_current { accent } else { text_muted })
                                    .child(item.badge),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .when(is_current, |d| {
                                        d.font_weight(FontWeight::MEDIUM).text_color(accent)
                                    })
                                    .when(!is_current, |d| d.text_color(text_primary))
                                    .child(item.label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .when(is_current, |d| {
                                d.child(ui_icon(UiIcon::Check, icon::SM, accent))
                            })
                            .child(render_menu_shortcut(
                                shortcut_label(item.shortcut),
                                &self.theme,
                                &mono_font,
                            )),
                    ),
            );
        }

        deferred(
            anchored()
                .position(position)
                .snap_to_window_with_margin(px(6.0))
                .child(box_el),
        )
        .into_any_element()
    }

    pub(super) fn render_quick_open_modal(&self, cx: &Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let mono_font = self.current_font_family(FontPickTarget::Code);
        let candidates_len = self.quick_open.candidates.len();
        let indexing_hint = self.quick_open.indexing && candidates_len == 0;
        let empty_hint = !self.quick_open.indexing && candidates_len == 0;
        let row_h = ui_scale::metric(chrome::PICKER_ROW_H);
        let list_h = ((candidates_len as f32) * f32::from(row_h)).min(320.0);

        div()
            .id("quick-open-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(modal_backdrop(&self.theme))
            .flex()
            .justify_center()
            .pt(px(72.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.close_modal(Some(w), cx);
                }),
            )
            .child(
                div()
                    .w(px(540.0))
                    .max_h(px(420.0))
                    .p_3()
                    .rounded(px(radius::MODAL))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .shadow(modal_shadow(&self.theme))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .h(px(36.0))
                            .px_3()
                            .rounded(px(radius::CARD))
                            .bg(c.editor_bg.gpui())
                            .border_1()
                            .border_color(c.accent.gpui())
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(ui_icon(UiIcon::Search, icon::MD, c.text_muted.gpui()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.quick_open.input.clone()),
                            )
                            .child(render_menu_shortcut("Esc", &self.theme, &mono_font)),
                    )
                    .when(indexing_hint, |d| {
                        d.child(
                            div()
                                .px_2()
                                .py_4()
                                .text_xs()
                                .text_color(c.text_muted.gpui())
                                .child("正在索引工作区文件…"),
                        )
                    })
                    .when(empty_hint, |d| {
                        d.child(
                            div()
                                .px_2()
                                .py_4()
                                .text_xs()
                                .text_color(c.text_muted.gpui())
                                .child("未找到匹配的文档"),
                        )
                    })
                    .when(candidates_len > 0, |d| {
                        d.child(
                            div().w_full().h(px(list_h)).min_h_0().child(
                                uniform_list(
                                    "qo-list-scroll",
                                    candidates_len,
                                    cx.processor(
                                        move |this, range: std::ops::Range<usize>, window, cx| {
                                            let c = &this.theme.colors;
                                            let base_font = window.text_style().font();
                                            let accent = c.accent.gpui();
                                            let accent_soft = c.accent_soft.gpui();
                                            let hover_bg = surface_hover(&this.theme);
                                            let text_primary = c.text_primary.gpui();
                                            let text_muted = c.text_muted.gpui();

                                            let mut items: Vec<AnyElement> = Vec::with_capacity(
                                                range.end.saturating_sub(range.start),
                                            );
                                            for ix in range {
                                                let Some(cand) = this.quick_open.candidates.get(ix)
                                                else {
                                                    continue;
                                                };
                                                let selected = ix == this.quick_open.selected;
                                                let cand_path = cand.path.clone();
                                                let name_el = build_highlighted_styled_text(
                                                    &cand.display_name,
                                                    &cand.name_highlights,
                                                    &base_font,
                                                    text_primary,
                                                    FontWeight::MEDIUM,
                                                    accent,
                                                );
                                                let has_dir = !cand.rel_dir.is_empty();
                                                let dir_el = has_dir.then(|| {
                                                    build_highlighted_styled_text(
                                                        &cand.rel_dir,
                                                        &cand.dir_highlights,
                                                        &base_font,
                                                        text_muted,
                                                        FontWeight::NORMAL,
                                                        accent,
                                                    )
                                                });

                                                items.push(
                                                    div()
                                                        .w_full()
                                                        .h(row_h)
                                                        .py(px(1.0))
                                                        .child(
                                                            div()
                                                                .id(("qo-item", ix))
                                                                .relative()
                                                                .w_full()
                                                                .h_full()
                                                                .px_3()
                                                                .rounded(px(radius::CONTROL))
                                                                .when(selected, |d| {
                                                                    d.bg(accent_soft).child(
                                                                        div()
                                                                            .absolute()
                                                                            .left_0()
                                                                            .top(px(5.0))
                                                                            .bottom(px(5.0))
                                                                            .w(px(2.0))
                                                                            .rounded_full()
                                                                            .bg(accent),
                                                                    )
                                                                })
                                                                .when(!selected, |d| {
                                                                    d.hover(move |s| s.bg(hover_bg))
                                                                })
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .justify_between()
                                                                .gap_3()
                                                                .text_xs()
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(
                                                                    move |this, _, window, cx| {
                                                                        this.close_modal(
                                                                            Some(window),
                                                                            cx,
                                                                        );
                                                                        this.open_path(
                                                                            cand_path.clone(),
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .child(
                                                                    div()
                                                                        .min_w_0()
                                                                        .when(has_dir, |d| {
                                                                            d.max_w(px(280.0))
                                                                        })
                                                                        .flex()
                                                                        .flex_row()
                                                                        .items_center()
                                                                        .gap_2()
                                                                        .child(ui_icon(
                                                                            UiIcon::FileText,
                                                                            icon::MD,
                                                                            if selected {
                                                                                accent
                                                                            } else {
                                                                                text_muted
                                                                            },
                                                                        ))
                                                                        .child(
                                                                            div()
                                                                                .flex_1()
                                                                                .min_w_0()
                                                                                .truncate()
                                                                                .child(name_el),
                                                                        ),
                                                                )
                                                                .when_some(dir_el, |d, el| {
                                                                    d.child(
                                                                        div()
                                                                            .flex_1()
                                                                            .min_w_0()
                                                                            .truncate()
                                                                            .text_right()
                                                                            .child(el),
                                                                    )
                                                                }),
                                                        )
                                                        .into_any_element(),
                                                );
                                            }
                                            items
                                        },
                                    ),
                                )
                                .w_full()
                                .h_full()
                                .track_scroll(self.quick_open.scroll.clone()),
                            ),
                        )
                    })
                    .when(self.quick_open.indexing && candidates_len > 0, |d| {
                        d.child(
                            div()
                                .px_2()
                                .text_xs()
                                .text_color(c.text_muted.gpui())
                                .child("正在后台继续索引工作区文件…"),
                        )
                    }),
            )
    }

    pub(super) fn render_font_picker(
        &self,
        target: FontPickTarget,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let theme_family = self.theme_font_family(target).to_string();
        let query = self
            .overlays
            .font_filter_input
            .read(cx)
            .text()
            .trim()
            .to_lowercase();
        let matches_query = |name: &str| query.is_empty() || name.to_lowercase().contains(&query);
        let matched = self
            .font_families
            .iter()
            .filter(|name| matches_query(name))
            .cloned()
            .collect::<Vec<String>>();
        let truncated = matched.len() > Self::FONT_PICKER_LIMIT;

        let mut rows: Vec<AnyElement> =
            Vec::with_capacity(matched.len().min(Self::FONT_PICKER_LIMIT) + 1);
        rows.push(
            self.font_choice_row(
                target,
                0,
                None,
                format!("跟随主题 · {theme_family}"),
                Some(theme_family.clone()),
                cx,
            )
            .into_any_element(),
        );
        for (ix, name) in matched
            .into_iter()
            .take(Self::FONT_PICKER_LIMIT)
            .enumerate()
        {
            rows.push(
                self.font_choice_row(
                    target,
                    ix + 1,
                    Some(name.clone()),
                    name.clone(),
                    Some(name),
                    cx,
                )
                .into_any_element(),
            );
        }

        div()
            .id(("font-picker-popover", target as usize))
            .w(px(268.0))
            .p(px(8.0))
            .rounded(px(radius::POPOVER))
            .bg(c.popup_bg.gpui())
            .border_1()
            .border_color(c.border.gpui())
            .shadow(popover_shadow(&self.theme))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(28.0))
                    .px_2()
                    .rounded(px(radius::CONTROL))
                    .bg(c.editor_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(ui_icon(UiIcon::Search, icon::SM, c.text_muted.gpui()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.overlays.font_filter_input.clone()),
                    ),
            )
            .child(
                div()
                    .id(("font-picker-list", target as usize))
                    .max_h(px(204.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(rows),
            )
            .when(truncated, |d| {
                d.child(
                    div()
                        .px_1()
                        .text_xs()
                        .text_color(c.text_muted.gpui())
                        .child(format!(
                            "仅显示前 {} 项，可输入关键字筛选",
                            Self::FONT_PICKER_LIMIT
                        )),
                )
            })
    }

    /// 字体候选行：整行用候选字族本身渲染，方便直接比较字形。
    fn font_choice_row(
        &self,
        target: FontPickTarget,
        ix: usize,
        value: Option<String>,
        label: String,
        preview: Option<String>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let is_current = self.font_override(target) == value.as_deref();
        let click_value = value;
        div()
            .id(("font-choice", ix))
            .h(px(chrome::MENU_ROW_H))
            .px_2()
            .rounded(px(radius::CONTROL))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .when_some(preview, |d, family| d.font_family(family))
            .when(is_current, |d| {
                d.bg(c.accent_soft.gpui())
                    .text_color(c.accent.gpui())
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(!is_current, |d| {
                d.text_color(c.text_primary.gpui())
                    .hover(move |s| s.bg(hover_bg))
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_font_override(target, click_value.clone(), cx);
                cx.notify();
            }))
            .child(div().truncate().child(label))
            .when(is_current, |d| {
                d.child(ui_icon(UiIcon::Check, icon::SM, c.accent.gpui()))
            })
    }
}

/// 代码块语言下拉选择器的单条候选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeLangPickerItem {
    pub lang_id: String,
    pub label: String,
    pub is_clear: bool,
    pub is_custom: bool,
    pub is_current: bool,
}

/// 根据用户输入查询串与代码块当前语言，构建可搜索语言下拉选择器候选项列表。
///
/// 规则：
/// - 空查询时，若当前代码块已有语言则置顶「清除语言（纯文本）」，随后按预设顺序展示全部常用语言；
/// - 非空查询时，使用 `fuzzy_match_subsequence` 同时对 `lang_id` 与展示名 `label` 打分取最高分，
///   对精确/前缀命中给予加权后按分数降序（同分保留原序）排列；
/// - 若首 token 非空、不含非法反引号 `` ` `` 且不以 `~` 开头，并与所有已命中项的 `lang_id`
///   均不大小写相等，则在末尾追加「使用自定义语言」条目。
pub fn build_code_lang_picker_items(query: &str, current_lang: &str) -> Vec<CodeLangPickerItem> {
    let cur = current_lang.trim();
    let trimmed = query.trim();

    if trimmed.is_empty() {
        let mut items =
            Vec::with_capacity(POPULAR_CODE_LANGUAGES.len() + usize::from(!cur.is_empty()));
        if !cur.is_empty() {
            items.push(CodeLangPickerItem {
                lang_id: String::new(),
                label: "清除语言（纯文本）".to_string(),
                is_clear: true,
                is_custom: false,
                is_current: false,
            });
        }
        for &(lang_id, label) in POPULAR_CODE_LANGUAGES {
            items.push(CodeLangPickerItem {
                lang_id: lang_id.to_string(),
                label: label.to_string(),
                is_clear: false,
                is_custom: false,
                is_current: !cur.is_empty() && lang_id.eq_ignore_ascii_case(cur),
            });
        }
        return items;
    }

    let trimmed_lower = trimmed.to_lowercase();
    let mut scored: Vec<(i32, usize, CodeLangPickerItem)> = Vec::new();
    for (orig_ix, &(lang_id, label)) in POPULAR_CODE_LANGUAGES.iter().enumerate() {
        let id_score = fuzzy_match_subsequence(trimmed, lang_id).map(|m| m.score);
        let label_score = fuzzy_match_subsequence(trimmed, label).map(|m| m.score);
        let Some(base_score) = (match (id_score, label_score) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }) else {
            continue;
        };

        // 精确命中与前缀命中适度加权，保证键入 "rust"/"ts"/"py" 时最相关语言稳居最前。
        let bonus = if lang_id.eq_ignore_ascii_case(trimmed) {
            10_000
        } else if label.eq_ignore_ascii_case(trimmed) {
            8_000
        } else if lang_id.to_lowercase().starts_with(&trimmed_lower) {
            2_000
        } else if label.to_lowercase().starts_with(&trimmed_lower) {
            1_000
        } else {
            0
        };

        scored.push((
            base_score + bonus,
            orig_ix,
            CodeLangPickerItem {
                lang_id: lang_id.to_string(),
                label: label.to_string(),
                is_clear: false,
                is_custom: false,
                is_current: !cur.is_empty() && lang_id.eq_ignore_ascii_case(cur),
            },
        ));
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut items: Vec<CodeLangPickerItem> = scored.into_iter().map(|(_, _, item)| item).collect();

    let custom_token = trimmed.split_whitespace().next().unwrap_or("");
    if !custom_token.is_empty()
        && !custom_token.contains('`')
        && !custom_token.starts_with('~')
        && !items
            .iter()
            .any(|item| item.lang_id.eq_ignore_ascii_case(custom_token))
        && !POPULAR_CODE_LANGUAGES
            .iter()
            .any(|&(lang_id, _)| lang_id.eq_ignore_ascii_case(custom_token))
    {
        items.push(CodeLangPickerItem {
            lang_id: custom_token.to_string(),
            label: format!("使用自定义语言：`{custom_token}`"),
            is_clear: false,
            is_custom: true,
            is_current: !cur.is_empty() && custom_token.eq_ignore_ascii_case(cur),
        });
    }

    items
}

/// 标题 `Hx` 级别选择器的单个选项元数据。
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeadingPickerItem {
    /// 目标级别：`1..=6` 对应 `H1`–`H6`，`0` 对应普通正文段落。
    pub level: u8,
    /// 左侧紧凑徽标文字（`H1`..`H6` 或 `¶`）。
    pub badge: &'static str,
    /// 选项中文名称。
    pub label: &'static str,
    /// 右侧平台自适应快捷键提示。
    pub shortcut: ShortcutHint,
}

/// 标题级别选择器的固定有序选项列表（`H1`–`H6` + `正文段落`）。
pub(crate) const HEADING_PICKER_ITEMS: [HeadingPickerItem; 7] = [
    HeadingPickerItem {
        level: 1,
        badge: "H1",
        label: "一级标题",
        shortcut: ShortcutHint::Heading1,
    },
    HeadingPickerItem {
        level: 2,
        badge: "H2",
        label: "二级标题",
        shortcut: ShortcutHint::Heading2,
    },
    HeadingPickerItem {
        level: 3,
        badge: "H3",
        label: "三级标题",
        shortcut: ShortcutHint::Heading3,
    },
    HeadingPickerItem {
        level: 4,
        badge: "H4",
        label: "四级标题",
        shortcut: ShortcutHint::Heading4,
    },
    HeadingPickerItem {
        level: 5,
        badge: "H5",
        label: "五级标题",
        shortcut: ShortcutHint::Heading5,
    },
    HeadingPickerItem {
        level: 6,
        badge: "H6",
        label: "六级标题",
        shortcut: ShortcutHint::Heading6,
    },
    HeadingPickerItem {
        level: 0,
        badge: "¶",
        label: "正文段落",
        shortcut: ShortcutHint::Paragraph,
    },
];

/// 标题级别选择器键盘输入解析结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeadingPickerKeyAction {
    /// 移动键盘高亮至指定项索引。
    Move(usize),
    /// 直接应用指定级别（`0` = 正文，`1..=6` = `H1`–`H6`）。
    Apply(u8),
    /// 确认应用当前键盘高亮项。
    ConfirmSelected,
    /// 忽略该按键（不吞掉事件，允许如 `Escape` 冒泡）。
    Ignored,
}

/// 将标题级别选择器收到的按键映射为确定动作（纯函数，便于无头测试）。
pub(super) fn resolve_heading_picker_key(
    key: &str,
    has_cmd_or_ctrl: bool,
    has_alt_or_shift_or_fn: bool,
    selected: usize,
    item_count: usize,
) -> HeadingPickerKeyAction {
    if has_alt_or_shift_or_fn {
        return HeadingPickerKeyAction::Ignored;
    }
    match key {
        "1" => return HeadingPickerKeyAction::Apply(1),
        "2" => return HeadingPickerKeyAction::Apply(2),
        "3" => return HeadingPickerKeyAction::Apply(3),
        "4" => return HeadingPickerKeyAction::Apply(4),
        "5" => return HeadingPickerKeyAction::Apply(5),
        "6" => return HeadingPickerKeyAction::Apply(6),
        "0" => return HeadingPickerKeyAction::Apply(0),
        _ => {}
    }
    if has_cmd_or_ctrl {
        return HeadingPickerKeyAction::Ignored;
    }
    match key {
        "up" => crate::app_state::step_cyclic_selection(selected, item_count, false)
            .map(|(next, _)| HeadingPickerKeyAction::Move(next))
            .unwrap_or(HeadingPickerKeyAction::Ignored),
        "down" => crate::app_state::step_cyclic_selection(selected, item_count, true)
            .map(|(next, _)| HeadingPickerKeyAction::Move(next))
            .unwrap_or(HeadingPickerKeyAction::Ignored),
        "enter" | "space" => HeadingPickerKeyAction::ConfirmSelected,
        _ => HeadingPickerKeyAction::Ignored,
    }
}

/// 按匹配字符下标集合将文本切分为 `(子串, 是否高亮)` 连续片段（安全支持 ASCII 与多字节 UTF-8 字符）。
pub(super) fn split_text_highlight_segments(
    text: &str,
    matched_char_indices: &[usize],
) -> Vec<(String, bool)> {
    if text.is_empty() {
        return Vec::new();
    }
    if matched_char_indices.is_empty() {
        return vec![(text.to_string(), false)];
    }
    let sorted_buf: Vec<usize>;
    let sorted: &[usize] = if matched_char_indices.windows(2).all(|w| w[0] < w[1]) {
        matched_char_indices
    } else {
        let mut buf = matched_char_indices.to_vec();
        buf.sort_unstable();
        buf.dedup();
        sorted_buf = buf;
        &sorted_buf
    };

    let mut segments = Vec::new();
    let mut cur_hl = false;
    let mut seg_start_byte = 0usize;
    let mut m_pos = 0usize;

    for (char_ix, (byte_ix, _)) in text.char_indices().enumerate() {
        while m_pos < sorted.len() && sorted[m_pos] < char_ix {
            m_pos += 1;
        }
        let is_hl = m_pos < sorted.len() && sorted[m_pos] == char_ix;
        if byte_ix == 0 {
            cur_hl = is_hl;
        } else if is_hl != cur_hl {
            segments.push((text[seg_start_byte..byte_ix].to_string(), cur_hl));
            seg_start_byte = byte_ix;
            cur_hl = is_hl;
        }
    }
    if seg_start_byte < text.len() {
        segments.push((text[seg_start_byte..].to_string(), cur_hl));
    }
    segments
}

/// 基于 `split_text_highlight_segments` 生成单行高亮 `StyledText`，保证连贯字距与单行省略号截断。
pub(crate) fn build_highlighted_styled_text(
    text: &str,
    matched_char_indices: &[usize],
    base_font: &Font,
    base_color: Hsla,
    base_weight: FontWeight,
    highlight_color: Hsla,
) -> StyledText {
    let mut normal_font = base_font.clone();
    normal_font.weight = base_weight;
    let mut hl_font = base_font.clone();
    hl_font.weight = FontWeight::SEMIBOLD;

    let segments = split_text_highlight_segments(text, matched_char_indices);
    let runs: Vec<TextRun> = segments
        .into_iter()
        .filter(|(s, _)| !s.is_empty())
        .map(|(seg, hl)| TextRun {
            len: seg.len(),
            font: if hl {
                hl_font.clone()
            } else {
                normal_font.clone()
            },
            color: if hl { highlight_color } else { base_color },
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect();
    let shared: SharedString = text.to_string().into();
    if runs.is_empty() {
        StyledText::new(shared)
    } else {
        StyledText::new(shared).with_runs(runs)
    }
}
