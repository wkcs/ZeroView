use crate::actions::*;
use crate::syntax::SyntaxEngine;
use crate::theme_ext::RgbaExt;
use gpui::{
    App, AvailableSpace, Bounds, ClipboardEntry, ClipboardItem, Context, CursorStyle, Element,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, ExternalPaths,
    FocusHandle, Focusable, Font, FontStyle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, InteractiveElement, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ScrollHandle, SharedString,
    StrikethroughStyle, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
    WrappedLine, div, fill, img, point, prelude::*, px, relative, size,
};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use zeroview_core::{
    BlockKind, CoalesceKind, Document, FindMatch, InlineStyle, MarkdownBlock, ProjectedLine,
    TableAlign, TableModel, ViewMode,
};
use zeroview_export::{import_image_file, is_image_path, resolve_image_path, save_rgba_png};
use zeroview_theme::Theme;
use zeroview_workspace::AppConfig;

#[derive(Clone, Debug)]
pub enum EditorEvent {
    DocumentChanged,
    OpenExternalFile(PathBuf),
    Notify(String),
}

impl EventEmitter<EditorEvent> for MarkdownEditor {}

#[derive(Clone)]
pub struct LineLayoutRecord {
    pub line_index: usize,
    pub buffer_range: Range<usize>,
    pub projected: ProjectedLine,
    pub bounds: Bounds<Pixels>,
    pub line_height: Pixels,
    pub wrapped_lines: SmallVec<[WrappedLine; 1]>,
}

pub struct MarkdownEditor {
    pub doc: Document,
    pub focus_handle: FocusHandle,
    pub scroll_handle: ScrollHandle,
    pub theme: Theme,
    pub config: AppConfig,
    pub marked_range: Option<Range<usize>>,
    pub is_selecting: bool,
    pub preferred_x: Option<Pixels>,
    pub line_records: Rc<RefCell<Vec<LineLayoutRecord>>>,
    pub find_matches: Vec<FindMatch>,
    pub active_find_idx: Option<usize>,
    pub zoom_scale: f32,
}

impl MarkdownEditor {
    pub fn new(doc: Document, theme: Theme, config: AppConfig, cx: &mut Context<Self>) -> Self {
        Self {
            doc,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            theme,
            config,
            marked_range: None,
            is_selecting: false,
            preferred_x: None,
            line_records: Rc::new(RefCell::new(Vec::new())),
            find_matches: Vec::new(),
            active_find_idx: None,
            zoom_scale: 1.0,
        }
    }

    pub fn apply_theme(&mut self, theme: Theme, config: AppConfig) {
        self.theme = theme;
        self.config = config;
    }

    pub fn jump_to_byte(&mut self, byte_offset: usize, cx: &mut Context<Self>) {
        self.doc.set_cursor(byte_offset, false);
        let target_block = self.doc.active_block_index().unwrap_or(0);
        self.scroll_handle.scroll_to_top_of_item(target_block);
        cx.notify();
    }

    fn base_font_size(&self) -> f32 {
        (self.config.font_size * self.zoom_scale).clamp(11.0, 32.0)
    }

    fn body_font(&self) -> Font {
        #[cfg(target_os = "windows")]
        let family = self.theme.sans_font.clone();
        #[cfg(target_os = "macos")]
        let family = if self.theme.sans_font == "Microsoft YaHei UI" {
            "PingFang SC".to_string()
        } else {
            self.theme.sans_font.clone()
        };
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let family = if self.theme.sans_font == "Microsoft YaHei UI" {
            "Noto Sans CJK SC".to_string()
        } else {
            self.theme.sans_font.clone()
        };
        gpui::font(family)
    }

    fn mono_font(&self) -> Font {
        #[cfg(target_os = "windows")]
        let family = self.theme.mono_font.clone();
        #[cfg(target_os = "macos")]
        let family = if self.theme.mono_font == "Consolas" {
            "Menlo".to_string()
        } else {
            self.theme.mono_font.clone()
        };
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let family = if self.theme.mono_font == "Consolas" {
            "monospace".to_string()
        } else {
            self.theme.mono_font.clone()
        };
        gpui::font(family)
    }

    fn emit_changed(&mut self, cx: &mut Context<Self>) {
        self.preferred_x = None;
        cx.emit(EditorEvent::DocumentChanged);
        if self.config.typewriter_mode {
            if let Some(block_ix) = self.doc.active_block_index() {
                self.scroll_handle.scroll_to_item(block_ix);
            }
        }
        cx.notify();
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.doc.buffer.range_from_utf16(range_utf16)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.doc.buffer.range_to_utf16(range)
    }

    fn hit_test(&self, pos: Point<Pixels>) -> usize {
        let records = self.line_records.borrow();
        if records.is_empty() {
            return self.doc.cursor_byte();
        }
        if pos.y < records[0].bounds.top() {
            return records[0].buffer_range.start;
        }
        for rec in records.iter() {
            if pos.y >= rec.bounds.top() && pos.y <= rec.bounds.bottom() {
                return index_in_record(rec, pos);
            }
        }
        // Fallback to nearest vertical record
        let mut best: Option<&LineLayoutRecord> = None;
        let mut best_dist = f32::MAX;
        for rec in records.iter() {
            let cy = (rec.bounds.top() + rec.bounds.bottom()) / 2.0;
            let dist = f32::from(pos.y - cy).abs();
            if dist < best_dist {
                best_dist = dist;
                best = Some(rec);
            }
        }
        if let Some(rec) = best {
            index_in_record(rec, pos)
        } else {
            self.doc.buffer.len_bytes()
        }
    }

    fn link_at_point(&self, pos: Point<Pixels>) -> Option<String> {
        let records = self.line_records.borrow();
        for rec in records.iter() {
            if rec.bounds.contains(&pos) {
                let local = pos - rec.bounds.origin;
                if let Some(wrapped) = rec.wrapped_lines.first() {
                    if let Ok(disp) = wrapped.index_for_position(local, rec.line_height) {
                        if let Some(url) = rec.projected.link_at_display_offset(disp) {
                            return Some(url.to_string());
                        }
                    }
                }
            }
        }
        None
    }

    fn caret_screen_x(&self, buffer_offset: usize) -> Pixels {
        let records = self.line_records.borrow();
        let line_idx = self.doc.buffer.byte_to_line(buffer_offset);
        if let Some(rec) = records.iter().find(|r| r.line_index == line_idx) {
            let disp = rec.projected.buffer_to_display(buffer_offset);
            if let Some(wrapped) = rec.wrapped_lines.first() {
                if let Some(pt) = wrapped.position_for_index(disp, rec.line_height) {
                    return rec.bounds.left() + pt.x;
                }
            }
            return rec.bounds.left();
        }
        px(120.0)
    }

    fn move_vertical(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let cur_byte = self.doc.cursor_byte();
        let target_x = if let Some(x) = self.preferred_x {
            x
        } else {
            let x = self.caret_screen_x(cur_byte);
            self.preferred_x = Some(x);
            x
        };

        let cur_line = self.doc.cursor_line();
        let next_line = if delta < 0 {
            cur_line.saturating_sub((-delta) as usize)
        } else {
            (cur_line + delta as usize).min(self.doc.buffer.len_lines().saturating_sub(1))
        };

        let target_offset = {
            let records = self.line_records.borrow();
            if let Some(rec) = records.iter().find(|r| r.line_index == next_line) {
                let local = point(
                    (target_x - rec.bounds.left()).max(px(0.0)),
                    px(f32::from(rec.line_height) * 0.5),
                );
                if let Some(wrapped) = rec.wrapped_lines.first() {
                    let disp = match wrapped.closest_index_for_position(local, rec.line_height) {
                        Ok(i) | Err(i) => i,
                    };
                    rec.projected.display_to_buffer(disp)
                } else {
                    rec.buffer_range.start
                }
            } else {
                let range = self.doc.buffer.line_byte_range(next_line);
                range.start
            }
        };

        self.doc.set_cursor(target_offset, extend);
        cx.notify();
    }

    // --- Action handlers ---

    fn on_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        if self.doc.selection.is_collapsed() {
            let prev = self.doc.buffer.prev_grapheme(self.doc.cursor_byte());
            self.doc.set_cursor(prev, false);
        } else {
            let start = self.doc.selection.range().start;
            self.doc.set_cursor(start, false);
        }
        cx.notify();
    }

    fn on_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        if self.doc.selection.is_collapsed() {
            let next = self.doc.buffer.next_grapheme(self.doc.cursor_byte());
            self.doc.set_cursor(next, false);
        } else {
            let end = self.doc.selection.range().end;
            self.doc.set_cursor(end, false);
        }
        cx.notify();
    }

    fn on_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, false, cx);
    }

    fn on_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, false, cx);
    }

    fn on_select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        let prev = self.doc.buffer.prev_grapheme(self.doc.cursor_byte());
        self.doc.set_cursor(prev, true);
        cx.notify();
    }

    fn on_select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        let next = self.doc.buffer.next_grapheme(self.doc.cursor_byte());
        self.doc.set_cursor(next, true);
        cx.notify();
    }

    fn on_select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, true, cx);
    }

    fn on_select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, true, cx);
    }

    fn on_home(&mut self, _: &MoveHome, _: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        let start = self.doc.buffer.line_byte_range(self.doc.cursor_line()).start;
        self.doc.set_cursor(start, false);
        cx.notify();
    }

    fn on_end(&mut self, _: &MoveEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        let end = self.doc.buffer.line_byte_range(self.doc.cursor_line()).end;
        self.doc.set_cursor(end, false);
        cx.notify();
    }

    fn on_select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        let start = self.doc.buffer.line_byte_range(self.doc.cursor_line()).start;
        self.doc.set_cursor(start, true);
        cx.notify();
    }

    fn on_select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        let end = self.doc.buffer.line_byte_range(self.doc.cursor_line()).end;
        self.doc.set_cursor(end, true);
        cx.notify();
    }

    fn on_word_left(&mut self, _: &MoveWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        let prev = self.doc.buffer.prev_word(self.doc.cursor_byte());
        self.doc.set_cursor(prev, false);
        cx.notify();
    }

    fn on_word_right(&mut self, _: &MoveWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        let next = self.doc.buffer.next_word(self.doc.cursor_byte());
        self.doc.set_cursor(next, false);
        cx.notify();
    }

    fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.select_all();
        cx.notify();
    }

    fn on_backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.backspace();
        self.emit_changed(cx);
    }

    fn on_delete(&mut self, _: &DeleteForward, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.delete_forward();
        self.emit_changed(cx);
    }

    fn on_enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.smart_enter();
        self.emit_changed(cx);
    }

    fn on_tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        let line_idx = self.doc.cursor_line();
        if let Some(block) = self.doc.active_block_index().and_then(|i| self.doc.blocks.get(i)) {
            if matches!(block.kind, BlockKind::ListItem { .. }) {
                let line_start = self.doc.buffer.line_byte_range(line_idx).start;
                let saved = self.doc.cursor_byte();
                self.doc
                    .replace_range(line_start..line_start, "  ", CoalesceKind::None);
                self.doc.set_cursor(saved + 2, false);
                self.emit_changed(cx);
                return;
            }
        }
        self.doc.insert_text("  ");
        self.emit_changed(cx);
    }

    fn on_shift_tab(&mut self, _: &ShiftTab, _: &mut Window, cx: &mut Context<Self>) {
        let line_idx = self.doc.cursor_line();
        let line_start = self.doc.buffer.line_byte_range(line_idx).start;
        let text = self.doc.buffer.line_text(line_idx);
        let remove_len = if text.starts_with("  ") {
            2
        } else if text.starts_with('\t') || text.starts_with(' ') {
            1
        } else {
            0
        };
        if remove_len > 0 {
            let saved = self.doc.cursor_byte();
            self.doc.replace_range(
                line_start..(line_start + remove_len),
                "",
                CoalesceKind::None,
            );
            self.doc
                .set_cursor(saved.saturating_sub(remove_len), false);
            self.emit_changed(cx);
        }
    }

    fn on_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.doc.undo() {
            self.emit_changed(cx);
        }
    }

    fn on_redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.doc.redo() {
            self.emit_changed(cx);
        }
    }

    fn on_copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.doc.selection.range();
        if !range.is_empty() {
            let selected = self.doc.buffer.slice_string(range);
            cx.write_to_clipboard(ClipboardItem::new_string(selected));
        }
    }

    fn on_cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.doc.selection.range();
        if !range.is_empty() {
            let selected = self.doc.buffer.slice_string(range.clone());
            cx.write_to_clipboard(ClipboardItem::new_string(selected));
            self.doc.replace_range(range, "", CoalesceKind::None);
            self.emit_changed(cx);
        }
    }

    fn on_paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        // 1. Check GPUI clipboard for image or text
        if let Some(item) = cx.read_from_clipboard() {
            for entry in item.entries() {
                if let ClipboardEntry::Image(gpui_img) = entry {
                    if let Ok(decoded) = image::load_from_memory(&gpui_img.bytes) {
                        let rgba = decoded.to_rgba8();
                        let (w, h) = rgba.dimensions();
                        if let Ok((_saved, md_ref)) = save_rgba_png(
                            self.doc.path.as_deref(),
                            &self.config.image_save_folder,
                            w,
                            h,
                            rgba.as_raw(),
                        ) {
                            self.doc.insert_text(&md_ref);
                            cx.emit(EditorEvent::Notify(format!("Image saved: {md_ref}")));
                            self.emit_changed(cx);
                            return;
                        }
                    }
                }
            }
            if let Some(text) = item.text() {
                self.doc.insert_text(&text);
                self.emit_changed(cx);
                return;
            }
        }

        // 2. Fallback to arboard for OS native RGBA image paste (e.g. Windows/macOS screenshots)
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if let Ok(img_data) = cb.get_image() {
                if let Ok((_saved, md_ref)) = save_rgba_png(
                    self.doc.path.as_deref(),
                    &self.config.image_save_folder,
                    img_data.width as u32,
                    img_data.height as u32,
                    &img_data.bytes,
                ) {
                    self.doc.insert_text(&md_ref);
                    cx.emit(EditorEvent::Notify(format!("Screenshot saved: {md_ref}")));
                    self.emit_changed(cx);
                }
            }
        }
    }

    // --- Typora Formatting Actions ---

    fn on_bold(&mut self, _: &FormatBold, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.toggle_inline_wrap("**");
        self.emit_changed(cx);
    }

    fn on_italic(&mut self, _: &FormatItalic, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.toggle_inline_wrap("*");
        self.emit_changed(cx);
    }

    fn on_inline_code(&mut self, _: &FormatInlineCode, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.toggle_inline_wrap("`");
        self.emit_changed(cx);
    }

    fn on_strike(&mut self, _: &FormatStrikethrough, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.toggle_inline_wrap("~~");
        self.emit_changed(cx);
    }

    fn on_highlight(&mut self, _: &FormatHighlight, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.toggle_inline_wrap("==");
        self.emit_changed(cx);
    }

    fn on_insert_link(&mut self, _: &InsertLink, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.insert_link();
        self.emit_changed(cx);
    }

    fn on_heading_1(&mut self, _: &Heading1, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.set_heading(1);
        self.emit_changed(cx);
    }
    fn on_heading_2(&mut self, _: &Heading2, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.set_heading(2);
        self.emit_changed(cx);
    }
    fn on_heading_3(&mut self, _: &Heading3, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.set_heading(3);
        self.emit_changed(cx);
    }
    fn on_heading_4(&mut self, _: &Heading4, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.set_heading(4);
        self.emit_changed(cx);
    }
    fn on_heading_5(&mut self, _: &Heading5, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.set_heading(5);
        self.emit_changed(cx);
    }
    fn on_heading_6(&mut self, _: &Heading6, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.set_heading(6);
        self.emit_changed(cx);
    }
    fn on_paragraph(&mut self, _: &Paragraph, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.set_heading(0);
        self.emit_changed(cx);
    }
    fn on_blockquote(&mut self, _: &ToggleBlockquote, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.toggle_line_prefix("> ");
        self.emit_changed(cx);
    }
    fn on_bullet_list(&mut self, _: &ToggleBulletList, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.toggle_line_prefix("- ");
        self.emit_changed(cx);
    }
    fn on_ordered_list(&mut self, _: &ToggleOrderedList, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.toggle_line_prefix("1. ");
        self.emit_changed(cx);
    }
    fn on_task_list(&mut self, _: &ToggleTaskList, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.toggle_line_prefix("- [ ] ");
        self.emit_changed(cx);
    }
    fn on_code_block(&mut self, _: &InsertCodeBlock, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.insert_code_block("rust");
        self.emit_changed(cx);
    }
    fn on_math_block(&mut self, _: &InsertMathBlock, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.insert_math_block();
        self.emit_changed(cx);
    }
    fn on_insert_table(&mut self, _: &InsertTable, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.insert_table(3, 2);
        self.emit_changed(cx);
    }
    fn on_insert_hr(&mut self, _: &InsertHr, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.insert_hr();
        self.emit_changed(cx);
    }

    fn on_char_palette(&mut self, _: &ShowCharacterPalette, window: &mut Window, _: &mut Context<Self>) {
        window.show_character_palette();
    }

    // --- Mouse Handlers ---

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        if event.modifiers.control || event.modifiers.platform {
            if let Some(url) = self.link_at_point(event.position) {
                cx.open_url(&url);
                return;
            }
        }
        self.is_selecting = true;
        self.preferred_x = None;
        let offset = self.hit_test(event.position);
        self.doc.set_cursor(offset, event.modifiers.shift);
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            let offset = self.hit_test(event.position);
            self.doc.set_cursor(offset, true);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_drop_paths(&mut self, paths: &ExternalPaths, _: &mut Window, cx: &mut Context<Self>) {
        for p in paths.paths() {
            if is_image_path(p) {
                if let Ok((_saved, md_ref)) = import_image_file(
                    p,
                    self.doc.path.as_deref(),
                    &self.config.image_save_folder,
                ) {
                    self.doc.insert_text(&format!("{md_ref}\n"));
                    cx.emit(EditorEvent::Notify(format!("Inserted image: {md_ref}")));
                    self.emit_changed(cx);
                }
            } else {
                cx.emit(EditorEvent::OpenExternalFile(p.clone()));
            }
        }
    }

    // --- Rendering helpers ---

    fn make_live_line(
        &self,
        line_index: usize,
        prefix_len: usize,
        hide_prefix: bool,
        inline_parse_rel: usize,
        font: Font,
        font_size: f32,
        base_color: Hsla,
        code_hl: Option<Vec<(Range<usize>, Hsla)>>,
        placeholder: Option<SharedString>,
        cx: &Context<Self>,
    ) -> LiveLineElement {
        let line_range = self.doc.buffer.line_byte_range(line_index);
        let line_text = self.doc.buffer.line_text(line_index);
        let source_mode = self.doc.view_mode == ViewMode::Source;
        let projected = ProjectedLine::project(
            &line_text,
            line_range.start,
            prefix_len,
            hide_prefix,
            &self.doc.selection,
            source_mode,
            inline_parse_rel,
        );
        let caret_offset = self.doc.cursor_byte();
        let is_caret_line = self.doc.cursor_line() == line_index;
        let find_highlights = self
            .find_matches
            .iter()
            .filter_map(|m| {
                let s = m.range.start.max(line_range.start);
                let e = m.range.end.min(line_range.end);
                (s < e).then_some(s..e)
            })
            .collect();

        LiveLineElement {
            editor: cx.entity(),
            line_index,
            projected,
            selection_range: self.doc.selection.range(),
            marked_range: self.marked_range.clone(),
            caret_offset,
            is_caret_line,
            font_size: px(font_size),
            line_height: px(font_size * self.config.line_height),
            font,
            mono_font: self.mono_font(),
            base_color,
            marker_color: self.theme.colors.syntax_marker.gpui(),
            link_color: self.theme.colors.link.gpui(),
            inline_code_bg: self.theme.colors.code_inline_bg.gpui(),
            highlight_bg: self.theme.colors.highlight_bg.gpui(),
            selection_bg: self.theme.colors.selection_bg.gpui(),
            caret_color: self.theme.colors.accent.gpui(),
            muted_color: self.theme.colors.text_muted.gpui(),
            find_highlight_bg: self.theme.colors.highlight_bg.gpui(),
            code_syntax_highlights: code_hl,
            find_highlights,
            placeholder,
            records: self.line_records.clone(),
        }
    }

    fn render_block(
        &self,
        block_ix: usize,
        block: &MarkdownBlock,
        active_block_ix: Option<usize>,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let is_active = active_block_ix == Some(block_ix);
        let source_mode = self.doc.view_mode == ViewMode::Source;
        let base_sz = self.base_font_size();
        let body_font = self.body_font();
        let mono_font = self.mono_font();
        let text_primary = self.theme.colors.text_primary.gpui();
        let is_empty_doc = self.doc.buffer.is_empty();

        let dim_opacity = if self.config.focus_mode && !source_mode && !is_active {
            0.28
        } else {
            1.0
        };

        // In Source Mode: every line in the block renders cleanly in monospace with visible syntax markers
        if source_mode {
            let mut container = div().flex().flex_col().w_full();
            for line_idx in block.line_range.clone() {
                let placeholder = if is_empty_doc && line_idx == 0 {
                    Some(SharedString::from("Start writing Markdown..."))
                } else {
                    None
                };
                container = container.child(
                    div()
                        .w_full()
                        .when(self.doc.cursor_line() == line_idx, |d| {
                            d.bg(self.theme.colors.active_line_bg.gpui())
                        })
                        .child(self.make_live_line(
                            line_idx,
                            0,
                            false,
                            0,
                            mono_font.clone(),
                            base_sz * 0.92,
                            text_primary,
                            None,
                            placeholder,
                            cx,
                        )),
                );
            }
            return container.into_any_element();
        }

        let el = match &block.kind {
            BlockKind::BlankLine => {
                let line_idx = block.line_range.start;
                div()
                    .w_full()
                    .child(self.make_live_line(
                        line_idx,
                        0,
                        false,
                        0,
                        body_font,
                        base_sz,
                        text_primary,
                        None,
                        None,
                        cx,
                    ))
                    .into_any_element()
            }

            BlockKind::Frontmatter { .. } => {
                if is_active {
                    let mut box_el = div()
                        .w_full()
                        .my_2()
                        .p_3()
                        .rounded_md()
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border.gpui())
                        .flex()
                        .flex_col();
                    for line_idx in block.line_range.clone() {
                        box_el = box_el.child(self.make_live_line(
                            line_idx,
                            0,
                            false,
                            0,
                            mono_font.clone(),
                            base_sz * 0.85,
                            self.theme.colors.text_secondary.gpui(),
                            None,
                            None,
                            cx,
                        ));
                    }
                    box_el.into_any_element()
                } else {
                    let first_byte = block.range.start;
                    div()
                        .id(("frontmatter", block_ix))
                        .my_2()
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border_subtle.gpui())
                        .text_xs()
                        .text_color(self.theme.colors.text_muted.gpui())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle);
                            this.doc.set_cursor(first_byte, false);
                            cx.notify();
                        }))
                        .child("YAML Frontmatter (click to edit)")
                        .into_any_element()
                }
            }

            BlockKind::Heading {
                level,
                marker_range,
                ..
            } => {
                let line_idx = block.line_range.start;
                let scale = match level {
                    1 => 2.00,
                    2 => 1.50,
                    3 => 1.25,
                    4 => 1.08,
                    5 => 1.00,
                    _ => 0.94,
                };
                let mut heading_font = body_font;
                heading_font.weight = FontWeight::BOLD;
                let prefix_len = marker_range.len();
                let show_border = *level <= 2;

                div()
                    .w_full()
                    .pt(px(if *level == 1 { 20.0 } else if *level == 2 { 16.0 } else { 12.0 }))
                    .pb(px(if show_border { 6.0 } else { 2.0 }))
                    .mb(px(8.0))
                    .when(show_border, |d| {
                        d.border_b_1().border_color(self.theme.colors.border_subtle.gpui())
                    })
                    .child(self.make_live_line(
                        line_idx,
                        prefix_len,
                        true,
                        prefix_len,
                        heading_font,
                        base_sz * scale,
                        if *level == 6 {
                            self.theme.colors.quote_text.gpui()
                        } else {
                            text_primary
                        },
                        None,
                        None,
                        cx,
                    ))
                    .into_any_element()
            }

            BlockKind::Paragraph { .. } => {
                let line_idx = block.line_range.start;
                let placeholder = if is_empty_doc && line_idx == 0 {
                    Some(SharedString::from("开始书写 Markdown..."))
                } else {
                    None
                };
                div()
                    .w_full()
                    .py(px(3.0))
                    .mb(px(4.0))
                    .child(self.make_live_line(
                        line_idx,
                        0,
                        false,
                        0,
                        body_font,
                        base_sz,
                        text_primary,
                        None,
                        placeholder,
                        cx,
                    ))
                    .into_any_element()
            }

            BlockKind::Blockquote { marker_range, .. } => {
                let line_idx = block.line_range.start;
                let prefix_len = marker_range.len();
                div()
                    .w_full()
                    .my(px(4.0))
                    .pl_4()
                    .pr_2()
                    .py(px(2.0))
                    .border_l_4()
                    .border_color(self.theme.colors.quote_border.gpui())
                    .child(self.make_live_line(
                        line_idx,
                        prefix_len,
                        true,
                        prefix_len,
                        body_font,
                        base_sz,
                        self.theme.colors.quote_text.gpui(),
                        None,
                        None,
                        cx,
                    ))
                    .into_any_element()
            }

            BlockKind::ListItem {
                ordered,
                number,
                indent,
                task,
                marker_range,
                content_range,
                ..
            } => {
                let line_idx = block.line_range.start;
                let line_start = self.doc.buffer.line_byte_range(line_idx).start;
                let prefix_len = content_range.start.saturating_sub(line_start);
                let indent_px = (*indent as f32) * 22.0;
                let checked = *task == Some(true);
                let text_col = if checked {
                    self.theme.colors.text_muted.gpui()
                } else {
                    text_primary
                };

                let marker_widget: gpui::AnyElement = if let Some(is_checked) = task {
                    let accent = self.theme.colors.accent.gpui();
                    let border = self.theme.colors.border.gpui();
                    div()
                        .id(("task-cb", block_ix))
                        .w(px(14.0))
                        .h(px(14.0))
                        .mt(px(5.0))
                        .mr(px(8.0))
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(if *is_checked { accent } else { border })
                        .when(*is_checked, |d| d.bg(accent))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(gpui::white())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.doc.toggle_task_block(block_ix) {
                                this.emit_changed(cx);
                            }
                        }))
                        .child(if *is_checked { "✓" } else { "" })
                        .into_any_element()
                } else if *ordered {
                    div()
                        .min_w(px(22.0))
                        .pr_1()
                        .pt(px(1.0))
                        .text_size(px(base_sz))
                        .text_color(self.theme.colors.text_secondary.gpui())
                        .child(format!("{}.", number.unwrap_or(1)))
                        .into_any_element()
                } else {
                    let _ = marker_range;
                    div()
                        .w(px(18.0))
                        .pt(px(1.0))
                        .text_size(px(base_sz))
                        .text_color(self.theme.colors.text_secondary.gpui())
                        .child(if *indent % 2 == 0 { "•" } else { "◦" })
                        .into_any_element()
                };

                div()
                    .w_full()
                    .pl(px(indent_px + 4.0))
                    .py(px(2.0))
                    .flex()
                    .flex_row()
                    .items_start()
                    .child(marker_widget)
                    .child(div().flex_1().min_w_0().child(self.make_live_line(
                        line_idx,
                        prefix_len,
                        true,
                        prefix_len,
                        body_font,
                        base_sz,
                        text_col,
                        None,
                        None,
                        cx,
                    )))
                    .into_any_element()
            }

            BlockKind::CodeBlock {
                lang,
                code_range,
                closed,
                ..
            } => {
                let start_line = block.line_range.start;
                let end_line = block.line_range.end;
                let inner_start = start_line + 1;
                let inner_end = if *closed && end_line > inner_start {
                    end_line - 1
                } else {
                    end_line
                };

                let code_lines: Vec<String> = (inner_start..inner_end)
                    .map(|li| self.doc.buffer.line_text(li))
                    .collect();
                let code_refs: Vec<&str> = code_lines.iter().map(|s| s.as_str()).collect();
                let highlights = SyntaxEngine::global().highlight_block_lines(
                    lang.as_deref(),
                    &code_refs,
                    &self.theme.colors.syntax_theme,
                );

                let code_to_copy = self.doc.buffer.slice_string(code_range.clone());
                let lang_label = lang
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("")
                    .to_string();

                let mut card = div()
                    .w_full()
                    .my_3()
                    .px_4()
                    .py_3()
                    .rounded(px(4.0))
                    .bg(self.theme.colors.code_bg.gpui())
                    .border_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .relative()
                    .flex()
                    .flex_col()
                    .child(
                        // Quiet Typora top-right language/copy overlay inside the code box
                        div()
                            .absolute()
                            .top(px(6.0))
                            .right(px(10.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(self.theme.colors.text_muted.gpui())
                            .when(!lang_label.is_empty(), |d| d.child(lang_label))
                            .child(
                                div()
                                    .id(("copy-code", block_ix))
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded(px(3.0))
                                    .cursor_pointer()
                                    .hover(|s| {
                                        s.bg(self.theme.colors.border_subtle.gpui())
                                            .text_color(self.theme.colors.text_primary.gpui())
                                    })
                                    .on_click(cx.listener(move |_this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code_to_copy.clone(),
                                        ));
                                        cx.emit(EditorEvent::Notify("已复制代码".into()));
                                    }))
                                    .child("复制"),
                            ),
                    );

                if is_active {
                    card = card.child(self.make_live_line(
                        start_line,
                        0,
                        false,
                        0,
                        mono_font.clone(),
                        base_sz * 0.85,
                        self.theme.colors.syntax_marker.gpui(),
                        None,
                        None,
                        cx,
                    ));
                }

                let mut body = div().flex().flex_col().w_full();
                for (offset, li) in (inner_start..inner_end).enumerate() {
                    let hl = highlights.get(offset).cloned();
                    body = body.child(self.make_live_line(
                        li,
                        0,
                        false,
                        0,
                        mono_font.clone(),
                        base_sz * 0.88,
                        text_primary,
                        hl,
                        None,
                        cx,
                    ));
                }
                card = card.child(body);

                if is_active && *closed && end_line > inner_start {
                    card = card.child(self.make_live_line(
                        end_line - 1,
                        0,
                        false,
                        0,
                        mono_font,
                        base_sz * 0.85,
                        self.theme.colors.syntax_marker.gpui(),
                        None,
                        None,
                        cx,
                    ));
                }

                card.into_any_element()
            }

            BlockKind::MathBlock { content_range, .. } => {
                if is_active {
                    let mut box_el = div()
                        .w_full()
                        .my_2()
                        .p_3()
                        .rounded(px(4.0))
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border.gpui())
                        .flex()
                        .flex_col();
                    for li in block.line_range.clone() {
                        box_el = box_el.child(self.make_live_line(
                            li,
                            0,
                            false,
                            0,
                            mono_font.clone(),
                            base_sz * 0.9,
                            text_primary,
                            None,
                            None,
                            cx,
                        ));
                    }
                    box_el.into_any_element()
                } else {
                    let expr = self.doc.buffer.slice_string(content_range.clone());
                    let jump_offset = content_range.start;
                    div()
                        .id(("math-block", block_ix))
                        .w_full()
                        .my_2()
                        .py_3()
                        .px_4()
                        .rounded(px(4.0))
                        .hover(|s| s.bg(self.theme.colors.code_bg.gpui()))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle);
                            this.doc.set_cursor(jump_offset, false);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_center()
                                .text_size(px(base_sz * 1.06))
                                .italic()
                                .text_color(text_primary)
                                .child(if expr.trim().is_empty() {
                                    "$$ ... $$".to_string()
                                } else {
                                    expr.trim().to_string()
                                }),
                        )
                        .into_any_element()
                }
            }

            BlockKind::Table { model, .. } => {
                if is_active {
                    let mut container = div()
                        .w_full()
                        .my_2()
                        .p_2()
                        .rounded(px(4.0))
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border.gpui())
                        .flex()
                        .flex_col()
                        .gap_1();

                    let model_add_row = model.clone();
                    let model_add_col = model.clone();
                    let model_fmt = model.clone();

                    container = container.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .pb_1()
                            .text_xs()
                            .text_color(self.theme.colors.text_muted.gpui())
                            .child(self.table_btn("tbl-add-row", block_ix, "+ 行", cx, move |this, bx| {
                                let mut m = model_add_row.clone();
                                m.insert_row(m.rows.len());
                                this.doc.update_table_block(bx, &m);
                            }))
                            .child(self.table_btn("tbl-add-col", block_ix, "+ 列", cx, move |this, bx| {
                                let mut m = model_add_col.clone();
                                m.insert_col(m.col_count());
                                this.doc.update_table_block(bx, &m);
                            }))
                            .child(self.table_btn("tbl-fmt", block_ix, "对齐整理", cx, move |this, bx| {
                                this.doc.update_table_block(bx, &model_fmt);
                            })),
                    );

                    for li in block.line_range.clone() {
                        container = container.child(self.make_live_line(
                            li,
                            0,
                            false,
                            0,
                            mono_font.clone(),
                            base_sz * 0.88,
                            text_primary,
                            None,
                            None,
                            cx,
                        ));
                    }
                    container.into_any_element()
                } else {
                    self.render_visual_table(block_ix, block.range.start, model, base_sz, cx)
                }
            }

            BlockKind::ThematicBreak => {
                if is_active {
                    let line_idx = block.line_range.start;
                    div()
                        .w_full()
                        .py_1()
                        .child(self.make_live_line(
                            line_idx,
                            0,
                            false,
                            0,
                            mono_font,
                            base_sz,
                            self.theme.colors.syntax_marker.gpui(),
                            None,
                            None,
                            cx,
                        ))
                        .into_any_element()
                } else {
                    let jump_offset = block.range.start;
                    div()
                        .id(("hr", block_ix))
                        .w_full()
                        .py_4()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle);
                            this.doc.set_cursor(jump_offset, false);
                            cx.notify();
                        }))
                        .child(div().w_full().h(px(2.0)).bg(self.theme.colors.border_subtle.gpui()))
                        .into_any_element()
                }
            }

            BlockKind::ImageBlock { alt, url, .. } => {
                let line_idx = block.line_range.start;
                let resolved = resolve_image_path(self.doc.path.as_deref(), url);
                let exists_local = resolved.as_ref().is_some_and(|p| p.is_file());

                if is_active || !exists_local {
                    let mut col = div().w_full().my_1().flex().flex_col().gap_1();
                    col = col.child(self.make_live_line(
                        line_idx,
                        0,
                        false,
                        0,
                        mono_font,
                        base_sz * 0.9,
                        self.theme.colors.link.gpui(),
                        None,
                        None,
                        cx,
                    ));
                    if let Some(local_path) = resolved.filter(|p| p.is_file()) {
                        col = col.child(
                            div()
                                .p_2()
                                .rounded_md()
                                .bg(self.theme.colors.code_bg.gpui())
                                .child(
                                    img(local_path)
                                        .max_h(px(220.0))
                                        .rounded_md(),
                                ),
                        );
                    }
                    col.into_any_element()
                } else if let Some(local_path) = resolved {
                    let jump_offset = block.range.start;
                    let caption = alt.clone();
                    div()
                        .id(("img-block", block_ix))
                        .w_full()
                        .my_3()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle);
                            this.doc.set_cursor(jump_offset, false);
                            cx.notify();
                        }))
                        .child(
                            img(local_path)
                                .max_w_full()
                                .max_h(px(460.0))
                                .rounded(px(6.0)),
                        )
                        .when(!caption.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(self.theme.colors.text_muted.gpui())
                                    .child(caption),
                            )
                        })
                        .into_any_element()
                } else {
                    div().into_any_element()
                }
            }
        };

        let _ = window;
        if dim_opacity < 1.0 {
            div().w_full().opacity(dim_opacity).child(el).into_any_element()
        } else {
            el
        }
    }

    fn table_btn(
        &self,
        id_prefix: &'static str,
        block_ix: usize,
        label: &'static str,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, usize) + 'static,
    ) -> impl IntoElement {
        div()
            .id((id_prefix, block_ix))
            .px_2()
            .py(px(2.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(self.theme.colors.border.gpui())
            .bg(self.theme.colors.editor_bg.gpui())
            .cursor_pointer()
            .hover(|s| s.bg(self.theme.colors.accent_soft.gpui()))
            .on_click(cx.listener(move |this, _, _, cx| {
                action(this, block_ix);
                this.emit_changed(cx);
            }))
            .child(label)
    }

    fn render_visual_table(
        &self,
        block_ix: usize,
        start_byte: usize,
        model: &TableModel,
        base_sz: f32,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let border = self.theme.colors.border.gpui();
        let header_bg = self.theme.colors.table_header_bg.gpui();
        let stripe_bg = self.theme.colors.table_stripe_bg.gpui();
        let text_primary = self.theme.colors.text_primary.gpui();

        let mut table = div()
            .id(("table-view", block_ix))
            .w_full()
            .my_3()
            .rounded(px(6.0))
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus_handle);
                this.doc.set_cursor(start_byte, false);
                cx.notify();
            }));

        // Header row
        let mut header_row = div()
            .w_full()
            .flex()
            .flex_row()
            .bg(header_bg)
            .border_b_1()
            .border_color(border);
        for (col_ix, h) in model.headers.iter().enumerate() {
            let align = model.alignments.get(col_ix).copied().unwrap_or(TableAlign::None);
            header_row = header_row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .when(col_ix > 0, |d| d.border_l_1().border_color(border))
                    .text_size(px(base_sz * 0.92))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_primary)
                    .when(align == TableAlign::Center, |d| d.text_center())
                    .when(align == TableAlign::Right, |d| d.text_right())
                    .child(h.clone()),
            );
        }
        table = table.child(header_row);

        // Body rows
        for (row_ix, row) in model.rows.iter().enumerate() {
            let mut r = div()
                .w_full()
                .flex()
                .flex_row()
                .when(row_ix % 2 == 1, |d| d.bg(stripe_bg))
                .when(row_ix + 1 < model.rows.len(), |d| {
                    d.border_b_1().border_color(border)
                });
            for col_ix in 0..model.col_count() {
                let cell = row.get(col_ix).cloned().unwrap_or_default();
                let align = model.alignments.get(col_ix).copied().unwrap_or(TableAlign::None);
                r = r.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px_3()
                        .py_2()
                        .when(col_ix > 0, |d| d.border_l_1().border_color(border))
                        .text_size(px(base_sz * 0.92))
                        .text_color(text_primary)
                        .when(align == TableAlign::Center, |d| d.text_center())
                        .when(align == TableAlign::Right, |d| d.text_right())
                        .child(if cell.is_empty() { " ".to_string() } else { cell }),
                );
            }
            table = table.child(r);
        }

        table.into_any_element()
    }
}

fn index_in_record(rec: &LineLayoutRecord, pos: Point<Pixels>) -> usize {
    let local = pos - rec.bounds.origin;
    if let Some(wrapped) = rec.wrapped_lines.first() {
        let disp = match wrapped.closest_index_for_position(local, rec.line_height) {
            Ok(i) | Err(i) => i,
        };
        rec.projected.display_to_buffer(disp)
    } else {
        rec.buffer_range.start
    }
}

impl Focusable for MarkdownEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for MarkdownEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.doc.buffer.slice_string(range))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.doc.selection.range()),
            reversed: self.doc.selection_reversed,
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
            .or(self.marked_range.take())
            .unwrap_or_else(|| self.doc.selection.range());

        let coalesce = if range.is_empty() && new_text.chars().count() == 1 && !new_text.contains('\n') {
            CoalesceKind::InsertWord
        } else {
            CoalesceKind::None
        };
        self.doc.replace_range(range, new_text, coalesce);
        self.emit_changed(cx);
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
            .or(self.marked_range.take())
            .unwrap_or_else(|| self.doc.selection.range());

        let start = range.start;
        self.doc.replace_range(range, new_text, CoalesceKind::None);
        if !new_text.is_empty() {
            self.marked_range = Some(start..(start + new_text.len()));
        } else {
            self.marked_range = None;
        }
        if let Some(sel_u16) = new_selected_range_utf16 {
            let rel = self.range_from_utf16(&sel_u16);
            let s = (start + rel.start).min(self.doc.buffer.len_bytes());
            let e = (start + rel.end).min(self.doc.buffer.len_bytes());
            self.doc.selection = zeroview_core::Selection::new(s, e);
        }
        self.emit_changed(cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let line_idx = self.doc.buffer.byte_to_line(range.start);
        let records = self.line_records.borrow();
        let rec = records.iter().find(|r| r.line_index == line_idx)?;
        let disp_start = rec.projected.buffer_to_display(range.start);
        let disp_end = rec.projected.buffer_to_display(range.end);
        let Some(wrapped) = rec.wrapped_lines.first() else {
            return Some(Bounds::new(rec.bounds.origin, size(px(2.0), rec.line_height)));
        };
        let p1 = wrapped
            .position_for_index(disp_start, rec.line_height)
            .unwrap_or_default();
        let p2 = wrapped
            .position_for_index(disp_end, rec.line_height)
            .unwrap_or(p1);
        let _ = bounds;
        Some(Bounds::from_corners(
            rec.bounds.origin + p1,
            rec.bounds.origin + point(p2.x + px(2.0), p2.y + rec.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        pt: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let buf = self.hit_test(pt);
        Some(self.doc.buffer.byte_to_utf16(buf))
    }
}

impl Render for MarkdownEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.line_records.borrow_mut().clear();

        let active_block = self.doc.active_block_index();
        let max_w = self.config.content_max_width.clamp(560.0, 1400.0);
        let typewriter_pad = if self.config.typewriter_mode {
            px(260.0)
        } else {
            px(32.0)
        };
        let bottom_pad = if self.config.typewriter_mode {
            px(340.0)
        } else {
            px(140.0)
        };

        let block_elements: Vec<gpui::AnyElement> = self
            .doc
            .blocks
            .iter()
            .enumerate()
            .map(|(ix, block)| self.render_block(ix, block, active_block, window, cx))
            .collect();

        div()
            .id("editor-root")
            .key_context("Editor")
            .track_focus(&self.focus_handle(cx))
            .size_full()
            .bg(self.theme.colors.editor_bg.gpui())
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_select_left))
            .on_action(cx.listener(Self::on_select_right))
            .on_action(cx.listener(Self::on_select_up))
            .on_action(cx.listener(Self::on_select_down))
            .on_action(cx.listener(Self::on_home))
            .on_action(cx.listener(Self::on_end))
            .on_action(cx.listener(Self::on_select_home))
            .on_action(cx.listener(Self::on_select_end))
            .on_action(cx.listener(Self::on_word_left))
            .on_action(cx.listener(Self::on_word_right))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_backspace))
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_tab))
            .on_action(cx.listener(Self::on_shift_tab))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_bold))
            .on_action(cx.listener(Self::on_italic))
            .on_action(cx.listener(Self::on_inline_code))
            .on_action(cx.listener(Self::on_strike))
            .on_action(cx.listener(Self::on_highlight))
            .on_action(cx.listener(Self::on_insert_link))
            .on_action(cx.listener(Self::on_heading_1))
            .on_action(cx.listener(Self::on_heading_2))
            .on_action(cx.listener(Self::on_heading_3))
            .on_action(cx.listener(Self::on_heading_4))
            .on_action(cx.listener(Self::on_heading_5))
            .on_action(cx.listener(Self::on_heading_6))
            .on_action(cx.listener(Self::on_paragraph))
            .on_action(cx.listener(Self::on_blockquote))
            .on_action(cx.listener(Self::on_bullet_list))
            .on_action(cx.listener(Self::on_ordered_list))
            .on_action(cx.listener(Self::on_task_list))
            .on_action(cx.listener(Self::on_code_block))
            .on_action(cx.listener(Self::on_math_block))
            .on_action(cx.listener(Self::on_insert_table))
            .on_action(cx.listener(Self::on_insert_hr))
            .on_action(cx.listener(Self::on_char_palette))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_drop::<ExternalPaths>(cx.listener(Self::on_drop_paths))
            .child(
                div()
                    .id("editor-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .px(px(56.0))
                    .child(
                        div()
                            .mx_auto()
                            .w_full()
                            .max_w(px(max_w))
                            .pt(typewriter_pad)
                            .pb(bottom_pad)
                            .flex()
                            .flex_col()
                            .children(block_elements),
                    ),
            )
    }
}

struct LiveLineElement {
    editor: Entity<MarkdownEditor>,
    line_index: usize,
    projected: ProjectedLine,
    selection_range: Range<usize>,
    marked_range: Option<Range<usize>>,
    caret_offset: usize,
    is_caret_line: bool,
    font_size: Pixels,
    line_height: Pixels,
    font: Font,
    mono_font: Font,
    base_color: Hsla,
    marker_color: Hsla,
    link_color: Hsla,
    inline_code_bg: Hsla,
    highlight_bg: Hsla,
    selection_bg: Hsla,
    caret_color: Hsla,
    muted_color: Hsla,
    find_highlight_bg: Hsla,
    code_syntax_highlights: Option<Vec<(Range<usize>, Hsla)>>,
    find_highlights: Vec<Range<usize>>,
    placeholder: Option<SharedString>,
    records: Rc<RefCell<Vec<LineLayoutRecord>>>,
}

struct LiveLineLayoutState {
    shared_lines: Rc<RefCell<SmallVec<[WrappedLine; 1]>>>,
    is_placeholder: bool,
}

struct LiveLinePrepaintState {
    wrapped_lines: SmallVec<[WrappedLine; 1]>,
    selection_quads: Vec<PaintQuad>,
    caret_quad: Option<PaintQuad>,
}

impl IntoElement for LiveLineElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl LiveLineElement {
    fn build_runs(&self, text: &str) -> Vec<TextRun> {
        if text.is_empty() {
            return Vec::new();
        }
        if let Some(hl) = &self.code_syntax_highlights {
            let mut runs = Vec::new();
            let mut cursor = 0usize;
            for (range, color) in hl {
                let s = range.start.min(text.len());
                let e = range.end.min(text.len());
                if s > cursor {
                    runs.push(TextRun {
                        len: s - cursor,
                        font: self.mono_font.clone(),
                        color: self.base_color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    });
                }
                if e > s {
                    runs.push(TextRun {
                        len: e - s,
                        font: self.mono_font.clone(),
                        color: *color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    });
                    cursor = e;
                }
            }
            if cursor < text.len() {
                runs.push(TextRun {
                    len: text.len() - cursor,
                    font: self.mono_font.clone(),
                    color: self.base_color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
            return runs;
        }

        let mut runs = Vec::with_capacity(self.projected.runs.len().max(1));
        for prun in &self.projected.runs {
            let len = prun.display_range.len();
            if len == 0 {
                continue;
            }
            let st: &InlineStyle = &prun.style;
            let mut font = if st.code || st.math {
                self.mono_font.clone()
            } else {
                self.font.clone()
            };
            if st.bold {
                font.weight = FontWeight::BOLD;
            }
            if st.italic {
                font.style = FontStyle::Italic;
            }
            let color = if st.is_marker {
                self.marker_color
            } else if st.link_url.is_some() || st.math {
                self.link_color
            } else {
                self.base_color
            };
            let has_find = self.find_highlights.iter().any(|fr| {
                prun.buffer_range.start < fr.end && prun.buffer_range.end > fr.start
            });
            let bg = if has_find {
                Some(self.find_highlight_bg)
            } else if st.highlight {
                Some(self.highlight_bg)
            } else if st.code || st.math {
                Some(self.inline_code_bg)
            } else {
                None
            };
            let is_marked = self.marked_range.as_ref().is_some_and(|mr| {
                prun.buffer_range.start < mr.end && prun.buffer_range.end > mr.start
            });
            let underline = if is_marked {
                Some(UnderlineStyle {
                    thickness: px(1.5),
                    color: Some(self.caret_color),
                    wavy: false,
                })
            } else if st.link_url.is_some() {
                Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(self.link_color),
                    wavy: false,
                })
            } else {
                None
            };
            let strikethrough = if st.strikethrough {
                Some(StrikethroughStyle {
                    thickness: px(1.2),
                    color: None,
                })
            } else {
                None
            };
            runs.push(TextRun {
                len,
                font,
                color,
                background_color: bg,
                underline,
                strikethrough,
            });
        }

        if runs.is_empty() {
            runs.push(TextRun {
                len: text.len(),
                font: self.font.clone(),
                color: self.base_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        runs
    }
}

impl Element for LiveLineElement {
    type RequestLayoutState = LiveLineLayoutState;
    type PrepaintState = LiveLinePrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();

        let (text, runs, is_placeholder) = if self.projected.display_text.is_empty() {
            if let Some(ph) = &self.placeholder {
                (
                    ph.clone(),
                    vec![TextRun {
                        len: ph.len(),
                        font: self.font.clone(),
                        color: self.muted_color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    true,
                )
            } else {
                (SharedString::from(""), Vec::new(), false)
            }
        } else {
            let t = SharedString::from(self.projected.display_text.clone());
            let r = self.build_runs(&self.projected.display_text);
            (t, r, false)
        };

        let line_height = self.line_height;
        let font_size = self.font_size;
        let shared_lines = Rc::new(RefCell::new(SmallVec::<[WrappedLine; 1]>::new()));
        let shared_clone = shared_lines.clone();

        let text_for_prepaint = text.clone();
        let runs_for_prepaint = runs.clone();

        let layout_id = window.request_measured_layout(
            style,
            move |known_dims, available, window, _| {
                let wrap_width = known_dims.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });

                if text.is_empty() {
                    return size(wrap_width.unwrap_or(px(400.0)), line_height);
                }

                let wrapped = window
                    .text_system()
                    .shape_text(text.clone(), font_size, &runs, wrap_width, None)
                    .unwrap_or_default();
                let mut total_h = px(0.0);
                for line in &wrapped {
                    total_h += line.size(line_height).height;
                }
                let final_h = total_h.max(line_height);
                *shared_clone.borrow_mut() = wrapped;
                size(wrap_width.unwrap_or(px(400.0)), final_h)
            },
        );

        let _ = (text_for_prepaint, runs_for_prepaint);
        (
            layout_id,
            LiveLineLayoutState {
                shared_lines,
                is_placeholder,
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout_state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let mut wrapped_lines = std::mem::take(&mut *layout_state.shared_lines.borrow_mut());
        if wrapped_lines.is_empty() {
            if layout_state.is_placeholder {
                if let Some(ph) = &self.placeholder {
                    let runs = vec![TextRun {
                        len: ph.len(),
                        font: self.font.clone(),
                        color: self.muted_color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }];
                    wrapped_lines = window
                        .text_system()
                        .shape_text(ph.clone(), self.font_size, &runs, Some(bounds.size.width), None)
                        .unwrap_or_default();
                }
            } else if !self.projected.display_text.is_empty() {
                let t = SharedString::from(self.projected.display_text.clone());
                let r = self.build_runs(&self.projected.display_text);
                wrapped_lines = window
                    .text_system()
                    .shape_text(t, self.font_size, &r, Some(bounds.size.width), None)
                    .unwrap_or_default();
            }
        }
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        let is_focused = focus_handle.is_focused(window);

        self.records.borrow_mut().push(LineLayoutRecord {
            line_index: self.line_index,
            buffer_range: self.projected.buffer_range.clone(),
            projected: self.projected.clone(),
            bounds,
            line_height: self.line_height,
            wrapped_lines: wrapped_lines.clone(),
        });

        let mut selection_quads = Vec::new();
        let line_buf = &self.projected.buffer_range;
        if !self.selection_range.is_empty()
            && self.selection_range.start <= line_buf.end
            && self.selection_range.end >= line_buf.start
        {
            let sel_s = self.selection_range.start.max(line_buf.start);
            let sel_e = self.selection_range.end.min(line_buf.end);
            let ds = self.projected.buffer_to_display(sel_s);
            let de = self.projected.buffer_to_display(sel_e);
            let extends_past_eol = self.selection_range.end > line_buf.end;

            if let Some(wl) = wrapped_lines.first() {
                let p1 = wl.position_for_index(ds, self.line_height).unwrap_or_default();
                let p2 = wl.position_for_index(de, self.line_height).unwrap_or(p1);
                if f32::from(p1.y - p2.y).abs() < 1.0 {
                    let right_x = if extends_past_eol {
                        bounds.right()
                    } else {
                        bounds.left() + p2.x
                    };
                    selection_quads.push(fill(
                        Bounds::from_corners(
                            point(bounds.left() + p1.x, bounds.top() + p1.y),
                            point(right_x.max(bounds.left() + p1.x + px(4.0)), bounds.top() + p1.y + self.line_height),
                        ),
                        self.selection_bg,
                    ));
                } else {
                    // Multi-row wrapped selection
                    selection_quads.push(fill(
                        Bounds::from_corners(
                            point(bounds.left() + p1.x, bounds.top() + p1.y),
                            point(bounds.right(), bounds.top() + p1.y + self.line_height),
                        ),
                        self.selection_bg,
                    ));
                    let mut y = p1.y + self.line_height;
                    while y + px(1.0) < p2.y {
                        selection_quads.push(fill(
                            Bounds::from_corners(
                                point(bounds.left(), bounds.top() + y),
                                point(bounds.right(), bounds.top() + y + self.line_height),
                            ),
                            self.selection_bg,
                        ));
                        y += self.line_height;
                    }
                    let last_right = if extends_past_eol {
                        bounds.right()
                    } else {
                        bounds.left() + p2.x
                    };
                    selection_quads.push(fill(
                        Bounds::from_corners(
                            point(bounds.left(), bounds.top() + p2.y),
                            point(last_right, bounds.top() + p2.y + self.line_height),
                        ),
                        self.selection_bg,
                    ));
                }
            } else if extends_past_eol {
                selection_quads.push(fill(
                    Bounds::new(bounds.origin, size(px(10.0), self.line_height)),
                    self.selection_bg,
                ));
            }
        }

        let caret_quad = if self.is_caret_line && is_focused && self.selection_range.is_empty() {
            let disp = self.projected.buffer_to_display(self.caret_offset);
            let pos = if !layout_state.is_placeholder {
                wrapped_lines
                    .first()
                    .and_then(|wl| wl.position_for_index(disp, self.line_height))
                    .unwrap_or_default()
            } else {
                Point::default()
            };
            Some(fill(
                Bounds::new(
                    point(bounds.left() + pos.x, bounds.top() + pos.y + px(2.0)),
                    size(px(2.0), (self.line_height - px(4.0)).max(px(12.0))),
                ),
                self.caret_color,
            ))
        } else {
            None
        };

        LiveLinePrepaintState {
            wrapped_lines,
            selection_quads,
            caret_quad,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.is_caret_line {
            let focus_handle = self.editor.read(cx).focus_handle.clone();
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.editor.clone()),
                cx,
            );
        }

        for quad in prepaint.selection_quads.drain(..) {
            window.paint_quad(quad);
        }

        let mut origin = bounds.origin;
        for wl in &prepaint.wrapped_lines {
            let _ = wl.paint_background(
                origin,
                self.line_height,
                TextAlign::Left,
                Some(bounds),
                window,
                cx,
            );
            let _ = wl.paint(
                origin,
                self.line_height,
                TextAlign::Left,
                Some(bounds),
                window,
                cx,
            );
            origin.y += wl.size(self.line_height).height;
        }

        if let Some(caret) = prepaint.caret_quad.take() {
            window.paint_quad(caret);
        }
    }
}
