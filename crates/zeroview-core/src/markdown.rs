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
    SubSup,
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

fn parse_standalone_image(line: &str, base_offset: usize) -> Option<StandaloneImage> {
    let trimmed = line.trim();
    if !trimmed.starts_with("![") || !trimmed.ends_with(')') {
        return None;
    }
    let trim_lead = line.len() - line.trim_start().len();
    let close_bracket = trimmed.find("](")?;
    // Ensure there are no trailing links or extra text on the same line
    let url_part = &trimmed[close_bracket + 2..trimmed.len() - 1];
    if url_part.contains('\n') {
        return None;
    }
    let alt = trimmed[2..close_bracket].to_string();
    let url = url_part
        .trim()
        .trim_matches(|c| c == '<' || c == '>')
        .to_string();
    let alt_start = base_offset + trim_lead + 2;
    let alt_end = base_offset + trim_lead + close_bracket;
    let url_start = alt_end + 2;
    let url_end = base_offset + trim_lead + trimmed.len() - 1;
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
            b'\\' | b'`' | b'!' | b'[' | b'<' | b'$' | b'*' | b'_' | b'~' | b'='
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
            b'\\' | b'`' | b'!' | b'[' | b'<' | b'$' | b'*' | b'_' | b'~' | b'='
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

        // Link `[text](url)`
        if b == b'[' {
            if let Some((span, next_i)) = try_parse_link_or_image(text, i, base_offset, false) {
                spans.push(span);
                i = next_i;
                continue;
            }
        }

        // Inline HTML (`<b>`, `<i>`, `<u>`, `<s>`, `<del>`, `<code>`, `<kbd>`, `<mark>`, `<a>`, `<br>`, `<!-- -->`)
        if b == b'<' {
            if let Some((html_spans, next_i)) = try_parse_inline_html(text, i, base_offset) {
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

fn try_parse_link_or_image(
    text: &str,
    start: usize,
    base_offset: usize,
    is_image: bool,
) -> Option<(InlineSpan, usize)> {
    let prefix_len = if is_image { 2 } else { 1 };
    let content_start = start + prefix_len;
    let mut i = content_start;
    let mut bracket_depth = 1usize;
    let mut close_bracket = None;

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
            bracket_depth += 1;
        } else if ch == ']' {
            bracket_depth -= 1;
            if bracket_depth == 0 {
                close_bracket = Some(i);
                break;
            }
        }
        i += ch.len_utf8();
    }

    let close_bracket = close_bracket?;
    if !text[close_bracket + 1..].starts_with('(') {
        return None;
    }
    let url_start = close_bracket + 2;
    let mut j = url_start;
    let mut paren_depth = 1usize;
    let mut close_paren = None;
    while j < text.len() {
        let ch = text[j..].chars().next()?;
        if ch == '\\' && j + 1 < text.len() {
            let next_len = text[j + 1..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(0);
            j += 1 + next_len;
            continue;
        }
        if ch == '(' {
            paren_depth += 1;
        } else if ch == ')' {
            paren_depth -= 1;
            if paren_depth == 0 {
                close_paren = Some(j);
                break;
            }
        }
        j += ch.len_utf8();
    }

    let close_paren = close_paren?;
    let full_end = close_paren + 1;
    let raw_url = text[url_start..close_paren].trim();
    let url = raw_url
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c| c == '<' || c == '>')
        .to_string();

    // Unwrap linked image badges like `[![Alt](img_url)](link_url)` so WYSIWYG shows `Alt` cleanly.
    let (open_end, disp_start, disp_end, close_start) = if !is_image {
        let raw_label = &text[content_start..close_bracket];
        let trim_lead = raw_label.len() - raw_label.trim_start().len();
        let trimmed = raw_label.trim();
        if trimmed.starts_with("![") {
            if let Some((inner_img, consumed)) = try_parse_link_or_image(trimmed, 0, 0, true) {
                if consumed == trimmed.len() && !inner_img.content_range.is_empty() {
                    let abs_inner_base = base_offset + content_start + trim_lead;
                    (
                        abs_inner_base + inner_img.content_range.start,
                        abs_inner_base + inner_img.content_range.start,
                        abs_inner_base + inner_img.content_range.end,
                        abs_inner_base + inner_img.content_range.end,
                    )
                } else {
                    (
                        base_offset + content_start,
                        base_offset + content_start,
                        base_offset + close_bracket,
                        base_offset + close_bracket,
                    )
                }
            } else {
                (
                    base_offset + content_start,
                    base_offset + content_start,
                    base_offset + close_bracket,
                    base_offset + close_bracket,
                )
            }
        } else {
            (
                base_offset + content_start,
                base_offset + content_start,
                base_offset + close_bracket,
                base_offset + close_bracket,
            )
        }
    } else {
        (
            base_offset + content_start,
            base_offset + content_start,
            base_offset + close_bracket,
            base_offset + close_bracket,
        )
    };

    let span = InlineSpan {
        kind: if is_image {
            InlineSpanKind::Image
        } else {
            InlineSpanKind::Link
        },
        full_range: (base_offset + start)..(base_offset + full_end),
        open_marker: (base_offset + start)..open_end,
        content_range: disp_start..disp_end,
        close_marker: close_start..(base_offset + full_end),
        url: Some(url),
    };
    Some((span, full_end))
}

fn try_parse_inline_html(
    text: &str,
    start: usize,
    base_offset: usize,
) -> Option<(Vec<InlineSpan>, usize)> {
    let slice = &text[start..];
    if slice.starts_with("<!--") {
        if let Some(rel) = slice[4..].find("-->") {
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

    // Self-closing or void inline tags (`<br>`, `<br/>`, `<hr/>`, `<img ...>`)
    if self_closing || matches!(tag.as_str(), "br" | "hr" | "wbr") {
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
        "sub" | "sup" => Some(InlineSpanKind::SubSup),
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
        out.extend(parse_inline_spans(
            &text[open_end..close_start],
            base_offset + open_end,
        ));
    }
    Some((out, close_end))
}
