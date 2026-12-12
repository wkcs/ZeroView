//! 编辑器输入事件、光标命中与链接跳转、键盘导航/格式化动作、鼠标选区、右键菜单及文件拖放。

use super::MarkdownEditor;
use super::blocks::media::{
    expand_image_save_folder, has_url_scheme, heading_slug, loose_slug, percent_decode,
};
use super::live_line::{
    locate_wrapped_segment, wrapped_lines_index_for_position_aligned,
    wrapped_lines_index_for_visual_row, wrapped_lines_position_for_index,
    wrapped_lines_visual_row_count, wrapped_segment_metrics,
};
use super::state::{
    CodeLangPickerRequest, EditorContextMenuRequest, EditorEvent, HeadingLevelPickerRequest,
    SelectionDragGranularity,
};
use super::table::{
    ActiveTableCell, first_link_in_markdown_cell, locate_table_cell_at_byte,
    try_clear_table_selection_safely,
};
use super::viewport::LineLayoutRecord;
use crate::actions::*;
use crate::html_render::LinkClickHandler;
use gpui::{
    App, ClickEvent, Context, ExternalPaths, Modifiers, ModifiersChangedEvent, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Window, point, px,
};
use std::path::{Path, PathBuf};
use zeroview_core::{
    BlockKind, Document, ProjectedLine, Selection, ViewMode, visible_line_content_start,
};
use zeroview_export::{format_image_ref, import_image_file, is_image_path, resolve_image_path};

/// 将字节偏移钳位至合法 UTF-8 字符边界，并在 `LivePreview` 下避让标题/列表/引用的隐藏前缀区间
/// `[line_start..content_start)`，防止光标落入 `# ` / `- ` / `> ` 内部造成“隐身”或输入错位；
/// `ViewMode::Source` 下 `visible_line_content_start` 返回 `line_start`，保持原位不变。
pub(crate) fn clamp_offset_out_of_hidden_prefix(doc: &Document, offset: usize) -> usize {
    let clamped = doc.buffer.clamp_byte_to_char_boundary(offset);
    let line_idx = doc.buffer.byte_to_line(clamped);
    let content_start = visible_line_content_start(doc, line_idx);
    clamped.max(content_start)
}

/// 切换视图模式后，若已回到 `LivePreview` 且当前选区处于折叠态，则将光标钳位出隐藏前缀，
/// 避免在源码模式下光标位于 `#` / `-` / `>` 前切回实时预览后隐身。
pub(in crate::editor_view) fn clamp_collapsed_cursor_after_mode_switch(doc: &mut Document) {
    if doc.view_mode == ViewMode::LivePreview && doc.selection.is_collapsed() {
        let cur = doc.cursor_byte();
        let safe = clamp_offset_out_of_hidden_prefix(doc, cur);
        if safe != cur {
            doc.set_cursor(safe, false);
        }
    }
}

/// 在 `ProjectedLine` 样式段中严格查找覆盖 `disp` 的非空链接目标（过滤空目标或纯空白 URL）。
pub(in crate::editor_view) fn strict_link_at_display_offset(
    projected: &ProjectedLine,
    disp: usize,
) -> Option<String> {
    for run in &projected.runs {
        if disp >= run.display_range.start && disp < run.display_range.end {
            return run.style.link_url.clone().filter(|u| !u.trim().is_empty());
        }
    }
    None
}

/// 计算画布非表格区域右键后的目标光标偏移：
/// - 若当前已有非空选区且命中点位于选区范围内（含边界），返回 `None` 保留原选区；
/// - 否则返回新光标偏移（`LivePreview` 下若落入隐藏前缀则归位至 `visible_line_content_start`）。
pub(in crate::editor_view) fn resolve_right_click_cursor_target(
    doc: &Document,
    hit_offset: usize,
) -> Option<usize> {
    let clamped = doc.buffer.clamp_byte_to_char_boundary(hit_offset);
    let cur_range = doc
        .buffer
        .clamp_range_to_char_boundary(doc.selection.range());
    if !cur_range.is_empty() && clamped >= cur_range.start && clamped <= cur_range.end {
        return None;
    }
    Some(clamp_offset_out_of_hidden_prefix(doc, clamped))
}

/// 将文档块类型映射为右键菜单所需的块元数据 `(heading_level, in_blockquote, in_list, is_paragraph)`。
/// 仅当当前块为普通段落或空行时将 `is_paragraph` 置为 `true`，避免在数学块/HTML 块/Frontmatter/图片块上误勾「正文」。
pub(in crate::editor_view) fn classify_block_for_context_menu(
    kind: &BlockKind,
) -> (Option<u8>, bool, bool, bool) {
    match kind {
        BlockKind::Heading { level, .. } => (Some(*level), false, false, false),
        BlockKind::Blockquote { .. } | BlockKind::Callout { .. } => (None, true, false, false),
        BlockKind::ListItem { .. } => (None, false, true, false),
        BlockKind::Paragraph { .. } | BlockKind::BlankLine => (None, false, false, true),
        _ => (None, false, false, false),
    }
}

/// 鼠标按下与松开间距平方超过该阈值（4px）即视为拖选而非单击。
pub(in crate::editor_view) const SELECTION_DRAG_THRESHOLD_SQ: f32 = 16.0;

/// 判断一次 `ClickEvent` 在按下与松开之间是否发生了超出点击阈值的位移。
pub(in crate::editor_view) fn click_moved_past_threshold(ev: &ClickEvent) -> bool {
    match ev {
        ClickEvent::Mouse(m) => {
            let dx = f32::from(m.up.position.x - m.down.position.x);
            let dy = f32::from(m.up.position.y - m.down.position.y);
            dx * dx + dy * dy > SELECTION_DRAG_THRESHOLD_SQ
        }
        ClickEvent::Keyboard(_) => false,
    }
}

/// 判断指定块类型在成为 `active_block` 时是否会发生显著块级变形（弹出工具栏或切源码框）。
pub(in crate::editor_view) fn block_morphs_on_active(kind: &BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Table { .. }
            | BlockKind::MathBlock { .. }
            | BlockKind::ImageBlock { .. }
            | BlockKind::ThematicBreak
            | BlockKind::Toc
            | BlockKind::LinkDef { .. }
            | BlockKind::Frontmatter { .. }
            | BlockKind::HtmlBlock { .. }
    )
}

/// 计算本帧应传给块渲染层的有效激活块：
/// - 拖选进行中冻结为起拖前的 `frozen_active_block`，避免指针路过表格/图片/数学块时整屏变形跳动；
/// - 折叠光标态直接返回当前光标所在块，保持原有所见即所得点哪改哪体验；
/// - 非空选区态仅当选区完全落于单个块内且（该块不会变形，或起拖前本就处于编辑态）才保持激活。
pub(in crate::editor_view) fn resolve_effective_active_block(
    doc: &Document,
    is_selecting: bool,
    frozen_active_block: Option<usize>,
    retained_active_block: Option<usize>,
) -> Option<usize> {
    if is_selecting {
        return frozen_active_block;
    }
    if doc.selection.is_collapsed() {
        return doc.active_block_index();
    }
    let ix = doc.active_block_index()?;
    let block = doc.blocks.get(ix)?;
    let sel = doc.selection.range();
    if sel.start >= block.range.start
        && sel.end <= block.range.end
        && (!block_morphs_on_active(&block.kind) || retained_active_block == Some(ix))
    {
        Some(ix)
    } else {
        None
    }
}

/// 根据当前指针纵坐标与视口上下边界 `[vp_top, vp_bottom]` 计算拖选边缘自动滚动步长（`scroll_handle.offset.y` 增量）：
/// - 靠近/越过顶部边缘返回正值（向上翻看更早内容）；
/// - 靠近/越过底部边缘返回负值（向下翻看后续内容）；
/// - 位于视口内部安全区或视口无效时返回 `0.0`。
pub(in crate::editor_view) fn compute_selection_autoscroll_delta(
    pointer_y: f32,
    vp_top: f32,
    vp_bottom: f32,
) -> f32 {
    let vp_h = vp_bottom - vp_top;
    if vp_h <= 1.0 {
        return 0.0;
    }
    const EDGE_ZONE: f32 = 36.0;
    const MAX_OUTSIDE: f32 = 160.0;
    const MIN_STEP: f32 = 4.0;
    const MAX_STEP: f32 = 36.0;

    let zone = EDGE_ZONE.min(vp_h * 0.25);
    if pointer_y < vp_top + zone {
        let depth = (vp_top + zone - pointer_y).clamp(0.0, zone + MAX_OUTSIDE);
        let t = (depth / (zone + MAX_OUTSIDE)).clamp(0.0, 1.0);
        MIN_STEP + (MAX_STEP - MIN_STEP) * t * t
    } else if pointer_y > vp_bottom - zone {
        let depth = (pointer_y - (vp_bottom - zone)).clamp(0.0, zone + MAX_OUTSIDE);
        let t = (depth / (zone + MAX_OUTSIDE)).clamp(0.0, 1.0);
        -(MIN_STEP + (MAX_STEP - MIN_STEP) * t * t)
    } else {
        0.0
    }
}

/// 根据拖选粒度（字符 / 双击选词 / 三击选行）与当前命中字节偏移计算 `(anchor, head)`。
pub(in crate::editor_view) fn compute_drag_selection_endpoints(
    doc: &Document,
    granularity: &SelectionDragGranularity,
    hit_offset: usize,
) -> (usize, usize) {
    let hit = doc.buffer.clamp_byte_to_char_boundary(hit_offset);
    match granularity {
        SelectionDragGranularity::Char => (doc.selection.anchor, hit),
        SelectionDragGranularity::Word { anchor_range } => {
            let target = doc.buffer.word_range_at(hit);
            if hit < anchor_range.start {
                (anchor_range.end, target.start.min(anchor_range.start))
            } else {
                (anchor_range.start, target.end.max(anchor_range.end))
            }
        }
        SelectionDragGranularity::Line { anchor_range } => {
            let target = doc.buffer.line_select_range(hit);
            if hit < anchor_range.start {
                (anchor_range.end, target.start.min(anchor_range.start))
            } else {
                (anchor_range.start, target.end.max(anchor_range.end))
            }
        }
    }
}

/// 链接跳转修饰键：macOS 只用 Cmd（platform），其他平台只用 Ctrl。
pub(in crate::editor_view) fn link_modifier_held(modifiers: &Modifiers) -> bool {
    #[cfg(target_os = "macos")]
    {
        modifiers.platform
    }
    #[cfg(not(target_os = "macos"))]
    {
        modifiers.control
    }
}

impl MarkdownEditor {
    /// 从右键上下文菜单打开链接（复用统一的 `#anchor`/本地相对文件/外部 URL 处理逻辑）。
    pub fn open_context_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_link(url, cx);
        // 右键菜单没有紧随的表格单元格 click 事件，必须复位消费标记以免吞掉下一次左键单击。
        self.links.click_consumed = false;
        window.focus(&self.focus_handle);
    }

    /// 激活链接：文档内锚点、外部 URL、相对路径文件各自处理。
    pub fn activate_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let target = url.trim();
        if target.is_empty() {
            return;
        }
        // 链接点击已消费本次点击：单元格/文本不再进入编辑。
        self.links.click_consumed = true;
        self.table.active_cell = None;
        if let Some(fn_label) = target.strip_prefix("zeroview-footnote:") {
            let return_byte = self
                .links
                .press
                .map(|(_, off)| off)
                .unwrap_or_else(|| self.doc.cursor_byte());
            self.jump_to_footnote_def(fn_label, return_byte, cx);
            return;
        }
        if let Some(anchor) = target.strip_prefix('#') {
            self.jump_to_anchor(anchor, cx);
            return;
        }
        if let Some(rest) = target.strip_prefix("file://") {
            let path = PathBuf::from(percent_decode(rest));
            let fallback_url = target.to_string();
            cx.spawn(async move |this, cx| {
                let exists =
                    crate::io_pool::run_blocking_io(move || path.exists().then_some(path)).await;
                let _ = this.update(cx, |_, cx| {
                    if let Some(existing) = exists {
                        cx.emit(EditorEvent::OpenExternalFile(existing));
                    } else {
                        cx.open_url(&fallback_url);
                    }
                });
            })
            .detach();
            return;
        }
        if has_url_scheme(target) {
            cx.open_url(target);
            return;
        }
        // 相对/绝对路径：去掉 `#锚点` 后放后台 I/O 池相对当前文档目录解析，避免网络盘卡主线程。
        let path_part = target.split('#').next().unwrap_or(target);
        if !path_part.is_empty() {
            let doc_path = self.doc.path.clone();
            let path_part_owned = path_part.to_string();
            let fallback_url = target.to_string();
            cx.spawn(async move |this, cx| {
                let resolved = crate::io_pool::run_blocking_io(move || {
                    resolve_image_path(doc_path.as_deref(), &path_part_owned).filter(|p| p.exists())
                })
                .await;
                let _ = this.update(cx, |_, cx| {
                    if let Some(existing) = resolved {
                        cx.emit(EditorEvent::OpenExternalFile(existing));
                    } else {
                        cx.open_url(&fallback_url);
                    }
                });
            })
            .detach();
            return;
        }
        cx.open_url(target);
    }

    /// 跳转到指定归一化标签的脚注定义处，并记录跳转前正文偏移供 `↩` 一键返回。
    pub(in crate::editor_view) fn jump_to_footnote_def(
        &mut self,
        normalized_label: &str,
        return_byte: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = zeroview_core::normalize_ref_label(normalized_label);
        let Some(meta) = self.doc.footnote_defs.get(&key).cloned() else {
            cx.emit(EditorEvent::Notify(format!(
                "未找到脚注定义 [^{normalized_label}]"
            )));
            return false;
        };
        self.links.footnote_return = Some((key, return_byte));
        self.jump_to_byte(meta.byte_offset, cx);
        true
    }

    /// 从脚注定义处跳回正文对应 `[^label]` 引用点（优先返回上次点击来源偏移，否则定位文中首次引用）。
    pub(in crate::editor_view) fn jump_back_to_footnote_ref(
        &mut self,
        normalized_label: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = zeroview_core::normalize_ref_label(normalized_label);
        if let Some((saved_label, saved_byte)) = self.links.footnote_return.as_ref()
            && saved_label == &key
            && *saved_byte <= self.doc.buffer.len_bytes()
        {
            let target = self.doc.buffer.clamp_byte_to_char_boundary(*saved_byte);
            self.jump_to_byte(target, cx);
            return true;
        }
        // 在正文块中查找首个匹配的 `InlineSpanKind::FootnoteRef`
        for block in &self.doc.blocks {
            if matches!(
                block.kind,
                BlockKind::FootnoteDef { .. }
                    | BlockKind::CodeBlock { .. }
                    | BlockKind::MathBlock { .. }
                    | BlockKind::Frontmatter { .. }
                    | BlockKind::HtmlBlock { .. }
            ) {
                continue;
            }
            for line_idx in block.line_range.clone() {
                let line_range = self.doc.buffer.line_byte_range(line_idx);
                let line_text = self.doc.buffer.line_text(line_idx);
                if !line_text.contains("[^") {
                    continue;
                }
                for span in zeroview_core::parse_inline_spans(&line_text, line_range.start) {
                    if span.kind == zeroview_core::InlineSpanKind::FootnoteRef
                        && span.url.as_deref() == Some(key.as_str())
                    {
                        self.jump_to_byte(span.full_range.start, cx);
                        return true;
                    }
                }
            }
        }
        cx.emit(EditorEvent::Notify(format!(
            "正文中未找到 [^{normalized_label}] 引用"
        )));
        false
    }

    /// 按标题锚点跳到当前文档对应标题；找不到返回 false。
    fn jump_to_anchor(&mut self, anchor: &str, cx: &mut Context<Self>) -> bool {
        let anchor = percent_decode(anchor);
        let anchor = anchor.trim();
        if anchor.is_empty() {
            return false;
        }
        let wanted = heading_slug(anchor);
        let loose = loose_slug(anchor);
        let found = self.doc.outline.iter().find(|item| {
            heading_slug(&item.title) == wanted
                || item.title.eq_ignore_ascii_case(anchor)
                || (!loose.is_empty() && loose_slug(&item.title) == loose)
        });
        let Some(item) = found else {
            return false;
        };
        let byte_offset = item.byte_offset;
        self.jump_to_byte(byte_offset, cx);
        true
    }

    /// 计算当前帧有效的激活块索引（拖选期间冻结块级变形）。
    pub(in crate::editor_view) fn effective_active_block(&self) -> Option<usize> {
        resolve_effective_active_block(
            &self.doc,
            self.selection_drag.active,
            self.selection_drag.frozen_active_block,
            self.selection_drag.retained_active_block,
        )
    }

    /// 判断块/单元格级 `on_click` 是否应被忽略（本次左键已演变为拖选或选区非空）。
    pub(in crate::editor_view) fn should_ignore_block_click(&self, ev: &ClickEvent) -> bool {
        self.selection_drag.moved_past_threshold
            || !self.doc.selection.is_collapsed()
            || click_moved_past_threshold(ev)
    }

    pub(in crate::editor_view) fn hit_test(&self, pos: Point<Pixels>) -> usize {
        let records = self.cache.line_records.borrow();
        let vp = self.viewport.scroll_handle.bounds();
        let viewport_y = (f32::from(vp.size.height) > 1.0).then_some((vp.top(), vp.bottom()));
        hit_test_in_records_with_viewport(&self.doc, &records, pos, viewport_y)
    }

    /// 严格判断窗口坐标 `pos` 是否直接命中某行布局内真实链接字形范围：
    /// 不回退 `hit_test(pos)` 兜底，也不吸附行右侧或文档底部空白区域。
    fn link_at_point_strict(&self, pos: Point<Pixels>) -> Option<String> {
        let records = self.cache.line_records.borrow();
        for rec in records.iter() {
            if rec.atomic_block || !rec.bounds.contains(&pos) {
                continue;
            }
            let local = pos - rec.bounds.origin;
            let disp = wrapped_lines_index_for_position_aligned(
                &rec.wrapped_lines,
                local,
                rec.line_height,
                rec.text_align,
                rec.bounds.size.width,
                true,
            )?;
            return strict_link_at_display_offset(&rec.projected, disp);
        }
        None
    }

    fn caret_screen_x(&self, buffer_offset: usize) -> Pixels {
        let records = self.cache.line_records.borrow();
        let line_idx = self.doc.buffer.byte_to_line(buffer_offset);
        if let Some(rec) = records.iter().find(|r| r.line_index == line_idx) {
            let disp = rec.projected.buffer_to_display(buffer_offset);
            if let Some(pt) =
                wrapped_lines_position_for_index(&rec.wrapped_lines, disp, rec.line_height)
            {
                return rec.bounds.left() + pt.x;
            }
            return rec.bounds.left();
        }
        px(120.0)
    }

    /// 根据当前滚动视口高度与正文字号估算翻页动作跨越的行数（最少 10 行）。
    fn page_line_step(&self) -> isize {
        let vp_h = f32::from(self.viewport.scroll_handle.bounds().size.height);
        let line_h = self.base_font_size() * self.config.line_height;
        compute_page_line_step(vp_h, line_h)
    }

    fn move_vertical(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        self.commit_active_composition(true, cx);
        let cur_byte = self.doc.cursor_byte();
        let target_x = if let Some(x) = self.preferred_x {
            x
        } else {
            let x = self.caret_screen_x(cur_byte);
            self.preferred_x = Some(x);
            x
        };

        let cur_line = self.doc.cursor_line();

        // 优先尝试在当前逻辑行（含 `<br>` 多分段与段内软换行）内部按视觉行偏移平滑移动。
        if delta != 0 {
            let within_line_offset = {
                let records = self.cache.line_records.borrow();
                records
                    .iter()
                    .find(|r| r.line_index == cur_line)
                    .and_then(|rec| {
                        let total_rows = wrapped_lines_visual_row_count(&rec.wrapped_lines);
                        if total_rows <= 1 {
                            return None;
                        }
                        let lh = f32::from(rec.line_height).max(1.0);
                        let disp = rec.projected.buffer_to_display(cur_byte);
                        let segs = wrapped_segment_metrics(&rec.wrapped_lines, rec.line_height);
                        let (seg_ix, local_idx, _y_off) = locate_wrapped_segment(&segs, disp);
                        let wl = rec.wrapped_lines.get(seg_ix)?;
                        let rows_before: usize = rec.wrapped_lines[..seg_ix]
                            .iter()
                            .map(|w| w.wrap_boundaries.len() + 1)
                            .sum();
                        let seg_pos = wl
                            .position_for_index(local_idx, rec.line_height)
                            .unwrap_or_default();
                        let row_in_seg =
                            (((f32::from(seg_pos.y) + lh * 0.25) / lh).floor().max(0.0) as usize)
                                .min(wl.wrap_boundaries.len());
                        let cur_row = (rows_before + row_in_seg).min(total_rows - 1);
                        let target_row_isize = cur_row as isize + delta;
                        if target_row_isize < 0 || target_row_isize >= total_rows as isize {
                            return None;
                        }
                        let mut next_row = target_row_isize as usize;
                        let local_x = (target_x - rec.bounds.left()).max(px(0.0));
                        let mut next_disp = wrapped_lines_index_for_visual_row(
                            &rec.wrapped_lines,
                            next_row,
                            local_x,
                            rec.line_height,
                        )?;
                        // 规避 GPUI 软换行边界索引归属上一行末尾导致的原地踏步
                        if (delta > 0 && next_disp <= disp) || (delta < 0 && next_disp >= disp) {
                            if delta > 0 && next_row + 1 < total_rows {
                                next_row += 1;
                            } else if delta < 0
                                && let Some(prev) = next_row.checked_sub(1)
                            {
                                next_row = prev;
                            } else {
                                return None;
                            }
                            next_disp = wrapped_lines_index_for_visual_row(
                                &rec.wrapped_lines,
                                next_row,
                                local_x,
                                rec.line_height,
                            )?;
                        }
                        Some(rec.projected.display_to_buffer(next_disp))
                    })
            };
            if let Some(offset) = within_line_offset {
                self.finish_cursor_move(offset, extend, false, cx);
                return;
            }
        }

        let next_line = if delta < 0 {
            cur_line.saturating_sub(delta.unsigned_abs())
        } else {
            (cur_line + delta as usize).min(self.doc.buffer.len_lines().saturating_sub(1))
        };

        let target_offset = {
            let records = self.cache.line_records.borrow();
            if let Some(rec) = records.iter().find(|r| r.line_index == next_line) {
                if !rec.wrapped_lines.is_empty() {
                    let total_rows = wrapped_lines_visual_row_count(&rec.wrapped_lines);
                    let entry_row =
                        visual_row_entry_for_line_move(cur_line, next_line, delta, total_rows);
                    let local_x = (target_x - rec.bounds.left()).max(px(0.0));
                    let disp = wrapped_lines_index_for_visual_row(
                        &rec.wrapped_lines,
                        entry_row,
                        local_x,
                        rec.line_height,
                    )
                    .unwrap_or(0);
                    rec.projected.display_to_buffer(disp)
                } else {
                    clamp_offset_out_of_hidden_prefix(&self.doc, rec.buffer_range.start)
                }
            } else {
                let raw = self.doc.buffer.line_byte_range(next_line).start;
                clamp_offset_out_of_hidden_prefix(&self.doc, raw)
            }
        };

        self.finish_cursor_move(target_offset, extend, false, cx);
    }

    pub(in crate::editor_view) fn finish_cursor_move(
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
        self.sync_viewport_outline_with_cursor(cx);
        self.scroll_to_cursor();
        cx.notify();
    }

    // --- Action handlers ---

    pub(in crate::editor_view) fn on_left(
        &mut self,
        _: &MoveLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let target = self.doc.smart_move_left_offset(false);
        self.finish_cursor_move(target, false, true, cx);
    }

    pub(in crate::editor_view) fn on_right(
        &mut self,
        _: &MoveRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let target = self.doc.smart_move_right_offset(false);
        self.finish_cursor_move(target, false, true, cx);
    }

    pub(in crate::editor_view) fn on_up(
        &mut self,
        _: &MoveUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.move_vertical(-1, false, cx);
    }

    pub(in crate::editor_view) fn on_down(
        &mut self,
        _: &MoveDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.move_vertical(1, false, cx);
    }

    pub(in crate::editor_view) fn on_select_left(
        &mut self,
        _: &SelectLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let prev = self.doc.smart_move_left_offset(true);
        self.finish_cursor_move(prev, true, true, cx);
    }

    pub(in crate::editor_view) fn on_select_right(
        &mut self,
        _: &SelectRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let next = self.doc.smart_move_right_offset(true);
        self.finish_cursor_move(next, true, true, cx);
    }

    pub(in crate::editor_view) fn on_select_up(
        &mut self,
        _: &SelectUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.move_vertical(-1, true, cx);
    }

    pub(in crate::editor_view) fn on_select_down(
        &mut self,
        _: &SelectDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.move_vertical(1, true, cx);
    }

    pub(in crate::editor_view) fn on_home(
        &mut self,
        _: &MoveHome,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let start = self.doc.smart_home_offset();
        self.finish_cursor_move(start, false, true, cx);
    }

    pub(in crate::editor_view) fn on_end(
        &mut self,
        _: &MoveEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let end = self.doc.buffer.line_byte_range(self.doc.cursor_line()).end;
        self.finish_cursor_move(end, false, true, cx);
    }

    pub(in crate::editor_view) fn on_select_home(
        &mut self,
        _: &SelectHome,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let start = self.doc.smart_home_offset();
        self.finish_cursor_move(start, true, true, cx);
    }

    pub(in crate::editor_view) fn on_select_end(
        &mut self,
        _: &SelectEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let end = self.doc.buffer.line_byte_range(self.doc.cursor_line()).end;
        self.finish_cursor_move(end, true, true, cx);
    }

    pub(in crate::editor_view) fn on_word_left(
        &mut self,
        _: &MoveWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let prev = self.doc.smart_move_word_left_offset(false);
        self.finish_cursor_move(prev, false, true, cx);
    }

    pub(in crate::editor_view) fn on_word_right(
        &mut self,
        _: &MoveWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let next = self.doc.smart_move_word_right_offset(false);
        self.finish_cursor_move(next, false, true, cx);
    }

    pub(in crate::editor_view) fn on_select_word_left(
        &mut self,
        _: &SelectWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let prev = self.doc.smart_move_word_left_offset(true);
        self.finish_cursor_move(prev, true, true, cx);
    }

    pub(in crate::editor_view) fn on_select_word_right(
        &mut self,
        _: &SelectWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let next = self.doc.smart_move_word_right_offset(true);
        self.finish_cursor_move(next, true, true, cx);
    }

    pub(in crate::editor_view) fn on_doc_start(
        &mut self,
        _: &MoveDocumentStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let start = clamp_offset_out_of_hidden_prefix(&self.doc, 0);
        self.finish_cursor_move(start, false, true, cx);
    }

    pub(in crate::editor_view) fn on_doc_end(
        &mut self,
        _: &MoveDocumentEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let end = self.doc.buffer.len_bytes();
        self.finish_cursor_move(end, false, true, cx);
    }

    pub(in crate::editor_view) fn on_select_doc_start(
        &mut self,
        _: &SelectDocumentStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let start = clamp_offset_out_of_hidden_prefix(&self.doc, 0);
        self.finish_cursor_move(start, true, true, cx);
    }

    pub(in crate::editor_view) fn on_select_doc_end(
        &mut self,
        _: &SelectDocumentEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let end = self.doc.buffer.len_bytes();
        self.finish_cursor_move(end, true, true, cx);
    }

    pub(in crate::editor_view) fn on_page_up(
        &mut self,
        _: &PageUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        let step = self.page_line_step();
        self.move_vertical(-step, false, cx);
    }

    pub(in crate::editor_view) fn on_page_down(
        &mut self,
        _: &PageDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        let step = self.page_line_step();
        self.move_vertical(step, false, cx);
    }

    pub(in crate::editor_view) fn on_select_page_up(
        &mut self,
        _: &SelectPageUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        let step = self.page_line_step();
        self.move_vertical(-step, true, cx);
    }

    pub(in crate::editor_view) fn on_select_page_down(
        &mut self,
        _: &SelectPageDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        let step = self.page_line_step();
        self.move_vertical(step, true, cx);
    }

    pub(in crate::editor_view) fn on_select_all(
        &mut self,
        _: &SelectAll,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_active_composition(true, cx);
        self.doc.select_all();
        cx.notify();
    }

    pub(in crate::editor_view) fn on_backspace(
        &mut self,
        _: &Backspace,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        if self.table.active_source.is_none()
            && self.active_source_block.is_none()
            && try_clear_table_selection_safely(&mut self.doc)
        {
            self.emit_changed(cx);
            return;
        }
        self.doc.backspace();
        self.emit_changed(cx);
    }

    pub(in crate::editor_view) fn on_delete(
        &mut self,
        _: &DeleteForward,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        if self.table.active_source.is_none()
            && self.active_source_block.is_none()
            && try_clear_table_selection_safely(&mut self.doc)
        {
            self.emit_changed(cx);
            return;
        }
        self.doc.delete_forward();
        self.emit_changed(cx);
    }

    pub(in crate::editor_view) fn on_delete_word_backward(
        &mut self,
        _: &DeleteWordBackward,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        self.doc.delete_word_backward();
        self.marked_range = self.doc.composition_range();
        self.emit_changed(cx);
    }

    pub(in crate::editor_view) fn on_delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        self.doc.smart_delete_to_line_start();
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    pub(in crate::editor_view) fn on_enter(
        &mut self,
        _: &Enter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        // 可视化表格内直接按 Enter：优先安全清格或进入所在单元格编辑，绝不插入原始 `\n` 拆裂表格管道结构。
        if self.doc.view_mode == ViewMode::LivePreview
            && self.table.active_source.is_none()
            && let Some((block_ix, cell_id)) =
                locate_table_cell_at_byte(&self.doc, self.doc.cursor_byte())
            && self.active_source_block != Some(block_ix)
        {
            if try_clear_table_selection_safely(&mut self.doc) {
                self.emit_changed(cx);
            } else {
                self.focus_table_cell_at(cell_id, None, window, cx);
            }
            return;
        }
        self.doc.smart_enter();
        self.emit_changed(cx);
    }

    pub(in crate::editor_view) fn on_soft_break(
        &mut self,
        _: &InsertSoftBreak,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 表格单元格激活时由 table_cell_input 的 MultilineInput 处理 Shift+Enter，避免误改主文档。
        if self.table.active_cell.is_some() {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        if self.doc.view_mode == ViewMode::LivePreview
            && self.table.active_source.is_none()
            && let Some((block_ix, _)) =
                locate_table_cell_at_byte(&self.doc, self.doc.cursor_byte())
            && self.active_source_block != Some(block_ix)
        {
            if !try_clear_table_selection_safely(&mut self.doc) {
                self.doc.insert_text("<br>");
            }
            if self.doc.edit_revision != rev_before || was_composing {
                self.emit_changed(cx);
            }
            return;
        }
        self.doc.smart_soft_break();
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    pub(in crate::editor_view) fn on_tab(
        &mut self,
        _: &Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            self.move_table_cell_tab(true, window, cx);
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        self.doc.indent_selection();
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    pub(in crate::editor_view) fn on_shift_tab(
        &mut self,
        _: &ShiftTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() {
            self.move_table_cell_tab(false, window, cx);
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        self.doc.outdent_selection();
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    pub(in crate::editor_view) fn on_undo(
        &mut self,
        _: &Undo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let exited_table_cell = self.table.active_cell.take().is_some();
        let had_block_drag = self.has_any_block_drag_state();
        self.clear_block_drag_state();
        if exited_table_cell {
            window.focus(&self.focus_handle);
        }
        let was_composing = self.commit_active_composition(false, cx);
        if self.doc.undo() || was_composing {
            self.emit_changed(cx);
        } else if exited_table_cell || had_block_drag {
            cx.notify();
        }
    }

    pub(in crate::editor_view) fn on_redo(
        &mut self,
        _: &Redo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let exited_table_cell = self.table.active_cell.take().is_some();
        let had_block_drag = self.has_any_block_drag_state();
        self.clear_block_drag_state();
        if exited_table_cell {
            window.focus(&self.focus_handle);
        }
        let was_composing = self.commit_active_composition(false, cx);
        if self.doc.redo() || was_composing {
            self.emit_changed(cx);
        } else if exited_table_cell || had_block_drag {
            cx.notify();
        }
    }

    // --- Typora Formatting Actions ---

    /// 在主文档可编辑状态下执行格式化或块级插入操作：
    /// 拦截表格单元格编辑态与大文件只读阶段，先提交未完成 IME，仅在实际修改或提交预编辑时广播变更。
    fn apply_main_doc_edit(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Document)) {
        if self.table.active_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        edit(&mut self.doc);
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    pub(in crate::editor_view) fn on_bold(
        &mut self,
        _: &FormatBold,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_inline_wrap("**"));
    }

    pub(in crate::editor_view) fn on_italic(
        &mut self,
        _: &FormatItalic,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_inline_wrap("*"));
    }

    pub(in crate::editor_view) fn on_inline_code(
        &mut self,
        _: &FormatInlineCode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_inline_wrap("`"));
    }

    pub(in crate::editor_view) fn on_strike(
        &mut self,
        _: &FormatStrikethrough,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_inline_wrap("~~"));
    }

    pub(in crate::editor_view) fn on_highlight(
        &mut self,
        _: &FormatHighlight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_inline_wrap("=="));
    }

    pub(in crate::editor_view) fn on_insert_link(
        &mut self,
        _: &InsertLink,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, Document::insert_link);
    }

    pub(in crate::editor_view) fn on_heading_1(
        &mut self,
        _: &Heading1,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(1));
    }
    pub(in crate::editor_view) fn on_heading_2(
        &mut self,
        _: &Heading2,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(2));
    }
    pub(in crate::editor_view) fn on_heading_3(
        &mut self,
        _: &Heading3,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(3));
    }
    pub(in crate::editor_view) fn on_heading_4(
        &mut self,
        _: &Heading4,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(4));
    }
    pub(in crate::editor_view) fn on_heading_5(
        &mut self,
        _: &Heading5,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(5));
    }
    pub(in crate::editor_view) fn on_heading_6(
        &mut self,
        _: &Heading6,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(6));
    }
    pub(in crate::editor_view) fn on_paragraph(
        &mut self,
        _: &Paragraph,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(0));
    }
    pub(in crate::editor_view) fn on_blockquote(
        &mut self,
        _: &ToggleBlockquote,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_line_prefix("> "));
    }
    pub(in crate::editor_view) fn on_bullet_list(
        &mut self,
        _: &ToggleBulletList,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_line_prefix("- "));
    }
    pub(in crate::editor_view) fn on_ordered_list(
        &mut self,
        _: &ToggleOrderedList,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_line_prefix("1. "));
    }
    pub(in crate::editor_view) fn on_task_list(
        &mut self,
        _: &ToggleTaskList,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_line_prefix("- [ ] "));
    }
    pub(in crate::editor_view) fn on_code_block(
        &mut self,
        _: &InsertCodeBlock,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.insert_code_block("rust"));
    }
    pub(in crate::editor_view) fn on_math_block(
        &mut self,
        _: &InsertMathBlock,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, Document::insert_math_block);
    }
    pub(in crate::editor_view) fn on_insert_table(
        &mut self,
        _: &InsertTable,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, |doc| doc.insert_table(3, 2));
    }
    pub(in crate::editor_view) fn on_insert_hr(
        &mut self,
        _: &InsertHr,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_main_doc_edit(cx, Document::insert_hr);
    }

    pub(in crate::editor_view) fn on_char_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    /// 捕获指定窗口坐标处的编辑器上下文并发射 `EditorEvent::OpenContextMenu`。
    pub(in crate::editor_view) fn open_context_menu_at(
        &mut self,
        pos: Point<Pixels>,
        table_cell: Option<ActiveTableCell>,
        cx: &mut Context<Self>,
    ) {
        self.commit_active_composition(true, cx);
        self.selection_drag.finish();
        self.table.drag = None;
        self.links.clear_press();
        self.preferred_x = None;
        self.mermaid.clear_interaction();

        let is_read_only = self.doc.is_loading_full;

        if let Some(cell) = table_cell
            && let Some(block) = self.doc.blocks.get(cell.block_ix).cloned()
            && let BlockKind::Table { model, .. } = block.kind
        {
            // 退出表格单元格内联输入框并清理其他块的源码展开态，
            // 避免右键菜单出现“看起来启用但静默无反应”的剪贴板陷阱，并将光标稳在表格块内。
            self.table.active_cell = None;
            if self.active_source_block != Some(cell.block_ix) {
                self.active_source_block = None;
            }
            if let Some(src) = self.table.active_source
                && (src.start_line != block.line_range.start
                    || src.end_line != block.line_range.end)
            {
                self.table.active_source = None;
            }
            let cur_sel = self
                .doc
                .buffer
                .clamp_range_to_char_boundary(self.doc.selection.range());
            let keep_table_selection = !cur_sel.is_empty()
                && cur_sel.start < block.range.end
                && cur_sel.end > block.range.start;
            if !keep_table_selection {
                self.doc.set_cursor(block.range.start, false);
            }

            let cell_raw = if cell.is_header {
                model.headers.get(cell.col_ix).map(String::as_str)
            } else {
                model
                    .rows
                    .get(cell.row_ix)
                    .and_then(|r| r.get(cell.col_ix))
                    .map(String::as_str)
            }
            .unwrap_or("");
            let link_url = first_link_in_markdown_cell(cell_raw);
            let req = EditorContextMenuRequest {
                position: pos,
                has_selection: keep_table_selection,
                in_code_block: false,
                is_read_only,
                is_paragraph: false,
                link_url,
                table_cell: Some(cell),
                table_col_count: model.col_count(),
                heading_level: None,
                in_blockquote: false,
                in_list: false,
            };
            cx.emit(EditorEvent::OpenContextMenu(req));
            cx.notify();
            return;
        }

        // 主画布非表格右键：退出可能残留的表格单元格聚焦并定位光标（若落在既有选区内则保留选区）。
        self.table.active_cell = None;
        let hit_offset = self.hit_test(pos);
        if let Some(target_off) = resolve_right_click_cursor_target(&self.doc, hit_offset) {
            let click_line = self.doc.buffer.byte_to_line(target_off);
            if let Some(src) = self.table.active_source
                && (click_line < src.start_line || click_line >= src.end_line)
            {
                self.table.active_source = None;
            }
            if let Some(sb_ix) = self.active_source_block {
                let keep = self
                    .doc
                    .blocks
                    .get(sb_ix)
                    .is_some_and(|b| target_off >= b.range.start && target_off <= b.range.end);
                if !keep {
                    self.active_source_block = None;
                }
            }
            self.doc.set_cursor(target_off, false);
        }

        let has_selection = !self.doc.selection.is_collapsed();
        let in_code_block = self.is_cursor_in_code_block();
        let link_url = self.link_at_point_strict(pos);
        let (heading_level, in_blockquote, in_list, is_paragraph) = self
            .doc
            .active_block_index()
            .and_then(|ix| self.doc.blocks.get(ix))
            .map(|b| classify_block_for_context_menu(&b.kind))
            .unwrap_or((None, false, false, false));

        let req = EditorContextMenuRequest {
            position: pos,
            has_selection,
            in_code_block,
            is_read_only,
            is_paragraph,
            link_url,
            table_cell: None,
            table_col_count: 0,
            heading_level,
            in_blockquote,
            in_list,
        };
        cx.emit(EditorEvent::OpenContextMenu(req));
        cx.notify();
    }

    pub(in crate::editor_view) fn on_right_click(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cancel_block_drag(cx) {
            cx.stop_propagation();
            return;
        }
        self.clear_block_drag_state();
        window.focus(&self.focus_handle);
        self.open_context_menu_at(event.position, None, cx);
    }

    /// 触发指定围栏代码块的顶层语言下拉选择器（大文件只读加载态下忽略）。
    pub(in crate::editor_view) fn open_code_lang_picker(
        &mut self,
        block_index: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        let was_composing = self.commit_active_composition(true, cx);
        let had_table_cell = self.table.active_cell.take().is_some();
        let had_mermaid_active = self.mermaid.active.take().is_some();
        let had_mermaid_pan = self.mermaid.pan.take().is_some();
        let had_mermaid = had_mermaid_active || had_mermaid_pan;
        self.selection_drag.finish();
        self.table.drag = None;
        self.links.clear_press();
        // 核对目标块仍是代码块并读取最新语言，避免陈旧索引或非代码块误弹。
        let Some(BlockKind::CodeBlock { lang, .. }) =
            self.doc.blocks.get(block_index).map(|b| &b.kind)
        else {
            if was_composing || had_table_cell || had_mermaid {
                cx.notify();
            }
            return;
        };
        let effective_lang = lang
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("")
            .to_string();
        cx.emit(EditorEvent::OpenCodeLangPicker(CodeLangPickerRequest {
            doc_id: self.doc.id,
            edit_revision: self.doc.edit_revision,
            block_index,
            current_lang: effective_lang,
            position,
        }));
        if was_composing || had_table_cell || had_mermaid {
            cx.notify();
        }
    }

    /// 在标题 `Hx` 徽标点击处请求打开顶层标题级别选择器（先提交 IME 并清理表格/Mermaid 活跃态）。
    pub(in crate::editor_view) fn open_heading_level_picker(
        &mut self,
        line_idx: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full || self.doc.view_mode != ViewMode::LivePreview {
            return;
        }
        let was_composing = self.commit_active_composition(true, cx);
        let had_table_cell = self.table.active_cell.take().is_some();
        let had_mermaid_active = self.mermaid.active.take().is_some();
        let had_mermaid_pan = self.mermaid.pan.take().is_some();
        let had_mermaid = had_mermaid_active || had_mermaid_pan;
        self.selection_drag.finish();
        self.table.drag = None;
        self.links.clear_press();

        let Some(current_level) = self.doc.blocks.iter().find_map(|block| {
            if block.line_range.start == line_idx
                && block.line_range.end == line_idx + 1
                && let BlockKind::Heading { level, .. } = block.kind
            {
                return Some(level);
            }
            None
        }) else {
            if was_composing || had_table_cell || had_mermaid {
                cx.notify();
            }
            return;
        };

        cx.emit(EditorEvent::OpenHeadingLevelPicker(
            HeadingLevelPickerRequest {
                doc_id: self.doc.id,
                edit_revision: self.doc.edit_revision,
                line_idx,
                current_level,
                position,
            },
        ));
        if was_composing || had_table_cell || had_mermaid {
            cx.notify();
        }
    }

    // --- Mouse Handlers ---

    pub(in crate::editor_view) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_block_drag_state();
        self.commit_active_composition(true, cx);
        self.table.active_cell = None;
        self.table.drag = None;
        self.links.click_consumed = false;
        // 点到图表以外：把滚轮还给页面滚动。
        self.mermaid.active = None;
        window.focus(&self.focus_handle);
        self.preferred_x = None;
        let prev_active_block = self.effective_active_block();
        let offset = self.hit_test(event.position);
        self.links.pending_click = if event.modifiers.shift || link_modifier_held(&event.modifiers)
        {
            None
        } else {
            self.link_at_point_strict(event.position)
        };
        if self.links.pending_click.is_some() {
            // 点链接不挪光标（避免把所在块切成编辑态）；拖动时才转为选区。
            self.links.press = Some((event.position, offset));
            self.selection_drag.finish();
            self.selection_drag.frozen_active_block = prev_active_block;
            cx.notify();
            return;
        }
        self.links.press = None;
        let click_line = self.doc.buffer.byte_to_line(offset);
        if let Some(src) = self.table.active_source
            && (click_line < src.start_line || click_line >= src.end_line)
        {
            self.table.active_source = None;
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
        // 双击选词（含合并 `_` 标识符）并允许继续按词拖选；三击选中当前逻辑行/段并允许继续按行拖选。
        if event.click_count == 2 {
            let r = self.doc.buffer.word_range_at(offset);
            self.doc.selection = Selection::new(r.start, r.end);
            self.doc.selection_reversed = false;
            self.selection_drag.begin(
                SelectionDragGranularity::Word { anchor_range: r },
                event.position,
                prev_active_block,
            );
            cx.notify();
            return;
        }
        if event.click_count >= 3 {
            let r = self.doc.buffer.line_select_range(offset);
            self.doc.selection = Selection::new(r.start, r.end);
            self.doc.selection_reversed = false;
            self.selection_drag.begin(
                SelectionDragGranularity::Line { anchor_range: r },
                event.position,
                prev_active_block,
            );
            cx.notify();
            return;
        }
        self.selection_drag.begin(
            SelectionDragGranularity::Char,
            event.position,
            prev_active_block,
        );
        self.doc.set_cursor(offset, event.modifiers.shift);
        cx.notify();
    }

    /// 悬停在链接上时光标自动切换为手型；按住编辑修饰键或正在拖选时恢复文本光标。
    /// 修饰键状态同时用于表格/HTML 内链接的可点击区域开关。
    fn refresh_link_cursor(
        &mut self,
        position: Option<Point<Pixels>>,
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) {
        let modifier_down = link_modifier_held(modifiers);
        let active = !modifier_down
            && !self.selection_drag.active
            && position.is_some_and(|pos| self.link_at_point_strict(pos).is_some());
        if modifier_down != self.links.modifier_down || active != self.links.cursor_active {
            self.links.modifier_down = modifier_down;
            self.links.cursor_active = active;
            cx.notify();
        }
    }

    /// 构造链接跳转回调：表格与 HTML 预览里的链接统一走 `activate_link`。
    /// 未按住编辑修饰键时链接可直接点击，按住时交给单元格/文本自己处理。
    pub(in crate::editor_view) fn link_click_handler(
        &self,
        cx: &Context<Self>,
    ) -> Option<LinkClickHandler> {
        if self.links.modifier_down {
            return None;
        }
        let weak = cx.entity().downgrade();
        Some(std::rc::Rc::new(move |url: &str, app: &mut App| {
            if let Some(entity) = weak.upgrade() {
                entity.update(app, |this, cx| this.activate_link(url, cx));
            }
        }))
    }

    pub(in crate::editor_view) fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = self.links.last_mouse_pos;
        self.refresh_link_cursor(position, &event.modifiers, cx);
    }

    pub(in crate::editor_view) fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.links.last_mouse_pos = Some(event.position);
        if self.handle_block_drag_move(event.position, window, cx) {
            cx.stop_propagation();
            return;
        }
        self.refresh_link_cursor(Some(event.position), &event.modifiers, cx);
        // 被拖的表格行/列跟着指针走。
        if let Some(drag) = self.table.drag.as_mut() {
            drag.pointer = event.position;
            drag.target = Self::table_drag_target_at(drag, event.position);
        }
        if self.table.drag.is_some() {
            self.schedule_table_frames(window, cx);
        }
        // 点住链接后开始拖动，或已在文本拖选态中：统一交由 `handle_selection_drag_move` 处理并阻断顶层重复转发。
        if self.handle_selection_drag_move(event.position, window, cx) {
            cx.stop_propagation();
            return;
        }
        // 表格/HTML 里的链接由 InteractiveText 在重绘时判定悬停，
        // 移动鼠标时主动重绘，手型光标才能跟上指针。
        if self.links.pending_click.is_some()
            || self.table.drag.is_some()
            || self.mermaid.pan.is_some()
        {
            cx.notify();
        }
        if self.handle_scrollbar_drag_move(event.position.y, cx) {
            if self.block_drag.hovered_unit_head.take().is_some() {
                cx.notify();
            }
            return;
        }
        // 非拖动/框选态下轻量更新当前悬停语义块首行，确保多行段落/引用手柄不闪烁。
        let next_head = if self.doc.view_mode == ViewMode::LivePreview
            && !self.doc.is_loading_full
            && self.table.drag.is_none()
            && self.table.active_source.is_none()
            && self.mermaid.pan.is_none()
        {
            self.drag_unit_head_at_point(event.position)
        } else {
            None
        };
        if next_head != self.block_drag.hovered_unit_head {
            self.block_drag.hovered_unit_head = next_head;
            cx.notify();
        }
    }

    /// 计算当前拖选指针相对编辑区滚动视口的边缘自动滚动步长。
    fn current_selection_autoscroll_delta(&self) -> f32 {
        if !self.selection_drag.active {
            return 0.0;
        }
        let Some(pointer) = self.selection_drag.pointer else {
            return 0.0;
        };
        let vp = self.viewport.scroll_handle.bounds();
        compute_selection_autoscroll_delta(
            f32::from(pointer.y),
            f32::from(vp.top()),
            f32::from(vp.bottom()),
        )
    }

    /// 按当前拖选粒度与指针位置更新文档选区，仅当选区实际变化时返回 `true`。
    fn apply_selection_drag_at(&mut self, pointer: Point<Pixels>) -> bool {
        let hit = self.hit_test(pointer);
        let (anchor, head) =
            compute_drag_selection_endpoints(&self.doc, &self.selection_drag.granularity, hit);
        let next_sel = Selection::new(anchor, head);
        let next_rev = head < anchor;
        if self.doc.selection != next_sel || self.doc.selection_reversed != next_rev {
            self.doc.selection = next_sel;
            self.doc.selection_reversed = next_rev;
            true
        } else {
            false
        }
    }

    /// 单飞排期下一帧：驱动拖选边缘平滑自动滚屏，以及自动滚屏/滚轮滚动后的选区终点补测。
    fn schedule_selection_drag_frames(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection_drag.frame_pending {
            return;
        }
        self.selection_drag.frame_pending = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.selection_drag.frame_pending = false;
            if !this.selection_drag.active {
                this.selection_drag.wheel_sync_pending = false;
                this.selection_drag.did_autoscroll = false;
                return;
            }

            let mut need_notify = false;
            let mut keep_running = false;

            let delta = this.current_selection_autoscroll_delta();
            if delta.abs() >= 0.01 {
                this.set_pending_typewriter_center(false);
                let cur = this.viewport.scroll_handle.offset();
                let gpui_max = f32::from(this.viewport.scroll_handle.max_offset().height);
                let vp_h = f32::from(this.viewport.scroll_handle.bounds().size.height);
                let (_, bottom_pad) = this.typewriter_padding();
                let model_max =
                    (this.viewport.vlayout.borrow().content_height() + bottom_pad - vp_h).max(0.0);
                let max_y = if gpui_max > 1.0 { gpui_max } else { model_max };
                let next_y = (f32::from(cur.y) + delta).clamp(-max_y, 0.0);
                if (next_y - f32::from(cur.y)).abs() > 0.05 {
                    this.viewport
                        .scroll_handle
                        .set_offset(point(cur.x, px(next_y)));
                    this.selection_drag.did_autoscroll = true;
                    need_notify = true;
                    keep_running = true;
                } else if this.selection_drag.did_autoscroll {
                    // 刚触顶/触底：补算最后一帧选区后停止排帧，避免空转。
                    this.selection_drag.did_autoscroll = false;
                    need_notify = true;
                }
            } else if this.selection_drag.did_autoscroll {
                this.selection_drag.did_autoscroll = false;
                need_notify = true;
            }

            if this.selection_drag.wheel_sync_pending {
                this.selection_drag.wheel_sync_pending = false;
                need_notify = true;
            }

            if let Some(pointer) = this.selection_drag.pointer
                && this.apply_selection_drag_at(pointer)
            {
                need_notify = true;
            }

            if need_notify {
                cx.notify();
            }
            if keep_running {
                this.schedule_selection_drag_frames(window, cx);
            }
        });
    }

    /// 响应编辑区与顶层窗口的鼠标移动：处理链接起拖转换、窗口外持续拖选与边缘自动滚屏。
    pub fn handle_selection_drag_move(
        &mut self,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some((start, offset)) = self.links.press {
            let dx = f32::from(pointer.x - start.x);
            let dy = f32::from(pointer.y - start.y);
            if dx * dx + dy * dy > SELECTION_DRAG_THRESHOLD_SQ {
                let frozen = self.selection_drag.frozen_active_block;
                self.links.clear_press();
                self.links.cursor_active = false;
                self.selection_drag
                    .begin(SelectionDragGranularity::Char, start, frozen);
                self.selection_drag.moved_past_threshold = true;
                self.selection_drag.pointer = Some(pointer);
                self.doc.set_cursor(offset, false);
                let _ = self.apply_selection_drag_at(pointer);
                if self.block_drag.hovered_unit_head.take().is_some() {
                    // 拖选期间隐藏左槽悬停手柄
                }
                if self.current_selection_autoscroll_delta().abs() >= 0.01 {
                    self.schedule_selection_drag_frames(window, cx);
                }
                cx.notify();
                return true;
            }
            return false;
        }

        if !self.selection_drag.active {
            return false;
        }

        self.selection_drag.pointer = Some(pointer);
        if let Some(origin) = self.selection_drag.press_origin {
            let dx = f32::from(pointer.x - origin.x);
            let dy = f32::from(pointer.y - origin.y);
            if dx * dx + dy * dy > SELECTION_DRAG_THRESHOLD_SQ {
                self.selection_drag.moved_past_threshold = true;
            }
        }
        // 双击/三击起拖时在未移动超过阈值前不缩回初始词/行选区。
        let allow_update = matches!(
            self.selection_drag.granularity,
            SelectionDragGranularity::Char
        ) || self.selection_drag.moved_past_threshold;

        let mut need_notify = self.block_drag.hovered_unit_head.take().is_some();
        if self.links.cursor_active {
            self.links.cursor_active = false;
            need_notify = true;
        }
        if allow_update && self.apply_selection_drag_at(pointer) {
            need_notify = true;
        }
        if self.current_selection_autoscroll_delta().abs() >= 0.01 {
            self.schedule_selection_drag_frames(window, cx);
        }
        if need_notify {
            cx.notify();
        }
        true
    }

    /// 拖选过程中滚动滚轮：下一帧行布局更新后按当前指针同步推进选区终点。
    pub(in crate::editor_view) fn handle_selection_drag_on_scroll_wheel(
        &mut self,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selection_drag.active {
            return;
        }
        self.selection_drag.pointer = Some(pointer);
        self.selection_drag.moved_past_threshold = true;
        self.selection_drag.wheel_sync_pending = true;
        self.schedule_selection_drag_frames(window, cx);
    }

    /// 顶层窗口收到鼠标左键松开时收口跨区拖选与链接按下态。
    pub fn finish_selection_drag(&mut self, cx: &mut Context<Self>) {
        let had = self.selection_drag.active || self.links.press.is_some();
        self.links.clear_press();
        self.selection_drag.finish();
        if had {
            cx.notify();
        }
    }

    pub(in crate::editor_view) fn on_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.block_drag.drag.is_some() {
            self.finish_block_drag(event.position, window, cx);
            return;
        }
        let was_selecting = self.selection_drag.active;
        let pending_link = self.links.pending_click.take();
        self.links.press = None;
        self.selection_drag.finish();
        self.finish_table_drag(window, cx);
        self.mermaid.pan = None;
        self.end_scrollbar_drag(cx);
        // 点一下就松开（未超过 4px 拖动阈值转换为选区），直接作为链接跳转；
        // 即便之前页面已有旧选区也能正常打开链接并清掉陈旧选区。
        if let Some(url) = pending_link {
            if !self.doc.selection.is_collapsed() {
                self.doc.set_cursor(self.doc.cursor_byte(), false);
            }
            self.activate_link(&url, cx);
            cx.notify();
            return;
        }
        // 拖选松手后通知重绘（用于结束拖动期块级激活冻结或刷新最终选区视觉态）。
        if was_selecting {
            // 打字机模式下仅在正文普通左键单击（非拖选、非链接点击、非表格单元格编辑）松手后居中，
            // 避免鼠标按下瞬间跳动导致拖选错位。
            if self.config.typewriter_mode
                && self.doc.selection.is_collapsed()
                && !self.links.click_consumed
                && self.table.active_cell.is_none()
            {
                self.set_pending_typewriter_center(true);
            }
            cx.notify();
        }
    }

    /// 指针在窗口外松开：中止链接跳转与所有拖动，不做跳转。
    pub(in crate::editor_view) fn on_mouse_up_out(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.links.pending_click = None;
        self.links.press = None;
        self.selection_drag.finish();
        self.table.drag = None;
        self.mermaid.pan = None;
        self.end_scrollbar_drag(cx);
        if self.block_drag.drag.is_some() {
            // 若指针只是微移到编辑区边缘（如标签栏 48px 容差内），交由 finish_block_drag 按当前落点语义决定提交或取消。
            self.finish_block_drag(event.position, window, cx);
            return;
        }
        self.clear_block_drag_state();
        cx.notify();
    }

    pub(in crate::editor_view) fn on_drop_paths(
        &mut self,
        paths: &ExternalPaths,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut image_paths = Vec::new();
        for p in paths.paths() {
            if is_image_path(p) {
                image_paths.push(p.clone());
            } else {
                cx.emit(EditorEvent::OpenExternalFile(p.clone()));
            }
        }
        // 大文件后台加载期间仍允许拖入打开其他文档，但禁止向只读缓冲插入图片。
        if image_paths.is_empty() || self.doc.is_loading_full {
            return;
        }
        let doc_path = self.doc.path.clone();
        let upload_cfg = crate::image_upload::ImageUploadConfig::from_app_config(&self.config);
        let auto_upload = upload_cfg.should_auto_upload();
        let copy_on_drop = self.config.copy_image_on_drop;
        if !copy_on_drop && !auto_upload {
            let (refs, snippet) =
                build_direct_drop_image_snippet(&image_paths, doc_path.as_deref());
            if refs.is_empty() {
                return;
            }
            let was_composing = self.commit_active_composition(false, cx);
            let rev_before = self.doc.edit_revision;
            self.doc.insert_text(&snippet);
            let msg = if refs.len() == 1 {
                "已插入图片引用".to_string()
            } else {
                format!("已插入 {} 张图片引用", refs.len())
            };
            cx.emit(EditorEvent::Notify(msg));
            if self.doc.edit_revision != rev_before || was_composing {
                self.emit_changed(cx);
            }
            return;
        }

        let folder = expand_image_save_folder(&self.config.image_save_folder, doc_path.as_deref());
        cx.spawn(async move |this, cx| {
            let (imported, custom_msg) = crate::io_pool::run_blocking_io(move || {
                let mut local_pairs: Vec<(PathBuf, String)> = Vec::new();
                if copy_on_drop {
                    for p in &image_paths {
                        if let Ok((saved, md_ref)) =
                            import_image_file(p, doc_path.as_deref(), &folder)
                        {
                            local_pairs.push((saved, md_ref));
                        }
                    }
                } else {
                    let (refs, _) =
                        build_direct_drop_image_snippet(&image_paths, doc_path.as_deref());
                    for (p, md_ref) in image_paths.into_iter().zip(refs) {
                        local_pairs.push((p, md_ref));
                    }
                }
                if auto_upload && !local_pairs.is_empty() {
                    let paths_to_upload: Vec<PathBuf> =
                        local_pairs.iter().map(|(p, _)| p.clone()).collect();
                    match crate::image_upload::upload_local_images(&paths_to_upload, &upload_cfg) {
                        Ok(urls) => {
                            let md_refs: Vec<String> = urls
                                .into_iter()
                                .zip(local_pairs.iter())
                                .map(|(u, (p, _))| {
                                    let alt =
                                        p.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
                                    format!("![{alt}]({u})")
                                })
                                .collect();
                            let msg = if md_refs.len() == 1 {
                                "拖入图片已自动上传至图床".to_string()
                            } else {
                                format!("已自动上传 {} 张拖入图片至图床", md_refs.len())
                            };
                            return (md_refs, Some(msg));
                        }
                        Err(err) => {
                            let fallback: Vec<String> =
                                local_pairs.into_iter().map(|(_, r)| r).collect();
                            return (
                                fallback,
                                Some(format!("图床上传失败，已回退本地引用：{err}")),
                            );
                        }
                    }
                }
                let refs: Vec<String> = local_pairs.into_iter().map(|(_, r)| r).collect();
                (refs, None)
            })
            .await;
            if imported.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if this.doc.is_loading_full {
                    return;
                }
                let was_composing = this.commit_active_composition(false, cx);
                let rev_before = this.doc.edit_revision;
                let mut snippet = String::new();
                for md_ref in &imported {
                    snippet.push_str(md_ref);
                    snippet.push('\n');
                }
                this.doc.insert_text(&snippet);
                let msg = custom_msg.unwrap_or_else(|| {
                    if imported.len() == 1 {
                        format!("已插入图片：{}", imported[0])
                    } else {
                        format!("已插入 {} 张图片", imported.len())
                    }
                });
                cx.emit(EditorEvent::Notify(msg));
                if this.doc.edit_revision != rev_before || was_composing {
                    this.emit_changed(cx);
                }
            });
        })
        .detach();
    }
}

/// 根据当前已渲染的行布局记录命中坐标 `pos` 对应的缓冲区字节偏移，
/// 并统一经 `clamp_offset_out_of_hidden_prefix` 钳位以防落入打字机顶部留白或空标题/列表/引用隐藏前缀。
#[cfg(test)]
pub(in crate::editor_view) fn hit_test_in_records(
    doc: &Document,
    records: &[LineLayoutRecord],
    pos: Point<Pixels>,
) -> usize {
    hit_test_in_records_with_viewport(doc, records, pos, None)
}

/// 视口感知的二维行记录命中算法：
/// - 优先裁剪掉视口外预取区（overscan）不可见记录，防止边缘拖选误命中屏外行；
/// - 顶/底越界分别精准吸附到首个可视行起点与末个可视行末尾；
/// - 同行多列记录（如 GFM 表格单元格 / HTML 并排文本）按水平区间距离选取最优列；
/// - 落入行间空隙时按 `[top, bottom]` 边距离（而非行中点 `cy`）选取最近行，消除高标题/折行跳行。
pub(in crate::editor_view) fn hit_test_in_records_with_viewport(
    doc: &Document,
    records: &[LineLayoutRecord],
    pos: Point<Pixels>,
    viewport_y: Option<(Pixels, Pixels)>,
) -> usize {
    if records.is_empty() {
        return clamp_offset_out_of_hidden_prefix(doc, doc.cursor_byte());
    }

    let visible: Vec<&LineLayoutRecord> = if let Some((vp_top, vp_bot)) = viewport_y {
        let filtered: Vec<&LineLayoutRecord> = records
            .iter()
            .filter(|rec| rec.bounds.bottom() >= vp_top && rec.bounds.top() <= vp_bot)
            .collect();
        if filtered.is_empty() {
            records.iter().collect()
        } else {
            filtered
        }
    } else {
        records.iter().collect()
    };

    let mut top_rec = visible[0];
    let mut bot_rec = visible[0];
    let mut min_top = visible[0].bounds.top();
    let mut max_bottom = visible[0].bounds.bottom();
    for &rec in &visible[1..] {
        if rec.bounds.top() < min_top
            || (rec.bounds.top() == min_top && rec.buffer_range.start < top_rec.buffer_range.start)
        {
            min_top = rec.bounds.top();
            top_rec = rec;
        }
        if rec.bounds.bottom() > max_bottom
            || (rec.bounds.bottom() == max_bottom
                && rec.buffer_range.end > bot_rec.buffer_range.end)
        {
            max_bottom = rec.bounds.bottom();
            bot_rec = rec;
        }
    }

    let raw = if pos.y < min_top {
        top_rec.buffer_range.start
    } else if pos.y > max_bottom {
        bot_rec.buffer_range.end
    } else {
        // 先寻找垂直区间包含 pos.y 的候选，并在多列场景下按水平边距离择优。
        let horiz_dist = |rec: &LineLayoutRecord| -> f32 {
            if pos.x < rec.bounds.left() {
                f32::from(rec.bounds.left() - pos.x)
            } else if pos.x > rec.bounds.right() {
                f32::from(pos.x - rec.bounds.right())
            } else {
                0.0
            }
        };
        let vert_dist = |rec: &LineLayoutRecord| -> f32 {
            if pos.y < rec.bounds.top() {
                f32::from(rec.bounds.top() - pos.y)
            } else if pos.y > rec.bounds.bottom() {
                f32::from(pos.y - rec.bounds.bottom())
            } else {
                0.0
            }
        };

        let mut best: Option<&LineLayoutRecord> = None;
        let mut best_key = (f32::MAX, f32::MAX, true);
        for &rec in &visible {
            let key = (vert_dist(rec), horiz_dist(rec), rec.atomic_block);
            let better = key.0 < best_key.0 - 0.01
                || ((key.0 - best_key.0).abs() <= 0.01
                    && (key.1 < best_key.1 - 0.01
                        || ((key.1 - best_key.1).abs() <= 0.01 && !key.2 && best_key.2)));
            if better {
                best_key = key;
                best = Some(rec);
            }
        }
        if let Some(rec) = best {
            index_in_record(doc, rec, pos)
        } else {
            doc.buffer.len_bytes()
        }
    };
    clamp_offset_out_of_hidden_prefix(doc, raw)
}

pub(in crate::editor_view) fn index_in_record(
    doc: &Document,
    rec: &LineLayoutRecord,
    pos: Point<Pixels>,
) -> usize {
    if rec.atomic_block {
        let mid_y = (rec.bounds.top() + rec.bounds.bottom()) / 2.0;
        let mid_x = (rec.bounds.left() + rec.bounds.right()) / 2.0;
        let h = f32::from(rec.bounds.size.height);
        let after = if h > 48.0 {
            pos.y >= mid_y
        } else {
            pos.x >= mid_x
        };
        let raw = if after {
            rec.buffer_range.end
        } else {
            rec.buffer_range.start
        };
        return clamp_offset_out_of_hidden_prefix(doc, raw);
    }
    let local = pos - rec.bounds.origin;
    let raw = if let Some(disp) = wrapped_lines_index_for_position_aligned(
        &rec.wrapped_lines,
        local,
        rec.line_height,
        rec.text_align,
        rec.bounds.size.width,
        false,
    ) {
        rec.projected.display_to_buffer(disp)
    } else {
        rec.buffer_range.start
    };
    clamp_offset_out_of_hidden_prefix(doc, raw)
}

/// 当 `copy_image_on_drop == false` 时，直接按拖入的本地图片路径构造 Markdown 图片引用片段（不复制任何文件）。
pub(in crate::editor_view) fn build_direct_drop_image_snippet(
    image_paths: &[PathBuf],
    doc_path: Option<&Path>,
) -> (Vec<String>, String) {
    let mut refs = Vec::with_capacity(image_paths.len());
    let mut snippet = String::new();
    for path in image_paths {
        let alt = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("image");
        let md_ref = format_image_ref(path, doc_path, alt);
        snippet.push_str(&md_ref);
        snippet.push('\n');
        refs.push(md_ref);
    }
    (refs, snippet)
}

/// 根据滚动视口高度与正文字号行高计算翻页导航跨越的行数（下限 10 行）。
pub(in crate::editor_view) fn compute_page_line_step(
    viewport_height: f32,
    line_height: f32,
) -> isize {
    if viewport_height <= 0.0 {
        return 10;
    }
    let lh = line_height.max(1.0);
    ((viewport_height / lh).floor() as isize).max(10)
}

/// 计算跨逻辑行上下导航落入目标逻辑行时应选中的视觉行索引，避免在首末行原地反向跳转。
pub(in crate::editor_view) fn visual_row_entry_for_line_move(
    cur_line: usize,
    next_line: usize,
    delta: isize,
    total_rows: usize,
) -> usize {
    let last_row = total_rows.saturating_sub(1);
    if next_line == cur_line {
        if delta < 0 { 0 } else { last_row }
    } else if delta < 0 {
        last_row
    } else {
        0
    }
}
