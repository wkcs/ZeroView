//! Markdown 编辑器视图模块入口、`MarkdownEditor` 状态宿主与生命周期/跳转公开 API。

mod block_drag_host;
mod blocks;
mod ime_clipboard;
mod input;
mod live_line;
mod render;
mod state;
mod table;
mod viewport;

#[cfg(test)]
mod tests;

pub use blocks::MermaidView;
pub(crate) use blocks::media::{normalize_path_lexical, resolve_relative_doc_target};
pub use state::{
    CodeLangPickerRequest, DocumentChangeMeta, EditorContextMenuRequest, EditorEvent,
    HeadingLevelPickerRequest,
};
#[cfg(test)]
pub use table::TableDragAxis;
pub use table::{ActiveTableCell, ActiveTableSource, TableDrag};
pub(in crate::editor_view) use table::{TableLayoutInfo, TableSettle};
#[cfg(test)]
use viewport::LineLayoutRecord;
pub(crate) use viewport::blank_line_height_px;
pub use viewport::{PendingScroll, compute_code_gutter_width};

pub(crate) use input::clamp_offset_out_of_hidden_prefix;
pub(in crate::editor_view) use input::{
    clamp_collapsed_cursor_after_mode_switch, link_modifier_held,
};
pub(in crate::editor_view) use render::{
    buffer_line_has_inline_image_hint, buffer_line_has_inline_image_hint_with_prefix,
    compute_inner_row_window, line_has_inline_image_hint,
};

#[cfg(test)]
use ime_clipboard::{
    is_selection_in_code_block, resolve_editor_ime_selection, resolve_smart_paste_text,
    should_reset_clipboard_on_error, should_trigger_smart_type,
};
#[cfg(test)]
use input::{
    build_direct_drop_image_snippet, classify_block_for_context_menu, compute_page_line_step,
    hit_test_in_records, index_in_record, resolve_right_click_cursor_target,
    strict_link_at_display_offset, visual_row_entry_for_line_move,
};
#[cfg(test)]
use render::chunks_have_inline_image_hint;
#[cfg(test)]
use table::first_link_in_markdown_cell;

use blocks::MermaidPan;
use live_line::FifoMap;
use state::{
    BlockDragState, FindHighlightState, LinkState, MermaidState, RenderCacheState,
    SelectionDragState, TableState, ViewportState,
};

use crate::text_input::{SimpleInputEvent, SimpleTextInput};
use gpui::{Context, EventEmitter, FocusHandle, Font, Pixels, Subscription, point, prelude::*, px};
use std::cell::RefCell;
use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use zeroview_core::{
    BlockKind, DiskProbeResult, DiskStamp, Document, FindMatch, HtmlNode, MarkdownBlock,
    OutlineDropPosition, OutlineMoveOutcome, ParsedDiskSnapshot, ReloadOutcome, parse_html_nodes,
};
use zeroview_theme::Theme;
use zeroview_workspace::AppConfig;

impl EventEmitter<EditorEvent> for MarkdownEditor {}

/// 查找跳转落点所在块的自动展开策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockRevealTarget {
    SourceBlock(usize),
    TableSource { start_line: usize, end_line: usize },
    None,
}

/// 根据行号在有序块列表中二分定位应切换为源码展示的块目标。
fn resolve_block_reveal_target(blocks: &[MarkdownBlock], line: usize) -> BlockRevealTarget {
    let ix = blocks.partition_point(|b| b.line_range.end <= line);
    let Some(block) = blocks.get(ix).filter(|b| line >= b.line_range.start) else {
        return BlockRevealTarget::None;
    };
    match &block.kind {
        BlockKind::Frontmatter { .. } | BlockKind::HtmlBlock { .. } => {
            BlockRevealTarget::SourceBlock(ix)
        }
        BlockKind::CodeBlock { lang, .. }
            if lang
                .as_deref()
                .is_some_and(|l| l.trim().eq_ignore_ascii_case("mermaid")) =>
        {
            BlockRevealTarget::SourceBlock(ix)
        }
        BlockKind::Table { .. } => BlockRevealTarget::TableSource {
            start_line: block.line_range.start,
            end_line: block.line_range.end,
        },
        _ => BlockRevealTarget::None,
    }
}

/// 块级 HTML 片段解析结果的编辑器本地 FIFO 缓存。
pub(in crate::editor_view) type HtmlAstCache = RefCell<FifoMap<u64, (String, Rc<Vec<HtmlNode>>)>>;

pub struct MarkdownEditor {
    pub doc: Document,
    pub focus_handle: FocusHandle,
    pub theme: Theme,
    pub config: AppConfig,
    pub zoom_scale: f32,
    marked_range: Option<Range<usize>>,
    selection_drag: SelectionDragState,
    preferred_x: Option<Pixels>,
    active_source_block: Option<usize>,
    /// 当前正打开顶层标题级别选择器的标题行索引（用于保持对应 `Hx` 徽标常显与主题高亮）。
    heading_picker_line: Option<usize>,
    toggled_html_details: HashSet<u64>,
    /// 正在后台计算字数统计的文档编辑版本号，避免同一修订被重复派发。
    stats_in_flight_rev: Option<u64>,
    viewport: ViewportState,
    cache: RenderCacheState,
    table: TableState,
    mermaid: MermaidState,
    block_drag: BlockDragState,
    links: LinkState,
    find: FindHighlightState,
    _sub: Subscription,
}

impl MarkdownEditor {
    pub fn new(doc: Document, theme: Theme, config: AppConfig, cx: &mut Context<Self>) -> Self {
        let table_cell_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("", cx);
            inp.set_multiline_wrap(true);
            inp.set_allow_newlines(true);
            inp.intercept_tabular_paste = true;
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
            SimpleInputEvent::TabularPaste(raw) => {
                this.paste_tsv_into_active_table_cell(raw, cx);
            }
            _ => {}
        });
        let cache = RenderCacheState::new(&theme, &config, cx.text_system());
        let initial_outline = doc.active_outline();
        Self {
            doc,
            focus_handle: cx.focus_handle(),
            theme,
            config,
            zoom_scale: 1.0,
            marked_range: None,
            selection_drag: SelectionDragState::default(),
            preferred_x: None,
            active_source_block: None,
            heading_picker_line: None,
            toggled_html_details: HashSet::new(),
            stats_in_flight_rev: None,
            viewport: ViewportState::new(initial_outline),
            cache,
            table: TableState::new(table_cell_input),
            mermaid: MermaidState::default(),
            block_drag: BlockDragState::default(),
            links: LinkState::default(),
            find: FindHighlightState::default(),
            _sub: sub,
        }
    }

    /// 返回当前文档中已匹配的查找结果切片。
    pub fn find_matches(&self) -> &[FindMatch] {
        self.find.matches()
    }

    /// 返回当前高亮选中的查找匹配索引。
    pub fn active_find_idx(&self) -> Option<usize> {
        self.find.active_idx()
    }

    /// 更新当前查找匹配列表与焦点匹配索引。
    pub fn set_find_matches(&mut self, matches: Vec<FindMatch>, active_idx: Option<usize>) {
        self.find.set_matches(matches, active_idx);
    }

    /// 更新当前高亮的查找匹配索引。
    pub fn set_active_find_idx(&mut self, active_idx: Option<usize>) {
        self.find.set_active(active_idx);
    }

    /// 清空当前文档的查找匹配与焦点高亮索引。
    pub fn clear_find_matches(&mut self) {
        self.find.clear();
    }

    /// 在保存或磁盘全量重载前提交活跃 IME 预编辑；仅在底层 `edit_revision` 推进时发射 `DocumentChanged`，
    /// 并返回是否实际修改了文档正文。
    pub fn commit_composition_before_save(&mut self, cx: &mut Context<Self>) -> bool {
        let had_marked = self.doc.is_composing() || self.marked_range.is_some();
        let changed = self.commit_active_composition(false, cx);
        if changed {
            self.emit_document_changed(false, cx);
        } else if had_marked {
            cx.notify();
        }
        changed
    }

    /// 供外部宿主（如查找替换）在直接改写 `self.doc` 后清理过期块拖拽并统一发射 `DocumentChanged`。
    pub fn finish_external_doc_edit(
        &mut self,
        follow_cursor: bool,
        cx: &mut Context<Self>,
    ) -> DocumentChangeMeta {
        let _ = self.clear_stale_block_drag();
        let meta = DocumentChangeMeta::from_document(&self.doc);
        self.emit_document_changed(follow_cursor, cx);
        meta
    }

    /// 返回当前打开标题级别选择器的标题行索引。
    pub fn heading_picker_line(&self) -> Option<usize> {
        self.heading_picker_line
    }

    /// 设置当前打开标题级别选择器的标题行索引。
    pub fn set_heading_picker_line(&mut self, line: Option<usize>) {
        self.heading_picker_line = line;
    }

    /// 返回当前视口（含文档末尾光标修正）对应的大纲标题索引。
    pub fn viewport_active_outline_idx(&self) -> Option<usize> {
        self.viewport.active_outline_idx
    }

    /// 退出当前表格单元格编辑、表格源码卡片或块级源码编辑态，返回此前是否存在活跃编辑态。
    pub fn clear_active_edit_modes(&mut self) -> bool {
        let had = self.table.is_editing() || self.active_source_block.is_some();
        self.table.clear_editing();
        self.active_source_block = None;
        had
    }

    pub(in crate::editor_view) fn cached_html_nodes(&self, raw: &str) -> Rc<Vec<HtmlNode>> {
        let mut hasher = DefaultHasher::new();
        raw.hash(&mut hasher);
        let key = hasher.finish();
        if let Some((cached_raw, nodes)) = self.cache.html_ast_cache.borrow().get(&key)
            && cached_raw == raw
        {
            return Rc::clone(nodes);
        }
        let nodes = Rc::new(parse_html_nodes(raw));
        let mut cache = self.cache.html_ast_cache.borrow_mut();
        cache.insert(key, (raw.to_string(), Rc::clone(&nodes)));
        nodes
    }

    pub fn apply_theme(&mut self, theme: Theme, config: AppConfig, cx: &mut Context<Self>) {
        self.theme = theme.clone();
        self.config = config;
        if !self.config.typewriter_mode {
            self.set_pending_typewriter_center(false);
        }
        self.cache
            .refresh_fonts(&self.theme, &self.config, cx.text_system());
        self.table
            .cell_input
            .update(cx, |i, _| i.apply_theme(&theme));
    }

    /// 全量重载磁盘内容后清理临时编辑态与缓存，并按最新块结构重建虚拟高度索引与滚动边界。
    pub fn reset_layout_after_reload(&mut self) {
        self.active_source_block = None;
        self.marked_range = self.doc.composition_range();
        self.selection_drag.finish();
        self.preferred_x = None;
        self.stats_in_flight_rev = None;
        self.doc.outline_collapsed.clear();

        self.table.reset_on_reload();
        self.mermaid.reset_on_reload();
        self.clear_block_drag_state();
        self.links.reset();
        self.find.clear();
        self.cache.clear_line_records();
        self.viewport.reset_on_reload();

        // 重置并按最新块结构重建虚拟高度索引，避免残留旧版实测高度导致空白或错位。
        let base_sz = self.base_font_size();
        let max_w = self.config.content_max_width.clamp(560.0, 1400.0);
        let top_pad = self.editor_top_pad();
        let estimate_w = self.effective_content_width(max_w);
        self.sync_virtual_layout(estimate_w, base_sz, top_pad);

        // 若新版本比原文档更短，将滚动偏移夹紧到重建后的有效高度范围内。
        let cur_off = self.viewport.scroll_handle.offset();
        let scrolled = (-f32::from(cur_off.y)).max(0.0);
        let vp_h = f32::from(self.viewport.scroll_handle.bounds().size.height);
        let model_h = self.viewport.vlayout.borrow().content_height();
        let (_, bottom_pad) = self.typewriter_padding();
        let max_scroll = if vp_h > 1.0 {
            (model_h + bottom_pad - vp_h).max(0.0)
        } else {
            model_h
        };
        if scrolled > max_scroll {
            self.viewport
                .scroll_handle
                .set_offset(point(cur_off.x, px(-max_scroll)));
        }
        self.viewport.active_outline_idx = self.doc.active_outline();
        self.viewport
            .last_scroll_spy_y
            .set((-f32::from(self.viewport.scroll_handle.offset().y)).max(0.0));
    }

    /// 根据重载结果复位临时编辑态并请求重绘。
    fn handle_reload_outcome(
        &mut self,
        outcome: ReloadOutcome,
        cx: &mut Context<Self>,
    ) -> ReloadOutcome {
        match outcome {
            ReloadOutcome::Reloaded => {
                self.reset_layout_after_reload();
                cx.notify();
            }
            ReloadOutcome::Missing | ReloadOutcome::Restored => {
                cx.notify();
            }
            ReloadOutcome::NoFile | ReloadOutcome::Unchanged | ReloadOutcome::Conflict => {}
        }
        outcome
    }

    /// 磁盘文件被外部修改或删改后同步内容与磁盘状态；内容重载时一并复位临时编辑态。
    /// 同步由外层监听与巡检驱动，这里不 emit 事件，避免在宿主自身更新中重入回调。
    #[allow(dead_code)]
    pub fn reload_from_disk(&mut self, cx: &mut Context<Self>) -> ReloadOutcome {
        let outcome = self.doc.reload_if_changed();
        self.handle_reload_outcome(outcome, cx)
    }

    /// 应用后台 I/O 线程探测到的磁盘变更结果（零主线程 I/O）。
    pub fn apply_disk_probe(
        &mut self,
        probe: DiskProbeResult,
        cx: &mut Context<Self>,
    ) -> ReloadOutcome {
        // 仅在磁盘文件确实发生变更时先提交未落盘的 IME 预编辑，
        // 避免定期 Unchanged 探针打断正在输入的输入法组合态。
        let committed_preedit = if matches!(probe, DiskProbeResult::Changed { .. }) {
            self.commit_active_composition(false, cx)
        } else {
            false
        };
        let outcome = self.doc.apply_disk_probe(probe);
        let res = self.handle_reload_outcome(outcome, cx);
        if committed_preedit
            && !matches!(
                res,
                ReloadOutcome::Reloaded | ReloadOutcome::Missing | ReloadOutcome::Restored
            )
        {
            cx.notify();
        }
        res
    }

    /// 应用大文件两阶段打开后台解析完成的完整快照（O(1) 切换并复位临时编辑态）。
    pub fn finish_staged_load(
        &mut self,
        stamp: Option<DiskStamp>,
        snapshot: ParsedDiskSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.doc.finish_staged_load(stamp, snapshot);
        let _ = self.handle_reload_outcome(ReloadOutcome::Reloaded, cx);
    }

    pub fn jump_to_byte(&mut self, byte_offset: usize, cx: &mut Context<Self>) {
        self.table.active_cell = None;
        self.table.active_source = None;
        self.active_source_block = None;
        self.set_pending_typewriter_center(false);
        let safe_offset = clamp_offset_out_of_hidden_prefix(&self.doc, byte_offset);
        self.doc.set_cursor(safe_offset, false);
        let target_block = self.doc.active_block_index().unwrap_or(0);
        self.viewport.pending_scroll = Some(PendingScroll::TopOfBlock(target_block));
        self.sync_viewport_outline_with_cursor(cx);
        cx.notify();
    }

    /// 查找跳转落入可折叠或可视化块（Frontmatter、HTML、Mermaid、表格）时自动切换至源码展开态。
    pub fn reveal_block_for_offset(&mut self, offset: usize) {
        let clamped = self.doc.buffer.clamp_byte_to_char_boundary(offset);
        let line = self.doc.buffer.byte_to_line(clamped);
        self.table.active_cell = None;
        self.table.active_source = None;
        self.active_source_block = None;
        match resolve_block_reveal_target(&self.doc.blocks, line) {
            BlockRevealTarget::SourceBlock(block_ix) => {
                self.active_source_block = Some(block_ix);
            }
            BlockRevealTarget::TableSource {
                start_line,
                end_line,
            } => {
                self.table.active_source = Some(ActiveTableSource {
                    start_line,
                    end_line,
                    known_total_lines: self.doc.buffer.len_lines(),
                });
            }
            BlockRevealTarget::None => {}
        }
    }

    /// 跳转到指定缓冲区间：安全钳位至字符边界、提交 IME 组合、设置选区、展开宿主块并滚动入视口。
    pub fn jump_to_match_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.commit_active_composition(true, cx);
        let s = self
            .doc
            .buffer
            .clamp_byte_to_char_boundary(range.start.min(range.end));
        let e = self
            .doc
            .buffer
            .clamp_byte_to_char_boundary(range.start.max(range.end));
        self.preferred_x = None;
        self.doc.selection = zeroview_core::Selection::new(s, e);
        self.doc.selection_reversed = false;
        self.reveal_block_for_offset(s);
        self.sync_viewport_outline_with_cursor(cx);
        self.scroll_to_cursor();
        cx.notify();
    }

    /// 切换某个标题的大纲折叠状态，返回切换后的状态。
    pub fn toggle_outline_collapsed(&mut self, byte_offset: usize) -> bool {
        self.doc.toggle_outline_collapsed(byte_offset)
    }

    /// 原位更新指定围栏代码块的语言标识（供顶层语言下拉选择器调用）。
    pub fn set_code_block_language(
        &mut self,
        block_index: usize,
        new_lang: &str,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        let had_table_cell = self.table.active_cell.take().is_some();
        let was_composing = self.commit_active_composition(false, cx);
        let changed = self.doc.set_code_block_language(block_index, new_lang);
        if changed {
            // 同步清除该块 Mermaid 视图态，既取消在途 180ms 清晰化重栅格化，也避免切回时残留旧缩放/平移。
            self.mermaid.clear_block(block_index);
        }
        if changed || was_composing {
            // 仅通知文档变更与重绘，不强行滚动回旧光标位置，避免长文档异位改语言时视口跳离当前代码块。
            self.emit_document_changed(false, cx);
        } else if had_table_cell {
            cx.notify();
        }
    }

    /// 原位更新指定标题行的级别（供顶层标题级别选择器调用，不强行滚动视口回旧光标）。
    pub fn set_heading_at_line(&mut self, line_idx: usize, level: u8, cx: &mut Context<Self>) {
        if self.doc.is_loading_full {
            return;
        }
        let had_table_cell = self.table.active_cell.take().is_some();
        let was_composing = self.commit_active_composition(false, cx);
        let changed = self.doc.set_heading_at_line(line_idx, level);
        if changed || was_composing {
            // 不强制将视口跳回旧光标，确保悬停修改远端标题时页面保持稳定。
            self.emit_document_changed(false, cx);
        } else if had_table_cell {
            cx.notify();
        }
    }

    /// 开始大纲拖动前收口编辑器内临时交互态并提交活跃 IME 预编辑，防止偏移漂移。
    pub fn prepare_for_outline_drag(&mut self, cx: &mut Context<Self>) {
        let was_composing = self.commit_active_composition(false, cx);
        let had_transient = self.table.active_cell.take().is_some()
            || self.table.drag.take().is_some()
            || self.active_source_block.take().is_some()
            || self.table.active_source.take().is_some()
            || self.mermaid.active.take().is_some()
            || self.mermaid.pan.take().is_some()
            || self.selection_drag.active
            || self.links.press.take().is_some()
            || self.links.pending_click.take().is_some()
            || self.has_any_block_drag_state();
        self.clear_block_drag_state();
        self.selection_drag.finish();
        if was_composing {
            self.emit_document_changed(false, cx);
        } else if had_transient {
            cx.notify();
        }
    }

    /// 执行大纲章节原子搬移，同步刷新文档变更事件并将光标与视口定位至搬移后的标题。
    pub fn move_outline_section(
        &mut self,
        src_idx: usize,
        drop: OutlineDropPosition,
        cx: &mut Context<Self>,
    ) -> Option<OutlineMoveOutcome> {
        if self.doc.is_loading_full {
            return None;
        }
        self.prepare_for_outline_drag(cx);
        let outcome = self.doc.move_outline_section(src_idx, drop)?;
        self.emit_document_changed(false, cx);
        self.jump_to_byte(outcome.new_heading_byte_offset, cx);
        Some(outcome)
    }

    pub(in crate::editor_view) fn is_selecting(&self) -> bool {
        self.selection_drag.active
    }

    pub(in crate::editor_view) fn base_font_size(&self) -> f32 {
        (self.config.font_size * self.zoom_scale).clamp(11.0, 32.0)
    }

    pub(in crate::editor_view) fn body_font(&self) -> Font {
        self.cache.body_font.clone()
    }

    pub(in crate::editor_view) fn mono_font(&self) -> Font {
        self.cache.mono_font.clone()
    }

    pub(in crate::editor_view) fn italic_for_font(&self, font: &Font, cx: &Context<Self>) -> Font {
        if font.family == self.cache.body_font.family && font.weight == self.cache.body_font.weight
        {
            self.cache.italic_body_font.clone()
        } else {
            crate::fonts::italic_font(cx.text_system(), font)
        }
    }

    pub(in crate::editor_view) fn emit_changed(&mut self, cx: &mut Context<Self>) {
        self.emit_document_changed(true, cx);
    }

    pub(in crate::editor_view) fn emit_document_changed(
        &mut self,
        follow_cursor: bool,
        cx: &mut Context<Self>,
    ) {
        // 任何文档编辑都与底层缓冲的组合态严格同步，避免残留过期下划线区间。
        self.marked_range = self.doc.composition_range();
        // 文档发生结构或内容变更时立即收口激活态拖动与悬停预览，保留已提交后的 `block_settle`。
        self.clear_active_block_drag_fields();
        self.sync_active_table_source_lines();
        self.preferred_x = None;
        cx.emit(EditorEvent::DocumentChanged(
            DocumentChangeMeta::from_document(&self.doc),
        ));
        self.sync_viewport_outline_with_cursor(cx);
        if follow_cursor {
            self.scroll_to_cursor();
        }
        cx.notify();
    }
}
