use crate::buffer::{CoalesceKind, Selection, TextBuffer};
use crate::markdown::{BlockKind, MarkdownBlock, parse_blocks};
use crate::outline::{OutlineItem, active_outline_index, extract_outline};
use crate::search::{FindMatch, FindOptions, find_matches, next_match_index, prev_match_index};
use crate::stats::{DocumentStats, compute_stats};
use crate::table_edit::TableModel;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    LivePreview,
    Source,
}

#[derive(Debug, Clone)]
pub struct Document {
    pub id: u64,
    pub path: Option<PathBuf>,
    pub virtual_title: Option<String>,
    pub buffer: TextBuffer,
    pub selection: Selection,
    pub selection_reversed: bool,
    pub dirty: bool,
    pub view_mode: ViewMode,
    pub blocks: Vec<MarkdownBlock>,
    pub outline: Vec<OutlineItem>,
    pub stats: DocumentStats,
}

impl Document {
    pub fn new(id: u64, content: &str, path: Option<PathBuf>) -> Self {
        let buffer = TextBuffer::from_str(content);
        let blocks = parse_blocks(&buffer);
        let outline = extract_outline(&blocks);
        let stats = compute_stats(content);
        Self {
            id,
            path,
            virtual_title: None,
            buffer,
            selection: Selection::collapsed(0),
            selection_reversed: false,
            dirty: false,
            view_mode: ViewMode::LivePreview,
            blocks,
            outline,
            stats,
        }
    }

    pub fn with_virtual_title(mut self, title: impl Into<String>) -> Self {
        self.virtual_title = Some(title.into());
        self
    }

    pub fn open_file(id: u64, path: &Path) -> std::io::Result<Self> {
        let bytes = fs::read(path)?;
        let decoded = decode_markdown_bytes(&bytes);
        // Normalize CRLF -> LF internally so Rope offsets and line parsing stay consistent across OSes
        let normalized = decoded.replace("\r\n", "\n");
        Ok(Self::new(id, &normalized, Some(path.to_path_buf())))
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        let Some(path) = self.path.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "document has no file path",
            ));
        };
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(path, self.buffer.text())?;
        self.dirty = false;
        Ok(())
    }

    pub fn save_as(&mut self, path: PathBuf) -> std::io::Result<()> {
        self.path = Some(path);
        self.save()
    }

    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(|s| s.to_string())
            .or_else(|| self.virtual_title.clone())
            .unwrap_or_else(|| "Untitled.md".to_string())
    }

    pub fn cursor_byte(&self) -> usize {
        self.selection.head
    }

    pub fn cursor_line(&self) -> usize {
        self.buffer.byte_to_line(self.selection.head)
    }

    pub fn active_block_index(&self) -> Option<usize> {
        let line = self.cursor_line();
        self.blocks
            .iter()
            .position(|b| line >= b.line_range.start && line < b.line_range.end)
    }

    pub fn active_outline(&self) -> Option<usize> {
        active_outline_index(&self.outline, self.cursor_byte())
    }

    pub fn reparse(&mut self) {
        self.blocks = parse_blocks(&self.buffer);
        self.outline = extract_outline(&self.blocks);
        self.stats = compute_stats(&self.buffer.text());
    }

    pub fn replace_range(&mut self, range: Range<usize>, new_text: &str, coalesce: CoalesceKind) {
        let normalized = new_text.replace("\r\n", "\n");
        let after = self
            .buffer
            .apply_edit(range, &normalized, self.selection.clone(), coalesce);
        self.selection = after;
        self.selection_reversed = false;
        self.dirty = true;
        self.reparse();
    }

    pub fn insert_text(&mut self, text: &str) {
        let range = self.selection.range();
        let coalesce = if range.is_empty() && text.chars().count() == 1 && !text.contains('\n') {
            CoalesceKind::InsertWord
        } else {
            CoalesceKind::None
        };
        self.replace_range(range, text, coalesce);
    }

    pub fn backspace(&mut self) {
        let range = self.selection.range();
        if !range.is_empty() {
            self.replace_range(range, "", CoalesceKind::None);
            return;
        }
        let head = self.selection.head;
        if head == 0 {
            return;
        }
        // In Live Preview WYSIWYG mode, Backspace right at the start of block content
        // strips the hidden block prefix (`## `, `> `, `- `, `1. `, `- [ ] `) cleanly.
        if self.view_mode == ViewMode::LivePreview {
            if let Some(block_ix) = self.active_block_index() {
                let block = &self.blocks[block_ix];
                let line_start = self.buffer.line_byte_range(self.cursor_line()).start;
                let prefix_end = match &block.kind {
                    BlockKind::Heading { content_range, .. }
                    | BlockKind::Blockquote { content_range, .. }
                    | BlockKind::ListItem { content_range, .. } => Some(content_range.start),
                    _ => None,
                };
                if let Some(pe) = prefix_end {
                    if head == pe && line_start < pe {
                        self.replace_range(line_start..pe, "", CoalesceKind::None);
                        return;
                    }
                }
            }
        }
        let prev = self.buffer.prev_grapheme(head);
        self.replace_range(prev..head, "", CoalesceKind::DeleteBackward);
    }

    pub fn delete_forward(&mut self) {
        let range = self.selection.range();
        if !range.is_empty() {
            self.replace_range(range, "", CoalesceKind::None);
            return;
        }
        let head = self.selection.head;
        if head >= self.buffer.len_bytes() {
            return;
        }
        let next = self.buffer.next_grapheme(head);
        self.replace_range(head..next, "", CoalesceKind::None);
    }

    pub fn undo(&mut self) -> bool {
        if let Some(sel) = self.buffer.undo() {
            self.selection = sel;
            self.selection_reversed = self.selection.head < self.selection.anchor;
            self.dirty = true;
            self.reparse();
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(sel) = self.buffer.redo() {
            self.selection = sel;
            self.selection_reversed = self.selection.head < self.selection.anchor;
            self.dirty = true;
            self.reparse();
            true
        } else {
            false
        }
    }

    pub fn set_cursor(&mut self, offset: usize, extend_selection: bool) {
        let clamped = self.buffer.clamp_byte_to_char_boundary(offset);
        if extend_selection {
            self.selection.head = clamped;
            self.selection_reversed = self.selection.head < self.selection.anchor;
        } else {
            self.selection = Selection::collapsed(clamped);
            self.selection_reversed = false;
        }
    }

    pub fn select_all(&mut self) {
        self.selection = Selection::new(0, self.buffer.len_bytes());
        self.selection_reversed = false;
    }

    pub fn toggle_view_mode(&mut self) {
        self.view_mode = match self.view_mode {
            ViewMode::LivePreview => ViewMode::Source,
            ViewMode::Source => ViewMode::LivePreview,
        };
    }

    /// Typora-style Smart Enter: continues bullet/ordered/task lists and blockquotes,
    /// and exits the list when pressing Enter on an empty list item.
    pub fn smart_enter(&mut self) {
        if !self.selection.is_collapsed() {
            self.insert_text("\n");
            return;
        }

        let head = self.selection.head;
        let line_idx = self.cursor_line();
        let line_range = self.buffer.line_byte_range(line_idx);
        let line_text = self.buffer.line_text(line_idx);

        // Only apply smart continuation when pressing Enter at or after list/quote prefix
        if let Some(block) = self
            .blocks
            .iter()
            .find(|b| line_idx >= b.line_range.start && line_idx < b.line_range.end)
            .cloned()
        {
            match block.kind {
                BlockKind::ListItem {
                    ordered,
                    number,
                    indent,
                    task,
                    content_range,
                    ..
                } if head >= content_range.start => {
                    let content = self.buffer.slice_string(content_range.clone());
                    if content.trim().is_empty() && head == line_range.end {
                        // Empty list item: clear prefix to exit list cleanly (Typora behavior)
                        self.replace_range(line_range, "", CoalesceKind::None);
                        return;
                    }
                    let indent_str = "  ".repeat(indent);
                    let next_prefix = if ordered {
                        let next_num = number.unwrap_or(1) + 1;
                        if task.is_some() {
                            format!("\n{indent_str}{next_num}. [ ] ")
                        } else {
                            format!("\n{indent_str}{next_num}. ")
                        }
                    } else if task.is_some() {
                        format!("\n{indent_str}- [ ] ")
                    } else {
                        let bullet = line_text.trim_start().chars().next().unwrap_or('-');
                        format!("\n{indent_str}{bullet} ")
                    };
                    self.replace_range(head..head, &next_prefix, CoalesceKind::None);
                    return;
                }
                BlockKind::Blockquote {
                    depth,
                    content_range,
                    ..
                } if head >= content_range.start => {
                    let content = self.buffer.slice_string(content_range);
                    if content.trim().is_empty() && head == line_range.end {
                        self.replace_range(line_range, "", CoalesceKind::None);
                        return;
                    }
                    let prefix = format!("\n{} ", ">".repeat(depth as usize));
                    self.replace_range(head..head, &prefix, CoalesceKind::None);
                    return;
                }
                _ => {}
            }
        }

        self.insert_text("\n");
    }

    /// Toggles `[ ]` <-> `[x]` at the task list item block index.
    pub fn toggle_task_block(&mut self, block_index: usize) -> bool {
        let Some(block) = self.blocks.get(block_index).cloned() else {
            return false;
        };
        if let BlockKind::ListItem {
            task: Some(checked),
            checkbox_range: Some(cb_range),
            ..
        } = block.kind
        {
            let replacement = if checked { "[ ]" } else { "[x]" };
            let saved_sel = self.selection.clone();
            self.buffer
                .apply_edit(cb_range, replacement, saved_sel.clone(), CoalesceKind::None);
            self.selection = saved_sel;
            self.dirty = true;
            self.reparse();
            true
        } else {
            false
        }
    }

    /// Wraps or unwraps the active selection (or inserts delimiters around caret) for Typora shortcuts.
    pub fn toggle_inline_wrap(&mut self, marker: &str) {
        let range = self.selection.range();
        let mlen = marker.len();
        if range.is_empty() {
            let pos = range.start;
            let insert = format!("{marker}{marker}");
            let saved = self.selection.clone();
            self.buffer
                .apply_edit(pos..pos, &insert, saved, CoalesceKind::None);
            self.selection = Selection::collapsed(pos + mlen);
            self.dirty = true;
            self.reparse();
            return;
        }

        let selected = self.buffer.slice_string(range.clone());
        if selected.starts_with(marker)
            && selected.ends_with(marker)
            && selected.len() >= mlen * 2
        {
            let inner = selected[mlen..selected.len() - mlen].to_string();
            let new_end = range.start + inner.len();
            self.buffer.apply_edit(
                range.clone(),
                &inner,
                self.selection.clone(),
                CoalesceKind::None,
            );
            self.selection = Selection::new(range.start, new_end);
            self.dirty = true;
            self.reparse();
            return;
        }

        // Check surrounding text
        if range.start >= mlen && range.end + mlen <= self.buffer.len_bytes() {
            let before = self.buffer.slice_string((range.start - mlen)..range.start);
            let after = self.buffer.slice_string(range.end..(range.end + mlen));
            if before == marker && after == marker {
                let outer = (range.start - mlen)..(range.end + mlen);
                let new_start = range.start - mlen;
                let new_end = new_start + selected.len();
                self.buffer.apply_edit(
                    outer,
                    &selected,
                    self.selection.clone(),
                    CoalesceKind::None,
                );
                self.selection = Selection::new(new_start, new_end);
                self.dirty = true;
                self.reparse();
                return;
            }
        }

        let wrapped = format!("{marker}{selected}{marker}");
        let new_start = range.start + mlen;
        let new_end = new_start + selected.len();
        self.buffer.apply_edit(
            range,
            &wrapped,
            self.selection.clone(),
            CoalesceKind::None,
        );
        self.selection = Selection::new(new_start, new_end);
        self.dirty = true;
        self.reparse();
    }

    pub fn insert_link(&mut self) {
        let range = self.selection.range();
        let selected = self.buffer.slice_string(range.clone());
        let label = if selected.is_empty() {
            "link text".to_string()
        } else {
            selected
        };
        let snippet = format!("[{label}](https://)");
        let url_start = range.start + label.len() + 3;
        let url_end = url_start + "https://".len();
        self.buffer.apply_edit(
            range,
            &snippet,
            self.selection.clone(),
            CoalesceKind::None,
        );
        self.selection = Selection::new(url_start, url_end);
        self.dirty = true;
        self.reparse();
    }

    /// Sets current line heading level (`0` = paragraph, `1..=6` = H1..H6).
    pub fn set_heading(&mut self, level: u8) {
        let line_idx = self.cursor_line();
        let line_range = self.buffer.line_byte_range(line_idx);
        let line_text = self.buffer.line_text(line_idx);
        let stripped = line_text.trim_start_matches('#').trim_start();
        let new_line = if level == 0 {
            stripped.to_string()
        } else {
            format!("{} {}", "#".repeat(level.min(6) as usize), stripped)
        };
        let end = line_range.start + new_line.len();
        self.replace_range(line_range, &new_line, CoalesceKind::None);
        self.selection = Selection::collapsed(end);
    }

    pub fn toggle_line_prefix(&mut self, prefix: &str) {
        let line_idx = self.cursor_line();
        let line_range = self.buffer.line_byte_range(line_idx);
        let line_text = self.buffer.line_text(line_idx);
        let new_line = if let Some(rest) = line_text.strip_prefix(prefix) {
            rest.to_string()
        } else {
            format!("{prefix}{line_text}")
        };
        let end = line_range.start + new_line.len();
        self.replace_range(line_range, &new_line, CoalesceKind::None);
        self.selection = Selection::collapsed(end);
    }

    pub fn insert_code_block(&mut self, lang: &str) {
        let line_idx = self.cursor_line();
        let line_end = self.buffer.line_byte_range(line_idx).end;
        let snippet = format!("\n```{lang}\n\n```\n");
        let caret = line_end + 4 + lang.len() + 1;
        self.replace_range(line_end..line_end, &snippet, CoalesceKind::None);
        self.selection = Selection::collapsed(caret);
    }

    pub fn insert_math_block(&mut self) {
        let line_idx = self.cursor_line();
        let line_end = self.buffer.line_byte_range(line_idx).end;
        let snippet = "\n$$\n\n$$\n";
        let caret = line_end + 4;
        self.replace_range(line_end..line_end, snippet, CoalesceKind::None);
        self.selection = Selection::collapsed(caret);
    }

    pub fn insert_table(&mut self, cols: usize, rows: usize) {
        let line_idx = self.cursor_line();
        let line_end = self.buffer.line_byte_range(line_idx).end;
        let model = TableModel::empty(cols, rows);
        let snippet = format!("\n{}\n", model.to_markdown());
        self.replace_range(line_end..line_end, &snippet, CoalesceKind::None);
    }

    pub fn insert_hr(&mut self) {
        let line_idx = self.cursor_line();
        let line_end = self.buffer.line_byte_range(line_idx).end;
        self.replace_range(line_end..line_end, "\n---\n", CoalesceKind::None);
    }

    pub fn update_table_block(&mut self, block_index: usize, model: &TableModel) -> bool {
        let Some(block) = self.blocks.get(block_index).cloned() else {
            return false;
        };
        if !matches!(block.kind, BlockKind::Table { .. }) {
            return false;
        }
        let formatted = model.to_markdown();
        self.replace_range(block.range, &formatted, CoalesceKind::None);
        true
    }

    pub fn find_all(&self, options: &FindOptions) -> Result<Vec<FindMatch>, String> {
        find_matches(&self.buffer.text(), options)
    }

    pub fn jump_next_match(&mut self, matches: &[FindMatch]) -> Option<usize> {
        let idx = next_match_index(matches, self.selection.range().end)?;
        let m = &matches[idx];
        self.selection = Selection::new(m.range.start, m.range.end);
        self.selection_reversed = false;
        Some(idx)
    }

    pub fn jump_prev_match(&mut self, matches: &[FindMatch]) -> Option<usize> {
        let idx = prev_match_index(matches, self.selection.range().start)?;
        let m = &matches[idx];
        self.selection = Selection::new(m.range.start, m.range.end);
        self.selection_reversed = false;
        Some(idx)
    }

    pub fn replace_current_match(&mut self, options: &FindOptions, replacement: &str) -> bool {
        let Ok(matches) = self.find_all(options) else {
            return false;
        };
        let cur = self.selection.range();
        if let Some(m) = matches.iter().find(|m| m.range == cur) {
            self.replace_range(m.range.clone(), replacement, CoalesceKind::None);
            true
        } else if self.jump_next_match(&matches).is_some() {
            let new_cur = self.selection.range();
            self.replace_range(new_cur, replacement, CoalesceKind::None);
            true
        } else {
            false
        }
    }

    pub fn replace_all_matches(&mut self, options: &FindOptions, replacement: &str) -> usize {
        let Ok(matches) = self.find_all(options) else {
            return 0;
        };
        let count = matches.len();
        if count == 0 {
            return 0;
        }
        let mut text = self.buffer.text();
        for m in matches.iter().rev() {
            text.replace_range(m.range.clone(), replacement);
        }
        let full = 0..self.buffer.len_bytes();
        self.replace_range(full, &text, CoalesceKind::None);
        count
    }
}

/// Decodes raw Markdown file bytes across UTF-8 (with or without BOM), UTF-16 LE/BE,
/// and common legacy Windows CJK/ANSI encodings (`GB18030` / fallback).
pub fn decode_markdown_bytes(bytes: &[u8]) -> String {
    // UTF-8 BOM
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(rest) {
            return s.to_string();
        }
    }
    // UTF-16 LE/BE BOM
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (decoded, _, _) = enc.decode(&bytes[bom_len..]);
        return decoded.into_owned();
    }
    // Strict UTF-8 first
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.strip_prefix('\u{FEFF}').unwrap_or(s).to_string();
    }
    // Fallback for GBK / GB18030 / Windows ANSI Markdown files
    let (decoded, _, had_errors) = encoding_rs::GB18030.decode(bytes);
    if !had_errors {
        return decoded.into_owned();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// Returns `true` when `err` originates from the Windows Cloud Files filter (`cldflt.sys`),
/// e.g. `ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING` (os error 362) on an unhydrated placeholder.
pub fn is_cloud_provider_error(err: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(err.raw_os_error(), Some(362..=399))
    }
    #[cfg(not(windows))]
    {
        let _ = err;
        false
    }
}

/// Formats a file-open I/O error with actionable context (especially for Windows cloud placeholders).
pub fn format_open_error(path: &Path, err: &std::io::Error) -> String {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string());

    #[cfg(windows)]
    if let Some(code) = err.raw_os_error() {
        if code == 362 {
            return format!(
                "无法打开「{name}」：该文件为云盘/NAS 在线占位文件，且云同步客户端未运行 (os error 362)。请先启动对应云同步客户端或将文件保留到本地。"
            );
        }
        if (363..=399).contains(&code) {
            return format!(
                "无法打开「{name}」：云文件读取失败 (os error {code}: {err})。请检查云同步程序状态或改打开本地文件。"
            );
        }
    }

    format!("无法打开「{name}」：{err}")
}
