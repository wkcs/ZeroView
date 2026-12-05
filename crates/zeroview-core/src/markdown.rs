use crate::buffer::{TextBuffer, trimmed_line_byte_len};
use crate::html::{
    detect_html_block_end_from_line, find_closing_tag_ci, find_tag_close, parse_tag_attrs,
    peek_html_tag_name,
};
use crate::table_edit::{TableAlign, TableModel};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkdownBlock {
    pub id: usize,
    pub line_range: Range<usize>,
    pub range: Range<usize>,
    pub kind: BlockKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockKind {
    Frontmatter {
        content_range: Range<usize>,
    },
    Heading {
        level: u8,
        marker_range: Range<usize>,
        content_range: Range<usize>,
        text: String,
    },
    Paragraph {
        content_range: Range<usize>,
    },
    BlankLine,
    Blockquote {
        depth: u8,
        marker_range: Range<usize>,
        content_range: Range<usize>,
    },
    ListItem {
        ordered: bool,
        number: Option<u64>,
        indent: usize,
        task: Option<bool>,
        marker_range: Range<usize>,
        checkbox_range: Option<Range<usize>>,
        content_range: Range<usize>,
    },
    CodeBlock {
        lang: Option<String>,
        fence_char: char,
        fence_start_range: Range<usize>,
        info_range: Range<usize>,
        code_range: Range<usize>,
        fence_end_range: Option<Range<usize>>,
        closed: bool,
    },
    MathBlock {
        open_range: Range<usize>,
        content_range: Range<usize>,
        close_range: Option<Range<usize>>,
        closed: bool,
    },
    Table {
        model: TableModel,
        alignments: Vec<TableAlign>,
    },
    ThematicBreak,
    ImageBlock {
        alt: String,
        url: String,
        alt_range: Range<usize>,
        url_range: Range<usize>,
    },
    HtmlBlock {
        raw: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineSpanKind {
    Bold,
    Italic,
    BoldItalic,
    Underline,
    Strikethrough,
    Highlight,
    InlineCode,
    InlineMath,
    /// 行内硬换行（`<br>` / `<br/>` / `<br />`）
    LineBreak,
    /// 下标（`<sub>...</sub>` 或 `~...~`）
    Subscript,
    /// 上标（`<sup>...</sup>` 或 `^...^`）
    Superscript,
    HtmlHidden,
    Link,
    Image,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSpan {
    pub kind: InlineSpanKind,
    pub full_range: Range<usize>,
    pub open_marker: Range<usize>,
    pub content_range: Range<usize>,
    pub close_marker: Range<usize>,
    pub url: Option<String>,
}

/// Parses the entire buffer into lossless byte-mapped Markdown blocks.
pub fn parse_blocks(buffer: &TextBuffer) -> Vec<MarkdownBlock> {
    parse_blocks_range(buffer, 0, buffer.len_lines()).0
}

/// 顺序行读取游标：复用 `ropey::iter::Lines` 摊还 O(1) 步进，并在单 chunk 行上零拷贝借用 `&str`，
/// 避免大文档块解析时每行重复做 O(log N) Rope 寻址和堆分配 `String`。
struct RopeLineCursor<'a> {
    buffer: &'a TextBuffer,
    lines: ropey::iter::Lines<'a>,
    next_line_idx: usize,
    next_byte_offset: usize,
    total_lines: usize,
}

impl<'a> RopeLineCursor<'a> {
    fn new(buffer: &'a TextBuffer, start_line: usize) -> Self {
        let total_lines = buffer.len_lines();
        let clamped = start_line.min(total_lines);
        let next_byte_offset = if clamped < total_lines {
            buffer.line_to_byte(clamped)
        } else {
            buffer.len_bytes()
        };
        Self {
            buffer,
            lines: buffer.rope().lines_at(clamped),
            next_line_idx: clamped,
            next_byte_offset,
            total_lines,
        }
    }

    fn seek(&mut self, line_idx: usize) {
        if line_idx == self.next_line_idx {
            return;
        }
        let clamped = line_idx.min(self.total_lines);
        if clamped > self.next_line_idx && clamped - self.next_line_idx <= 8 {
            while self.next_line_idx < clamped {
                if let Some(slice) = self.lines.next() {
                    self.next_byte_offset += slice.len_bytes();
                }
                self.next_line_idx += 1;
            }
            return;
        }
        self.lines = self.buffer.rope().lines_at(clamped);
        self.next_line_idx = clamped;
        self.next_byte_offset = if clamped < self.total_lines {
            self.buffer.line_to_byte(clamped)
        } else {
            self.buffer.len_bytes()
        };
    }

    /// 读取第 `line_idx` 行的 `(可编辑字节区间, 整行结束字节偏移, 去掉换行符的行文本)`。
    fn read_line(&mut self, line_idx: usize) -> (Range<usize>, usize, Cow<'a, str>) {
        self.seek(line_idx);
        let Some(slice) = self.lines.next() else {
            let end = self.buffer.len_bytes();
            return (end..end, end, Cow::Borrowed(""));
        };
        let start = self.next_byte_offset;
        let full_len = slice.len_bytes();
        self.next_byte_offset += full_len;
        self.next_line_idx += 1;

        let trimmed_len = trimmed_line_byte_len(slice);
        let text = if let Some(s) = slice.as_str() {
            Cow::Borrowed(&s[..trimmed_len])
        } else {
            let mut owned = String::with_capacity(trimmed_len);
            for chunk in slice.chunks() {
                let rem = trimmed_len.saturating_sub(owned.len());
                if rem == 0 {
                    break;
                }
                owned.push_str(&chunk[..chunk.len().min(rem)]);
            }
            Cow::Owned(owned)
        };
        (start..(start + trimmed_len), start + full_len, text)
    }
}

/// Parses `[start_line, end_limit)` into blocks.
///
/// `hit_limit` reports that a multi-line construct (fence / math / html / table) ran into
/// `end_limit` and may continue past it — callers doing incremental re-parsing must then
/// fall back to a full parse. Block ids start at 0 and are renumbered by the caller.
pub fn parse_blocks_range(
    buffer: &TextBuffer,
    start_line: usize,
    end_limit: usize,
) -> (Vec<MarkdownBlock>, bool) {
    let total_lines = buffer.len_lines();
    let limit = end_limit.clamp(start_line, total_lines);
    let mut hit_limit = false;
    let mut blocks = Vec::with_capacity(limit.saturating_sub(start_line).min(1024));
    let mut line_idx = start_line;
    let mut next_id = 0usize;
    let mut cursor = RopeLineCursor::new(buffer, start_line);

    // Optional YAML frontmatter at very top of file (`---` on line 0)
    if start_line == 0 && total_lines >= 2 {
        let (first_range, first_full_end, first_text) = cursor.read_line(0);
        if first_text.trim() == "---" {
            let mut end_line = None;
            let mut close_range = 0..0;
            for i in 1..limit {
                let (r, _, t) = cursor.read_line(i);
                let trimmed = t.trim();
                if trimmed == "---" || trimmed == "..." {
                    end_line = Some(i);
                    close_range = r;
                    break;
                }
            }
            if let Some(close_idx) = end_line {
                if close_idx + 1 > limit {
                    return (blocks, true);
                }
                let start_byte = first_range.start;
                let end_byte = close_range.end;
                let content_start = first_full_end;
                let content_end = close_range.start;
                blocks.push(MarkdownBlock {
                    id: next_id,
                    line_range: 0..(close_idx + 1),
                    range: start_byte..end_byte,
                    kind: BlockKind::Frontmatter {
                        content_range: content_start..content_end.max(content_start),
                    },
                });
                next_id += 1;
                line_idx = close_idx + 1;
            } else if limit < total_lines {
                // 顶部 frontmatter 的结束行可能在增量区间之外，交给全量解析
                return (blocks, true);
            }
        }
    }

    while line_idx < limit {
        let (line_range, line_full_end, line_text_cow) = cursor.read_line(line_idx);
        let line_text = line_text_cow.as_ref();
        let trimmed = line_text.trim();

        if trimmed.is_empty() {
            blocks.push(MarkdownBlock {
                id: next_id,
                line_range: line_idx..(line_idx + 1),
                range: line_range,
                kind: BlockKind::BlankLine,
            });
            next_id += 1;
            line_idx += 1;
            continue;
        }

        let first_byte = trimmed.as_bytes()[0];

        // Fenced Code Block (``` or ~~~)
        if matches!(first_byte, b'`' | b'~')
            && let Some((fence_char, fence_len, info_offset, lang)) = parse_fence_open(line_text)
        {
            let start_line = line_idx;
            let fence_start_range = line_range.clone();
            let info_range = (line_range.start + info_offset)..line_range.end;
            let code_start = line_full_end;

            let mut close_line = None;
            let mut close_range = 0..0;
            let mut scan = line_idx + 1;
            while scan < limit {
                let (r, _, candidate) = cursor.read_line(scan);
                if is_fence_close(candidate.as_ref(), fence_char, fence_len) {
                    close_line = Some(scan);
                    close_range = r;
                    break;
                }
                scan += 1;
            }
            if close_line.is_none() && limit < total_lines {
                hit_limit = true;
            }

            if let Some(end_line) = close_line {
                let code_end = close_range.start;
                blocks.push(MarkdownBlock {
                    id: next_id,
                    line_range: start_line..(end_line + 1),
                    range: line_range.start..close_range.end,
                    kind: BlockKind::CodeBlock {
                        lang,
                        fence_char,
                        fence_start_range,
                        info_range,
                        code_range: code_start..code_end.max(code_start),
                        fence_end_range: Some(close_range),
                        closed: true,
                    },
                });
                next_id += 1;
                line_idx = end_line + 1;
            } else {
                let doc_end = buffer.line_to_byte(limit);
                blocks.push(MarkdownBlock {
                    id: next_id,
                    line_range: start_line..limit,
                    range: line_range.start..doc_end,
                    kind: BlockKind::CodeBlock {
                        lang,
                        fence_char,
                        fence_start_range,
                        info_range,
                        code_range: code_start..doc_end.max(code_start),
                        fence_end_range: None,
                        closed: false,
                    },
                });
                next_id += 1;
                line_idx = limit;
            }
            continue;
        }

        // Display Math Block ($$ ... $$)
        if first_byte == b'$' && trimmed.starts_with("$$") {
            let start_line = line_idx;
            let open_range = line_range.clone();
            // Single-line `$$ expr $$`
            if trimmed.len() > 4 && trimmed.ends_with("$$") {
                let first_rel = line_text.find("$$").unwrap_or(0);
                let last_rel = line_text.rfind("$$").unwrap_or(first_rel + 2);
                let c_start = line_range.start + first_rel + 2;
                let c_end = (line_range.start + last_rel).max(c_start);
                blocks.push(MarkdownBlock {
                    id: next_id,
                    line_range: start_line..(start_line + 1),
                    range: line_range.clone(),
                    kind: BlockKind::MathBlock {
                        open_range: line_range.start..c_start,
                        content_range: c_start..c_end,
                        close_range: Some(c_end..line_range.end),
                        closed: true,
                    },
                });
                next_id += 1;
                line_idx += 1;
                continue;
            }

            let content_start = line_full_end;
            let mut close_line = None;
            let mut close_range = 0..0;
            let mut scan = line_idx + 1;
            while scan < limit {
                let (r, _, candidate) = cursor.read_line(scan);
                if candidate.trim() == "$$" {
                    close_line = Some(scan);
                    close_range = r;
                    break;
                }
                scan += 1;
            }
            if close_line.is_none() && limit < total_lines {
                hit_limit = true;
            }
            if let Some(end_line) = close_line {
                let content_end = close_range.start;
                blocks.push(MarkdownBlock {
                    id: next_id,
                    line_range: start_line..(end_line + 1),
                    range: line_range.start..close_range.end,
                    kind: BlockKind::MathBlock {
                        open_range,
                        content_range: content_start..content_end.max(content_start),
                        close_range: Some(close_range),
                        closed: true,
                    },
                });
                next_id += 1;
                line_idx = end_line + 1;
            } else {
                let doc_end = buffer.line_to_byte(limit);
                blocks.push(MarkdownBlock {
                    id: next_id,
                    line_range: start_line..limit,
                    range: line_range.start..doc_end,
                    kind: BlockKind::MathBlock {
                        open_range,
                        content_range: content_start..doc_end.max(content_start),
                        close_range: None,
                        closed: false,
                    },
                });
                next_id += 1;
                line_idx = limit;
            }
            continue;
        }

        // HTML Block (`<div>`, `<table>`, `<details>`, `<p>`, `<h1>`, `<img>`, `<!-- ... -->`, etc.)
        if first_byte == b'<'
            && let Some(end_line) = detect_html_block_end_from_line(buffer, line_idx, line_text)
        {
            if end_line > limit {
                // HTML 块超越了增量区间，交给调用方回退到全量解析
                return (blocks, true);
            }
            let end_byte = buffer.line_byte_range(end_line - 1).end;
            let raw = buffer.slice_string(line_range.start..end_byte);
            blocks.push(MarkdownBlock {
                id: next_id,
                line_range: line_idx..end_line,
                range: line_range.start..end_byte,
                kind: BlockKind::HtmlBlock { raw },
            });
            next_id += 1;
            line_idx = end_line;
            continue;
        }

        // GFM Table (header line + separator line + optional body rows)
        // 先确认当前行含 `|` 且下一行同时含 `|` 与 `-`，非表格行零多余读行与零 Vec/String 分配。
        if line_idx + 1 < limit && trimmed.contains('|') {
            let (next_range, _, next_text_cow) = cursor.read_line(line_idx + 1);
            let next_str = next_text_cow.as_ref();
            if next_str.contains('|') && next_str.contains('-') {
                let mut table_lines: Vec<Cow<'_, str>> = Vec::with_capacity(6);
                table_lines.push(line_text_cow.clone());
                table_lines.push(next_text_cow);
                let mut last_end_byte = next_range.end;
                let mut scan = line_idx + 2;
                while scan < limit {
                    let (row_range, _, row_cow) = cursor.read_line(scan);
                    let row_str = row_cow.as_ref();
                    if row_str.trim().is_empty() || !row_str.contains('|') {
                        break;
                    }
                    last_end_byte = row_range.end;
                    table_lines.push(row_cow);
                    scan += 1;
                }
                let reached_limit = scan >= limit && limit < total_lines;
                let refs: Vec<&str> = table_lines.iter().map(Cow::as_ref).collect();
                if let Some(model) = TableModel::parse_lines(&refs) {
                    // 表格可能还有更多行落在增量区间之外
                    hit_limit |= reached_limit;
                    let end_line = line_idx + table_lines.len();
                    let alignments = model.alignments.clone();
                    blocks.push(MarkdownBlock {
                        id: next_id,
                        line_range: line_idx..end_line,
                        range: line_range.start..last_end_byte,
                        kind: BlockKind::Table { model, alignments },
                    });
                    next_id += 1;
                    line_idx = end_line;
                    continue;
                }
            }
        }

        // ATX Heading (`# ` .. `###### `)
        if first_byte == b'#'
            && let Some((level, marker_len)) = parse_atx_heading(line_text)
        {
            let marker_range = line_range.start..(line_range.start + marker_len);
            let content_range = (line_range.start + marker_len)..line_range.end;
            let text = line_text[marker_len..]
                .trim_end_matches('#')
                .trim()
                .to_string();
            blocks.push(MarkdownBlock {
                id: next_id,
                line_range: line_idx..(line_idx + 1),
                range: line_range,
                kind: BlockKind::Heading {
                    level,
                    marker_range,
                    content_range,
                    text,
                },
            });
            next_id += 1;
            line_idx += 1;
            continue;
        }

        // Thematic Break (`---`, `***`, `___`)
        if matches!(first_byte, b'-' | b'*' | b'_') && is_thematic_break(trimmed) {
            blocks.push(MarkdownBlock {
                id: next_id,
                line_range: line_idx..(line_idx + 1),
                range: line_range,
                kind: BlockKind::ThematicBreak,
            });
            next_id += 1;
            line_idx += 1;
            continue;
        }

        // Blockquote (`> `)
        if first_byte == b'>'
            && let Some((depth, marker_len)) = parse_blockquote_prefix(line_text)
        {
            let marker_range = line_range.start..(line_range.start + marker_len);
            let content_range = (line_range.start + marker_len)..line_range.end;
            blocks.push(MarkdownBlock {
                id: next_id,
                line_range: line_idx..(line_idx + 1),
                range: line_range,
                kind: BlockKind::Blockquote {
                    depth,
                    marker_range,
                    content_range,
                },
            });
            next_id += 1;
            line_idx += 1;
            continue;
        }

        // List Item (Bullet / Ordered / Task List)
        if matches!(first_byte, b'-' | b'*' | b'+' | b'0'..=b'9')
            && let Some(parsed) = parse_list_prefix(line_text)
        {
            let marker_range =
                (line_range.start + parsed.marker_start)..(line_range.start + parsed.marker_end);
            let checkbox_range = parsed
                .checkbox_rel
                .map(|r| (line_range.start + r.start)..(line_range.start + r.end));
            let content_range = (line_range.start + parsed.content_start)..line_range.end;
            blocks.push(MarkdownBlock {
                id: next_id,
                line_range: line_idx..(line_idx + 1),
                range: line_range,
                kind: BlockKind::ListItem {
                    ordered: parsed.ordered,
                    number: parsed.number,
                    indent: parsed.indent,
                    task: parsed.task,
                    marker_range,
                    checkbox_range,
                    content_range,
                },
            });
            next_id += 1;
            line_idx += 1;
            continue;
        }

        // Standalone Image Block `![alt](url)`
        if first_byte == b'!'
            && let Some(img) = parse_standalone_image(line_text, line_range.start)
        {
            blocks.push(MarkdownBlock {
                id: next_id,
                line_range: line_idx..(line_idx + 1),
                range: line_range,
                kind: BlockKind::ImageBlock {
                    alt: img.alt,
                    url: img.url,
                    alt_range: img.alt_range,
                    url_range: img.url_range,
                },
            });
            next_id += 1;
            line_idx += 1;
            continue;
        }

        // Default: Paragraph line
        blocks.push(MarkdownBlock {
            id: next_id,
            line_range: line_idx..(line_idx + 1),
            range: line_range.clone(),
            kind: BlockKind::Paragraph {
                content_range: line_range,
            },
        });
        next_id += 1;
        line_idx += 1;
    }

    if blocks.is_empty() {
        blocks.push(MarkdownBlock {
            id: 0,
            line_range: 0..1,
            range: 0..0,
            kind: BlockKind::Paragraph {
                content_range: 0..0,
            },
        });
    }

    (blocks, hit_limit)
}

pub fn parse_fence_open(line: &str) -> Option<(char, usize, usize, Option<String>)> {
    let trimmed_start = line.trim_start();
    let leading = line.len() - trimmed_start.len();
    if leading > 3 {
        return None;
    }
    let first = trimmed_start.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed_start.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = &trimmed_start[count * first.len_utf8()..];
    if first == '`' && rest.contains('`') {
        return None;
    }
    let info_trimmed = rest.trim();
    let lang = if info_trimmed.is_empty() {
        None
    } else {
        info_trimmed.split_whitespace().next().map(str::to_string)
    };
    Some((first, count, leading + count * first.len_utf8(), lang))
}

fn is_fence_close(line: &str, fence_char: char, min_len: usize) -> bool {
    let trimmed_start = line.trim_start();
    let leading = line.len() - trimmed_start.len();
    if leading > 3 {
        return false;
    }
    let count = trimmed_start
        .chars()
        .take_while(|&c| c == fence_char)
        .count();
    count >= min_len
        && trimmed_start[count * fence_char.len_utf8()..]
            .trim()
            .is_empty()
}

pub fn parse_atx_heading(line: &str) -> Option<(u8, usize)> {
    let trimmed = line.trim_start();
    let leading = line.len() - trimmed.len();
    if leading > 3 {
        return None;
    }
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &trimmed[hashes..];
    if after.is_empty() {
        return Some((hashes as u8, leading + hashes));
    }
    if after.starts_with(' ') || after.starts_with('\t') {
        return Some((hashes as u8, leading + hashes + 1));
    }
    None
}

fn is_thematic_break(trimmed: &str) -> bool {
    let mut chars = trimmed.chars().filter(|c| !c.is_whitespace());
    let Some(first) = chars.next() else {
        return false;
    };
    if first != '-' && first != '*' && first != '_' {
        return false;
    }
    let mut count = 1usize;
    for ch in chars {
        if ch != first {
            return false;
        }
        count += 1;
    }
    count >= 3
}

pub fn parse_blockquote_prefix(line: &str) -> Option<(u8, usize)> {
    let mut idx = 0usize;
    let bytes = line.as_bytes();
    while idx < bytes.len() && idx < 3 && bytes[idx] == b' ' {
        idx += 1;
    }
    if idx >= bytes.len() || bytes[idx] != b'>' {
        return None;
    }
    let mut depth = 0u8;
    while idx < bytes.len() && bytes[idx] == b'>' {
        depth = depth.saturating_add(1);
        idx += 1;
        if idx < bytes.len() && bytes[idx] == b' ' {
            idx += 1;
        }
    }
    Some((depth, idx))
}

struct ParsedList {
    ordered: bool,
    number: Option<u64>,
    indent: usize,
    task: Option<bool>,
    marker_start: usize,
    marker_end: usize,
    checkbox_rel: Option<Range<usize>>,
    content_start: usize,
}

fn parse_list_prefix(line: &str) -> Option<ParsedList> {
    let mut indent_spaces = 0usize;
    let mut idx = 0usize;
    for (pos, ch) in line.char_indices() {
        match ch {
            ' ' => {
                indent_spaces += 1;
                idx = pos + 1;
            }
            '\t' => {
                indent_spaces += 4;
                idx = pos + 1;
            }
            _ => break,
        }
    }
    let rest = &line[idx..];
    let marker_start = idx;

    let (ordered, number, marker_len) = if let Some(after) = rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .or_else(|| rest.strip_prefix("+ "))
    {
        let _ = after;
        (false, None, 2usize)
    } else {
        let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let after_digits = &rest[digits..];
        if !after_digits.starts_with(". ") && !after_digits.starts_with(") ") {
            return None;
        }
        let num = rest[..digits].parse::<u64>().ok();
        (true, num, digits + 2)
    };

    let marker_end = marker_start + marker_len;
    let after_marker = &line[marker_end..];
    let (task, checkbox_rel, content_start) = if after_marker.starts_with("[ ] ") {
        (
            Some(false),
            Some(marker_end..(marker_end + 3)),
            marker_end + 4,
        )
    } else if after_marker.starts_with("[x] ") || after_marker.starts_with("[X] ") {
        (
            Some(true),
            Some(marker_end..(marker_end + 3)),
            marker_end + 4,
        )
    } else if after_marker == "[ ]" {
        (
            Some(false),
            Some(marker_end..(marker_end + 3)),
            marker_end + 3,
        )
    } else if after_marker == "[x]" || after_marker == "[X]" {
        (
            Some(true),
            Some(marker_end..(marker_end + 3)),
            marker_end + 3,
        )
    } else {
        (None, None, marker_end)
    };

    Some(ParsedList {
        ordered,
        number,
        indent: indent_spaces / 2,
        task,
        marker_start,
        marker_end,
        checkbox_rel,
        content_start,
    })
}

struct StandaloneImage {
    alt: String,
    url: String,
    alt_range: Range<usize>,
    url_range: Range<usize>,
}

/// 统计 `bytes` 中下标 `pos` 之前紧邻的连续反斜杠 `\` 数量。
#[inline]
fn count_preceding_backslashes(bytes: &[u8], pos: usize) -> usize {
    let mut n = 0usize;
    let mut k = pos;
    while k > 0 && bytes[k - 1] == b'\\' {
        n += 1;
        k -= 1;
    }
    n
}

/// 剥离 HTML 标签名之后尾部紧贴 `>` 的自闭合斜杠 `/`（不预先 `trim_end()`）。
///
/// 仅当 `/` 位于末尾且其前为标签名（空前缀）、空白字符或引号（`"` / `'`）时才视为自闭合斜杠剥离，
/// 避免误伤 `<img src=https://example.com/ >` 或 `<img src="a.png" alt=foo/ >` 末尾合法的 `/`。
pub(crate) fn strip_html_self_closing_slash(after_name: &str) -> &str {
    if let Some(before) = after_name.strip_suffix('/') {
        let prev_ok = match before.chars().next_back() {
            None => true,
            Some(c) => c.is_whitespace() || c == '"' || c == '\'',
        };
        if prev_ok {
            return before;
        }
    }
    after_name
}

/// 跳过当前位置起的非换行空白字符（与 `char::is_whitespace` 一致，遇 `\n`/`\r` 停止）。
#[inline]
fn skip_inline_whitespace(text: &str, mut pos: usize) -> usize {
    while pos < text.len() {
        let Some(ch) = text[pos..].chars().next() else {
            break;
        };
        if ch == '\n' || ch == '\r' || !ch.is_whitespace() {
            break;
        }
        pos += ch.len_utf8();
    }
    pos
}

/// 解析 Markdown 链接/图片目标括号 `(...)` 内部原文，返回 `(干净 URL, 可选标题)`。
///
/// 规则：
/// - 先 `trim()`，空输入返回 `None`；
/// - 若以 `'<'` 开头：查找首个未转义的 `'>'` 提取目标 URL（允许内部空格，拒绝控制字符与未转义 `<`），
///   其后仅允许为空白或合法可选标题（`"..."` / `'...'` / `(...)`）后接空白；
/// - 否则：扫描至首个空白字符作为目标 URL（要求圆括号配对平衡、不含控制字符），
///   其后同样仅允许为空白或合法可选标题后接空白。
pub fn parse_markdown_link_dest(raw: &str) -> Option<(String, Option<String>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();

    if bytes[0] == b'<' {
        let mut i = 1usize;
        let mut close_gt = None;
        while i < trimmed.len() {
            let ch = trimmed[i..].chars().next()?;
            if ch.is_control() {
                return None;
            }
            if ch == '<' && count_preceding_backslashes(bytes, i).is_multiple_of(2) {
                return None;
            }
            if ch == '>' && count_preceding_backslashes(bytes, i).is_multiple_of(2) {
                close_gt = Some(i);
                break;
            }
            i += ch.len_utf8();
        }
        let close_gt = close_gt?;
        let raw_url = &trimmed[1..close_gt];
        if raw_url.is_empty() {
            return None;
        }
        // 仅反转义尖括号内对 `<`/`>` 的转义，避免破坏 Windows 路径中的普通反斜杠。
        let url = if raw_url.contains("\\>") || raw_url.contains("\\<") {
            let mut out = String::with_capacity(raw_url.len());
            let mut k = 0usize;
            let rb = raw_url.as_bytes();
            while k < raw_url.len() {
                if rb[k] == b'\\'
                    && matches!(rb.get(k + 1), Some(b'>' | b'<'))
                    && count_preceding_backslashes(rb, k).is_multiple_of(2)
                {
                    out.push(rb[k + 1] as char);
                    k += 2;
                    continue;
                }
                let ch = raw_url[k..].chars().next()?;
                out.push(ch);
                k += ch.len_utf8();
            }
            out
        } else {
            raw_url.to_string()
        };
        let rest = &trimmed[close_gt + 1..];
        let title = parse_optional_link_title(rest)?;
        return Some((url, title));
    }

    // 非尖括号裸目标：扫描至首个空白，同时检查圆括号平衡并拒绝控制字符。
    let mut i = 0usize;
    let mut paren_depth = 0usize;
    while i < trimmed.len() {
        let ch = trimmed[i..].chars().next()?;
        if ch.is_whitespace() {
            break;
        }
        if ch.is_control() {
            return None;
        }
        if ch == '\\'
            && i + 1 < bytes.len()
            && matches!(bytes[i + 1], b'(' | b')' | b'\\')
        {
            i += 2;
            continue;
        }
        if ch == '(' {
            paren_depth += 1;
        } else if ch == ')' {
            if paren_depth == 0 {
                return None;
            }
            paren_depth -= 1;
        }
        i += ch.len_utf8();
    }
    if paren_depth != 0 || i == 0 {
        return None;
    }
    let url = trimmed[..i].to_string();
    let rest = &trimmed[i..];
    let title = parse_optional_link_title(rest)?;
    Some((url, title))
}

/// 解析链接/图片目标后的可选标题（`"..."` / `'...'` / `(...)`），若存在非法尾随文本返回 `None`。
fn parse_optional_link_title(rest: &str) -> Option<Option<String>> {
    if rest.is_empty() {
        return Some(None);
    }
    // 目标与标题之间必须存在至少一个空白字符
    if !rest.chars().next()?.is_whitespace() {
        return None;
    }
    let after_ws = rest.trim_start();
    if after_ws.is_empty() {
        return Some(None);
    }
    let (open_ch, close_ch) = match after_ws.chars().next()? {
        '"' => ('"', '"'),
        '\'' => ('\'', '\''),
        '(' => ('(', ')'),
        _ => return None,
    };

    let mut title = String::new();
    let mut i = open_ch.len_utf8();
    let mut close_end = None;
    while i < after_ws.len() {
        let ch = after_ws[i..].chars().next()?;
        if ch == '\n' || ch == '\r' {
            return None;
        }
        if ch == '\\' && i + 1 < after_ws.len() {
            let next_ch = after_ws[i + 1..].chars().next()?;
            if next_ch == '\n' || next_ch == '\r' {
                return None;
            }
            if next_ch == close_ch || next_ch == open_ch || next_ch == '\\' {
                title.push(next_ch);
            } else {
                title.push('\\');
                title.push(next_ch);
            }
            i += 1 + next_ch.len_utf8();
            continue;
        }
        if open_ch == '(' && ch == '(' {
            return None;
        }
        if ch == close_ch {
            close_end = Some(i + ch.len_utf8());
            break;
        }
        title.push(ch);
        i += ch.len_utf8();
    }

    let close_end = close_end?;
    if !after_ws[close_end..].trim().is_empty() {
        return None;
    }
    Some(Some(title))
}

/// 从 `open_bracket`（指向 `'['`）起按反斜杠转义与嵌套层级扫描匹配的闭合 `']'` 字节下标。
fn scan_matching_bracket(text: &str, open_bracket: usize) -> Option<usize> {
    let mut i = open_bracket + 1;
    let mut depth = 1usize;
    while i < text.len() {
        let ch = text[i..].chars().next()?;
        if ch == '\\' && i + 1 < text.len() {
            let next_len = text[i + 1..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(0);
            i += 1 + next_len;
            continue;
        }
        if ch == '[' {
            depth += 1;
        } else if ch == ']' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += ch.len_utf8();
    }
    None
}

/// 从 `open_paren`（指向 `'('`）起按转义、尖括号 `<...>` 与引号/括号标题扫描对应的平衡闭合 `')'` 字节下标。
fn scan_link_dest_close_paren(text: &str, open_paren: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(open_paren) != Some(&b'(') {
        return None;
    }
    let mut j = skip_inline_whitespace(text, open_paren + 1);
    if j >= bytes.len() || matches!(bytes[j], b'\n' | b'\r') {
        return None;
    }
    if bytes[j] == b')' {
        return Some(j);
    }

    // 1. 扫描目标 URL 区间（支持 `<...>` 或圆括号平衡的裸目标）
    if bytes[j] == b'<' {
        j += 1;
        let mut found_gt = false;
        while j < text.len() {
            let ch = text[j..].chars().next()?;
            if ch.is_control() {
                return None;
            }
            if ch == '<' && count_preceding_backslashes(bytes, j).is_multiple_of(2) {
                return None;
            }
            if ch == '>' && count_preceding_backslashes(bytes, j).is_multiple_of(2) {
                j += 1;
                found_gt = true;
                break;
            }
            j += ch.len_utf8();
        }
        if !found_gt {
            return None;
        }
    } else {
        let mut paren_depth = 1usize;
        while j < text.len() {
            let ch = text[j..].chars().next()?;
            if ch == '\n' || ch == '\r' {
                return None;
            }
            if ch == '\\'
                && j + 1 < bytes.len()
                && matches!(bytes[j + 1], b'(' | b')' | b'\\')
            {
                j += 2;
                continue;
            }
            if ch == '(' {
                paren_depth += 1;
            } else if ch == ')' {
                paren_depth -= 1;
                if paren_depth == 0 {
                    return Some(j);
                }
            } else if ch.is_whitespace() {
                if paren_depth != 1 {
                    return None;
                }
                break;
            } else if ch.is_control() {
                return None;
            }
            j += ch.len_utf8();
        }
    }

    // 2. 扫描目标后的空白与可选标题（`"..."` / `'...'` / `(...)`）直至外层闭合 `)`
    j = skip_inline_whitespace(text, j);
    if j >= bytes.len() || matches!(bytes[j], b'\n' | b'\r') {
        return None;
    }
    if bytes[j] == b')' {
        return Some(j);
    }

    let (open_ch, close_ch) = match text[j..].chars().next()? {
        '"' => ('"', '"'),
        '\'' => ('\'', '\''),
        '(' => ('(', ')'),
        _ => return None,
    };
    j += open_ch.len_utf8();
    let mut closed_title = false;
    while j < text.len() {
        let ch = text[j..].chars().next()?;
        if ch == '\n' || ch == '\r' {
            return None;
        }
        if ch == '\\' && j + 1 < text.len() {
            let next_len = text[j + 1..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(0);
            j += 1 + next_len;
            continue;
        }
        if open_ch == '(' && ch == '(' {
            return None;
        }
        if ch == close_ch {
            j += ch.len_utf8();
            closed_title = true;
            break;
        }
        j += ch.len_utf8();
    }
    if !closed_title {
        return None;
    }
    j = skip_inline_whitespace(text, j);
    if bytes.get(j) == Some(&b')') {
        Some(j)
    } else {
        None
    }
}

fn parse_standalone_image(line: &str, base_offset: usize) -> Option<StandaloneImage> {
    let trimmed = line.trim();
    if !trimmed.starts_with("![") {
        return None;
    }
    let trim_lead = line.len() - line.trim_start().len();
    let close_bracket = scan_matching_bracket(trimmed, 1)?;
    if trimmed.as_bytes().get(close_bracket + 1) != Some(&b'(') {
        return None;
    }
    let close_paren = scan_link_dest_close_paren(trimmed, close_bracket + 1)?;
    // 关键约束：闭合 `)` 后若仍存在任意非空白字符（如同行多图或图后正文），返回 None 回归段落块。
    if close_paren + 1 != trimmed.len() {
        return None;
    }
    let raw_dest = &trimmed[close_bracket + 2..close_paren];
    let (url, _title) = parse_markdown_link_dest(raw_dest)?;
    let alt = trimmed[2..close_bracket].to_string();
    let alt_start = base_offset + trim_lead + 2;
    let alt_end = base_offset + trim_lead + close_bracket;
    let url_start = alt_end + 2;
    let url_end = base_offset + trim_lead + close_paren;
    Some(StandaloneImage {
        alt,
        url,
        alt_range: alt_start..alt_end,
        url_range: url_start..url_end,
    })
}

/// Parses inline Markdown/Typora spans (`**bold**`, `*italic*`, `~~strike~~`, `` `code` ``,
/// `==highlight==`, `$math$`, `[text](url)`, `![alt](url)`) inside a single line or slice.
pub fn parse_inline_spans(text: &str, base_offset: usize) -> Vec<InlineSpan> {
    parse_inline_spans_nested(text, base_offset, 0)
}

/// 单行行内 Markdown/HTML 语法解析字节上限（8KB）。
/// 超长单行（如压缩 JSON / Base64）跳过行内嵌套扫描，防止病理性输入引发回溯卡顿。
pub const INLINE_PARSE_MAX_BYTES: usize = 8 * 1024;

/// 快速预检整段文本是否包含任何行内 Markdown/HTML 语法起始字节。
#[inline]
fn has_inline_syntax_byte(bytes: &[u8]) -> bool {
    bytes.iter().any(|&b| {
        matches!(
            b,
            b'\\' | b'`' | b'!' | b'[' | b'<' | b'$' | b'*' | b'_' | b'~' | b'=' | b'^'
        )
    })
}

/// 根据 UTF-8 首字节直接推导字节长度，避免热循环逐字符解码 `char`。
#[inline]
fn utf8_char_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first < 0xE0 {
        2
    } else if first < 0xF0 {
        3
    } else {
        4
    }
}

/// 容器样式（粗体/斜体/删除线…）内部仍可能有链接、行内代码等：递归解析内部内容，
/// 投影时按区间嵌套叠加样式。否则 `**[链接](url)**` 会把 Markdown 原文当字面量渲染。
fn parse_inline_spans_nested(text: &str, base_offset: usize, depth: usize) -> Vec<InlineSpan> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > INLINE_PARSE_MAX_BYTES || !has_inline_syntax_byte(bytes) {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        // 非语法起始字节快速步进（无需解码完整 UTF-8 字符）
        if !matches!(
            b,
            b'\\' | b'`' | b'!' | b'[' | b'<' | b'$' | b'*' | b'_' | b'~' | b'=' | b'^'
        ) {
            i += utf8_char_len(b);
            continue;
        }

        // Escaped character: skip `\` and following character
        if b == b'\\' && i + 1 < bytes.len() {
            i += 1 + utf8_char_len(bytes[i + 1]);
            continue;
        }

        // Inline code: `` `...` ``
        if b == b'`' {
            let tick_count = bytes[i..].iter().take_while(|&&c| c == b'`').count();
            let content_start = i + tick_count;
            if let Some(close_rel) = find_closing_ticks(&text[content_start..], tick_count) {
                let content_end = content_start + close_rel;
                let full_end = content_end + tick_count;
                spans.push(InlineSpan {
                    kind: InlineSpanKind::InlineCode,
                    full_range: (base_offset + i)..(base_offset + full_end),
                    open_marker: (base_offset + i)..(base_offset + content_start),
                    content_range: (base_offset + content_start)..(base_offset + content_end),
                    close_marker: (base_offset + content_end)..(base_offset + full_end),
                    url: None,
                });
                i = full_end;
                continue;
            }
            i += tick_count;
            continue;
        }

        // Image `![alt](url)`
        if b == b'!' && bytes.get(i + 1) == Some(&b'[') {
            if let Some((span, next_i)) = try_parse_link_or_image(text, i, base_offset, true) {
                spans.push(span);
                i = next_i;
                continue;
            }
        }

        // Link `[text](url)`：标准保留外层标记并递归解析内部图片与样式（遵守 CommonMark 禁止 link-in-link）
        if b == b'[' {
            if let Some((span, next_i)) = try_parse_link_or_image(text, i, base_offset, false) {
                let content_start = span.content_range.start - base_offset;
                let content_end = span.content_range.end - base_offset;
                spans.push(span);
                if depth < 3 && content_start < content_end {
                    let nested = parse_inline_spans_nested(
                        &text[content_start..content_end],
                        base_offset + content_start,
                        depth + 1,
                    );
                    spans.extend(
                        nested
                            .into_iter()
                            .filter(|s| s.kind != InlineSpanKind::Link),
                    );
                }
                i = next_i;
                continue;
            }
        }

        // 行内 HTML（`<b>`、`<i>`、`<u>`、`<s>`、`<del>`、`<code>`、`<kbd>`、`<mark>`、`<a>`、`<br>`、`<img ...>`、`<sub>`/`<sup>`、`<!-- -->`）
        if b == b'<' {
            if let Some((html_spans, next_i)) = try_parse_inline_html(text, i, base_offset, depth) {
                spans.extend(html_spans);
                i = next_i;
                continue;
            }
        }

        // Inline Math `$...$` (single `$`, non-empty, no space adjacent to delimiters)
        if b == b'$' && bytes.get(i + 1) != Some(&b'$') {
            let content_start = i + 1;
            if content_start < bytes.len()
                && bytes[content_start] != b' '
                && bytes[content_start] != b'$'
            {
                if let Some(close_rel) = find_closing_inline_math(&text[content_start..]) {
                    let content_end = content_start + close_rel;
                    let full_end = content_end + 1;
                    spans.push(InlineSpan {
                        kind: InlineSpanKind::InlineMath,
                        full_range: (base_offset + i)..(base_offset + full_end),
                        open_marker: (base_offset + i)..(base_offset + content_start),
                        content_range: (base_offset + content_start)..(base_offset + content_end),
                        close_marker: (base_offset + content_end)..(base_offset + full_end),
                        url: None,
                    });
                    i = full_end;
                    continue;
                }
            }
        }

        // BoldItalic `***...***` or `___...___`
        if (b == b'*' && bytes[i..].starts_with(b"***"))
            || (b == b'_' && bytes[i..].starts_with(b"___"))
        {
            let delim = &text[i..i + 3];
            if let Some(span_end) = find_closing_delim(text, i + 3, delim, b == b'_') {
                let content_start = i + 3;
                let content_end = span_end - 3;
                spans.push(InlineSpan {
                    kind: InlineSpanKind::BoldItalic,
                    full_range: (base_offset + i)..(base_offset + span_end),
                    open_marker: (base_offset + i)..(base_offset + content_start),
                    content_range: (base_offset + content_start)..(base_offset + content_end),
                    close_marker: (base_offset + content_end)..(base_offset + span_end),
                    url: None,
                });
                push_nested_spans(
                    &mut spans,
                    text,
                    base_offset,
                    content_start,
                    content_end,
                    depth,
                );
                i = span_end;
                continue;
            }
        }

        // Bold `**...**` or `__...__`
        if (b == b'*' && bytes[i..].starts_with(b"**"))
            || (b == b'_' && bytes[i..].starts_with(b"__"))
        {
            let delim = &text[i..i + 2];
            if let Some(span_end) = find_closing_delim(text, i + 2, delim, b == b'_') {
                let content_start = i + 2;
                let content_end = span_end - 2;
                spans.push(InlineSpan {
                    kind: InlineSpanKind::Bold,
                    full_range: (base_offset + i)..(base_offset + span_end),
                    open_marker: (base_offset + i)..(base_offset + content_start),
                    content_range: (base_offset + content_start)..(base_offset + content_end),
                    close_marker: (base_offset + content_end)..(base_offset + span_end),
                    url: None,
                });
                push_nested_spans(
                    &mut spans,
                    text,
                    base_offset,
                    content_start,
                    content_end,
                    depth,
                );
                i = span_end;
                continue;
            }
        }

        // Strikethrough `~~...~~`
        if b == b'~' && bytes[i..].starts_with(b"~~") {
            if let Some(span_end) = find_closing_delim(text, i + 2, "~~", false) {
                let content_start = i + 2;
                let content_end = span_end - 2;
                spans.push(InlineSpan {
                    kind: InlineSpanKind::Strikethrough,
                    full_range: (base_offset + i)..(base_offset + span_end),
                    open_marker: (base_offset + i)..(base_offset + content_start),
                    content_range: (base_offset + content_start)..(base_offset + content_end),
                    close_marker: (base_offset + content_end)..(base_offset + span_end),
                    url: None,
                });
                push_nested_spans(
                    &mut spans,
                    text,
                    base_offset,
                    content_start,
                    content_end,
                    depth,
                );
                i = span_end;
                continue;
            }
        }

        // Highlight `==...==`
        if b == b'=' && bytes[i..].starts_with(b"==") {
            if let Some(span_end) = find_closing_delim(text, i + 2, "==", false) {
                let content_start = i + 2;
                let content_end = span_end - 2;
                spans.push(InlineSpan {
                    kind: InlineSpanKind::Highlight,
                    full_range: (base_offset + i)..(base_offset + span_end),
                    open_marker: (base_offset + i)..(base_offset + content_start),
                    content_range: (base_offset + content_start)..(base_offset + content_end),
                    close_marker: (base_offset + content_end)..(base_offset + span_end),
                    url: None,
                });
                push_nested_spans(
                    &mut spans,
                    text,
                    base_offset,
                    content_start,
                    content_end,
                    depth,
                );
                i = span_end;
                continue;
            }
        }

        // 下标 `~...~`（严格置于 `~~删除线~~` 之后；前后均不可紧邻 `~`，内容非空且不含空白）
        if b == b'~'
            && bytes.get(i + 1) != Some(&b'~')
            && (i == 0 || bytes[i - 1] != b'~')
        {
            let content_start = i + 1;
            if let Some(content_end) = find_closing_subscript(text, content_start) {
                let span_end = content_end + 1;
                spans.push(InlineSpan {
                    kind: InlineSpanKind::Subscript,
                    full_range: (base_offset + i)..(base_offset + span_end),
                    open_marker: (base_offset + i)..(base_offset + content_start),
                    content_range: (base_offset + content_start)..(base_offset + content_end),
                    close_marker: (base_offset + content_end)..(base_offset + span_end),
                    url: None,
                });
                push_nested_spans(
                    &mut spans,
                    text,
                    base_offset,
                    content_start,
                    content_end,
                    depth,
                );
                i = span_end;
                continue;
            }
        }

        // 上标 `^...^`（彻底免疫 `[^1]` 脚注与 `^^`，内容非空且不含空白、`[`、`]`、`^`）
        if b == b'^'
            && bytes.get(i + 1) != Some(&b'^')
            && (i == 0 || (bytes[i - 1] != b'[' && bytes[i - 1] != b'^'))
        {
            let content_start = i + 1;
            if let Some(content_end) = find_closing_superscript(text, content_start) {
                let span_end = content_end + 1;
                spans.push(InlineSpan {
                    kind: InlineSpanKind::Superscript,
                    full_range: (base_offset + i)..(base_offset + span_end),
                    open_marker: (base_offset + i)..(base_offset + content_start),
                    content_range: (base_offset + content_start)..(base_offset + content_end),
                    close_marker: (base_offset + content_end)..(base_offset + span_end),
                    url: None,
                });
                push_nested_spans(
                    &mut spans,
                    text,
                    base_offset,
                    content_start,
                    content_end,
                    depth,
                );
                i = span_end;
                continue;
            }
        }

        // Italic `*...*` or `_..._`
        if b == b'*' || b == b'_' {
            let underscore_ok = if b == b'_' {
                let prev_char = text[..i].chars().next_back();
                prev_char.is_none_or(|c| !c.is_alphanumeric())
            } else {
                true
            };
            if underscore_ok {
                let delim = if b == b'*' { "*" } else { "_" };
                if let Some(span_end) = find_closing_delim(text, i + 1, delim, b == b'_') {
                    let content_start = i + 1;
                    let content_end = span_end - 1;
                    spans.push(InlineSpan {
                        kind: InlineSpanKind::Italic,
                        full_range: (base_offset + i)..(base_offset + span_end),
                        open_marker: (base_offset + i)..(base_offset + content_start),
                        content_range: (base_offset + content_start)..(base_offset + content_end),
                        close_marker: (base_offset + content_end)..(base_offset + span_end),
                        url: None,
                    });
                    push_nested_spans(
                        &mut spans,
                        text,
                        base_offset,
                        content_start,
                        content_end,
                        depth,
                    );
                    i = span_end;
                    continue;
                }
            }
        }

        i += 1;
    }

    spans
}

/// 递归解析容器样式的内容区间（`depth` 限制最大嵌套层数，避免病态输入反复扫描）。
fn push_nested_spans(
    spans: &mut Vec<InlineSpan>,
    text: &str,
    base_offset: usize,
    content_start: usize,
    content_end: usize,
    depth: usize,
) {
    if depth >= 3 || content_start >= content_end {
        return;
    }
    spans.extend(parse_inline_spans_nested(
        &text[content_start..content_end],
        base_offset + content_start,
        depth + 1,
    ));
}

fn find_closing_ticks(haystack: &str, tick_count: usize) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let count = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if count == tick_count && i > 0 {
                return Some(i);
            }
            i += count;
        } else {
            i += haystack[i..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(1);
        }
    }
    None
}

fn find_closing_inline_math(haystack: &str) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = haystack[i..].chars().next()?;
        if ch == '\\' && i + 1 < bytes.len() {
            let next_len = haystack[i + 1..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(0);
            i += 1 + next_len;
            continue;
        }
        if ch == '$' {
            if bytes[i..].starts_with(b"$$") {
                return None;
            }
            if i > 0 {
                let prev_space = haystack[..i].ends_with(' ');
                let next_digit = haystack[i + 1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit());
                if !prev_space && !next_digit {
                    return Some(i);
                }
            }
        }
        i += ch.len_utf8();
    }
    None
}

fn find_closing_delim(
    text: &str,
    content_start: usize,
    delim: &str,
    underscore_boundary: bool,
) -> Option<usize> {
    if content_start >= text.len() {
        return None;
    }
    if text[content_start..].starts_with(' ') || text[content_start..].starts_with('\t') {
        return None;
    }

    let mut i = content_start;
    while i + delim.len() <= text.len() {
        if !text.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let ch = text[i..].chars().next()?;
        if ch == '\\' && i + 1 < text.len() {
            let next_len = text[i + 1..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(0);
            i += 1 + next_len;
            continue;
        }
        if text[i..].starts_with(delim) && i > content_start {
            // Do not close right after whitespace
            if text[..i].ends_with(' ') || text[..i].ends_with('\t') {
                i += delim.len();
                continue;
            }
            // Do not match `**` when closing `*` unless exact match
            if delim == "*" && text[i..].starts_with("**") {
                i += 1;
                continue;
            }
            if underscore_boundary {
                let after = text[i + delim.len()..].chars().next();
                if after.is_some_and(|c| c.is_alphanumeric()) {
                    i += delim.len();
                    continue;
                }
            }
            return Some(i + delim.len());
        }
        i += ch.len_utf8();
    }
    None
}

/// 扫描行内下标 `~...~` 的闭合 `~` 位置：要求非空、不含空白，且不可命中 `~~` 的组成部分。
fn find_closing_subscript(text: &str, content_start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut j = content_start;
    while j < text.len() {
        let ch = text[j..].chars().next()?;
        if ch == '\\' && j + 1 < text.len() {
            let next_ch = text[j + 1..].chars().next()?;
            if next_ch.is_whitespace() {
                return None;
            }
            j += 1 + next_ch.len_utf8();
            continue;
        }
        if ch.is_whitespace() {
            return None;
        }
        if ch == '~' {
            if bytes.get(j + 1) == Some(&b'~') {
                return None;
            }
            return if j > content_start { Some(j) } else { None };
        }
        j += ch.len_utf8();
    }
    None
}

/// 扫描行内上标 `^...^` 的闭合 `^` 位置：要求非空、不含空白/`[`/`]`/`^`，且不可命中 `^^`。
fn find_closing_superscript(text: &str, content_start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut j = content_start;
    while j < text.len() {
        let ch = text[j..].chars().next()?;
        if ch == '\\' && j + 1 < text.len() {
            let next_ch = text[j + 1..].chars().next()?;
            if next_ch.is_whitespace() {
                return None;
            }
            j += 1 + next_ch.len_utf8();
            continue;
        }
        if ch.is_whitespace() || ch == '[' || ch == ']' {
            return None;
        }
        if ch == '^' {
            if bytes.get(j + 1) == Some(&b'^') {
                return None;
            }
            return if j > content_start { Some(j) } else { None };
        }
        j += ch.len_utf8();
    }
    None
}

fn try_parse_link_or_image(
    text: &str,
    start: usize,
    base_offset: usize,
    is_image: bool,
) -> Option<(InlineSpan, usize)> {
    let prefix_len = if is_image { 2 } else { 1 };
    let open_bracket = start + prefix_len - 1;
    let content_start = start + prefix_len;
    let close_bracket = scan_matching_bracket(text, open_bracket)?;
    if !text[close_bracket + 1..].starts_with('(') {
        return None;
    }
    let open_paren = close_bracket + 1;
    let close_paren = scan_link_dest_close_paren(text, open_paren)?;
    let full_end = close_paren + 1;
    let url_start = open_paren + 1;
    let (url, _title) = parse_markdown_link_dest(&text[url_start..close_paren])?;

    let span = InlineSpan {
        kind: if is_image {
            InlineSpanKind::Image
        } else {
            InlineSpanKind::Link
        },
        full_range: (base_offset + start)..(base_offset + full_end),
        open_marker: (base_offset + start)..(base_offset + content_start),
        content_range: (base_offset + content_start)..(base_offset + close_bracket),
        close_marker: (base_offset + close_bracket)..(base_offset + full_end),
        url: Some(url),
    };
    Some((span, full_end))
}

fn try_parse_inline_html(
    text: &str,
    start: usize,
    base_offset: usize,
    depth: usize,
) -> Option<(Vec<InlineSpan>, usize)> {
    let slice = &text[start..];
    if let Some(after_open) = slice.strip_prefix("<!--") {
        if let Some(rel) = after_open.find("-->") {
            let end = start + 4 + rel + 3;
            let span = InlineSpan {
                kind: InlineSpanKind::HtmlHidden,
                full_range: (base_offset + start)..(base_offset + end),
                open_marker: (base_offset + start)..(base_offset + end),
                content_range: (base_offset + end)..(base_offset + end),
                close_marker: (base_offset + end)..(base_offset + end),
                url: None,
            };
            return Some((vec![span], end));
        }
        return None;
    }

    let (tag, is_closing) = peek_html_tag_name(slice)?;
    if is_closing {
        return None;
    }
    let gt_rel = find_tag_close(slice)?;
    let open_end = start + gt_rel + 1;
    let tag_inner = &text[start + 1..start + gt_rel];
    let self_closing = tag_inner.trim_end().ends_with('/');

    // 行内硬换行标签：大小写不敏感匹配 `<br>` / `<br/>` / `<br />`（允许空白与自闭合斜杠）
    if tag == "br" {
        let after_name = tag_inner[tag.len().min(tag_inner.len())..].trim();
        if after_name.is_empty() || after_name == "/" {
            let span = InlineSpan {
                kind: InlineSpanKind::LineBreak,
                full_range: (base_offset + start)..(base_offset + open_end),
                open_marker: (base_offset + start)..(base_offset + open_end),
                content_range: (base_offset + open_end)..(base_offset + open_end),
                close_marker: (base_offset + open_end)..(base_offset + open_end),
                url: None,
            };
            return Some((vec![span], open_end));
        }
        return None;
    }

    // 行内 HTML 图片标签：无论 `<img ...>` 还是 `<img ... />` 均提取 `src`，无有效 `src` 不误吞为 HtmlHidden
    if tag == "img" {
        let after_name = tag.len().min(tag_inner.len());
        let attr_slice = strip_html_self_closing_slash(&tag_inner[after_name..]);
        let attrs = parse_tag_attrs(attr_slice);
        let src = attrs
            .into_iter()
            .find(|(k, _)| k == "src")
            .map(|(_, v)| v.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let span = InlineSpan {
            kind: InlineSpanKind::Image,
            full_range: (base_offset + start)..(base_offset + open_end),
            open_marker: (base_offset + start)..(base_offset + open_end),
            content_range: (base_offset + open_end)..(base_offset + open_end),
            close_marker: (base_offset + open_end)..(base_offset + open_end),
            url: Some(src),
        };
        return Some((vec![span], open_end));
    }

    // 其余自闭合或空元素（`<hr/>`, `<wbr>` 等）仍按隐藏标签处理
    if self_closing || matches!(tag.as_str(), "hr" | "wbr") {
        let span = InlineSpan {
            kind: InlineSpanKind::HtmlHidden,
            full_range: (base_offset + start)..(base_offset + open_end),
            open_marker: (base_offset + start)..(base_offset + open_end),
            content_range: (base_offset + open_end)..(base_offset + open_end),
            close_marker: (base_offset + open_end)..(base_offset + open_end),
            url: None,
        };
        return Some((vec![span], open_end));
    }

    let span_kind = match tag.as_str() {
        "b" | "strong" => Some(InlineSpanKind::Bold),
        "i" | "em" => Some(InlineSpanKind::Italic),
        "u" | "ins" => Some(InlineSpanKind::Underline),
        "s" | "del" | "strike" => Some(InlineSpanKind::Strikethrough),
        "mark" => Some(InlineSpanKind::Highlight),
        "code" | "kbd" | "samp" => Some(InlineSpanKind::InlineCode),
        "a" => Some(InlineSpanKind::Link),
        "sub" => Some(InlineSpanKind::Subscript),
        "sup" => Some(InlineSpanKind::Superscript),
        "span" | "font" => Some(InlineSpanKind::HtmlHidden),
        _ => None,
    }?;

    let (close_rel_start, close_rel_end) = find_closing_tag_ci(&text[open_end..], &tag)?;
    let close_start = open_end + close_rel_start;
    let close_end = open_end + close_rel_end;

    let url = if span_kind == InlineSpanKind::Link {
        let after_name = tag.len().min(tag_inner.len());
        let attrs = parse_tag_attrs(&tag_inner[after_name..]);
        attrs.into_iter().find(|(k, _)| k == "href").map(|(_, v)| v)
    } else {
        None
    };

    let mut out = vec![InlineSpan {
        kind: span_kind,
        full_range: (base_offset + start)..(base_offset + close_end),
        open_marker: (base_offset + start)..(base_offset + open_end),
        content_range: (base_offset + open_end)..(base_offset + close_start),
        close_marker: (base_offset + close_start)..(base_offset + close_end),
        url,
    }];
    if span_kind != InlineSpanKind::InlineCode {
        let mut nested = Vec::new();
        push_nested_spans(&mut nested, text, base_offset, open_end, close_start, depth);
        if span_kind == InlineSpanKind::Link {
            nested.retain(|s| s.kind != InlineSpanKind::Link);
        }
        out.extend(nested);
    }
    Some((out, close_end))
}
