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

    /// 从二维 TSV/Excel 单元格矩阵构造新 GFM 表格（首行作为表头，其余行作为数据行）。
    pub fn from_tsv_grid(mut grid: Vec<Vec<String>>) -> Option<Self> {
        let cols = grid.iter().map(Vec::len).max().unwrap_or(0);
        if cols < 2 || grid.len() < 2 {
            return None;
        }
        for row in &mut grid {
            row.resize(cols, String::new());
        }
        let headers = grid.remove(0);
        let alignments = vec![TableAlign::None; cols];
        Some(Self {
            headers,
            alignments,
            rows: grid,
        })
    }

    /// 从指定起始单元格向右下铺开写入二维矩阵，不足的列与数据行自动扩展；
    /// 返回实际写入的 `(行数, 列数)`。
    pub fn paste_grid_at(
        &mut self,
        start_is_header: bool,
        start_row: usize,
        start_col: usize,
        grid: &[Vec<String>],
    ) -> (usize, usize) {
        let grid_rows = grid.len();
        let grid_cols = grid.iter().map(Vec::len).max().unwrap_or(0);
        if grid_rows == 0 || grid_cols == 0 {
            return (0, 0);
        }

        // 1. 按需向右扩展列
        let target_cols = start_col + grid_cols;
        while self.col_count() < target_cols {
            let next_ix = self.col_count();
            self.headers.push(format!("Column {}", next_ix + 1));
            self.alignments.push(TableAlign::None);
            for row in &mut self.rows {
                row.push(String::new());
            }
        }
        let final_cols = self.col_count();
        for row in &mut self.rows {
            if row.len() < final_cols {
                row.resize(final_cols, String::new());
            }
        }

        // 2. 按需向下扩展数据行
        let needed_body_rows = if start_is_header {
            grid_rows.saturating_sub(1)
        } else {
            start_row + grid_rows
        };
        while self.rows.len() < needed_body_rows {
            self.rows.push(vec![String::new(); self.col_count()]);
        }

        // 3. 逐格写入内容
        for (dr, src_row) in grid.iter().enumerate() {
            for (dc, cell_val) in src_row.iter().enumerate() {
                let col = start_col + dc;
                if start_is_header && dr == 0 {
                    if let Some(slot) = self.headers.get_mut(col) {
                        *slot = cell_val.clone();
                    }
                } else {
                    let body_row = if start_is_header {
                        dr - 1
                    } else {
                        start_row + dr
                    };
                    if let Some(slot) = self.rows.get_mut(body_row).and_then(|r| r.get_mut(col)) {
                        *slot = cell_val.clone();
                    }
                }
            }
        }

        (grid_rows, grid_cols)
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

/// 清洗单个粘贴表格单元文本：将内部换行转为 `<br>` 并转义未转义的 `|`，防止破坏 GFM 表格列结构。
fn sanitize_pasted_cell(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len() + 4);
    let mut prev_backslash = false;
    for ch in trimmed.chars() {
        match ch {
            '\n' => {
                out.push_str("<br>");
                prev_backslash = false;
            }
            '|' if !prev_backslash => {
                out.push_str("\\|");
                prev_backslash = false;
            }
            '\\' => {
                out.push('\\');
                prev_backslash = !prev_backslash;
            }
            other => {
                out.push(other);
                prev_backslash = false;
            }
        }
    }
    out
}

/// 按 RFC 4180 / Excel 剪贴板规则解析制表符分隔文本（支持双引号包裹的格内换行与 `""` 转义）。
fn parse_raw_tsv_rows(text: &str) -> Vec<Vec<String>> {
    let trimmed_end = text.trim_end_matches(['\r', '\n']);
    if trimmed_end.is_empty() {
        return Vec::new();
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut cur_cell = String::new();
    let mut in_quotes = false;
    let mut at_cell_start = true;
    let mut chars = trimmed_end.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur_cell.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur_cell.push(ch);
            }
            continue;
        }
        match ch {
            '"' if at_cell_start => {
                in_quotes = true;
                at_cell_start = false;
            }
            '\t' => {
                cur_row.push(sanitize_pasted_cell(&cur_cell));
                cur_cell.clear();
                at_cell_start = true;
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                cur_row.push(sanitize_pasted_cell(&cur_cell));
                cur_cell.clear();
                rows.push(std::mem::take(&mut cur_row));
                at_cell_start = true;
            }
            '\n' => {
                cur_row.push(sanitize_pasted_cell(&cur_cell));
                cur_cell.clear();
                rows.push(std::mem::take(&mut cur_row));
                at_cell_start = true;
            }
            other => {
                cur_cell.push(other);
                at_cell_start = false;
            }
        }
    }
    cur_row.push(sanitize_pasted_cell(&cur_cell));
    rows.push(cur_row);
    rows
}

/// 解析粘贴进**表格单元格**的多格 Excel/TSV 数据（至少 2 列或至少 2 行），单格普通文本返回 `None`。
pub fn parse_tsv_grid_for_cell(text: &str) -> Option<Vec<Vec<String>>> {
    if !text.contains('\t') && !text.contains('\n') && !text.contains('\r') {
        return None;
    }
    let rows = parse_raw_tsv_rows(text);
    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || (rows.len() < 2 && max_cols < 2) {
        return None;
    }
    Some(rows)
}

/// 解析粘贴进**文档正文**的 Excel/TSV 表格数据：
/// 要求至少 2 行且至少 2 列，并至少有半数行包含制表符且首行非缩进代码，避免误伤普通缩进纯文本。
pub fn parse_tsv_grid_for_document(text: &str) -> Option<Vec<Vec<String>>> {
    if !text.contains('\t') || (!text.contains('\n') && !text.contains('\r')) {
        return None;
    }
    // 排除前导 Tab 缩进代码片段（如 `\tlet x = 1;\n\tlet y = 2;`）
    if text.lines().all(|l| l.is_empty() || l.starts_with('\t')) {
        return None;
    }
    let rows = parse_raw_tsv_rows(text);
    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.len() < 2 || max_cols < 2 {
        return None;
    }
    let multi_col_rows = rows.iter().filter(|r| r.len() >= 2).count();
    if multi_col_rows * 2 < rows.len() {
        return None;
    }
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tsv_grid_parsing_and_paste_grid_expand_cleanly() {
        let excel = "指标\t数值\t备注\r\n延迟\t\"12ms\r\n(P99)\"\tA|B\r\n吞吐\t1000\t\"包含\"\"引号\"\"\"\r\n";
        let grid = parse_tsv_grid_for_document(excel).expect("应解析为有效 TSV 网格");
        assert_eq!(grid.len(), 3);
        assert_eq!(grid[0], vec!["指标", "数值", "备注"]);
        assert_eq!(grid[1], vec!["延迟", "12ms<br>(P99)", "A\\|B"]);
        assert_eq!(grid[2], vec!["吞吐", "1000", "包含\"引号\""]);

        let mut model = TableModel::empty(2, 1);
        let (r_cnt, c_cnt) = model.paste_grid_at(false, 0, 1, &grid);
        assert_eq!((r_cnt, c_cnt), (3, 3));
        assert_eq!(model.col_count(), 4);
        assert_eq!(model.rows.len(), 3);
        assert_eq!(model.rows[0][1], "指标");
        assert_eq!(model.rows[1][2], "12ms<br>(P99)");
        assert_eq!(model.rows[2][3], "包含\"引号\"");

        // 缩进代码不应误识别为文档级 TSV 表格
        assert!(parse_tsv_grid_for_document("\tfoo();\n\tbar();").is_none());
        // 单列多行可在单元格内纵向铺开
        let col = parse_tsv_grid_for_cell("A\nB\nC").expect("单列多行应可在表格内铺开");
        assert_eq!(col.len(), 3);
        assert_eq!(col[2], vec!["C"]);
    }
}
