//! 编辑器输入事件、光标命中与链接跳转、键盘导航/格式化动作、鼠标选区、右键菜单及文件拖放。

use super::MarkdownEditor;
use super::blocks::media::{
    expand_image_save_folder, has_url_scheme, heading_slug, loose_slug, percent_decode,
};
use super::live_line::{
    locate_wrapped_segment, wrapped_lines_index_for_position, wrapped_lines_index_for_visual_row,
    wrapped_lines_position_for_index, wrapped_lines_visual_row_count, wrapped_segment_metrics,
};
use super::state::{
    CodeLangPickerRequest, EditorContextMenuRequest, EditorEvent, HeadingLevelPickerRequest,
};
use super::table::{ActiveTableCell, first_link_in_markdown_cell};
use super::viewport::LineLayoutRecord;
use crate::actions::*;
use crate::html_render::LinkClickHandler;
use gpui::{
    App, Context, ExternalPaths, Modifiers, ModifiersChangedEvent, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Window, px,
};
use std::path::{Path, PathBuf};
use zeroview_core::{BlockKind, Document, ProjectedLine, ViewMode, visible_line_content_start};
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
        BlockKind::Blockquote { .. } => (None, true, false, false),
        BlockKind::ListItem { .. } => (None, false, true, false),
        BlockKind::Paragraph { .. } | BlockKind::BlankLine => (None, false, false, true),
        _ => (None, false, false, false),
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

    pub(in crate::editor_view) fn hit_test(&self, pos: Point<Pixels>) -> usize {
        let records = self.cache.line_records.borrow();
        hit_test_in_records(&self.doc, &records, pos)
    }

    /// 严格判断窗口坐标 `pos` 是否直接命中某行布局内真实链接字形范围：
    /// 不回退 `hit_test(pos)` 兜底，也不吸附行右侧或文档底部空白区域。
    fn link_at_point_strict(&self, pos: Point<Pixels>) -> Option<String> {
        let records = self.cache.line_records.borrow();
        for rec in records.iter() {
            if !rec.bounds.contains(&pos) {
                continue;
            }
            let local = pos - rec.bounds.origin;
            let disp =
                wrapped_lines_index_for_position(&rec.wrapped_lines, local, rec.line_height, true)?;
            return strict_link_at_display_offset(&rec.projected, disp);
        }
        None
    }

    fn link_at_point(&self, pos: Point<Pixels>) -> Option<String> {
        let hit = {
            let records = self.cache.line_records.borrow();
            let mut hit = None;
            for rec in records.iter() {
                if !rec.bounds.contains(&pos) {
                    continue;
                }
                let local = pos - rec.bounds.origin;
                let Some(disp) = wrapped_lines_index_for_position(
                    &rec.wrapped_lines,
                    local,
                    rec.line_height,
                    false,
                ) else {
                    continue;
                };
                hit = rec
                    .projected
                    .link_at_display_offset(disp)
                    .map(|url| url.to_string());
                break;
            }
            hit
        };
        if hit.is_some() {
            return hit;
        }
        // 兜底：用缓冲区偏移再确认一次（行内 shaping 命中可能正好落在链接边界外）
        self.link_at_buffer(self.hit_test(pos))
    }

    fn link_at_buffer(&self, offset: usize) -> Option<String> {
        let line_idx = self.doc.buffer.byte_to_line(offset);
        let records = self.cache.line_records.borrow();
        let rec = records.iter().find(|r| r.line_index == line_idx)?;
        let disp = rec.projected.buffer_to_display(offset);
        rec.projected
            .link_at_display_offset(disp)
            .map(|url| url.to_string())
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
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() || self.doc.is_loading_full {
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
        self.is_selecting = false;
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
            self.doc.set_cursor(block.range.start, false);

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
                has_selection: false,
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
        self.is_selecting = false;
        self.table.drag = None;
        self.links.press = None;
        self.links.pending_click = None;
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
        self.is_selecting = false;
        self.table.drag = None;
        self.links.press = None;
        self.links.pending_click = None;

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
        let offset = self.hit_test(event.position);
        self.links.pending_click = if link_modifier_held(&event.modifiers) {
            None
        } else {
            self.link_at_point(event.position)
        };
        if self.links.pending_click.is_some() {
            // 点链接不挪光标（避免把所在块切成编辑态）；拖动时才转为选区。
            self.links.press = Some((event.position, offset));
            self.is_selecting = false;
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
        // 双击选词（含合并 `_` 标识符），三击选中当前逻辑行/段；均关闭拖选避免微动缩回选区。
        if event.click_count == 2 {
            let r = self.doc.buffer.word_range_at(offset);
            self.doc.selection = zeroview_core::Selection::new(r.start, r.end);
            self.doc.selection_reversed = false;
            self.is_selecting = false;
            cx.notify();
            return;
        }
        if event.click_count >= 3 {
            let r = self.doc.buffer.line_select_range(offset);
            self.doc.selection = zeroview_core::Selection::new(r.start, r.end);
            self.doc.selection_reversed = false;
            self.is_selecting = false;
            cx.notify();
            return;
        }
        self.is_selecting = true;
        self.doc.set_cursor(offset, event.modifiers.shift);
        cx.notify();
    }

    /// 悬停在链接上时光标自动切换为手型；按住编辑修饰键时恢复文本光标。
    /// 修饰键状态同时用于表格/HTML 内链接的可点击区域开关。
    fn refresh_link_cursor(
        &mut self,
        position: Option<Point<Pixels>>,
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) {
        let modifier_down = link_modifier_held(modifiers);
        let active =
            !modifier_down && position.is_some_and(|pos| self.link_at_point(pos).is_some());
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
        // 点住链接后开始拖动：放弃跳转，改为从链接处拉选。
        if let Some((start, offset)) = self.links.press {
            let dx = f32::from(event.position.x - start.x);
            let dy = f32::from(event.position.y - start.y);
            if dx * dx + dy * dy > 16.0 {
                self.links.press = None;
                self.links.pending_click = None;
                self.is_selecting = true;
                self.doc.set_cursor(offset, false);
                self.doc.set_cursor(self.hit_test(event.position), true);
                cx.notify();
            }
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
        if self.is_selecting {
            if self.block_drag.hovered_unit_head.take().is_some() {
                cx.notify();
            }
            let offset = self.hit_test(event.position);
            self.doc.set_cursor(offset, true);
            cx.notify();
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
        let was_selecting = self.is_selecting;
        let pending_link = self.links.pending_click.take();
        self.links.press = None;
        self.is_selecting = false;
        self.finish_table_drag(window, cx);
        self.mermaid.pan = None;
        self.end_scrollbar_drag(cx);
        // 点一下就松开、没有拖选出选区，才把它当作链接跳转。
        if let Some(url) = pending_link
            && self.doc.selection.is_collapsed()
        {
            self.activate_link(&url, cx);
            return;
        }
        // 打字机模式下仅在正文普通左键单击（非拖选、非链接点击、非表格单元格编辑）松手后居中，
        // 避免鼠标按下瞬间跳动导致拖选错位。
        if self.config.typewriter_mode
            && was_selecting
            && self.doc.selection.is_collapsed()
            && !self.links.click_consumed
            && self.table.active_cell.is_none()
        {
            self.set_pending_typewriter_center(true);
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
        self.is_selecting = false;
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
        if !self.config.copy_image_on_drop {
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
            let imported = crate::io_pool::run_blocking_io(move || {
                let mut refs = Vec::new();
                for p in image_paths {
                    if let Ok((_saved, md_ref)) =
                        import_image_file(&p, doc_path.as_deref(), &folder)
                    {
                        refs.push(md_ref);
                    }
                }
                refs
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
                let msg = if imported.len() == 1 {
                    format!("已插入图片：{}", imported[0])
                } else {
                    format!("已插入 {} 张图片", imported.len())
                };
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
pub(in crate::editor_view) fn hit_test_in_records(
    doc: &Document,
    records: &[LineLayoutRecord],
    pos: Point<Pixels>,
) -> usize {
    let raw = if records.is_empty() {
        doc.cursor_byte()
    } else if pos.y < records[0].bounds.top() {
        records[0].buffer_range.start
    } else if let Some(rec) = records
        .iter()
        .find(|rec| pos.y >= rec.bounds.top() && pos.y <= rec.bounds.bottom())
    {
        index_in_record(doc, rec, pos)
    } else {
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
    let local = pos - rec.bounds.origin;
    let raw = if let Some(disp) =
        wrapped_lines_index_for_position(&rec.wrapped_lines, local, rec.line_height, false)
    {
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
