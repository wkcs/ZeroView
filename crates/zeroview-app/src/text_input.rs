use crate::theme_ext::RgbaExt;
use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, Context, CursorStyle, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, Hsla,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, ShapedLine, SharedString, Style, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, WrappedLine, actions, div, fill, point, prelude::*, px, relative, rgba,
    size,
};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;
use zeroview_theme::Theme;

actions!(
    zv_input,
    [
        InputBackspace,
        InputDelete,
        InputLeft,
        InputRight,
        InputSelectLeft,
        InputSelectRight,
        InputSelectAll,
        InputHome,
        InputEnd,
        InputPaste,
        InputCopy,
        InputCut,
        InputSubmit,
    ]
);

pub fn bind_simple_input_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let mod_key = "cmd";
    #[cfg(not(target_os = "macos"))]
    let mod_key = "ctrl";

    cx.bind_keys([
        KeyBinding::new("backspace", InputBackspace, Some("SimpleInput")),
        KeyBinding::new("delete", InputDelete, Some("SimpleInput")),
        KeyBinding::new("left", InputLeft, Some("SimpleInput")),
        KeyBinding::new("right", InputRight, Some("SimpleInput")),
        KeyBinding::new("shift-left", InputSelectLeft, Some("SimpleInput")),
        KeyBinding::new("shift-right", InputSelectRight, Some("SimpleInput")),
        KeyBinding::new(&format!("{mod_key}-a"), InputSelectAll, Some("SimpleInput")),
        KeyBinding::new(&format!("{mod_key}-v"), InputPaste, Some("SimpleInput")),
        KeyBinding::new(&format!("{mod_key}-c"), InputCopy, Some("SimpleInput")),
        KeyBinding::new(&format!("{mod_key}-x"), InputCut, Some("SimpleInput")),
        KeyBinding::new("home", InputHome, Some("SimpleInput")),
        KeyBinding::new("end", InputEnd, Some("SimpleInput")),
        KeyBinding::new("enter", InputSubmit, Some("SimpleInput")),
    ]);
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub enum SimpleInputEvent {
    Changed(String),
    Submitted(String),
}

impl gpui::EventEmitter<SimpleInputEvent> for SimpleTextInput {}

pub struct SimpleTextInput {
    pub focus_handle: FocusHandle,
    pub content: SharedString,
    pub placeholder: SharedString,
    pub selected_range: Range<usize>,
    pub selection_reversed: bool,
    pub marked_range: Option<Range<usize>>,
    pub multiline_wrap: bool,
    last_layout: Option<ShapedLine>,
    last_wrapped: SmallVec<[WrappedLine; 1]>,
    last_line_height: Pixels,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    accent_color: Hsla,
    text_color: Hsla,
    muted_color: Hsla,
}

impl SimpleTextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: "".into(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            multiline_wrap: false,
            last_layout: None,
            last_wrapped: SmallVec::new(),
            last_line_height: px(20.0),
            last_bounds: None,
            is_selecting: false,
            accent_color: rgba(0x0969DAFF).into(),
            text_color: rgba(0x24292FFF).into(),
            muted_color: rgba(0x6E7781FF).into(),
        }
    }

    pub fn set_multiline_wrap(&mut self, wrap: bool) {
        self.multiline_wrap = wrap;
    }

    pub fn apply_theme(&mut self, theme: &Theme) {
        self.accent_color = theme.colors.accent.gpui();
        self.text_color = theme.colors.text_primary.gpui();
        self.muted_color = theme.colors.text_muted.gpui();
    }

    pub fn text(&self) -> &str {
        self.content.as_ref()
    }

    #[allow(dead_code)]
    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let s: SharedString = text.into();
        let len = s.len();
        self.content = s;
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    /// Sets input text and pre-selects `0..select_end` (defaults to full text) so
    /// inline file create/rename immediately replaces the default stem on typing.
    pub fn set_text_selected(
        &mut self,
        text: impl Into<SharedString>,
        select_end: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let s: SharedString = text.into();
        let mut end = select_end.unwrap_or(s.len()).min(s.len());
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        self.content = s;
        self.selected_range = 0..end;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify();
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let Some(bounds) = self.last_bounds.as_ref() else {
            return 0;
        };
        if self.multiline_wrap {
            if let Some(wl) = self.last_wrapped.first() {
                let local = position - bounds.origin;
                return match wl.closest_index_for_position(local, self.last_line_height) {
                    Ok(i) | Err(i) => i.min(self.content.len()),
                };
            }
        }
        if let Some(line) = self.last_layout.as_ref() {
            line.closest_index_for_x(position.x - bounds.left())
        } else {
            0
        }
    }

    fn left(&mut self, _: &InputLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx);
        }
    }

    fn right(&mut self, _: &InputRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx);
        }
    }

    fn select_left(&mut self, _: &InputSelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &InputSelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn select_all(&mut self, _: &InputSelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx);
    }

    fn home(&mut self, _: &InputHome, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn end(&mut self, _: &InputEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx);
    }

    fn backspace(&mut self, _: &InputBackspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &InputDelete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn paste(&mut self, _: &InputPaste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, &text.replace(['\r', '\n'], " "), window, cx);
        }
    }

    fn copy(&mut self, _: &InputCopy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &InputCut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn submit(&mut self, _: &InputSubmit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SimpleInputEvent::Submitted(self.content.to_string()));
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.is_selecting = true;
        let idx = self.index_for_mouse_position(event.position);
        if event.modifiers.shift {
            self.select_to(idx, cx);
        } else {
            self.move_to(idx, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        }
    }
}

impl EntityInputHandler for SimpleTextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let updated = format!(
            "{}{}{}",
            &self.content[..range.start],
            new_text,
            &self.content[range.end..]
        );
        self.content = updated.clone().into();
        let caret = range.start + new_text.len();
        self.selected_range = caret..caret;
        self.marked_range.take();
        cx.emit(SimpleInputEvent::Changed(updated));
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let updated = format!(
            "{}{}{}",
            &self.content[..range.start],
            new_text,
            &self.content[range.end..]
        );
        self.content = updated.clone().into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        self.selected_range = new_selected_range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .map(|nr| nr.start + range.start..nr.end + range.start)
            .unwrap_or(range.start + new_text.len()..range.start + new_text.len());
        cx.emit(SimpleInputEvent::Changed(updated));
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        if self.multiline_wrap {
            let wl = self.last_wrapped.first()?;
            let lh = self.last_line_height;
            let p1 = wl.position_for_index(range.start, lh).unwrap_or_default();
            let p2 = wl.position_for_index(range.end, lh).unwrap_or(p1);
            return Some(Bounds::from_corners(
                bounds.origin + p1,
                bounds.origin + point(p2.x + px(2.0), p2.y + lh),
            ));
        }
        let last_layout = self.last_layout.as_ref()?;
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(range.start),
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(range.end),
                bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        pt: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let line_pt = self.last_bounds?.localize(&pt)?;
        if self.multiline_wrap {
            let wl = self.last_wrapped.first()?;
            let utf8_idx = match wl.closest_index_for_position(line_pt, self.last_line_height) {
                Ok(i) | Err(i) => i.min(self.content.len()),
            };
            return Some(self.offset_to_utf16(utf8_idx));
        }
        let last_layout = self.last_layout.as_ref()?;
        let utf8_idx = last_layout.index_for_x(pt.x - line_pt.x)?;
        Some(self.offset_to_utf16(utf8_idx))
    }
}

struct SimpleInputElement {
    input: Entity<SimpleTextInput>,
}

#[derive(Default)]
struct SimpleInputShared {
    wrapped: SmallVec<[WrappedLine; 1]>,
    wrap_width: Option<Pixels>,
}

struct SimpleInputLayoutState {
    multiline: bool,
    is_empty: bool,
    display_text: SharedString,
    runs: Vec<TextRun>,
    font_size: Pixels,
    line_height: Pixels,
    shared: Rc<RefCell<SimpleInputShared>>,
}

struct SimpleInputPrepaint {
    line: Option<ShapedLine>,
    wrapped: SmallVec<[WrappedLine; 1]>,
    line_height: Pixels,
    cursor: Option<PaintQuad>,
    selection_quads: Vec<PaintQuad>,
}

impl IntoElement for SimpleInputElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for SimpleInputElement {
    type RequestLayoutState = SimpleInputLayoutState;
    type PrepaintState = SimpleInputPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let multiline = input.multiline_wrap;
        let content = input.content.clone();
        let is_empty = content.is_empty();
        let (display_text, text_color) = if is_empty {
            (input.placeholder.clone(), input.muted_color)
        } else {
            (content, input.text_color)
        };
        let marked_range = input.marked_range.clone();
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let run = TextRun {
            len: display_text.len(),
            font: text_style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs: Vec<TextRun> = if !is_empty {
            if let Some(marked) = marked_range.as_ref() {
                vec![
                    TextRun {
                        len: marked.start,
                        ..run.clone()
                    },
                    TextRun {
                        len: marked.end - marked.start,
                        underline: Some(UnderlineStyle {
                            color: Some(run.color),
                            thickness: px(1.),
                            wavy: false,
                        }),
                        ..run.clone()
                    },
                    TextRun {
                        len: display_text.len().saturating_sub(marked.end),
                        ..run
                    },
                ]
                .into_iter()
                .filter(|r| r.len > 0)
                .collect()
            } else {
                vec![run]
            }
        } else {
            vec![run]
        };

        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.min_size.width = relative(0.).into();

        let shared = Rc::new(RefCell::new(SimpleInputShared::default()));
        let layout_id = if multiline {
            let shared_clone = shared.clone();
            let dt = display_text.clone();
            let runs_clone = runs.clone();
            window.request_measured_layout(style, move |known_dims, available, window, _| {
                if known_dims.width.is_some_and(|w| w <= px(2.0))
                    || (known_dims.width.is_none()
                        && (available.width == AvailableSpace::MinContent
                            || matches!(available.width, AvailableSpace::Definite(w) if w <= px(2.0))))
                {
                    return size(px(1.0), line_height);
                }
                let wrap_width = known_dims
                    .width
                    .or(match available.width {
                        AvailableSpace::Definite(w) => Some(w),
                        _ => None,
                    })
                    .map(|w| w.max(px(1.0)));

                if dt.is_empty() {
                    return size(wrap_width.unwrap_or(px(1.0)), line_height);
                }

                let wrapped = window
                    .text_system()
                    .shape_text(dt.clone(), font_size, &runs_clone, wrap_width, None)
                    .unwrap_or_default();
                let mut total_h = px(0.0);
                let mut max_w = px(0.0);
                for wl in &wrapped {
                    let lsz = wl.size(line_height);
                    total_h += lsz.height;
                    max_w = max_w.max(lsz.width);
                }
                let final_h = total_h.max(line_height);
                {
                    let mut guard = shared_clone.borrow_mut();
                    guard.wrapped = wrapped;
                    guard.wrap_width = wrap_width;
                }
                size(wrap_width.unwrap_or_else(|| max_w.max(px(1.0))), final_h)
            })
        } else {
            style.size.height = line_height.into();
            window.request_layout(style, [], cx)
        };

        (
            layout_id,
            SimpleInputLayoutState {
                multiline,
                is_empty,
                display_text,
                runs,
                font_size,
                line_height,
                shared,
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let accent_color = input.accent_color;
        let line_height = layout.line_height;

        if layout.multiline {
            let target_w = bounds.size.width.max(px(1.0));
            let (mut wrapped, cached_w) = {
                let mut guard = layout.shared.borrow_mut();
                (std::mem::take(&mut guard.wrapped), guard.wrap_width)
            };
            let width_matches =
                cached_w.is_some_and(|w| (f32::from(w) - f32::from(target_w)).abs() <= 0.5);
            if !layout.display_text.is_empty() && (wrapped.is_empty() || !width_matches) {
                wrapped = window
                    .text_system()
                    .shape_text(
                        layout.display_text.clone(),
                        layout.font_size,
                        &layout.runs,
                        Some(target_w),
                        None,
                    )
                    .unwrap_or_default();
            }

            let mut selection_quads = Vec::new();
            let mut cursor_quad = None;

            if selected_range.is_empty() || layout.is_empty {
                let pos = if !layout.is_empty {
                    wrapped
                        .first()
                        .and_then(|wl| wl.position_for_index(cursor, line_height))
                        .unwrap_or_default()
                } else {
                    Point::default()
                };
                cursor_quad = Some(fill(
                    Bounds::new(
                        point(bounds.left() + pos.x, bounds.top() + pos.y + px(1.5)),
                        size(px(1.5), (line_height - px(3.0)).max(px(12.0))),
                    ),
                    accent_color,
                ));
            } else if let Some(wl) = wrapped.first() {
                let p1 = wl
                    .position_for_index(selected_range.start, line_height)
                    .unwrap_or_default();
                let p2 = wl
                    .position_for_index(selected_range.end, line_height)
                    .unwrap_or(p1);
                let sel_bg = accent_color.opacity(0.22);
                if f32::from(p1.y - p2.y).abs() < 1.0 {
                    selection_quads.push(fill(
                        Bounds::from_corners(
                            point(bounds.left() + p1.x, bounds.top() + p1.y),
                            point(bounds.left() + p2.x, bounds.top() + p1.y + line_height),
                        ),
                        sel_bg,
                    ));
                } else {
                    selection_quads.push(fill(
                        Bounds::from_corners(
                            point(bounds.left() + p1.x, bounds.top() + p1.y),
                            point(bounds.right(), bounds.top() + p1.y + line_height),
                        ),
                        sel_bg,
                    ));
                    let mut y = p1.y + line_height;
                    while y + px(1.0) < p2.y {
                        selection_quads.push(fill(
                            Bounds::from_corners(
                                point(bounds.left(), bounds.top() + y),
                                point(bounds.right(), bounds.top() + y + line_height),
                            ),
                            sel_bg,
                        ));
                        y += line_height;
                    }
                    selection_quads.push(fill(
                        Bounds::from_corners(
                            point(bounds.left(), bounds.top() + p2.y),
                            point(bounds.left() + p2.x, bounds.top() + p2.y + line_height),
                        ),
                        sel_bg,
                    ));
                }
            }

            return SimpleInputPrepaint {
                line: None,
                wrapped,
                line_height,
                cursor: cursor_quad,
                selection_quads,
            };
        }

        let shaped = window.text_system().shape_line(
            layout.display_text.clone(),
            layout.font_size,
            &layout.runs,
            None,
        );
        let cursor_x = if layout.is_empty {
            px(0.)
        } else {
            shaped.x_for_index(cursor)
        };

        let (selection_quads, cursor_quad) = if selected_range.is_empty() || layout.is_empty {
            (
                Vec::new(),
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_x, bounds.top()),
                        size(px(1.5), bounds.bottom() - bounds.top()),
                    ),
                    accent_color,
                )),
            )
        } else {
            (
                vec![fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + shaped.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + shaped.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    accent_color.opacity(0.22),
                )],
                None,
            )
        };

        SimpleInputPrepaint {
            line: Some(shaped),
            wrapped: SmallVec::new(),
            line_height,
            cursor: cursor_quad,
            selection_quads,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        for sel in prepaint.selection_quads.drain(..) {
            window.paint_quad(sel);
        }
        if layout.multiline {
            let mut origin = bounds.origin;
            for wl in &prepaint.wrapped {
                let _ = wl.paint(
                    origin,
                    prepaint.line_height,
                    TextAlign::Left,
                    Some(bounds),
                    window,
                    cx,
                );
                origin.y += wl.size(prepaint.line_height).height;
            }
            if focus_handle.is_focused(window) {
                if let Some(cursor) = prepaint.cursor.take() {
                    window.paint_quad(cursor);
                }
            }
            let wrapped = std::mem::take(&mut prepaint.wrapped);
            let lh = prepaint.line_height;
            self.input.update(cx, |input, _| {
                input.last_layout = None;
                input.last_wrapped = wrapped;
                input.last_line_height = lh;
                input.last_bounds = Some(bounds);
            });
        } else {
            let line = prepaint.line.take().unwrap();
            let _ = line.paint(bounds.origin, prepaint.line_height, window, cx);
            if focus_handle.is_focused(window) {
                if let Some(cursor) = prepaint.cursor.take() {
                    window.paint_quad(cursor);
                }
            }
            self.input.update(cx, |input, _| {
                input.last_layout = Some(line);
                input.last_wrapped.clear();
                input.last_line_height = prepaint.line_height;
                input.last_bounds = Some(bounds);
            });
        }
    }
}

impl Render for SimpleTextInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("SimpleInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::submit))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .when(!self.multiline_wrap, |d| {
                d.text_size(px(13.)).line_height(px(20.))
            })
            .child(SimpleInputElement { input: cx.entity() })
    }
}

impl Focusable for SimpleTextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
