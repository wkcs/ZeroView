use ropey::Rope;
use std::ops::Range;
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn collapsed(offset: usize) -> Self {
        Self {
            anchor: offset,
            head: offset,
        }
    }

    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    pub fn is_collapsed(&self) -> bool {
        self.anchor == self.head
    }

    pub fn range(&self) -> Range<usize> {
        if self.anchor <= self.head {
            self.anchor..self.head
        } else {
            self.head..self.anchor
        }
    }
}

#[derive(Debug, Clone)]
struct EditOperation {
    range: Range<usize>,
    old_text: String,
    new_text: String,
    before_selection: Selection,
    after_selection: Selection,
    timestamp: Instant,
    coalesce_kind: CoalesceKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoalesceKind {
    None,
    InsertWord,
    DeleteBackward,
}

/// 事务式 IME 组合会话状态：预编辑期间不进入撤销栈，仅在提交时合并为单条编辑记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositionSession {
    /// 组合区间在缓冲中的起始字节偏移。
    pub start: usize,
    /// 当前预编辑文本占用的字节长度。
    pub preedit_len: usize,
    /// 进入组合时被替换的原选区文本（若进入时为折叠光标则为空串）。
    pub original_text: String,
    /// 进入组合前的原始选区（用于提交时记录 `before_selection`）。
    pub before_selection: Selection,
}

/// 将字节偏移安全钳位至字符串合法的 UTF-8 字符边界（不越过 `text.len()`，落在多字节内部时回退到字符首字节）。
#[inline]
pub fn clamp_char_boundary(text: &str, byte_idx: usize) -> usize {
    let mut idx = byte_idx.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// 将相对字符串 `text` 的 UTF-16 码元偏移换算为 UTF-8 字节偏移（超长安全钳位至末尾）。
pub fn utf16_offset_in_str(text: &str, utf16_units: usize) -> usize {
    let mut acc = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if acc >= utf16_units {
            return byte_idx;
        }
        acc += ch.len_utf16();
    }
    text.len()
}

/// Rope-backed UTF-8 text buffer with lossless byte/char/UTF-16/line indexing and undo/redo.
#[derive(Debug, Clone)]
pub struct TextBuffer {
    rope: Rope,
    undo_stack: Vec<EditOperation>,
    redo_stack: Vec<EditOperation>,
    composition: Option<CompositionSession>,
}

impl Default for TextBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl From<&str> for TextBuffer {
    fn from(text: &str) -> Self {
        Self::from_text(text)
    }
}

impl TextBuffer {
    pub fn new() -> Self {
        Self {
            rope: Rope::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            composition: None,
        }
    }

    pub fn from_text(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            composition: None,
        }
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// 返回 O(1) 原子引用计数的 Rope 快照，供后台异步流式写盘或搜索使用。
    pub fn rope_snapshot(&self) -> Rope {
        self.rope.clone()
    }

    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_bytes() == 0
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn slice_string(&self, range: Range<usize>) -> String {
        let clamped = self.clamp_range_to_char_boundary(range);
        let c_start = self.rope.byte_to_char(clamped.start);
        let c_end = self.rope.byte_to_char(clamped.end);
        self.rope.slice(c_start..c_end).to_string()
    }

    pub fn line_text(&self, line_idx: usize) -> String {
        if line_idx >= self.len_lines() {
            return String::new();
        }
        let slice = self.rope.line(line_idx);
        let len = trimmed_line_byte_len(slice);
        if let Some(s) = slice.as_str() {
            return s[..len].to_string();
        }
        let mut text = String::with_capacity(len);
        for chunk in slice.chunks() {
            let rem = len.saturating_sub(text.len());
            if rem == 0 {
                break;
            }
            text.push_str(&chunk[..chunk.len().min(rem)]);
        }
        text
    }

    /// Length of a line's editable content, excluding its trailing newline.
    pub fn line_len_bytes(&self, line_idx: usize) -> usize {
        if line_idx >= self.len_lines() {
            return 0;
        }
        trimmed_line_byte_len(self.rope.line(line_idx))
    }

    /// One-pass line accessor: returns the line's editable byte range and its text.
    /// Avoids the double Rope lookup that `line_byte_range` + `line_text` costs.
    pub fn line_info(&self, line_idx: usize) -> (Range<usize>, String) {
        if line_idx >= self.len_lines() {
            let end = self.len_bytes();
            return (end..end, String::new());
        }
        let start = self.rope.line_to_byte(line_idx);
        let slice = self.rope.line(line_idx);
        let len = trimmed_line_byte_len(slice);
        let text = if let Some(s) = slice.as_str() {
            s[..len].to_string()
        } else {
            let mut buf = String::with_capacity(len);
            for chunk in slice.chunks() {
                let rem = len.saturating_sub(buf.len());
                if rem == 0 {
                    break;
                }
                buf.push_str(&chunk[..chunk.len().min(rem)]);
            }
            buf
        };
        (start..(start + len), text)
    }

    pub fn line_byte_range(&self, line_idx: usize) -> Range<usize> {
        if line_idx >= self.len_lines() {
            let end = self.len_bytes();
            return end..end;
        }
        let start = self.rope.line_to_byte(line_idx);
        start..(start + self.line_len_bytes(line_idx))
    }

    pub fn line_full_byte_range(&self, line_idx: usize) -> Range<usize> {
        if line_idx >= self.len_lines() {
            let end = self.len_bytes();
            return end..end;
        }
        let start = self.rope.line_to_byte(line_idx);
        let end = if line_idx + 1 < self.len_lines() {
            self.rope.line_to_byte(line_idx + 1)
        } else {
            self.len_bytes()
        };
        start..end
    }

    pub fn byte_to_line(&self, byte_idx: usize) -> usize {
        let clamped = byte_idx.min(self.len_bytes());
        self.rope.byte_to_line(clamped)
    }

    /// Byte offset where `line_idx` starts (clamped to the last line).
    pub fn line_to_byte(&self, line_idx: usize) -> usize {
        let clamped = line_idx.min(self.len_lines().saturating_sub(1));
        self.rope.line_to_byte(clamped)
    }

    pub fn byte_to_line_col(&self, byte_idx: usize) -> (usize, usize) {
        let clamped = self.clamp_byte_to_char_boundary(byte_idx);
        let line = self.rope.byte_to_line(clamped);
        let line_start = self.rope.line_to_byte(line);
        let col_chars = self.rope.byte_to_char(clamped) - self.rope.byte_to_char(line_start);
        (line, col_chars)
    }

    pub fn byte_to_utf16(&self, byte_idx: usize) -> usize {
        let clamped = self.clamp_byte_to_char_boundary(byte_idx);
        let char_idx = self.rope.byte_to_char(clamped);
        self.rope.char_to_utf16_cu(char_idx)
    }

    pub fn utf16_to_byte(&self, utf16_idx: usize) -> usize {
        let clamped = utf16_idx.min(self.rope.len_utf16_cu());
        let char_idx = self.rope.utf16_cu_to_char(clamped);
        self.rope.char_to_byte(char_idx)
    }

    pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.byte_to_utf16(range.start)..self.byte_to_utf16(range.end)
    }

    pub fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.utf16_to_byte(range_utf16.start)..self.utf16_to_byte(range_utf16.end)
    }

    pub fn clamp_byte_to_char_boundary(&self, byte_idx: usize) -> usize {
        let mut idx = byte_idx.min(self.len_bytes());
        while idx > 0 && !self.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    }

    pub fn clamp_range_to_char_boundary(&self, range: Range<usize>) -> Range<usize> {
        let start = self.clamp_byte_to_char_boundary(range.start.min(range.end));
        let end = self.clamp_byte_to_char_boundary(range.start.max(range.end));
        start..end
    }

    pub fn is_char_boundary(&self, byte_idx: usize) -> bool {
        if byte_idx >= self.len_bytes() {
            return byte_idx == self.len_bytes();
        }
        let char_idx = self.rope.byte_to_char(byte_idx);
        self.rope.char_to_byte(char_idx) == byte_idx
    }

    pub fn prev_grapheme(&self, byte_idx: usize) -> usize {
        let idx = self.clamp_byte_to_char_boundary(byte_idx);
        if idx == 0 {
            return 0;
        }
        let line_idx = self.rope.byte_to_line(idx);
        let line_start = self.rope.line_to_byte(line_idx);
        if idx == line_start && line_idx > 0 {
            return self.line_byte_range(line_idx - 1).end;
        }
        let line_str = self.slice_string(line_start..idx);
        if let Some((rel, _)) = line_str.grapheme_indices(true).next_back() {
            line_start + rel
        } else {
            idx.saturating_sub(1)
        }
    }

    pub fn next_grapheme(&self, byte_idx: usize) -> usize {
        let idx = self.clamp_byte_to_char_boundary(byte_idx);
        if idx >= self.len_bytes() {
            return self.len_bytes();
        }
        let line_idx = self.rope.byte_to_line(idx);
        let line_range = self.line_byte_range(line_idx);
        if idx >= line_range.end {
            let full_end = self.line_full_byte_range(line_idx).end;
            return full_end;
        }
        let tail = self.slice_string(idx..line_range.end);
        if let Some(first) = tail.graphemes(true).next() {
            idx + first.len()
        } else {
            line_range.end
        }
    }

    pub fn prev_word(&self, byte_idx: usize) -> usize {
        let idx = self.clamp_byte_to_char_boundary(byte_idx);
        if idx == 0 {
            return 0;
        }
        let line_idx = self.rope.byte_to_line(idx);
        let line_start = self.rope.line_to_byte(line_idx);
        if idx == line_start {
            return self.prev_grapheme(idx);
        }
        let prefix = self.slice_string(line_start..idx);
        let mut last_start = 0;
        for (offset, word) in prefix.split_word_bound_indices() {
            if !word.chars().all(|c| c.is_whitespace()) {
                last_start = offset;
            }
        }
        line_start + last_start
    }

    pub fn next_word(&self, byte_idx: usize) -> usize {
        let idx = self.clamp_byte_to_char_boundary(byte_idx);
        if idx >= self.len_bytes() {
            return self.len_bytes();
        }
        let line_idx = self.rope.byte_to_line(idx);
        let line_end = self.line_byte_range(line_idx).end;
        if idx >= line_end {
            return self.next_grapheme(idx);
        }
        let suffix = self.slice_string(idx..line_end);
        for (offset, word) in suffix.split_word_bound_indices() {
            let end = offset + word.len();
            if end > 0 && !word.chars().all(|c| c.is_whitespace()) {
                return idx + end;
            }
        }
        line_end
    }

    /// Applies an edit, returning the new cursor byte offset after `new_text`.
    pub fn apply_edit(
        &mut self,
        range: Range<usize>,
        new_text: &str,
        before_selection: Selection,
        coalesce_kind: CoalesceKind,
    ) -> Selection {
        let range = self.clamp_range_to_char_boundary(range);
        let old_text = self.slice_string(range.clone());
        if old_text == new_text {
            return Selection::collapsed(range.start + new_text.len());
        }

        self.replace_raw(range.clone(), new_text);
        let after_offset = range.start + new_text.len();
        let after_selection = Selection::collapsed(after_offset);
        let now = Instant::now();

        self.redo_stack.clear();

        let can_coalesce = if let Some(prev) = self.undo_stack.last_mut() {
            now.duration_since(prev.timestamp) <= Duration::from_millis(800)
                && prev.coalesce_kind == coalesce_kind
                && match coalesce_kind {
                    CoalesceKind::InsertWord => {
                        range.is_empty()
                            && range.start == prev.range.start + prev.new_text.len()
                            && !new_text.contains(['\n', '\r'])
                            && new_text.chars().count() == 1
                            && !new_text.chars().all(|c| c.is_whitespace())
                    }
                    CoalesceKind::DeleteBackward => {
                        new_text.is_empty() && range.end == prev.range.start
                    }
                    CoalesceKind::None => false,
                }
        } else {
            false
        };

        if can_coalesce && let Some(prev) = self.undo_stack.last_mut() {
            match coalesce_kind {
                CoalesceKind::InsertWord => {
                    prev.new_text.push_str(new_text);
                    prev.after_selection = after_selection.clone();
                    prev.timestamp = now;
                    return after_selection;
                }
                CoalesceKind::DeleteBackward => {
                    let mut combined = old_text;
                    combined.push_str(&prev.old_text);
                    prev.old_text = combined;
                    prev.range.start = range.start;
                    prev.after_selection = after_selection.clone();
                    prev.timestamp = now;
                    return after_selection;
                }
                CoalesceKind::None => {}
            }
        }

        self.undo_stack.push(EditOperation {
            range,
            old_text,
            new_text: new_text.to_string(),
            before_selection,
            after_selection: after_selection.clone(),
            timestamp: now,
            coalesce_kind,
        });
        after_selection
    }

    /// 预览下一次 `undo` 将修改的当前缓冲字节区间，供文档层执行增量重解析。
    pub fn peek_undo_range(&self) -> Option<Range<usize>> {
        let op = self.undo_stack.last()?;
        let end = (op.range.start + op.new_text.len()).min(self.len_bytes());
        Some(op.range.start.min(end)..end)
    }

    /// 预览下一次 `redo` 将修改的当前缓冲字节区间，供文档层执行增量重解析。
    pub fn peek_redo_range(&self) -> Option<Range<usize>> {
        let op = self.redo_stack.last()?;
        let end = (op.range.start + op.old_text.len()).min(self.len_bytes());
        Some(op.range.start.min(end)..end)
    }

    pub fn undo(&mut self) -> Option<Selection> {
        let op = self.undo_stack.pop()?;
        let new_end = op.range.start + op.new_text.len();
        self.replace_raw(op.range.start..new_end, &op.old_text);
        let sel = op.before_selection.clone();
        self.redo_stack.push(op);
        Some(sel)
    }

    pub fn redo(&mut self) -> Option<Selection> {
        let op = self.redo_stack.pop()?;
        let old_end = op.range.start + op.old_text.len();
        self.replace_raw(op.range.start..old_end, &op.new_text);
        let sel = op.after_selection.clone();
        self.undo_stack.push(op);
        Some(sel)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// 返回当前撤销栈深度，供文档层校验单次编辑是否压入了新的撤销记录。
    pub(crate) fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    /// 同步更新最近一次入栈编辑的 `after_selection`，避免 `redo()` 时丢失自定义选区或拉偏远端光标。
    pub(crate) fn set_last_undo_after_selection(&mut self, selection: Selection) {
        if let Some(last) = self.undo_stack.last_mut() {
            last.after_selection = selection;
        }
    }

    pub fn composition(&self) -> Option<&CompositionSession> {
        self.composition.as_ref()
    }

    pub fn composition_range(&self) -> Option<Range<usize>> {
        self.composition
            .as_ref()
            .map(|c| c.start..(c.start + c.preedit_len))
    }

    /// 开始或更新预编辑区间（纯原始写盘，不修改 undo/redo 栈）。
    /// 返回 `(被替换的旧字节区间, 新预编辑字节区间)`。
    pub(crate) fn update_composition_raw(
        &mut self,
        range: Range<usize>,
        preedit: &str,
        before_selection: Selection,
    ) -> (Range<usize>, Range<usize>) {
        let clamped = self.clamp_range_to_char_boundary(range);
        let cur_range = self
            .composition
            .as_ref()
            .map(|session| session.start..(session.start + session.preedit_len));
        if let Some(cur_range) = cur_range
            && clamped == cur_range
        {
            self.replace_raw(cur_range.clone(), preedit);
            if let Some(session) = self.composition.as_mut() {
                session.preedit_len = preedit.len();
            }
            let new_range = clamped.start..(clamped.start + preedit.len());
            return (cur_range, new_range);
        }
        let original_text = self.slice_string(clamped.clone());
        self.replace_raw(clamped.clone(), preedit);
        let new_range = clamped.start..(clamped.start + preedit.len());
        self.composition = Some(CompositionSession {
            start: clamped.start,
            preedit_len: preedit.len(),
            original_text,
            before_selection,
        });
        (clamped, new_range)
    }

    /// 结束当前组合会话并把缓冲还原回组合前的 `original_text`，返回会话快照供调用方决定是否执行单次 `apply_edit`。
    pub(crate) fn take_and_restore_composition(&mut self) -> Option<CompositionSession> {
        let session = self.composition.take()?;
        let cur_end = (session.start + session.preedit_len).min(self.len_bytes());
        let cur_range = self.clamp_range_to_char_boundary(session.start..cur_end);
        self.replace_raw(cur_range, &session.original_text);
        Some(session)
    }

    /// 计算双击 `byte_idx` 时应选中的词区间：
    /// 基于 UAX#29 词边界，同时合并标识符内相邻的 `_`（如 `foo_bar`）。
    pub fn word_range_at(&self, byte_idx: usize) -> Range<usize> {
        let idx = self.clamp_byte_to_char_boundary(byte_idx);
        let line_idx = self.byte_to_line(idx);
        let line_range = self.line_byte_range(line_idx);
        let line_start = line_range.start;
        let line_end = line_range.end;
        if line_start >= line_end {
            return line_start..line_start;
        }
        let line_text = self.slice_string(line_start..line_end);
        let rel = idx.saturating_sub(line_start).min(line_text.len());

        // 先按 UAX#29 分段，再合并由字母/数字/下划线组成的连续标识符段。
        let mut raw_tokens: Vec<(usize, usize, bool)> = Vec::new();
        for (off, tok) in line_text.split_word_bound_indices() {
            let end = off + tok.len();
            let is_ident = tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if is_ident
                && let Some(last) = raw_tokens.last_mut()
                && last.2
                && last.1 == off
            {
                last.1 = end;
                continue;
            }
            raw_tokens.push((off, end, is_ident));
        }
        if raw_tokens.is_empty() {
            return line_start..line_end;
        }

        // 优先匹配包含 `rel` 的段；点击落在末尾时回退到最后一段。
        for &(s, e, _) in &raw_tokens {
            if rel >= s && rel < e {
                return (line_start + s)..(line_start + e);
            }
        }
        let (s, e, _) = raw_tokens[raw_tokens.len() - 1];
        (line_start + s)..(line_start + e)
    }

    /// 返回当前逻辑行（不含行尾换行符）的字节范围，供三击选行/段使用。
    pub fn line_select_range(&self, byte_idx: usize) -> Range<usize> {
        let idx = self.clamp_byte_to_char_boundary(byte_idx);
        let line_idx = self.byte_to_line(idx);
        self.line_byte_range(line_idx)
    }

    fn replace_raw(&mut self, range: Range<usize>, new_text: &str) {
        let c_start = self.rope.byte_to_char(range.start);
        let c_end = self.rope.byte_to_char(range.end);
        if c_start != c_end {
            self.rope.remove(c_start..c_end);
        }
        if !new_text.is_empty() {
            self.rope.insert(c_start, new_text);
        }
    }
}

#[inline]
pub(crate) fn trimmed_line_byte_len(slice: ropey::RopeSlice<'_>) -> usize {
    let mut len = slice.len_bytes();
    if let Some(s) = slice.as_str() {
        let bytes = s.as_bytes();
        if len > 0 && bytes[len - 1] == b'\n' {
            len -= 1;
            if len > 0 && bytes[len - 1] == b'\r' {
                len -= 1;
            }
        } else if len > 0 && bytes[len - 1] == b'\r' {
            len -= 1;
        }
        return len;
    }
    if len > 0 && slice.byte(len - 1) == b'\n' {
        len -= 1;
        if len > 0 && slice.byte(len - 1) == b'\r' {
            len -= 1;
        }
    } else if len > 0 && slice.byte(len - 1) == b'\r' {
        len -= 1;
    }
    len
}
