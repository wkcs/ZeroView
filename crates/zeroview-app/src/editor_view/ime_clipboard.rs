//! IME 输入法组合态、UTF-16 选区同步、系统剪贴板读写与智能粘贴路由。

use super::MarkdownEditor;
use super::blocks::media::expand_image_save_folder;
use super::live_line::wrapped_lines_position_for_index;
use super::state::{DocumentChangeMeta, EditorEvent};
use super::table::try_clear_table_selection_safely;
use crate::actions::{Copy, CopyAsHtml, CopyAsPlainText, Cut, Paste, PasteAsPlainText};
use crate::image_upload::{ImageUploadConfig, upload_local_images};
use gpui::{
    App, Bounds, ClipboardEntry, ClipboardItem, Context, EntityInputHandler, FocusHandle,
    Focusable, Pixels, Point, UTF16Selection, Window, point, px, size,
};
use std::ops::Range;
use std::sync::{Mutex, OnceLock};
use zeroview_core::{
    BlockKind, CoalesceKind, Document, TableModel, ViewMode, html_to_markdown_if_rich,
    parse_tsv_grid_for_document, strip_markdown_to_plain_text,
};
use zeroview_export::{
    ZEROVIEW_RICH_CLIPBOARD_MARKER, markdown_to_rich_clipboard_html, save_rgba_png,
};

/// 触发双格式富文本复制的最大选区字节数上限（512 KiB），避免超大文档复制阻塞剪贴板渲染。
const MAX_RICH_CLIPBOARD_BYTES: usize = 512 * 1024;

/// 提交当前活跃 IME 预编辑并同步刷新 `marked_range`；
/// 仅当底层文档 `edit_revision` 确实推进时返回 `true`（避免空预编辑或原值回退误报变更）。
pub(in crate::editor_view) fn commit_preedit_and_sync_marked(
    doc: &mut Document,
    marked_range: &mut Option<Range<usize>>,
) -> bool {
    let rev_before = doc.edit_revision;
    doc.commit_current_preedit();
    *marked_range = doc.composition_range();
    doc.edit_revision != rev_before
}

impl MarkdownEditor {
    /// 若当前存在活跃的 IME 预编辑，先提交当前预编辑并清除组合区间标记；
    /// 仅当底层 `edit_revision` 确实推进时返回 `true`，且在 `emit_event` 为 `true` 时广播 `DocumentChanged`。
    pub(in crate::editor_view) fn commit_active_composition(
        &mut self,
        emit_event: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let changed = commit_preedit_and_sync_marked(&mut self.doc, &mut self.marked_range);
        if changed && emit_event {
            cx.emit(EditorEvent::DocumentChanged(
                DocumentChangeMeta::from_document(&self.doc),
            ));
        }
        changed
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        let r = self.doc.buffer.range_from_utf16(range_utf16);
        r.start.min(r.end)..r.start.max(r.end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.doc.buffer.range_to_utf16(range)
    }

    /// 判断当前主文档光标（或选区起点）是否处于代码块内。
    pub(in crate::editor_view) fn is_cursor_in_code_block(&self) -> bool {
        is_selection_in_code_block(&self.doc)
    }

    /// 读取当前主文档选区内的原始 Markdown 文本；选区为空或处于表格单元格编辑态时返回 `None`。
    fn selected_markdown_text(&self) -> Option<String> {
        if self.table.active_cell.is_some() {
            return None;
        }
        let range = self
            .doc
            .buffer
            .clamp_range_to_char_boundary(self.doc.selection.range());
        if range.is_empty() {
            None
        } else {
            Some(self.doc.buffer.slice_string(range))
        }
    }

    /// 按当前配置与光标上下文决定写入双格式（富文本 HTML + 无损 Markdown）或纯文本剪贴板。
    fn write_editor_copy(&self, selected: String, cx: &mut Context<Self>) {
        if should_copy_dual_format(
            self.config.copy_rich_html,
            self.doc.view_mode,
            self.is_cursor_in_code_block(),
            selected.len(),
        ) {
            let rich_html = markdown_to_rich_clipboard_html(&selected, &self.theme, true);
            if matches!(
                with_system_clipboard(|cb| cb.set_html(rich_html.as_str(), Some(selected.as_str()))),
                Some(Ok(()))
            ) {
                return;
            }
        }
        cx.write_to_clipboard(ClipboardItem::new_string(selected));
    }

    pub(in crate::editor_view) fn on_copy(
        &mut self,
        _: &Copy,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(selected) = self.selected_markdown_text() {
            self.write_editor_copy(selected, cx);
        }
    }

    pub(in crate::editor_view) fn on_copy_plain(
        &mut self,
        _: &CopyAsPlainText,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(selected) = self.selected_markdown_text() else {
            return;
        };
        let plain = strip_markdown_to_plain_text(&selected);
        cx.write_to_clipboard(ClipboardItem::new_string(plain));
        cx.emit(EditorEvent::Notify("已复制为纯文本".into()));
    }

    pub(in crate::editor_view) fn on_copy_html(
        &mut self,
        _: &CopyAsHtml,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(selected) = self.selected_markdown_text() else {
            return;
        };
        let rich_html = markdown_to_rich_clipboard_html(&selected, &self.theme, false);
        let plain = strip_markdown_to_plain_text(&selected);
        match with_system_clipboard(|cb| cb.set_html(rich_html.as_str(), Some(plain.as_str()))) {
            Some(Ok(())) => {
                cx.emit(EditorEvent::Notify("已复制为富文本 HTML".into()));
            }
            _ => {
                cx.write_to_clipboard(ClipboardItem::new_string(rich_html));
                cx.emit(EditorEvent::Notify(
                    "已复制 HTML 源码（系统富文本剪贴板不可用）".into(),
                ));
            }
        }
    }

    pub(in crate::editor_view) fn on_cut(
        &mut self,
        _: &Cut,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        let range = self
            .doc
            .buffer
            .clamp_range_to_char_boundary(self.doc.selection.range());
        if !range.is_empty() {
            let selected = self.doc.buffer.slice_string(range.clone());
            self.write_editor_copy(selected, cx);
            if !(self.table.active_source.is_none()
                && self.active_source_block.is_none()
                && try_clear_table_selection_safely(&mut self.doc))
            {
                self.doc.replace_range(range, "", CoalesceKind::None);
            }
        }
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    pub(in crate::editor_view) fn on_paste(
        &mut self,
        _: &Paste,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;

        // 1. 提取纯文本（优先 GPUI 剪贴板，缺失时回退共享系统剪贴板）
        // 在 Linux X11 / Windows 下 GPUI 仅返回单一剪贴板条目（X11 甚至图片优先于文本），
        // 先探测系统纯文本再决定是否走纯图片落盘，避免图文混合粘贴被图片分支误截胡。
        let gpui_item = cx.read_from_clipboard();
        let gpui_plain = gpui_item
            .as_ref()
            .and_then(|item| item.text())
            .filter(|s| !s.is_empty());
        let plain = gpui_plain.or_else(|| {
            with_system_clipboard(arboard::Clipboard::get_text)
                .and_then(Result::ok)
                .filter(|s| !s.is_empty())
        });

        // 2. 纯文本为空且 GPUI 剪贴板包含图片时，沿用既有异步 PNG 落盘并插入图片流程
        if plain.is_none()
            && let Some(item) = gpui_item.as_ref()
        {
            for entry in item.entries() {
                if let ClipboardEntry::Image(gpui_img) = entry {
                    if was_composing {
                        self.emit_changed(cx);
                    }
                    let raw_bytes = gpui_img.bytes.clone();
                    let doc_path = self.doc.path.clone();
                    let folder = expand_image_save_folder(
                        &self.config.image_save_folder,
                        doc_path.as_deref(),
                    );
                    let upload_cfg = ImageUploadConfig::from_app_config(&self.config);
                    cx.spawn(async move |this, cx| {
                        let outcome = crate::io_pool::run_blocking_io(move || {
                            let decoded = image::load_from_memory(&raw_bytes).ok()?;
                            let rgba = decoded.to_rgba8();
                            let (w, h) = rgba.dimensions();
                            let (saved_path, md_ref) =
                                save_rgba_png(doc_path.as_deref(), &folder, w, h, rgba.as_raw())
                                    .ok()?;
                            if upload_cfg.should_auto_upload() {
                                match upload_local_images(&[saved_path], &upload_cfg) {
                                    Ok(mut urls) if !urls.is_empty() => {
                                        let remote = urls.remove(0);
                                        return Some((
                                            format!("![]({remote})"),
                                            "图片已自动上传至图床".to_string(),
                                        ));
                                    }
                                    Err(err) => {
                                        return Some((
                                            md_ref,
                                            format!("图床上传失败，已回退本地保存：{err}"),
                                        ));
                                    }
                                    _ => {}
                                }
                            }
                            let msg = format!("图片已保存：{md_ref}");
                            Some((md_ref, msg))
                        })
                        .await;
                        if let Some((md_ref, msg)) = outcome {
                            let _ = this.update(cx, |this, cx| {
                                let rev = this.doc.edit_revision;
                                this.doc.insert_text(&md_ref);
                                if this.doc.edit_revision != rev {
                                    cx.emit(EditorEvent::Notify(msg));
                                    this.emit_changed(cx);
                                }
                            });
                        }
                    })
                    .detach();
                    return;
                }
            }
        }

        let in_code_block = self.is_cursor_in_code_block();

        // 3. 正文区选字贴 URL 自动成链（优先于 HTML→Markdown 富文本转换）
        if !in_code_block
            && let Some(raw_plain) = plain.as_deref()
            && self.doc.try_paste_url_on_selection(raw_plain)
        {
            if self.doc.edit_revision != rev_before || was_composing {
                self.emit_changed(cx);
            }
            return;
        }

        // 4. 正文区尝试读取 HTML 并执行智能粘贴路由，代码块内或无语义 HTML 自动退回纯文本
        let html = if in_code_block {
            None
        } else {
            with_system_clipboard(|cb| cb.get().html())
                .and_then(Result::ok)
                .filter(|s| !s.is_empty())
        };

        if let Some(text) =
            resolve_smart_paste_text(in_code_block, plain.as_deref(), html.as_deref())
            && !text.is_empty()
        {
            self.doc.insert_text(&text);
            if self.doc.edit_revision != rev_before || was_composing {
                self.emit_changed(cx);
            }
            return;
        }

        // 5. 纯截图兜底：通过共享系统剪贴板读取原生 RGBA 图片，后台编码写盘
        if let Some(img_data) =
            with_system_clipboard(arboard::Clipboard::get_image).and_then(Result::ok)
        {
            if was_composing {
                self.emit_changed(cx);
            }
            let w = img_data.width as u32;
            let h = img_data.height as u32;
            let rgba_bytes = img_data.bytes.into_owned();
            let doc_path = self.doc.path.clone();
            let folder =
                expand_image_save_folder(&self.config.image_save_folder, doc_path.as_deref());
            let upload_cfg = ImageUploadConfig::from_app_config(&self.config);
            cx.spawn(async move |this, cx| {
                let outcome = crate::io_pool::run_blocking_io(move || {
                    let (saved_path, md_ref) =
                        save_rgba_png(doc_path.as_deref(), &folder, w, h, &rgba_bytes).ok()?;
                    if upload_cfg.should_auto_upload() {
                        match upload_local_images(&[saved_path], &upload_cfg) {
                            Ok(mut urls) if !urls.is_empty() => {
                                let remote = urls.remove(0);
                                return Some((
                                    format!("![]({remote})"),
                                    "截图已自动上传至图床".to_string(),
                                ));
                            }
                            Err(err) => {
                                return Some((
                                    md_ref,
                                    format!("图床上传失败，已回退本地保存：{err}"),
                                ));
                            }
                            _ => {}
                        }
                    }
                    let msg = format!("截图已保存：{md_ref}");
                    Some((md_ref, msg))
                })
                .await;
                if let Some((md_ref, msg)) = outcome {
                    let _ = this.update(cx, |this, cx| {
                        let rev = this.doc.edit_revision;
                        this.doc.insert_text(&md_ref);
                        if this.doc.edit_revision != rev {
                            cx.emit(EditorEvent::Notify(msg));
                            this.emit_changed(cx);
                        }
                    });
                }
            })
            .detach();
            return;
        }

        if was_composing {
            self.emit_changed(cx);
        }
    }

    pub(in crate::editor_view) fn on_paste_plain(
        &mut self,
        _: &PasteAsPlainText,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.active_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;

        // 仅读取纯文本（GPUI 优先，回退系统剪贴板），跳过 HTML 转换与选字贴 URL 成链
        let plain = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                with_system_clipboard(arboard::Clipboard::get_text)
                    .and_then(Result::ok)
                    .filter(|s| !s.is_empty())
            });

        if let Some(text) = plain {
            self.doc.insert_text(&text);
        }

        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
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

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.commit_active_composition(false, cx) {
            self.emit_changed(cx);
        } else {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        // 仅在非 IME 组合态且未指定显式替换范围的单字符输入时尝试自动配对/包裹/跳过。
        if let Some(ch) =
            should_trigger_smart_type(self.doc.is_composing(), range_utf16.is_none(), new_text)
        {
            let rev_before = self.doc.edit_revision;
            if self.doc.try_smart_type_char(ch) {
                if self.doc.edit_revision != rev_before {
                    self.emit_changed(cx);
                } else {
                    // 闭合符跳过未修改缓冲，仅同步光标状态，避免多余广播 DocumentChanged。
                    self.preferred_x = None;
                    self.sync_viewport_outline_with_cursor(cx);
                    self.scroll_to_cursor();
                    cx.notify();
                }
                return;
            }
        }
        let range = range_utf16.as_ref().map(|r| self.range_from_utf16(r));
        let target_empty = range
            .as_ref()
            .map_or_else(|| self.doc.selection.is_collapsed(), |r| r.is_empty());
        let coalesce = if target_empty
            && !self.doc.is_composing()
            && new_text.chars().count() == 1
            && !new_text.contains(['\n', '\r'])
        {
            CoalesceKind::InsertWord
        } else {
            CoalesceKind::None
        };
        self.doc.commit_composition(range, new_text, coalesce);
        self.marked_range = self.doc.composition_range();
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
        if self.doc.is_loading_full {
            return;
        }
        let range = range_utf16.as_ref().map(|r| self.range_from_utf16(r));
        self.marked_range = self.doc.update_composition(range, new_text);
        if let (Some(marked), Some(sel_u16)) = (&self.marked_range, new_selected_range_utf16) {
            let (s, e, reversed) =
                resolve_editor_ime_selection(marked.start, marked.end, new_text, sel_u16);
            let s = self.doc.buffer.clamp_byte_to_char_boundary(s);
            let e = self.doc.buffer.clamp_byte_to_char_boundary(e);
            self.doc.selection = zeroview_core::Selection::new(s, e);
            self.doc.selection_reversed = reversed;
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
        let records = self.cache.line_records.borrow();
        let rec = records.iter().find(|r| r.line_index == line_idx)?;
        let disp_start = rec.projected.buffer_to_display(range.start);
        let disp_end = rec.projected.buffer_to_display(range.end);
        if rec.wrapped_lines.is_empty() {
            return Some(Bounds::new(
                rec.bounds.origin,
                size(px(2.0), rec.line_height),
            ));
        }
        let p1 = wrapped_lines_position_for_index(&rec.wrapped_lines, disp_start, rec.line_height)
            .unwrap_or_default();
        let p2 = wrapped_lines_position_for_index(&rec.wrapped_lines, disp_end, rec.line_height)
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

/// 根据相对 `new_text` 的 UTF-16 选区计算组合区间内的绝对缓冲选区端点与方向标记。
pub(in crate::editor_view) fn resolve_editor_ime_selection(
    marked_start: usize,
    marked_end: usize,
    new_text: &str,
    sel_u16: Range<usize>,
) -> (usize, usize, bool) {
    let rel_start = zeroview_core::utf16_offset_in_str(new_text, sel_u16.start);
    let rel_end = zeroview_core::utf16_offset_in_str(new_text, sel_u16.end);
    let s = (marked_start + rel_start).min(marked_end);
    let e = (marked_start + rel_end).min(marked_end);
    (s, e, e < s)
}

/// 仅在非 IME 组合态、未显式指定 UTF-16 替换范围且输入为单个 Unicode 字符时允许触发自动配对。
pub(in crate::editor_view) fn should_trigger_smart_type(
    is_composing: bool,
    range_utf16_is_none: bool,
    new_text: &str,
) -> Option<char> {
    if is_composing || !range_utf16_is_none {
        return None;
    }
    let mut chars = new_text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some(ch)
}

/// 进程级可复用系统剪贴板句柄。
///
/// 按需懒初始化并长期保活，避免频繁开关剪贴板会话，同时在 Linux X11/Wayland 下维持富文本剪贴板所有权。
static SHARED_CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();

/// 判断系统剪贴板错误是否属于连接/句柄级故障（需要丢弃并重建句柄）。
///
/// 对 `ContentNotAvailable` / `ConversionFailure` / `ClipboardOccupied` 保留现有句柄，
/// 避免破坏 Linux X11 下已持有的剪贴板所有权。
pub(in crate::editor_view) fn should_reset_clipboard_on_error(err: &arboard::Error) -> bool {
    matches!(
        err,
        arboard::Error::ClipboardNotSupported | arboard::Error::Unknown { .. }
    )
}

/// 通过共享 `arboard::Clipboard` 执行剪贴板操作；锁中毒恢复或遇到连接级错误时主动重置句柄，初始化失败返回 `None` 平滑降级。
fn with_system_clipboard<R>(
    f: impl FnOnce(&mut arboard::Clipboard) -> Result<R, arboard::Error>,
) -> Option<Result<R, arboard::Error>> {
    let mutex = SHARED_CLIPBOARD.get_or_init(|| Mutex::new(None));
    let mut guard = match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            let mut recovered = poisoned.into_inner();
            *recovered = None;
            recovered
        }
    };
    if guard.is_none() {
        *guard = arboard::Clipboard::new().ok();
    }
    let res = {
        let cb = guard.as_mut()?;
        f(cb)
    };
    if let Err(ref err) = res
        && should_reset_clipboard_on_error(err)
    {
        *guard = None;
    }
    Some(res)
}

/// 判断当前复制操作是否应同时写入富文本 HTML（`CF_HTML` / `text/html`）与无损 Markdown 纯文本。
///
/// 仅在开关开启、处于即时渲染模式、选区不在代码块内且体积不超过阈值时启用，
/// 源码模式和代码块内保持纯净源码复制，避免粘贴进终端/IDE/聊天框带上冗余富文本样式。
pub(in crate::editor_view) fn should_copy_dual_format(
    copy_rich_html: bool,
    view_mode: ViewMode,
    in_code_block: bool,
    selected_len: usize,
) -> bool {
    copy_rich_html
        && view_mode == ViewMode::LivePreview
        && !in_code_block
        && selected_len > 0
        && selected_len <= MAX_RICH_CLIPBOARD_BYTES
}

/// 判断剪贴板 HTML 是否源自 ZeroView 自身双格式复制。
pub(in crate::editor_view) fn is_zeroview_rich_clipboard_html(html: &str) -> bool {
    html.contains(ZEROVIEW_RICH_CLIPBOARD_MARKER)
}

/// 根据光标是否位于代码块内以及剪贴板纯文本/HTML 内容，决策智能粘贴应插入的最终文本。
///
/// - ZeroView 自身双格式复制来源（含 `data-zeroview-md="1"` 标记）：直接取无损 Markdown 纯文本；
/// - 代码块内（`in_code_block == true`）：禁用 HTML→Markdown 与 TSV 表格转换，仅保留非空纯文本；
/// - 正文区（`in_code_block == false`）：优先尝试将语义富文本 HTML 转为 Markdown，
///   其次识别 Excel/Sheets 多行多列 TSV 并转为对齐 GFM 表格，否则回退非空纯文本。
pub(in crate::editor_view) fn resolve_smart_paste_text(
    in_code_block: bool,
    plain: Option<&str>,
    html: Option<&str>,
) -> Option<String> {
    let plain = plain.filter(|s| !s.is_empty());
    if plain.is_some() && html.is_some_and(is_zeroview_rich_clipboard_html) {
        return plain.map(ToOwned::to_owned);
    }
    if !in_code_block
        && let Some(md) = html
            .filter(|s| !s.is_empty())
            .and_then(html_to_markdown_if_rich)
        && !md.is_empty()
    {
        return Some(md);
    }
    if !in_code_block
        && let Some(raw_plain) = plain
        && let Some(grid) = parse_tsv_grid_for_document(raw_plain)
        && let Some(model) = TableModel::from_tsv_grid(grid)
    {
        return Some(model.to_markdown());
    }
    plain.map(ToOwned::to_owned)
}

/// 判断文档当前光标或非空选区两端是否落入代码块内。
///
/// - 折叠选区检查 `selection.head` 所在行；
/// - 非空选区先钳位至字符边界，同时检查选区起点 `range.start` 与最后一个被选中字节 `range.end.saturating_sub(1).max(range.start)`
///   所在行，确保正反向跨区拖选对称且不误伤代码块前一行末尾换行边界。
pub(in crate::editor_view) fn is_selection_in_code_block(doc: &Document) -> bool {
    let line_is_code_block = |line: usize| -> bool {
        let ix = doc.blocks.partition_point(|b| b.line_range.end <= line);
        matches!(
            doc.blocks.get(ix),
            Some(b) if line >= b.line_range.start && matches!(b.kind, BlockKind::CodeBlock { .. })
        )
    };

    if doc.selection.is_collapsed() {
        let line = doc.buffer.byte_to_line(doc.selection.head);
        return line_is_code_block(line);
    }

    let range = doc
        .buffer
        .clamp_range_to_char_boundary(doc.selection.range());
    if range.is_empty() {
        let line = doc.buffer.byte_to_line(range.start);
        return line_is_code_block(line);
    }
    let start_line = doc.buffer.byte_to_line(range.start);
    let end_line = doc
        .buffer
        .byte_to_line(range.end.saturating_sub(1).max(range.start));
    line_is_code_block(start_line) || line_is_code_block(end_line)
}
