use crate::actions::*;
use crate::html_render::{HtmlRenderer, render_inline_markup_text};
use crate::icons::{UiIcon, ui_icon};
use crate::image_fast::fast_local_img;
use crate::math_render::{MathElement, math_serif_font};
use crate::syntax::SyntaxEngine;
use crate::text_input::{SimpleInputEvent, SimpleTextInput};
use crate::theme_ext::RgbaExt;
use gpui::{
    App, AvailableSpace, Bounds, ClipboardEntry, ClipboardItem, Context, CursorStyle, Element,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, ExternalPaths,
    FocusHandle, Focusable, Font, FontStyle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, InteractiveElement, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ScrollHandle, SharedString,
    StrikethroughStyle, Style, Subscription, TextAlign, TextRun, UTF16Selection, UnderlineStyle,
    Window, WrappedLine, div, fill, point, prelude::*, px, relative, size,
};
use smallvec::SmallVec;
use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use unicode_width::UnicodeWidthStr;
use zeroview_core::{
    BlockKind, CoalesceKind, Document, FindMatch, HtmlAlign, HtmlNode, InlineStyle, MarkdownBlock,
    ProjectedLine, TableAlign, TableModel, ViewMode, parse_html_nodes,
};
use zeroview_export::{import_image_file, is_image_path, resolve_image_path, save_rgba_png};
use zeroview_theme::Theme;
use zeroview_workspace::AppConfig;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveTableCell {
    pub block_ix: usize,
    pub is_header: bool,
    pub row_ix: usize,
    pub col_ix: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveTableSource {
    pub start_line: usize,
    pub end_line: usize,
    pub known_total_lines: usize,
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingScroll {
    TopOfBlock(usize),
    EnsureBlockVisible(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ModeSwitchAnchor {
    Top,
    Bottom,
    CursorLine {
        line_idx: usize,
        block_ix: usize,
        rel_y: f32,
        frac_in_block: f32,
    },
    ViewportTop {
        block_ix: usize,
        frac_in_block: f32,
        top_line_idx: Option<(usize, f32)>,
    },
}

/// Computes the clamped negative `offset.y` placing `target_unscrolled_y` at `vp_top + rel_y`.
fn resolve_anchor_scroll_offset(
    target_unscrolled_y: f32,
    vp_top: f32,
    rel_y: f32,
    max_scroll: f32,
) -> f32 {
    let desired_scrolled = (target_unscrolled_y - vp_top - rel_y).clamp(0.0, max_scroll.max(0.0));
    -desired_scrolled
}

fn table_row_line_index(block: &MarkdownBlock, cell: ActiveTableCell) -> usize {
    if cell.is_header {
        block.line_range.start
    } else {
        (block.line_range.start + 2 + cell.row_ix).min(block.line_range.end.saturating_sub(1))
    }
}

fn table_cell_fraction(block: &MarkdownBlock, cell: ActiveTableCell) -> f32 {
    let total_visual = match &block.kind {
        BlockKind::Table { model, .. } => (model.rows.len() + 1).max(1),
        _ => block.line_range.len().max(1),
    };
    let visual_ix = if cell.is_header { 0 } else { cell.row_ix + 1 };
    (visual_ix as f32 / total_visual as f32).clamp(0.0, 1.0)
}

fn block_fraction_for_line(block: &MarkdownBlock, line_idx: usize) -> f32 {
    if let BlockKind::Table { model, .. } = &block.kind {
        let total_visual = (model.rows.len() + 1).max(1);
        let visual_ix = if line_idx <= block.line_range.start + 1 {
            0
        } else {
            (line_idx - (block.line_range.start + 2) + 1).min(model.rows.len())
        };
        return (visual_ix as f32 / total_visual as f32).clamp(0.0, 1.0);
    }
    let len = block.line_range.len().max(1);
    ((line_idx.saturating_sub(block.line_range.start)) as f32 / len as f32).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug)]
struct ScrollbarDrag {
    grab_offset_in_thumb: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ScrollbarGeometry {
    view_h: f32,
    max_scroll: f32,
    offset_y: f32,
    track_pad_y: f32,
    track_h: f32,
    thumb_top: f32,
    thumb_h: f32,
    thumb_travel: f32,
}

impl ScrollbarGeometry {
    /// Computes thumb size and vertical offset metrics for a scrollable viewport.
    fn compute(view_h: f32, max_scroll: f32, offset_y: f32) -> Option<Self> {
        if view_h <= 1.0 || max_scroll <= 1.0 {
            return None;
        }
        let track_pad_y = 6.0_f32;
        let track_h = (view_h - track_pad_y * 2.0).max(1.0);
        let total_h = view_h + max_scroll;
        let thumb_h = ((view_h / total_h) * track_h).clamp(28.0_f32.min(track_h), track_h);
        let thumb_travel = (track_h - thumb_h).max(0.0);
        let scrolled = (-offset_y).clamp(0.0, max_scroll);
        let ratio = (scrolled / max_scroll).clamp(0.0, 1.0);
        let thumb_top = ratio * thumb_travel;
        Some(Self {
            view_h,
            max_scroll,
            offset_y,
            track_pad_y,
            track_h,
            thumb_top,
            thumb_h,
            thumb_travel,
        })
    }

    fn from_scroll_handle(handle: &ScrollHandle) -> Option<Self> {
        Self::compute(
            f32::from(handle.bounds().size.height),
            f32::from(handle.max_offset().height),
            f32::from(handle.offset().y),
        )
    }

    fn snapshot(&self) -> (f32, f32, f32) {
        let scrolled = (-self.offset_y).clamp(0.0, self.max_scroll);
        (self.view_h, self.max_scroll, -scrolled)
    }

    fn snapshot_of(handle: &ScrollHandle) -> (f32, f32, f32) {
        Self::from_scroll_handle(handle)
            .map(|g| g.snapshot())
            .unwrap_or((0.0, 0.0, 0.0))
    }

    fn contains_thumb_y(&self, local_y: f32) -> bool {
        local_y >= self.thumb_top && local_y <= self.thumb_top + self.thumb_h
    }

    fn scroll_offset_for_pointer_y(&self, local_y: f32, grab_offset: f32) -> f32 {
        if self.thumb_travel <= 0.0 || self.max_scroll <= 0.0 {
            return 0.0;
        }
        let new_thumb_top = (local_y - grab_offset).clamp(0.0, self.thumb_travel);
        let ratio = (new_thumb_top / self.thumb_travel).clamp(0.0, 1.0);
        -(ratio * self.max_scroll)
    }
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
    pub active_table_cell: Option<ActiveTableCell>,
    pub table_cell_input: Entity<SimpleTextInput>,
    pub active_source_block: Option<usize>,
    pub active_table_source: Option<ActiveTableSource>,
    pub toggled_html_details: HashSet<u64>,
    pending_scroll: Option<PendingScroll>,
    pending_mode_anchor: Rc<Cell<Option<ModeSwitchAnchor>>>,
    last_block_to_child: Rc<RefCell<Vec<usize>>>,
    scrollbar_drag: Option<ScrollbarDrag>,
    rendered_scroll_metrics: Rc<Cell<(f32, f32, f32)>>,
    html_ast_cache: RefCell<HashMap<u64, (String, Rc<Vec<HtmlNode>>)>>,
    live_shape_cache: Rc<RefCell<HashMap<LiveShapeKey, CachedShapedLine>>>,
    _sub: Subscription,
}

impl MarkdownEditor {
    pub fn new(doc: Document, theme: Theme, config: AppConfig, cx: &mut Context<Self>) -> Self {
        let table_cell_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("", cx);
            inp.set_multiline_wrap(true);
            inp.apply_theme(&theme);
            inp
        });
        let sub = cx.subscribe(&table_cell_input, |this, _, event, cx| match event {
            SimpleInputEvent::Changed(new_text) => {
                this.commit_active_table_cell(new_text, cx);
            }
            SimpleInputEvent::Submitted(_) => {
                this.advance_table_cell_row(cx);
            }
        });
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
            active_table_cell: None,
            table_cell_input,
            active_source_block: None,
            active_table_source: None,
            toggled_html_details: HashSet::new(),
            pending_scroll: None,
            pending_mode_anchor: Rc::new(Cell::new(None)),
            last_block_to_child: Rc::new(RefCell::new(Vec::new())),
            scrollbar_drag: None,
            rendered_scroll_metrics: Rc::new(Cell::new((0.0, 0.0, 0.0))),
            html_ast_cache: RefCell::new(HashMap::new()),
            live_shape_cache: Rc::new(RefCell::new(HashMap::new())),
            _sub: sub,
        }
    }

    fn cached_html_nodes(&self, raw: &str) -> Rc<Vec<HtmlNode>> {
        let mut hasher = DefaultHasher::new();
        raw.hash(&mut hasher);
        let key = hasher.finish();
        if let Some((cached_raw, nodes)) = self.html_ast_cache.borrow().get(&key) {
            if cached_raw == raw {
                return Rc::clone(nodes);
            }
        }
        let nodes = Rc::new(parse_html_nodes(raw));
        let mut cache = self.html_ast_cache.borrow_mut();
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(key, (raw.to_string(), Rc::clone(&nodes)));
        nodes
    }

    pub fn apply_theme(&mut self, theme: Theme, config: AppConfig, cx: &mut Context<Self>) {
        self.theme = theme.clone();
        self.config = config;
        self.table_cell_input
            .update(cx, |i, _| i.apply_theme(&theme));
    }

    fn commit_active_table_cell(&mut self, new_text: &str, cx: &mut Context<Self>) {
        let Some(cell) = self.active_table_cell else {
            return;
        };
        let Some(block) = self.doc.blocks.get(cell.block_ix).cloned() else {
            return;
        };
        if let BlockKind::Table { mut model, .. } = block.kind {
            let sanitized = new_text.replace(['\r', '\n'], " ").replace('|', "\\|");
            if cell.is_header {
                if let Some(slot) = model.headers.get_mut(cell.col_ix) {
                    *slot = sanitized;
                }
            } else if let Some(row) = model.rows.get_mut(cell.row_ix) {
                if let Some(slot) = row.get_mut(cell.col_ix) {
                    *slot = sanitized;
                }
            }
            if self.doc.update_table_block(cell.block_ix, &model) {
                cx.emit(EditorEvent::DocumentChanged);
                cx.notify();
            }
        }
    }

    fn focus_table_cell(
        &mut self,
        cell: ActiveTableCell,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(block) = self.doc.blocks.get(cell.block_ix).cloned() else {
            return;
        };
        if let BlockKind::Table { model, .. } = block.kind {
            let text = if cell.is_header {
                model.headers.get(cell.col_ix).cloned().unwrap_or_default()
            } else {
                model
                    .rows
                    .get(cell.row_ix)
                    .and_then(|r| r.get(cell.col_ix))
                    .cloned()
                    .unwrap_or_default()
            };
            self.active_table_cell = Some(cell);
            self.doc.set_cursor(block.range.start, false);
            self.table_cell_input.update(cx, |i, cx| {
                i.set_text(text.replace("\\|", "|"), cx);
            });
            window.focus(&self.table_cell_input.read(cx).focus_handle);
            cx.notify();
        }
    }

    fn advance_table_cell_row(&mut self, cx: &mut Context<Self>) {
        let Some(mut cell) = self.active_table_cell else {
            return;
        };
        let Some(block) = self.doc.blocks.get(cell.block_ix).cloned() else {
            return;
        };
        if let BlockKind::Table { mut model, .. } = block.kind {
            if cell.is_header {
                if model.rows.is_empty() {
                    model.insert_row(0);
                    let _ = self.doc.update_table_block(cell.block_ix, &model);
                }
                cell.is_header = false;
                cell.row_ix = 0;
            } else if cell.row_ix + 1 < model.rows.len() {
                cell.row_ix += 1;
            } else {
                model.insert_row(model.rows.len());
                let _ = self.doc.update_table_block(cell.block_ix, &model);
                cell.row_ix = model.rows.len().saturating_sub(1);
            }
            let text = model
                .rows
                .get(cell.row_ix)
                .and_then(|r| r.get(cell.col_ix))
                .cloned()
                .unwrap_or_default();
            self.active_table_cell = Some(cell);
            self.table_cell_input
                .update(cx, |i, cx| i.set_text(text.replace("\\|", "|"), cx));
            cx.emit(EditorEvent::DocumentChanged);
            cx.notify();
        }
    }

    fn move_table_cell_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cell) = self.active_table_cell else {
            return;
        };
        let Some(block) = self.doc.blocks.get(cell.block_ix).cloned() else {
            return;
        };
        if let BlockKind::Table { mut model, .. } = block.kind {
            let cols = model.col_count().max(1);
            let total_rows = 1 + model.rows.len();
            let cur_row = if cell.is_header { 0 } else { cell.row_ix + 1 };
            let flat = cur_row * cols + cell.col_ix;
            let total_cells = total_rows * cols;
            let next_flat = if forward {
                if flat + 1 < total_cells {
                    flat + 1
                } else {
                    model.insert_row(model.rows.len());
                    let _ = self.doc.update_table_block(cell.block_ix, &model);
                    cx.emit(EditorEvent::DocumentChanged);
                    flat + 1
                }
            } else {
                flat.saturating_sub(1)
            };
            let nr = next_flat / cols;
            let nc = next_flat % cols;
            let next_cell = ActiveTableCell {
                block_ix: cell.block_ix,
                is_header: nr == 0,
                row_ix: nr.saturating_sub(1),
                col_ix: nc,
            };
            self.focus_table_cell(next_cell, window, cx);
        }
    }

    pub fn jump_to_byte(&mut self, byte_offset: usize, cx: &mut Context<Self>) {
        self.active_table_cell = None;
        self.active_table_source = None;
        self.active_source_block = None;
        self.doc.set_cursor(byte_offset, false);
        let target_block = self.doc.active_block_index().unwrap_or(0);
        self.pending_scroll = Some(PendingScroll::TopOfBlock(target_block));
        cx.notify();
    }

    pub fn scroll_to_cursor(&mut self) {
        if let Some(block_ix) = self.doc.active_block_index() {
            self.pending_scroll = Some(PendingScroll::EnsureBlockVisible(block_ix));
        }
    }

    fn bounds_for_block(&self, block_ix: usize) -> Option<Bounds<Pixels>> {
        let child_ix = self.last_block_to_child.borrow().get(block_ix).copied()?;
        self.scroll_handle.bounds_for_item(child_ix)
    }

    /// Snapshots the visible viewport anchor (preferring the on-screen cursor line,
    /// otherwise the topmost visible block/line) so toggling Source <-> LivePreview
    /// lands at the matching document position.
    fn capture_mode_switch_anchor(&self) -> Option<ModeSwitchAnchor> {
        let vp = self.scroll_handle.bounds();
        let vp_h = f32::from(vp.size.height);
        if vp_h <= 1.0 {
            return None;
        }
        let vp_top = f32::from(vp.top());
        let vp_bot = vp_top + vp_h;
        let max_scroll = f32::from(self.scroll_handle.max_offset().height);
        let offset_y = f32::from(self.scroll_handle.offset().y);
        let scrolled = (-offset_y).clamp(0.0, max_scroll);
        let max_rel_y = (vp_h - 24.0).max(0.0);

        if let Some(cell) = self.active_table_cell {
            if let Some(block) = self.doc.blocks.get(cell.block_ix) {
                let line_idx = table_row_line_index(block, cell);
                let frac_in_block = table_cell_fraction(block, cell);
                if let Some(item_b) = self.bounds_for_block(cell.block_ix) {
                    let est_y = f32::from(item_b.top())
                        + offset_y
                        + frac_in_block * f32::from(item_b.size.height);
                    if est_y >= vp_top - 8.0 && est_y <= vp_bot + 8.0 {
                        return Some(ModeSwitchAnchor::CursorLine {
                            line_idx,
                            block_ix: cell.block_ix,
                            rel_y: (est_y - vp_top).clamp(0.0, max_rel_y),
                            frac_in_block,
                        });
                    }
                }
            }
        } else if let Some((line_top, line_bot)) = self.current_cursor_line_band() {
            let t = f32::from(line_top);
            let b = f32::from(line_bot);
            if b >= vp_top && t <= vp_bot {
                let line_idx = self.doc.cursor_line();
                let block_ix = self.doc.active_block_index().unwrap_or(0);
                let frac_in_block = self
                    .doc
                    .blocks
                    .get(block_ix)
                    .map(|blk| block_fraction_for_line(blk, line_idx))
                    .unwrap_or(0.0);
                return Some(ModeSwitchAnchor::CursorLine {
                    line_idx,
                    block_ix,
                    rel_y: (t - vp_top).clamp(0.0, max_rel_y),
                    frac_in_block,
                });
            }
        } else if let Some(block_ix) = self.doc.active_block_index() {
            if let (Some(block), Some(item_b)) = (
                self.doc.blocks.get(block_ix),
                self.bounds_for_block(block_ix),
            ) {
                let screen_top = f32::from(item_b.top()) + offset_y;
                let screen_bot = f32::from(item_b.bottom()) + offset_y;
                if screen_bot >= vp_top && screen_top <= vp_bot {
                    let line_idx = self.doc.cursor_line();
                    let frac_in_block = block_fraction_for_line(block, line_idx);
                    let est_y = screen_top + frac_in_block * f32::from(item_b.size.height);
                    if est_y >= vp_top - 8.0 && est_y <= vp_bot + 8.0 {
                        return Some(ModeSwitchAnchor::CursorLine {
                            line_idx,
                            block_ix,
                            rel_y: (est_y - vp_top).clamp(0.0, max_rel_y),
                            frac_in_block,
                        });
                    }
                }
            }
        }

        if scrolled <= 1.0 {
            return Some(ModeSwitchAnchor::Top);
        }
        if max_scroll > 1.0 && scrolled >= max_scroll - 2.0 {
            return Some(ModeSwitchAnchor::Bottom);
        }

        let records = self.line_records.borrow();
        for (block_ix, block) in self.doc.blocks.iter().enumerate() {
            let Some(item_b) = self.bounds_for_block(block_ix) else {
                continue;
            };
            let screen_top = f32::from(item_b.top()) + offset_y;
            let screen_bot = f32::from(item_b.bottom()) + offset_y;
            if screen_bot > vp_top + 2.0 {
                let item_h = f32::from(item_b.size.height).max(1.0);
                let frac_in_block = ((vp_top - screen_top) / item_h).clamp(0.0, 1.0);
                let top_line_idx = records
                    .iter()
                    .find(|r| {
                        r.line_index >= block.line_range.start
                            && r.line_index < block.line_range.end
                            && f32::from(r.bounds.bottom()) > vp_top + 2.0
                    })
                    .map(|r| {
                        let lh = f32::from(r.bounds.size.height).max(1.0);
                        let fl = ((vp_top - f32::from(r.bounds.top())) / lh).clamp(0.0, 1.0);
                        (r.line_index, fl)
                    });
                return Some(ModeSwitchAnchor::ViewportTop {
                    block_ix,
                    frac_in_block,
                    top_line_idx,
                });
            }
        }

        Some(ModeSwitchAnchor::Bottom)
    }

    pub fn toggle_view_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.capture_mode_switch_anchor();
        if let Some(cell) = self.active_table_cell.take() {
            if let Some(block) = self.doc.blocks.get(cell.block_ix) {
                let target_line = table_row_line_index(block, cell);
                let line_start = self.doc.buffer.line_byte_range(target_line).start;
                self.doc.set_cursor(line_start, false);
            }
            window.focus(&self.focus_handle);
        }
        self.active_table_source = None;
        self.active_source_block = None;
        self.doc.toggle_view_mode();
        self.pending_scroll = None;
        self.pending_mode_anchor.set(anchor);
        cx.notify();
    }

    fn scrollbar_geometry(&self) -> Option<ScrollbarGeometry> {
        ScrollbarGeometry::from_scroll_handle(&self.scroll_handle)
    }

    pub fn handle_scrollbar_drag_move(
        &mut self,
        pointer_y: Pixels,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.scrollbar_drag else {
            return false;
        };
        if let Some(geom) = self.scrollbar_geometry() {
            self.apply_scrollbar_drag(pointer_y, &geom, drag.grab_offset_in_thumb);
            cx.notify();
        }
        true
    }

    pub fn end_scrollbar_drag(&mut self, cx: &mut Context<Self>) {
        if self.scrollbar_drag.take().is_some() {
            cx.notify();
        }
    }

    fn scrollbar_local_y(&self, pointer_y: Pixels, geom: &ScrollbarGeometry) -> f32 {
        let vp_top = self.scroll_handle.bounds().top();
        f32::from(pointer_y - vp_top) - geom.track_pad_y
    }

    fn apply_scrollbar_drag(&self, pointer_y: Pixels, geom: &ScrollbarGeometry, grab_offset: f32) {
        let local_y = self.scrollbar_local_y(pointer_y, geom);
        let new_y = geom.scroll_offset_for_pointer_y(local_y, grab_offset);
        let cur_x = self.scroll_handle.offset().x;
        self.scroll_handle.set_offset(point(cur_x, px(new_y)));
    }

    fn current_cursor_line_band(&self) -> Option<(Pixels, Pixels)> {
        let cur_line = self.doc.cursor_line();
        let records = self.line_records.borrow();
        let rec = records.iter().find(|r| r.line_index == cur_line)?;
        if let Some(wl) = rec.wrapped_lines.first() {
            let disp = rec.projected.buffer_to_display(self.doc.cursor_byte());
            if let Some(pt) = wl.position_for_index(disp, rec.line_height) {
                let top = rec.bounds.top() + pt.y;
                return Some((top, top + rec.line_height));
            }
        }
        Some((rec.bounds.top(), rec.bounds.bottom()))
    }

    fn ensure_block_or_cursor_visible(
        &self,
        child_ix: usize,
        prev_cursor_band: Option<(Pixels, Pixels)>,
    ) {
        let vp = self.scroll_handle.bounds();
        let vp_h = f32::from(vp.size.height);
        if vp_h > 1.0 {
            if let Some(item_b) = self.scroll_handle.bounds_for_item(child_ix) {
                if f32::from(item_b.size.height) > vp_h - 16.0 {
                    if let Some((line_top, line_bot)) = prev_cursor_band {
                        let offset = self.scroll_handle.offset();
                        let margin = px(18.0);
                        if line_top < vp.top() + margin {
                            let delta = (vp.top() + margin) - line_top;
                            self.scroll_handle
                                .set_offset(point(offset.x, offset.y + delta));
                        } else if line_bot > vp.bottom() - margin {
                            let delta = (vp.bottom() - margin) - line_bot;
                            self.scroll_handle
                                .set_offset(point(offset.x, offset.y + delta));
                        }
                        return;
                    }
                    // For large non-LineLayout blocks (e.g. visual tables), avoid snapping back
                    // to the top if part of the block is already visible in the viewport.
                    let cur_y = self.scroll_handle.offset().y;
                    let visible_top = item_b.top() + cur_y;
                    let visible_bot = item_b.bottom() + cur_y;
                    if visible_bot > vp.top() && visible_top < vp.bottom() {
                        return;
                    }
                }
            }
        }
        self.scroll_handle.scroll_to_item(child_ix);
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

    fn sync_active_table_source_lines(&mut self) {
        let Some(src) = &mut self.active_table_source else {
            return;
        };
        let cur_total = self.doc.buffer.len_lines().max(1);
        let delta = cur_total as isize - src.known_total_lines as isize;
        if delta != 0 {
            let cur_line = self.doc.cursor_line();
            if cur_line < src.start_line {
                src.start_line = (src.start_line as isize + delta).max(0) as usize;
                src.end_line =
                    (src.end_line as isize + delta).max(src.start_line as isize + 1) as usize;
            } else {
                src.end_line = (src.end_line as isize + delta)
                    .clamp(src.start_line as isize + 1, cur_total as isize)
                    as usize;
            }
            src.known_total_lines = cur_total;
        }
        if src.start_line >= cur_total {
            self.active_table_source = None;
        }
    }

    fn emit_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_active_table_source_lines();
        self.preferred_x = None;
        cx.emit(EditorEvent::DocumentChanged);
        self.scroll_to_cursor();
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

        self.finish_cursor_move(target_offset, extend, false, cx);
    }

    fn finish_cursor_move(
        &mut self,
        offset: usize,
        extend: bool,
        clear_preferred_x: bool,
        cx: &mut Context<Self>,
    ) {
        if clear_preferred_x {
            self.preferred_x = None;
        }
        self.doc.set_cursor(offset, extend);
        self.scroll_to_cursor();
        cx.notify();
    }

    // --- Action handlers ---

    fn on_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        let target = if self.doc.selection.is_collapsed() {
            self.doc.buffer.prev_grapheme(self.doc.cursor_byte())
        } else {
            self.doc.selection.range().start
        };
        self.finish_cursor_move(target, false, true, cx);
    }

    fn on_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        let target = if self.doc.selection.is_collapsed() {
            self.doc.buffer.next_grapheme(self.doc.cursor_byte())
        } else {
            self.doc.selection.range().end
        };
        self.finish_cursor_move(target, false, true, cx);
    }

    fn on_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, false, cx);
    }

    fn on_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, false, cx);
    }

    fn on_select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        let prev = self.doc.buffer.prev_grapheme(self.doc.cursor_byte());
        self.finish_cursor_move(prev, true, true, cx);
    }

    fn on_select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        let next = self.doc.buffer.next_grapheme(self.doc.cursor_byte());
        self.finish_cursor_move(next, true, true, cx);
    }

    fn on_select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, true, cx);
    }

    fn on_select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, true, cx);
    }

    fn on_home(&mut self, _: &MoveHome, _: &mut Window, cx: &mut Context<Self>) {
        let start = self.doc.buffer.line_byte_range(self.doc.cursor_line()).start;
        self.finish_cursor_move(start, false, true, cx);
    }

    fn on_end(&mut self, _: &MoveEnd, _: &mut Window, cx: &mut Context<Self>) {
        let end = self.doc.buffer.line_byte_range(self.doc.cursor_line()).end;
        self.finish_cursor_move(end, false, true, cx);
    }

    fn on_select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        let start = self.doc.buffer.line_byte_range(self.doc.cursor_line()).start;
        self.finish_cursor_move(start, true, true, cx);
    }

    fn on_select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        let end = self.doc.buffer.line_byte_range(self.doc.cursor_line()).end;
        self.finish_cursor_move(end, true, true, cx);
    }

    fn on_word_left(&mut self, _: &MoveWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        let prev = self.doc.buffer.prev_word(self.doc.cursor_byte());
        self.finish_cursor_move(prev, false, true, cx);
    }

    fn on_word_right(&mut self, _: &MoveWordRight, _: &mut Window, cx: &mut Context<Self>) {
        let next = self.doc.buffer.next_word(self.doc.cursor_byte());
        self.finish_cursor_move(next, false, true, cx);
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

    fn on_tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            self.move_table_cell_tab(true, window, cx);
            return;
        }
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

    fn on_shift_tab(&mut self, _: &ShiftTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            self.move_table_cell_tab(false, window, cx);
            return;
        }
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
        self.active_table_cell = None;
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
        let click_line = self.doc.buffer.byte_to_line(offset);
        if let Some(src) = self.active_table_source {
            if click_line < src.start_line || click_line >= src.end_line {
                self.active_table_source = None;
            }
        }
        if let Some(sb_ix) = self.active_source_block {
            let keep = self
                .doc
                .blocks
                .get(sb_ix)
                .is_some_and(|b| offset >= b.range.start && offset <= b.range.end);
            if !keep {
                self.active_source_block = None;
            }
        }
        self.doc.set_cursor(offset, event.modifiers.shift);
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.handle_scrollbar_drag_move(event.position.y, cx) {
            return;
        }
        if self.is_selecting {
            let offset = self.hit_test(event.position);
            self.doc.set_cursor(offset, true);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.is_selecting = false;
        self.end_scrollbar_drag(cx);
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

    #[allow(clippy::too_many_arguments)]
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
        self.make_live_line_opts(
            line_index,
            prefix_len,
            hide_prefix,
            inline_parse_rel,
            font,
            font_size,
            base_color,
            code_hl,
            placeholder,
            false,
            true,
            false,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn make_raw_line(
        &self,
        line_index: usize,
        font: Font,
        font_size: f32,
        base_color: Hsla,
        code_hl: Option<Vec<(Range<usize>, Hsla)>>,
        placeholder: Option<SharedString>,
        cx: &Context<Self>,
    ) -> LiveLineElement {
        self.make_live_line_opts(
            line_index,
            0,
            false,
            0,
            font,
            font_size,
            base_color,
            code_hl,
            placeholder,
            false,
            false,
            true,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn make_live_line_opts(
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
        reveal_prefix_on_cursor: bool,
        reveal_inline_on_cursor: bool,
        force_source: bool,
        cx: &Context<Self>,
    ) -> LiveLineElement {
        let line_range = self.doc.buffer.line_byte_range(line_index);
        let line_text = self.doc.buffer.line_text(line_index);
        let source_mode = force_source || self.doc.view_mode == ViewMode::Source;
        let projected = ProjectedLine::project_live(
            &line_text,
            line_range.start,
            prefix_len,
            hide_prefix,
            &self.doc.selection,
            source_mode,
            inline_parse_rel,
            reveal_prefix_on_cursor,
            reveal_inline_on_cursor,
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
            shape_cache: self.live_shape_cache.clone(),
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
                        .min_w_0()
                        .flex()
                        .flex_col()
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
                    .min_w_0()
                    .flex()
                    .flex_col()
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
                if self.active_source_block == Some(block_ix) {
                    let mut box_el = div()
                        .w_full()
                        .min_w_0()
                        .my_2()
                        .p_3()
                        .rounded_md()
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border.gpui())
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .text_color(self.theme.colors.text_muted.gpui())
                                .child("YAML Frontmatter")
                                .child(
                                    div()
                                        .id(("fm-done", block_ix))
                                        .px_2()
                                        .py(px(1.0))
                                        .rounded(px(3.0))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(self.theme.colors.border_subtle.gpui()))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.active_source_block = None;
                                            cx.notify();
                                        }))
                                        .child("收起"),
                                ),
                        );
                    for line_idx in block.line_range.clone() {
                        box_el = box_el.child(self.make_raw_line(
                            line_idx,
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
                        .w_full()
                        .min_w_0()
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
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle);
                            this.active_source_block = Some(block_ix);
                            this.doc.set_cursor(first_byte, false);
                            cx.notify();
                        }))
                        .child("YAML Frontmatter (点击编辑)")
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
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .pt(px(if *level == 1 { 20.0 } else if *level == 2 { 16.0 } else { 12.0 }))
                    .pb(px(if show_border { 6.0 } else { 2.0 }))
                    .mb(px(8.0))
                    .when(show_border, |d| {
                        d.border_b_1().border_color(self.theme.colors.border_subtle.gpui())
                    })
                    .child(self.make_live_line_opts(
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
                        true,
                        true,
                        false,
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
                    .min_w_0()
                    .flex()
                    .flex_col()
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
                    .min_w_0()
                    .flex()
                    .flex_col()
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
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.doc.toggle_task_block(block_ix) {
                                this.emit_changed(cx);
                            }
                        }))
                        .when(*is_checked, |d| d.child(ui_icon(UiIcon::Check, 10.5, gpui::white())))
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
                    .min_w_0()
                    .pl(px(indent_px + 4.0))
                    .py(px(2.0))
                    .flex()
                    .flex_row()
                    .items_start()
                    .child(marker_widget)
                    .child(div().flex_1().min_w_0().flex().flex_col().child(self.make_live_line(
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
                    .unwrap_or("code")
                    .to_string();
                let doc_cursor_line = self.doc.cursor_line();
                let show_fences = self.active_source_block == Some(block_ix)
                    || doc_cursor_line == start_line
                    || (*closed && end_line > inner_start && doc_cursor_line == end_line - 1);

                let mut card = div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .my_3()
                    .rounded(px(6.0))
                    .bg(self.theme.colors.code_bg.gpui())
                    .border_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .px_3p5()
                            .py_1p5()
                            .border_b_1()
                            .border_color(self.theme.colors.border_subtle.gpui())
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(self.theme.colors.text_muted.gpui())
                            .child(lang_label)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id(("toggle-code-fence", block_ix))
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded(px(3.0))
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(self.theme.colors.border_subtle.gpui())
                                                    .text_color(self.theme.colors.text_primary.gpui())
                                            })
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.active_source_block = if show_fences {
                                                    None
                                                } else {
                                                    Some(block_ix)
                                                };
                                                cx.notify();
                                            }))
                                            .child(if show_fences { "收起标签" } else { "语言/围栏" }),
                                    )
                                    .child(
                                        div()
                                            .id(("copy-code", block_ix))
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded(px(3.0))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap_1()
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(self.theme.colors.border_subtle.gpui())
                                                    .text_color(self.theme.colors.text_primary.gpui())
                                            })
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(move |_this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    code_to_copy.clone(),
                                                ));
                                                cx.emit(EditorEvent::Notify("已复制代码".into()));
                                            }))
                                            .child(ui_icon(
                                                UiIcon::Copy,
                                                11.5,
                                                self.theme.colors.text_muted.gpui(),
                                            ))
                                            .child("复制"),
                                    ),
                            ),
                    );

                let mut body = div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap(px(1.0));

                if show_fences {
                    body = body.child(self.make_raw_line(
                        start_line,
                        mono_font.clone(),
                        base_sz * 0.86,
                        self.theme.colors.syntax_marker.gpui(),
                        None,
                        None,
                        cx,
                    ));
                }

                if inner_start >= inner_end && !show_fences {
                    let placeholder = Some(SharedString::from(" "));
                    body = body.child(self.make_raw_line(
                        start_line,
                        mono_font.clone(),
                        base_sz * 0.90,
                        text_primary,
                        None,
                        placeholder,
                        cx,
                    ));
                } else {
                    for (offset, li) in (inner_start..inner_end).enumerate() {
                        let hl = highlights.get(offset).cloned();
                        body = body.child(self.make_raw_line(
                            li,
                            mono_font.clone(),
                            base_sz * 0.90,
                            text_primary,
                            hl,
                            None,
                            cx,
                        ));
                    }
                }

                if show_fences && *closed && end_line > inner_start {
                    body = body.child(self.make_raw_line(
                        end_line - 1,
                        mono_font,
                        base_sz * 0.86,
                        self.theme.colors.syntax_marker.gpui(),
                        None,
                        None,
                        cx,
                    ));
                }

                card = card.child(body);
                card.into_any_element()
            }

            BlockKind::MathBlock { content_range, .. } => {
                let expr = self.doc.buffer.slice_string(content_range.clone());
                let trimmed_expr = expr.trim().to_string();
                if is_active {
                    let mut box_el = div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .my_2()
                        .p_3()
                        .rounded(px(6.0))
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border.gpui())
                        .flex()
                        .flex_col()
                        .gap_1();
                    for li in block.line_range.clone() {
                        box_el = box_el.child(self.make_raw_line(
                            li,
                            mono_font.clone(),
                            base_sz * 0.9,
                            text_primary,
                            None,
                            None,
                            cx,
                        ));
                    }
                    if !trimmed_expr.is_empty() {
                        box_el = box_el.child(
                            div()
                                .id(("math-live-preview", block_ix))
                                .w_full()
                                .min_w_0()
                                .mt_2()
                                .pt_3()
                                .border_t_1()
                                .border_color(self.theme.colors.border_subtle.gpui())
                                .overflow_x_scroll()
                                .flex()
                                .flex_row()
                                .justify_center()
                                .items_center()
                                .child(MathElement {
                                    expr: trimmed_expr,
                                    font_size: base_sz * 1.18,
                                    color: text_primary,
                                    text_font: body_font.clone(),
                                    mono_font: mono_font.clone(),
                                    display_mode: true,
                                }),
                        );
                    }
                    box_el.into_any_element()
                } else {
                    let jump_offset = content_range.start;
                    div()
                        .id(("math-block", block_ix))
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .my_2()
                        .py_3()
                        .px_4()
                        .rounded(px(6.0))
                        .hover(|s| s.bg(self.theme.colors.code_bg.gpui()))
                        .overflow_x_scroll()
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
                        .child(if trimmed_expr.is_empty() {
                            div()
                                .text_center()
                                .text_size(px(base_sz * 1.0))
                                .text_color(self.theme.colors.text_muted.gpui())
                                .child("$$ ... $$")
                                .into_any_element()
                        } else {
                            MathElement {
                                expr: trimmed_expr,
                                font_size: base_sz * 1.24,
                                color: text_primary,
                                text_font: body_font.clone(),
                                mono_font: mono_font.clone(),
                                display_mode: true,
                            }
                            .into_any_element()
                        })
                        .into_any_element()
                }
            }

            BlockKind::Table { model, .. } => {
                if self.active_source_block == Some(block_ix) {
                    self.render_table_source_card(
                        block.line_range.start,
                        block.line_range.end,
                        base_sz,
                        cx,
                    )
                } else {
                    let show_toolbar = is_active
                        || self
                            .active_table_cell
                            .is_some_and(|c| c.block_ix == block_ix);
                    let active_col = self
                        .active_table_cell
                        .filter(|c| c.block_ix == block_ix)
                        .map(|c| c.col_ix)
                        .unwrap_or(0);
                    let active_row = self
                        .active_table_cell
                        .filter(|c| c.block_ix == block_ix && !c.is_header)
                        .map(|c| c.row_ix);

                    let m_add_row = model.clone();
                    let m_del_row = model.clone();
                    let m_add_col = model.clone();
                    let m_del_col = model.clone();
                    let m_align_l = model.clone();
                    let m_align_c = model.clone();
                    let m_align_r = model.clone();
                    let m_fmt = model.clone();
                    let table_start = block.range.start;
                    let table_lines = block.line_range.clone();
                    let total_lines = self.doc.buffer.len_lines();

                    div()
                        .w_full()
                        .min_w_0()
                        .my_3()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .when(show_toolbar, |d| {
                            d.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(5.0))
                                    .bg(self.theme.colors.code_bg.gpui())
                                    .border_1()
                                    .border_color(self.theme.colors.border_subtle.gpui())
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(self.theme.colors.text_muted.gpui())
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_1()
                                            .child(self.table_btn("tbl-add-row", block_ix, "+ 行", cx, move |this, bx| {
                                                let mut m = m_add_row.clone();
                                                let insert_at = active_row.map(|r| r + 1).unwrap_or(m.rows.len());
                                                m.insert_row(insert_at);
                                                this.doc.update_table_block(bx, &m);
                                            }))
                                            .child(self.table_btn("tbl-del-row", block_ix, "- 删行", cx, move |this, bx| {
                                                let mut m = m_del_row.clone();
                                                let del_ix = active_row.unwrap_or_else(|| m.rows.len().saturating_sub(1));
                                                m.remove_row(del_ix);
                                                this.doc.update_table_block(bx, &m);
                                                this.active_table_cell = None;
                                            }))
                                            .child(self.table_btn("tbl-add-col", block_ix, "+ 列", cx, move |this, bx| {
                                                let mut m = m_add_col.clone();
                                                m.insert_col((active_col + 1).min(m.col_count()));
                                                this.doc.update_table_block(bx, &m);
                                            }))
                                            .child(self.table_btn("tbl-del-col", block_ix, "- 删列", cx, move |this, bx| {
                                                let mut m = m_del_col.clone();
                                                m.remove_col(active_col);
                                                this.doc.update_table_block(bx, &m);
                                                this.active_table_cell = None;
                                            }))
                                            .child(self.table_btn("tbl-al-l", block_ix, "左", cx, move |this, bx| {
                                                let mut m = m_align_l.clone();
                                                m.set_alignment(active_col, TableAlign::Left);
                                                this.doc.update_table_block(bx, &m);
                                            }))
                                            .child(self.table_btn("tbl-al-c", block_ix, "中", cx, move |this, bx| {
                                                let mut m = m_align_c.clone();
                                                m.set_alignment(active_col, TableAlign::Center);
                                                this.doc.update_table_block(bx, &m);
                                            }))
                                            .child(self.table_btn("tbl-al-r", block_ix, "右", cx, move |this, bx| {
                                                let mut m = m_align_r.clone();
                                                m.set_alignment(active_col, TableAlign::Right);
                                                this.doc.update_table_block(bx, &m);
                                            }))
                                            .child(self.table_btn("tbl-fmt", block_ix, "对齐整理", cx, move |this, bx| {
                                                this.doc.update_table_block(bx, &m_fmt);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id(("tbl-src", block_ix))
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .border_1()
                                            .border_color(self.theme.colors.border.gpui())
                                            .bg(self.theme.colors.editor_bg.gpui())
                                            .cursor_pointer()
                                            .hover(|s| s.bg(self.theme.colors.accent_soft.gpui()))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.active_table_cell = None;
                                                this.active_source_block = None;
                                                this.active_table_source = Some(ActiveTableSource {
                                                    start_line: table_lines.start,
                                                    end_line: table_lines.end,
                                                    known_total_lines: total_lines,
                                                });
                                                let cur_line = this.doc.cursor_line();
                                                if cur_line < table_lines.start
                                                    || cur_line >= table_lines.end
                                                {
                                                    this.doc.set_cursor(table_start, false);
                                                }
                                                window.focus(&this.focus_handle);
                                                cx.notify();
                                            }))
                                            .child("源码"),
                                    ),
                            )
                        })
                        .child(self.render_visual_table(block_ix, block.range.start, model, base_sz, cx))
                        .into_any_element()
                }
            }

            BlockKind::HtmlBlock { raw } => {
                if self.active_source_block == Some(block_ix) {
                    let mut container = div()
                        .w_full()
                        .min_w_0()
                        .my_2()
                        .p_3()
                        .rounded(px(6.0))
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border.gpui())
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .text_color(self.theme.colors.text_muted.gpui())
                                .child("HTML 源码")
                                .child(
                                    div()
                                        .id(("html-render", block_ix))
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(self.theme.colors.border.gpui())
                                        .bg(self.theme.colors.editor_bg.gpui())
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(self.theme.colors.accent_soft.gpui()))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.active_source_block = None;
                                            cx.notify();
                                        }))
                                        .child(ui_icon(
                                            UiIcon::ArrowLeft,
                                            11.5,
                                            self.theme.colors.text_muted.gpui(),
                                        ))
                                        .child("渲染视图"),
                                ),
                        );
                    for li in block.line_range.clone() {
                        container = container.child(self.make_raw_line(
                            li,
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
                    let html_nodes = self.cached_html_nodes(raw);
                    let only_comments = html_nodes
                        .iter()
                        .all(|n| matches!(n, HtmlNode::Comment));
                    if only_comments {
                        div().w_full().h(px(2.0)).into_any_element()
                    } else {
                        let rendered = HtmlRenderer::render_block_nodes(
                            &html_nodes,
                            &self.theme,
                            body_font.clone(),
                            mono_font.clone(),
                            base_sz,
                            self.config.line_height,
                            self.doc.path.as_deref(),
                            block_ix,
                            &self.toggled_html_details,
                            cx,
                            |this, key| {
                                if !this.toggled_html_details.insert(key) {
                                    this.toggled_html_details.remove(&key);
                                }
                            },
                        );
                        let start_byte = block.range.start;
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .justify_end()
                                    .child(
                                        div()
                                            .id(("html-edit", block_ix))
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded(px(3.0))
                                            .bg(self.theme.colors.code_bg.gpui())
                                            .border_1()
                                            .border_color(self.theme.colors.border_subtle.gpui())
                                            .text_xs()
                                            .text_color(self.theme.colors.text_muted.gpui())
                                            .opacity(0.6)
                                            .hover(|s| {
                                                s.opacity(1.0)
                                                    .text_color(self.theme.colors.text_primary.gpui())
                                            })
                                            .cursor_pointer()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                window.focus(&this.focus_handle);
                                                this.doc.set_cursor(start_byte, false);
                                                this.active_source_block = Some(block_ix);
                                                cx.notify();
                                            }))
                                            .child("HTML"),
                                    ),
                            )
                            .child(rendered)
                            .into_any_element()
                    }
                }
            }

            BlockKind::ThematicBreak => {
                if is_active {
                    let line_idx = block.line_range.start;
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .py_1()
                        .child(self.make_raw_line(
                            line_idx,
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

                if is_active || self.active_source_block == Some(block_ix) || !exists_local {
                    let mut col = div().w_full().min_w_0().my_1().flex().flex_col().gap_1();
                    col = col.child(self.make_raw_line(
                        line_idx,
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
                                    fast_local_img(local_path)
                                        .max_w_full()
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
                        .min_w_0()
                        .my_3()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle);
                            this.doc.set_cursor(jump_offset, false);
                            cx.notify();
                        }))
                        .child(
                            fast_local_img(local_path)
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
            div().w_full().min_w_0().opacity(dim_opacity).child(el).into_any_element()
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
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
        let accent = self.theme.colors.accent.gpui();
        let editor_bg = self.theme.colors.editor_bg.gpui();
        let header_bg = self.theme.colors.table_header_bg.gpui();
        let stripe_bg = self.theme.colors.table_stripe_bg.gpui();
        let text_primary = self.theme.colors.text_primary.gpui();
        let body_font = self.body_font();
        let mono_font = self.mono_font();
        let cols = model.col_count().max(1);

        let mut col_widths = Vec::with_capacity(cols);
        for col_ix in 0..cols {
            let hdr_chars = model.headers.get(col_ix).map(|s| s.width() + 2).unwrap_or(4);
            let mut max_w_chars = hdr_chars;
            for row in &model.rows {
                if let Some(c) = row.get(col_ix) {
                    max_w_chars = max_w_chars.max(c.width());
                }
            }
            let est =
                (max_w_chars.clamp(4, 52) as f32 * (base_sz * 0.65) + 36.0).clamp(84.0, 340.0);
            col_widths.push(est);
        }
        let total_est: f32 = col_widths.iter().sum::<f32>().max(1.0);
        let max_w = self.config.content_max_width.clamp(560.0, 1400.0);
        let use_horizontal_scroll = cols >= 7 && (cols as f32 * 84.0) > max_w;

        fn size_table_cell<E: Styled>(
            cell: E,
            col_w: f32,
            total_w: f32,
            horizontal_scroll: bool,
        ) -> E {
            if horizontal_scroll {
                cell.w(px(col_w)).flex_shrink_0()
            } else {
                cell.w(relative(col_w / total_w)).min_w(px(48.0))
            }
        }

        let mut table_grid = div()
            .w_full()
            .when(use_horizontal_scroll, |d| d.min_w(px(total_est)))
            .min_w_0()
            .flex()
            .flex_col();

        // Header row
        let mut header_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_row()
            .bg(header_bg)
            .border_b_1()
            .border_color(border);
        for (col_ix, h) in model.headers.iter().enumerate() {
            let align = model.alignments.get(col_ix).copied().unwrap_or(TableAlign::None);
            let html_align = match align {
                TableAlign::Center => HtmlAlign::Center,
                TableAlign::Right => HtmlAlign::Right,
                TableAlign::Left => HtmlAlign::Left,
                TableAlign::None => HtmlAlign::Default,
            };
            let cell_id = ActiveTableCell {
                block_ix,
                is_header: true,
                row_ix: 0,
                col_ix,
            };
            let is_editing = self.active_table_cell == Some(cell_id);
            let mut hdr_font = body_font.clone();
            hdr_font.weight = FontWeight::SEMIBOLD;

            let cell_body: gpui::AnyElement = if is_editing {
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .px_1p5()
                    .py(px(2.0))
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(accent)
                    .bg(editor_bg)
                    .overflow_hidden()
                    .font(hdr_font)
                    .text_size(px(base_sz * 0.92))
                    .line_height(px(base_sz * 0.92 * 1.45))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.table_cell_input.clone())
                    .into_any_element()
            } else {
                render_inline_markup_text(
                    ("tbl-hdr", (block_ix << 10) ^ col_ix),
                    h,
                    hdr_font,
                    mono_font.clone(),
                    base_sz * 0.92,
                    1.45,
                    text_primary,
                    &self.theme,
                    html_align,
                )
            };

            let cell_box = div()
                .id(("tbl-hdr-cell", (block_ix << 10) ^ col_ix))
                .flex()
                .flex_col()
                .px_3()
                .py_2()
                .overflow_hidden()
                .when(col_ix > 0, |d| d.border_l_1().border_color(border))
                .cursor_text()
                .hover(|s| s.bg(self.theme.colors.accent_soft.gpui().opacity(0.35)))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let _ = start_byte;
                    this.focus_table_cell(cell_id, window, cx);
                }))
                .child(cell_body);
            let cell_box = size_table_cell(
                cell_box,
                col_widths[col_ix],
                total_est,
                use_horizontal_scroll,
            );
            header_row = header_row.child(cell_box);
        }
        table_grid = table_grid.child(header_row);

        // Body rows
        for (row_ix, row) in model.rows.iter().enumerate() {
            let mut r = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_row()
                .when(row_ix % 2 == 1, |d| d.bg(stripe_bg))
                .when(row_ix + 1 < model.rows.len(), |d| {
                    d.border_b_1().border_color(border)
                });
            for col_ix in 0..cols {
                let cell = row.get(col_ix).cloned().unwrap_or_default();
                let align = model.alignments.get(col_ix).copied().unwrap_or(TableAlign::None);
                let html_align = match align {
                    TableAlign::Center => HtmlAlign::Center,
                    TableAlign::Right => HtmlAlign::Right,
                    TableAlign::Left => HtmlAlign::Left,
                    TableAlign::None => HtmlAlign::Default,
                };
                let cell_id = ActiveTableCell {
                    block_ix,
                    is_header: false,
                    row_ix,
                    col_ix,
                };
                let is_editing = self.active_table_cell == Some(cell_id);
                let unique_ix = (block_ix << 16) ^ ((row_ix + 1) << 6) ^ col_ix;

                let cell_body: gpui::AnyElement = if is_editing {
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .px_1p5()
                        .py(px(2.0))
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(accent)
                        .bg(editor_bg)
                        .overflow_hidden()
                        .font(body_font.clone())
                        .text_size(px(base_sz * 0.92))
                        .line_height(px(base_sz * 0.92 * 1.45))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(self.table_cell_input.clone())
                        .into_any_element()
                } else {
                    render_inline_markup_text(
                        ("tbl-cell", unique_ix),
                        &cell,
                        body_font.clone(),
                        mono_font.clone(),
                        base_sz * 0.92,
                        1.45,
                        text_primary,
                        &self.theme,
                        html_align,
                    )
                };

                let cell_box = div()
                    .id(("tbl-cell-box", unique_ix))
                    .flex()
                    .flex_col()
                    .px_3()
                    .py_2()
                    .overflow_hidden()
                    .when(col_ix > 0, |d| d.border_l_1().border_color(border))
                    .cursor_text()
                    .hover(|s| s.bg(self.theme.colors.accent_soft.gpui().opacity(0.28)))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.focus_table_cell(cell_id, window, cx);
                    }))
                    .child(cell_body);
                let cell_box = size_table_cell(
                    cell_box,
                    col_widths[col_ix],
                    total_est,
                    use_horizontal_scroll,
                );
                r = r.child(cell_box);
            }
            table_grid = table_grid.child(r);
        }

        div()
            .id(("table-scroll", block_ix))
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .rounded(px(6.0))
            .border_1()
            .border_color(border)
            .when(use_horizontal_scroll, |d| d.overflow_x_scroll())
            .when(!use_horizontal_scroll, |d| d.overflow_hidden())
            .child(table_grid)
            .into_any_element()
    }
}

fn index_in_record(rec: &LineLayoutRecord, pos: Point<Pixels>) -> usize {
    let mut local = pos - rec.bounds.origin;
    if let Some(wrapped) = rec.wrapped_lines.first() {
        let max_y = (wrapped.wrap_boundaries.len() as f32 * f32::from(rec.line_height))
            + (f32::from(rec.line_height) * 0.5);
        local.y = px(f32::from(local.y).clamp(1.0, max_y.max(1.0)));
        local.x = local.x.max(px(0.0));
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

impl MarkdownEditor {
    fn render_table_source_card(
        &self,
        start_line: usize,
        end_line: usize,
        base_sz: f32,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let mono_font = self.mono_font();
        let text_primary = self.theme.colors.text_primary.gpui();
        let clamped_end = end_line.min(self.doc.buffer.len_lines());
        if start_line >= clamped_end {
            return div().into_any_element();
        }
        let line_count = clamped_end - start_line;
        let make_back_btn = |id_name: &'static str| {
            div()
                .id((id_name, start_line))
                .px_2()
                .py(px(2.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(self.theme.colors.accent.gpui())
                .bg(self.theme.colors.accent_soft.gpui())
                .text_color(self.theme.colors.accent.gpui())
                .font_weight(FontWeight::MEDIUM)
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.active_table_source = None;
                    this.active_source_block = None;
                    window.focus(&this.focus_handle);
                    cx.notify();
                }))
                .child(ui_icon(
                    UiIcon::ArrowLeft,
                    11.5,
                    self.theme.colors.accent.gpui(),
                ))
                .child("表格视图")
        };

        let mut container = div()
            .w_full()
            .min_w_0()
            .my_2()
            .p_3()
            .rounded(px(6.0))
            .bg(self.theme.colors.code_bg.gpui())
            .border_1()
            .border_color(self.theme.colors.border.gpui())
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .id(("tbl-src-hdr", start_line))
                    .w_full()
                    .min_w_0()
                    .pb_1p5()
                    .border_b_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(self.theme.colors.text_muted.gpui())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child("表格源码 · 点击任意行可直接编辑")
                    .child(make_back_btn("tbl-visual")),
            );

        for li in start_line..clamped_end {
            container = container.child(self.make_raw_line(
                li,
                mono_font.clone(),
                base_sz * 0.88,
                text_primary,
                None,
                None,
                cx,
            ));
        }
        if line_count >= 8 {
            container = container.child(
                div()
                    .w_full()
                    .min_w_0()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .flex()
                    .flex_row()
                    .justify_end()
                    .text_xs()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(make_back_btn("tbl-visual-btm")),
            );
        }
        container.into_any_element()
    }

    fn render_vertical_scrollbar(&self, cx: &Context<Self>) -> Option<gpui::AnyElement> {
        let geom = self.scrollbar_geometry()?;
        let dragging = self.scrollbar_drag.is_some();
        let muted = self.theme.colors.text_muted.gpui();
        let accent = self.theme.colors.accent.gpui();
        let track_bg = self.theme.colors.border_subtle.gpui().opacity(0.35);
        let thumb_color = if dragging {
            accent.opacity(0.85)
        } else {
            muted.opacity(0.45)
        };
        let thumb_hover_color = accent.opacity(0.78);

        Some(
            div()
                .id("editor-scrollbar")
                .group("ed-sb")
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(14.0))
                .cursor_default()
                .when(dragging, |d| d.bg(track_bg))
                .hover(move |s| s.bg(track_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if let Some(g) = this.scrollbar_geometry() {
                            let local_y = this.scrollbar_local_y(ev.position.y, &g);
                            let grab_offset = if g.contains_thumb_y(local_y) {
                                local_y - g.thumb_top
                            } else {
                                g.thumb_h * 0.5
                            };
                            this.apply_scrollbar_drag(ev.position.y, &g, grab_offset);
                            this.scrollbar_drag = Some(ScrollbarDrag {
                                grab_offset_in_thumb: grab_offset,
                            });
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .id("editor-scrollbar-thumb")
                        .absolute()
                        .top(px(geom.track_pad_y + geom.thumb_top))
                        .right(px(3.0))
                        .w(px(if dragging { 7.0 } else { 5.0 }))
                        .h(px(geom.thumb_h))
                        .rounded(px(4.0))
                        .bg(thumb_color)
                        .group_hover("ed-sb", move |s| s.w(px(7.0)).bg(thumb_hover_color)),
                )
                .into_any_element(),
        )
    }
}

/// Adjusts `scroll_handle` after layout prepaint so toggling between Source and
/// Live Preview mode lands at the exact matching line/block position.
fn apply_pending_mode_anchor(
    anchor: ModeSwitchAnchor,
    sb: &ScrollHandle,
    line_records: &[LineLayoutRecord],
    block_to_child: &[usize],
) -> bool {
    let vp = sb.bounds();
    let vp_top = f32::from(vp.top());
    let max_scroll = f32::from(sb.max_offset().height);
    let cur_off = sb.offset();
    let cur_y = f32::from(cur_off.y);

    let block_unscrolled_y = |block_ix: usize, frac: f32| -> Option<f32> {
        let child_ix = *block_to_child.get(block_ix)?;
        let item_b = sb.bounds_for_item(child_ix)?;
        Some(f32::from(item_b.top()) + frac * f32::from(item_b.size.height))
    };

    let desired_y = match anchor {
        ModeSwitchAnchor::Top => 0.0,
        ModeSwitchAnchor::Bottom => -max_scroll.max(0.0),
        ModeSwitchAnchor::CursorLine {
            line_idx,
            block_ix,
            rel_y,
            frac_in_block,
        } => {
            if let Some(rec) = line_records.iter().find(|r| r.line_index == line_idx) {
                let unscrolled_top = f32::from(rec.bounds.top()) - cur_y;
                resolve_anchor_scroll_offset(unscrolled_top, vp_top, rel_y, max_scroll)
            } else if let Some(unscrolled_top) = block_unscrolled_y(block_ix, frac_in_block) {
                resolve_anchor_scroll_offset(unscrolled_top, vp_top, rel_y, max_scroll)
            } else {
                cur_y
            }
        }
        ModeSwitchAnchor::ViewportTop {
            block_ix,
            frac_in_block,
            top_line_idx,
        } => {
            let line_unscrolled = top_line_idx.and_then(|(line_idx, frac_in_line)| {
                line_records
                    .iter()
                    .find(|r| r.line_index == line_idx)
                    .map(|rec| {
                        f32::from(rec.bounds.top()) - cur_y
                            + frac_in_line * f32::from(rec.bounds.size.height)
                    })
            });
            if let Some(unscrolled_top) =
                line_unscrolled.or_else(|| block_unscrolled_y(block_ix, frac_in_block))
            {
                resolve_anchor_scroll_offset(unscrolled_top, vp_top, 0.0, max_scroll)
            } else {
                cur_y
            }
        }
    };

    sb.set_offset(point(cur_off.x, px(desired_y)));
    (desired_y - cur_y).abs() > 0.5
}

/// Centers a block within a full-width flex row so Taffy resolves `max_w` before
/// measuring wrapped text height (preventing flex-column height under-reporting).
fn wrap_scroll_block(max_w: f32, content: gpui::AnyElement) -> gpui::AnyElement {
    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .justify_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .max_w(px(max_w))
                .flex()
                .flex_col()
                .child(content),
        )
        .into_any_element()
}

impl Render for MarkdownEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prev_cursor_band = if matches!(
            self.pending_scroll,
            Some(PendingScroll::EnsureBlockVisible(_))
        ) {
            self.current_cursor_line_band()
        } else {
            None
        };
        self.line_records.borrow_mut().clear();

        let active_block = self.doc.active_block_index();
        let base_sz = self.config.font_size * self.zoom_scale;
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

        let mut scroll_children: Vec<gpui::AnyElement> =
            Vec::with_capacity(self.doc.blocks.len() + 2);
        scroll_children.push(div().w_full().h(typewriter_pad).flex_shrink_0().into_any_element());

        let mut block_to_child = vec![1usize; self.doc.blocks.len()];
        let mut table_card_child_ix: Option<usize> = None;
        for (ix, block) in self.doc.blocks.iter().enumerate() {
            if let Some(src) = self.active_table_source {
                if block.line_range.end > src.start_line && block.line_range.start < src.end_line {
                    let child_ix = *table_card_child_ix.get_or_insert_with(|| {
                        let c_ix = scroll_children.len();
                        let card = self.render_table_source_card(
                            src.start_line,
                            src.end_line,
                            base_sz,
                            cx,
                        );
                        scroll_children.push(wrap_scroll_block(max_w, card));
                        c_ix
                    });
                    block_to_child[ix] = child_ix;
                    continue;
                }
            }
            block_to_child[ix] = scroll_children.len();
            let block_el = self.render_block(ix, block, active_block, window, cx);
            scroll_children.push(wrap_scroll_block(max_w, block_el));
        }
        scroll_children.push(div().w_full().h(bottom_pad).flex_shrink_0().into_any_element());
        *self.last_block_to_child.borrow_mut() = block_to_child.clone();

        if let Some(pending) = self.pending_scroll.take() {
            match pending {
                PendingScroll::TopOfBlock(block_ix) => {
                    let child_ix = if block_ix == 0 {
                        0
                    } else {
                        block_to_child.get(block_ix).copied().unwrap_or(1)
                    };
                    self.scroll_handle.scroll_to_top_of_item(child_ix);
                }
                PendingScroll::EnsureBlockVisible(block_ix) => {
                    let child_ix = block_to_child.get(block_ix).copied().unwrap_or(1);
                    self.ensure_block_or_cursor_visible(child_ix, prev_cursor_band);
                }
            }
        } else if let Some(anchor) = self.pending_mode_anchor.get() {
            match anchor {
                ModeSwitchAnchor::Top => {
                    self.pending_mode_anchor.set(None);
                    let cur_x = self.scroll_handle.offset().x;
                    self.scroll_handle.set_offset(point(cur_x, px(0.0)));
                }
                ModeSwitchAnchor::Bottom => {
                    self.pending_mode_anchor.set(None);
                    self.scroll_handle.scroll_to_bottom();
                }
                ModeSwitchAnchor::ViewportTop { block_ix, .. } => {
                    if let Some(&child_ix) = block_to_child.get(block_ix) {
                        self.scroll_handle.scroll_to_top_of_item(child_ix);
                    }
                }
                ModeSwitchAnchor::CursorLine { block_ix, .. } => {
                    if let Some(&child_ix) = block_to_child.get(block_ix) {
                        self.scroll_handle.scroll_to_item(child_ix);
                    }
                }
            }
        }

        let cur_metrics = ScrollbarGeometry::snapshot_of(&self.scroll_handle);
        self.rendered_scroll_metrics.set(cur_metrics);

        let sb_for_sync = self.scroll_handle.clone();
        let metrics_ref = self.rendered_scroll_metrics.clone();
        let mode_anchor_ref = self.pending_mode_anchor.clone();
        let line_records_ref = self.line_records.clone();
        let block_to_child_ref = self.last_block_to_child.clone();
        let self_entity = cx.entity().downgrade();
        let scrollbar_el = self.render_vertical_scrollbar(cx);

        div()
            .id("editor-root")
            .key_context("Editor")
            .track_focus(&self.focus_handle(cx))
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .relative()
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
                    .on_children_prepainted(move |_, window, _| {
                        let anchor_moved = mode_anchor_ref.take().is_some_and(|anchor| {
                            let records = line_records_ref.borrow();
                            let btc = block_to_child_ref.borrow();
                            apply_pending_mode_anchor(anchor, &sb_for_sync, &records, &btc)
                        });
                        let new_metrics = ScrollbarGeometry::snapshot_of(&sb_for_sync);
                        let prev = metrics_ref.get();
                        let changed = anchor_moved
                            || (new_metrics.0 - prev.0).abs() > 0.5
                            || (new_metrics.1 - prev.1).abs() > 0.5
                            || (new_metrics.2 - prev.2).abs() > 0.5;
                        if changed {
                            let weak = self_entity.clone();
                            window.on_next_frame(move |_, cx| {
                                if let Some(ed) = weak.upgrade() {
                                    let _ = ed.update(cx, |_, cx| cx.notify());
                                }
                            });
                        }
                    })
                    .id("editor-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .track_scroll(&self.scroll_handle)
                    .px(px(48.0))
                    .flex()
                    .flex_col()
                    .children(scroll_children),
            )
            .children(scrollbar_el)
    }
}

#[derive(Hash, PartialEq, Eq)]
struct LiveShapeKey {
    text_hash: u64,
    text_len: usize,
    runs_sig: u64,
    runs_len: usize,
    font_size_bits: u32,
    line_height_bits: u32,
    wrap_width_q: Option<u32>,
}

struct CachedShapedLine {
    text: SharedString,
    runs_sig: u64,
    wrap_width: Option<Pixels>,
    lines: SmallVec<[WrappedLine; 1]>,
    size: gpui::Size<Pixels>,
}

#[inline]
fn hash_hsla(c: Hsla, h: &mut DefaultHasher) {
    c.h.to_bits().hash(h);
    c.s.to_bits().hash(h);
    c.l.to_bits().hash(h);
    c.a.to_bits().hash(h);
}

fn runs_signature(runs: &[TextRun]) -> u64 {
    let mut h = DefaultHasher::new();
    runs.len().hash(&mut h);
    for r in runs {
        r.len.hash(&mut h);
        r.font.family.as_ref().hash(&mut h);
        r.font.weight.0.to_bits().hash(&mut h);
        (r.font.style as u8).hash(&mut h);
        hash_hsla(r.color, &mut h);
        match r.background_color {
            Some(bg) => {
                1u8.hash(&mut h);
                hash_hsla(bg, &mut h);
            }
            None => 0u8.hash(&mut h),
        }
        match &r.underline {
            Some(u) => {
                1u8.hash(&mut h);
                f32::from(u.thickness).to_bits().hash(&mut h);
                if let Some(c) = u.color {
                    1u8.hash(&mut h);
                    hash_hsla(c, &mut h);
                } else {
                    0u8.hash(&mut h);
                }
            }
            None => 0u8.hash(&mut h),
        }
        r.strikethrough.is_some().hash(&mut h);
    }
    h.finish()
}

#[derive(Default)]
struct LiveLineShared {
    lines: SmallVec<[WrappedLine; 1]>,
    wrap_width: Option<Pixels>,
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
    shape_cache: Rc<RefCell<HashMap<LiveShapeKey, CachedShapedLine>>>,
}

struct LiveLineLayoutState {
    shared: Rc<RefCell<LiveLineShared>>,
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
            let mut font = if st.code {
                self.mono_font.clone()
            } else if st.math {
                let mut mf = math_serif_font();
                mf.style = FontStyle::Italic;
                mf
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
            } else if st.link_url.is_some() {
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
            } else if st.code {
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
            } else if st.underline {
                Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(color),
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
        style.min_size.width = relative(0.).into();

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
        let shared = Rc::new(RefCell::new(LiveLineShared::default()));
        let shared_clone = shared.clone();
        let shape_cache = self.shape_cache.clone();
        let runs_sig = runs_signature(&runs);
        let mut text_hasher = DefaultHasher::new();
        text.as_ref().hash(&mut text_hasher);
        let text_hash = text_hasher.finish();

        let layout_id = window.request_measured_layout(
            style,
            move |known_dims, available, window, _| {
                // Skip Taffy zero-width / min-content probes without shaping at 1px width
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

                if text.is_empty() {
                    return size(wrap_width.unwrap_or(px(1.0)), line_height);
                }

                let wrap_width_q = wrap_width.map(|w| (f32::from(w) * 4.0).round() as u32);
                let cache_key = LiveShapeKey {
                    text_hash,
                    text_len: text.len(),
                    runs_sig,
                    runs_len: runs.len(),
                    font_size_bits: f32::from(font_size).to_bits(),
                    line_height_bits: f32::from(line_height).to_bits(),
                    wrap_width_q,
                };

                {
                    let cache = shape_cache.borrow();
                    if let Some(entry) = cache.get(&cache_key) {
                        let width_ok = match (entry.wrap_width, wrap_width) {
                            (Some(a), Some(b)) => (f32::from(a) - f32::from(b)).abs() <= 0.5,
                            (None, None) => true,
                            _ => false,
                        };
                        if width_ok && entry.runs_sig == runs_sig && entry.text.as_ref() == text.as_ref() {
                            let mut guard = shared_clone.borrow_mut();
                            guard.lines = entry.lines.clone();
                            guard.wrap_width = wrap_width;
                            return entry.size;
                        }
                    }
                }

                let wrapped = window
                    .text_system()
                    .shape_text(text.clone(), font_size, &runs, wrap_width, None)
                    .unwrap_or_default();
                let mut total_h = px(0.0);
                let mut max_w = px(0.0);
                for line in &wrapped {
                    let lsz = line.size(line_height);
                    total_h += lsz.height;
                    max_w = max_w.max(lsz.width);
                }
                let final_h = total_h.max(line_height);
                let out_sz = size(wrap_width.unwrap_or_else(|| max_w.max(px(1.0))), final_h);
                {
                    let mut cache = shape_cache.borrow_mut();
                    if cache.len() >= 4096 {
                        cache.clear();
                    }
                    cache.insert(
                        cache_key,
                        CachedShapedLine {
                            text: text.clone(),
                            runs_sig,
                            wrap_width,
                            lines: wrapped.clone(),
                            size: out_sz,
                        },
                    );
                }
                {
                    let mut guard = shared_clone.borrow_mut();
                    guard.lines = wrapped;
                    guard.wrap_width = wrap_width;
                }
                out_sz
            },
        );

        (
            layout_id,
            LiveLineLayoutState {
                shared,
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
        let target_w = bounds.size.width.max(px(1.0));
        let (mut wrapped_lines, cached_wrap_w) = {
            let mut guard = layout_state.shared.borrow_mut();
            (std::mem::take(&mut guard.lines), guard.wrap_width)
        };
        let width_matches = cached_wrap_w
            .is_some_and(|w| (f32::from(w) - f32::from(target_w)).abs() <= 0.5);
        if wrapped_lines.is_empty() || !width_matches {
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
                        .shape_text(ph.clone(), self.font_size, &runs, Some(target_w), None)
                        .unwrap_or_default();
                }
            } else if !self.projected.display_text.is_empty() {
                let t = SharedString::from(self.projected.display_text.clone());
                let r = self.build_runs(&self.projected.display_text);
                wrapped_lines = window
                    .text_system()
                    .shape_text(t, self.font_size, &r, Some(target_w), None)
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

#[cfg(test)]
mod tests {
    use super::{
        ActiveTableCell, ScrollbarGeometry, block_fraction_for_line, resolve_anchor_scroll_offset,
        table_cell_fraction, table_row_line_index,
    };
    use zeroview_core::{BlockKind, MarkdownBlock, TableModel};

    #[test]
    fn scrollbar_hidden_when_content_fits_viewport() {
        assert!(ScrollbarGeometry::compute(744.0, 0.0, 0.0).is_none());
        assert!(ScrollbarGeometry::compute(744.0, 0.5, 0.0).is_none());
        assert!(ScrollbarGeometry::compute(0.0, 500.0, 0.0).is_none());
    }

    #[test]
    fn scrollbar_maps_top_bottom_and_drag_accurately() {
        let top = ScrollbarGeometry::compute(800.0, 1600.0, 0.0).expect("scrollable");
        assert!((top.thumb_top - 0.0).abs() < 1e-4);
        assert!(top.thumb_h >= 28.0 && top.thumb_h < top.track_h);

        let bot = ScrollbarGeometry::compute(800.0, 1600.0, -1600.0).expect("scrollable");
        assert!((bot.thumb_top - bot.thumb_travel).abs() < 1e-4);

        let mid_y = top.scroll_offset_for_pointer_y(top.thumb_travel * 0.5, 0.0);
        assert!((mid_y - (-800.0)).abs() < 1e-3);

        let bottom_y = top.scroll_offset_for_pointer_y(top.track_h, top.thumb_h * 0.5);
        assert!((bottom_y - (-1600.0)).abs() < 1e-3);
    }

    #[test]
    fn mode_switch_anchor_scroll_offset_clamps_cleanly() {
        // Placing unscrolled item at y=1200 to viewport top=32 + rel_y=200 => scroll 968px down (-968).
        let off = resolve_anchor_scroll_offset(1200.0, 32.0, 200.0, 1500.0);
        assert!((off - (-968.0)).abs() < 1e-4);

        // Above document top clamps cleanly to 0.
        let top = resolve_anchor_scroll_offset(100.0, 32.0, 200.0, 1500.0);
        assert!((top - 0.0).abs() < 1e-4);

        // Past max_scroll clamps cleanly to -max_scroll.
        let bot = resolve_anchor_scroll_offset(2000.0, 32.0, 100.0, 1500.0);
        assert!((bot - (-1500.0)).abs() < 1e-4);
    }

    #[test]
    fn mode_switch_table_mapping_matches_source_lines_and_visual_rows() {
        let block = MarkdownBlock {
            id: 0,
            range: 0..200,
            line_range: 34..40, // header=34, sep=35, rows=36..39 (4 data rows)
            kind: BlockKind::Table {
                model: TableModel {
                    headers: vec!["A".into(), "B".into()],
                    alignments: vec![],
                    rows: vec![
                        vec!["1".into(), "a".into()],
                        vec!["2".into(), "b".into()],
                        vec!["3".into(), "c".into()],
                        vec!["4".into(), "d".into()],
                    ],
                },
                alignments: vec![],
            },
        };
        let hdr = ActiveTableCell {
            block_ix: 5,
            is_header: true,
            row_ix: 0,
            col_ix: 0,
        };
        assert_eq!(table_row_line_index(&block, hdr), 34);
        assert!((table_cell_fraction(&block, hdr) - 0.0).abs() < 1e-4);

        let row2 = ActiveTableCell {
            block_ix: 5,
            is_header: false,
            row_ix: 2,
            col_ix: 1,
        };
        assert_eq!(table_row_line_index(&block, row2), 38);
        assert!((table_cell_fraction(&block, row2) - 0.6).abs() < 1e-4);
        assert!((block_fraction_for_line(&block, 38) - 0.6).abs() < 1e-4);
    }
}
