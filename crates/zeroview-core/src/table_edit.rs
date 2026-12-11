use serde::{Deserialize, Serialize};
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TableAlign {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableModel {
    pub headers: Vec<String>,
    pub alignments: Vec<TableAlign>,
    pub rows: Vec<Vec<String>>,
}

impl TableModel {
    pub fn empty(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        Self {
            headers: (1..=cols).map(|i| format!("Column {i}")).collect(),
            alignments: vec![TableAlign::None; cols],
            rows: (0..rows).map(|_| vec![String::new(); cols]).collect(),
        }
    }

    pub fn parse_lines(lines: &[&str]) -> Option<Self> {
        if lines.len() < 2 {
            return None;
        }
        let headers = split_table_row(lines[0])?;
        let sep_cells = split_table_row(lines[1])?;
        if headers.is_empty() || sep_cells.len() != headers.len() {
            return None;
        }
        let mut alignments = Vec::with_capacity(sep_cells.len());
        for cell in &sep_cells {
            let trimmed = cell.trim();
            if trimmed.is_empty() || !trimmed.chars().all(|c| c == '-' || c == ':') {
                return None;
            }
            let dash_count = trimmed.chars().filter(|&c| c == '-').count();
            if dash_count == 0 {
                return None;
            }
            let left = trimmed.starts_with(':');
            let right = trimmed.ends_with(':');
            alignments.push(match (left, right) {
                (true, true) => TableAlign::Center,
                (true, false) => TableAlign::Left,
                (false, true) => TableAlign::Right,
                (false, false) => TableAlign::None,
            });
        }

        let col_count = headers.len();
        let mut rows = Vec::new();
        for line in &lines[2..] {
            let Some(mut cells) = split_table_row(line) else {
                break;
            };
            cells.resize(col_count, String::new());
            cells.truncate(col_count);
            rows.push(cells);
        }

        Some(Self {
            headers,
            alignments,
            rows,
        })
    }

    pub fn col_count(&self) -> usize {
        self.headers.len()
    }

    pub fn insert_row(&mut self, row_index: usize) {
        let idx = row_index.min(self.rows.len());
        self.rows.insert(idx, vec![String::new(); self.col_count()]);
    }

    pub fn remove_row(&mut self, row_index: usize) {
        if row_index < self.rows.len() {
            self.rows.remove(row_index);
        }
    }

    pub fn insert_col(&mut self, col_index: usize) {
        let idx = col_index.min(self.col_count());
        self.headers.insert(idx, format!("Column {}", idx + 1));
        self.alignments.insert(idx, TableAlign::None);
        for row in &mut self.rows {
            row.insert(idx, String::new());
        }
    }

    pub fn remove_col(&mut self, col_index: usize) {
        if self.col_count() <= 1 || col_index >= self.col_count() {
            return;
        }
        self.headers.remove(col_index);
        self.alignments.remove(col_index);
        for row in &mut self.rows {
            if col_index < row.len() {
                row.remove(col_index);
            }
        }
    }

    /// 把某一行移动到 `to` 位置（拖动排序用）；`to` 是移动后的最终下标。
    pub fn move_row(&mut self, from: usize, to: usize) {
        if from >= self.rows.len() || self.rows.len() < 2 {
            return;
        }
        let row = self.rows.remove(from);
        let to = to.min(self.rows.len());
        self.rows.insert(to, row);
    }

    /// 把某一列（表头、对齐方式、各单元格）移动到 `to` 位置。
    pub fn move_col(&mut self, from: usize, to: usize) {
        if from >= self.col_count() || self.col_count() < 2 {
            return;
        }
        let header = self.headers.remove(from);
        let align = self.alignments.remove(from);
        let to = to.min(self.headers.len());
        self.headers.insert(to, header);
        self.alignments.insert(to, align);
        for row in &mut self.rows {
            if from < row.len() {
                let cell = row.remove(from);
                row.insert(to.min(row.len()), cell);
            }
        }
    }

    pub fn set_alignment(&mut self, col_index: usize, align: TableAlign) {
        if let Some(slot) = self.alignments.get_mut(col_index) {
            *slot = align;
        }
    }

    pub fn to_markdown(&self) -> String {
        let cols = self.col_count();
        let mut widths = vec![3usize; cols];
        for (i, h) in self.headers.iter().enumerate() {
            widths[i] = widths[i].max(h.trim().width());
        }
        for row in &self.rows {
            for (i, cell) in row.iter().enumerate().take(cols) {
                widths[i] = widths[i].max(cell.trim().width());
            }
        }

        let mut out = String::new();
        // Header
        out.push('|');
        for (i, h) in self.headers.iter().enumerate() {
            let trimmed = h.trim();
            let pad = widths[i].saturating_sub(trimmed.width());
            out.push(' ');
            out.push_str(trimmed);
            out.push_str(&" ".repeat(pad));
            out.push_str(" |");
        }
        out.push('\n');

        // Separator
        out.push('|');
        for (i, align) in self.alignments.iter().enumerate() {
            let w = widths[i].max(3);
            let sep = match align {
                TableAlign::None => "-".repeat(w),
                TableAlign::Left => format!(":{}", "-".repeat(w.saturating_sub(1).max(2))),
                TableAlign::Right => format!("{}:", "-".repeat(w.saturating_sub(1).max(2))),
                TableAlign::Center => format!(":{}:", "-".repeat(w.saturating_sub(2).max(1))),
            };
            out.push(' ');
            out.push_str(&sep);
            out.push_str(" |");
        }
        out.push('\n');

        // Body rows
        for row in &self.rows {
            out.push('|');
            for (i, width) in widths.iter().enumerate() {
                let cell = row.get(i).map(|s| s.trim()).unwrap_or("");
                let pad = width.saturating_sub(cell.width());
                out.push(' ');
                out.push_str(cell);
                out.push_str(&" ".repeat(pad));
                out.push_str(" |");
            }
            out.push('\n');
        }
        if out.ends_with('\n') {
            out.pop();
        }
        out
    }
}

pub fn split_table_row(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);

    let mut cells = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            current.push(ch);
            continue;
        }
        if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());
    if cells.is_empty() { None } else { Some(cells) }
}

/// 将单行 GFM 表格源码切分为每个单元格内容（去除首尾空白后）在缓冲中的精确字节区间，
/// 切分规则与 [`split_table_row`] 保持 1:1 对齐（支持可选首尾 `|` 及转义 `\|`）。
pub fn split_table_row_ranges(line: &str, line_start_byte: usize) -> Option<Vec<Range<usize>>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let lead_ws = line.len() - line.trim_start().len();
    let trail_end = line.trim_end().len();
    let mut inner_start = lead_ws;
    let mut inner_end = trail_end;
    if line[inner_start..inner_end].starts_with('|') {
        inner_start += 1;
    }
    if inner_end > inner_start && line[inner_start..inner_end].ends_with('|') {
        inner_end -= 1;
    }
    let inner = &line[inner_start..inner_end];

    let mut ranges = Vec::new();
    let mut seg_start = 0usize;
    let mut escaped = false;
    for (rel_i, ch) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '|' {
            ranges.push(trimmed_slice_range(
                inner,
                seg_start,
                rel_i,
                line_start_byte + inner_start,
            ));
            seg_start = rel_i + 1;
        }
    }
    ranges.push(trimmed_slice_range(
        inner,
        seg_start,
        inner.len(),
        line_start_byte + inner_start,
    ));
    if ranges.is_empty() {
        None
    } else {
        Some(ranges)
    }
}

fn trimmed_slice_range(
    inner: &str,
    seg_start: usize,
    seg_end: usize,
    base_byte: usize,
) -> Range<usize> {
    let slice = &inner[seg_start..seg_end];
    let lead = slice.len() - slice.trim_start().len();
    let trimmed = slice.trim();
    if trimmed.is_empty() {
        let mid = base_byte + seg_start + (seg_end - seg_start).min(lead);
        mid..mid
    } else {
        let s = base_byte + seg_start + lead;
        s..(s + trimmed.len())
    }
}
