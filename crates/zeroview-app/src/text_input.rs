use crate::theme_ext::RgbaExt;
use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, Context, CursorStyle, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, Hsla,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, ShapedLine, SharedString, Style, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, WrappedLine, actions, div, fill, point, prelude::*, px, relative, rgba,
    size,
};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;
use zeroview_theme::Theme;

actions!(
    zv_input,
    [
        InputBackspace,
        InputDelete,
        InputLeft,
        InputRight,
        InputWordLeft,
        InputWordRight,
        InputSelectLeft,
        InputSelectRight,
        InputSelectWordLeft,
        InputSelectWordRight,
        InputSelectAll,
        InputHome,
        InputEnd,
        InputSelectHome,
        InputSelectEnd,
        InputDeleteWordBackward,
        InputDeleteToLineStart,
        InputPaste,
        InputCopy,
        InputCut,
        InputSubmit,
        InputShiftSubmit,
        InputInsertNewline,
        InputUp,
        InputDown,
        InputTab,
        InputShiftTab,
    ]
);

pub fn bind_simple_input_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let mod_key = "cmd";
    #[cfg(not(target_os = "macos"))]
    let mod_key = "ctrl";

    let mut bindings = vec![
        KeyBinding::new("backspace", InputBackspace, Some("SimpleInput")),
        KeyBinding::new("delete", InputDelete, Some("SimpleInput")),
        KeyBinding::new("left", InputLeft, Some("SimpleInput")),
        KeyBinding::new("right", InputRight, Some("SimpleInput")),
        KeyBinding::new("shift-left", InputSelectLeft, Some("SimpleInput")),
        KeyBinding::new("shift-right", InputSelectRight, Some("SimpleInput")),
        KeyBinding::new(&format!("{mod_key}-a"), InputSelectAll, Some("SimpleInput")),
        KeyBinding::new(&format!("{mod_key}-v"), InputPaste, Some("SimpleInput")),
        KeyBinding::new(&format!("{mod_key}-c"), InputCopy, Some("SimpleInput")),
        KeyBinding::new(&format!("{mod_key}-x"), InputCut, Some("SimpleInput")),
        KeyBinding::new("home", InputHome, Some("SimpleInput")),
        KeyBinding::new("end", InputEnd, Some("SimpleInput")),
        KeyBinding::new("shift-home", InputSelectHome, Some("SimpleInput")),
        KeyBinding::new("shift-end", InputSelectEnd, Some("SimpleInput")),
        KeyBinding::new("enter", InputSubmit, Some("SimpleInput")),
        // 仅向显式启用 NavInput 上下文的输入框转发列表/面板导航键，避免影响表格单元格 Tab 跳格
        KeyBinding::new("shift-enter", InputShiftSubmit, Some("NavInput")),
        // 仅向显式启用 MultilineInput 上下文的输入框绑定 Shift+Enter 插入换行，不污染单行/导航输入框
        KeyBinding::new("shift-enter", InputInsertNewline, Some("MultilineInput")),
        KeyBinding::new("up", InputUp, Some("NavInput")),
        KeyBinding::new("down", InputDown, Some("NavInput")),
        KeyBinding::new("tab", InputTab, Some("NavInput")),
        KeyBinding::new("shift-tab", InputShiftTab, Some("NavInput")),
    ];

    // macOS 输入框遵循系统原生行首尾与按词导航/删除习惯
    #[cfg(target_os = "macos")]
    bindings.extend([
        KeyBinding::new("cmd-left", InputHome, Some("SimpleInput")),
        KeyBinding::new("cmd-right", InputEnd, Some("SimpleInput")),
        KeyBinding::new("cmd-shift-left", InputSelectHome, Some("SimpleInput")),
        KeyBinding::new("cmd-shift-right", InputSelectEnd, Some("SimpleInput")),
        KeyBinding::new("alt-left", InputWordLeft, Some("SimpleInput")),
        KeyBinding::new("alt-right", InputWordRight, Some("SimpleInput")),
        KeyBinding::new("alt-shift-left", InputSelectWordLeft, Some("SimpleInput")),
        KeyBinding::new("alt-shift-right", InputSelectWordRight, Some("SimpleInput")),
        KeyBinding::new(
            "alt-backspace",
            InputDeleteWordBackward,
            Some("SimpleInput"),
        ),
        KeyBinding::new("cmd-backspace", InputDeleteToLineStart, Some("SimpleInput")),
    ]);

    // Windows / Linux 输入框按词导航与按词删除
    #[cfg(not(target_os = "macos"))]
    bindings.extend([
        KeyBinding::new("ctrl-left", InputWordLeft, Some("SimpleInput")),
        KeyBinding::new("ctrl-right", InputWordRight, Some("SimpleInput")),
        KeyBinding::new("ctrl-shift-left", InputSelectWordLeft, Some("SimpleInput")),
        KeyBinding::new(
            "ctrl-shift-right",
            InputSelectWordRight,
            Some("SimpleInput"),
        ),
        KeyBinding::new(
            "ctrl-backspace",
            InputDeleteWordBackward,
            Some("SimpleInput"),
        ),
    ]);

    cx.bind_keys(bindings);
}

/// 将字节偏移安全钳位至字符串合法的 UTF-8 字符边界。
fn clamp_char_boundary(text: &str, byte_idx: usize) -> usize {
    zeroview_core::clamp_char_boundary(text, byte_idx)
}

/// 将字节区间安全规整为字符串内的合法 UTF-8 字符边界区间，并保证 `start <= end`。
fn clamp_byte_range(text: &str, range: Range<usize>) -> Range<usize> {
    let a = clamp_char_boundary(text, range.start);
    let b = clamp_char_boundary(text, range.end);
    a.min(b)..a.max(b)
}

/// 计算单行输入框双击 `byte_idx` 命中的词区间（复用 UAX#29 分词并合并标识符内的 `_`）。
fn word_range_at_str(text: &str, byte_idx: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let idx = clamp_char_boundary(text, byte_idx);
    let mut tokens: Vec<(usize, usize, bool)> = Vec::new();
    for (off, tok) in text.split_word_bound_indices() {
        let end = off + tok.len();
        let is_ident = tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if is_ident
            && let Some(last) = tokens.last_mut()
            && last.2
            && last.1 == off
        {
            last.1 = end;
            continue;
        }
        tokens.push((off, end, is_ident));
    }
    if tokens.is_empty() {
        return 0..text.len();
    }
    for &(s, e, _) in &tokens {
        if idx >= s && idx < e {
            return s..e;
        }
    }
    let (s, e, _) = tokens[tokens.len() - 1];
    s..e
}

/// 计算从 `byte_idx` 向左跳转一个词后的 UTF-8 字节偏移（跳过纯空白段）。
fn prev_word_offset(text: &str, byte_idx: usize) -> usize {
    let idx = clamp_char_boundary(text, byte_idx);
    if idx == 0 {
        return 0;
    }
    let prefix = &text[..idx];
    let mut last_start = 0;
    for (offset, word) in prefix.split_word_bound_indices() {
        if !word.chars().all(|c| c.is_whitespace()) {
            last_start = offset;
        }
    }
    last_start
}

/// 计算从 `byte_idx` 向右跳转一个词后的 UTF-8 字节偏移（跳过纯空白段）。
fn next_word_offset(text: &str, byte_idx: usize) -> usize {
    let idx = clamp_char_boundary(text, byte_idx);
    if idx >= text.len() {
        return text.len();
    }
    let suffix = &text[idx..];
    for (offset, word) in suffix.split_word_bound_indices() {
        let end = offset + word.len();
        if end > 0 && !word.chars().all(|c| c.is_whitespace()) {
            return idx + end;
        }
    }
    text.len()
}

/// 根据相对 `new_text` 的 UTF-16 选区计算绝对选区字节范围与是否反向。
fn resolve_ime_selection_range(
    range_start: usize,
    new_text: &str,
    new_selected_range_utf16: Option<Range<usize>>,
) -> (Range<usize>, bool) {
    if let Some(r) = new_selected_range_utf16 {
        let rel_start = zeroview_core::utf16_offset_in_str(new_text, r.start);
        let rel_end = zeroview_core::utf16_offset_in_str(new_text, r.end);
        let start = range_start + rel_start;
        let end = range_start + rel_end;
        (start.min(end)..start.max(end), end < start)
    } else {
        let caret = range_start + new_text.len();
        (caret..caret, false)
    }
}

/// 解析文本替换的目标字节区间：显式传入区间优先，其次回退到 `marked_range`，最后使用 `selected_range`。
fn resolve_replacement_range(
    explicit_range: Option<Range<usize>>,
    marked_range: Option<&Range<usize>>,
    selected_range: &Range<usize>,
) -> Range<usize> {
    explicit_range
        .or_else(|| marked_range.cloned())
        .unwrap_or_else(|| selected_range.clone())
}

/// 解析替换区间并拼接新文本，同时重置光标至替换末端并退出反向选区与 IME 组合态。
/// 切片前会对目标区间执行长度与 UTF-8 字符边界钳位，防止组合区间失步时越界 panic。
fn apply_text_replacement(
    content: &str,
    explicit_range: Option<Range<usize>>,
    marked_range: &mut Option<Range<usize>>,
    selected_range: &mut Range<usize>,
    selection_reversed: &mut bool,
    new_text: &str,
) -> String {
    let raw_range =
        resolve_replacement_range(explicit_range, marked_range.as_ref(), selected_range);
    let range = clamp_byte_range(content, raw_range);
    let updated = format!(
        "{}{}{}",
        &content[..range.start],
        new_text,
        &content[range.end..]
    );
    let caret = range.start + new_text.len();
    *selected_range = caret..caret;
    *selection_reversed = false;
    *marked_range = None;
    updated
}

/// 解析 IME 预编辑替换区间并拼接组合文本，同步更新 `marked_range` 与组合内选区。
/// 切片前会对目标区间执行长度与 UTF-8 字符边界钳位，防止越界或落到多字节字符中间触发 panic。
fn apply_marked_text_replacement(
    content: &str,
    explicit_range: Option<Range<usize>>,
    marked_range: &mut Option<Range<usize>>,
    selected_range: &mut Range<usize>,
    selection_reversed: &mut bool,
    new_text: &str,
    new_selected_range_utf16: Option<Range<usize>>,
) -> String {
    let raw_range =
        resolve_replacement_range(explicit_range, marked_range.as_ref(), selected_range);
    let range = clamp_byte_range(content, raw_range);
    let updated = format!(
        "{}{}{}",
        &content[..range.start],
        new_text,
        &content[range.end..]
    );
    if !new_text.is_empty() {
        *marked_range = Some(range.start..range.start + new_text.len());
    } else {
        *marked_range = None;
    }
    // `new_selected_range_utf16` 是相对 `new_text` 的 UTF-16 偏移，需局部换算再加 `range.start`
    let (sel, reversed) =
        resolve_ime_selection_range(range.start, new_text, new_selected_range_utf16);
    *selected_range = sel;
    *selection_reversed = reversed;
    updated
}

#[derive(Clone, Debug)]
pub enum SimpleInputEvent {
    Changed(String),
    Submitted(String),
    ShiftSubmitted(String),
    /// 当 `intercept_tabular_paste == true` 且剪贴板为多格 Excel/TSV 数据时上报宿主处理。
    TabularPaste(String),
    MoveUp,
    MoveDown,
    Tab,
    ShiftTab,
}

impl gpui::EventEmitter<SimpleInputEvent> for SimpleTextInput {}

/// 根据导航键转发与多行换行开关返回对应的 GPUI key_context 字符串。
/// 导航框（`emit_nav_keys == true`）优先保持 `NavInput` 上下文，确保查找框 `Shift+Enter` 行为不受影响。
fn key_context_for_input(emit_nav_keys: bool, allow_newlines: bool) -> &'static str {
    if emit_nav_keys {
        "SimpleInput NavInput"
    } else if allow_newlines {
        "SimpleInput MultilineInput"
    } else {
        "SimpleInput"
    }
}

/// 规范化剪贴板粘贴文本：启用多行换行时将 `\r\n` 与 `\r` 统一为 `\n`，单行模式维持空格替换。
fn normalize_pasted_text(text: &str, allow_newlines: bool) -> String {
    if allow_newlines {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.replace(['\r', '\n'], " ")
    }
}

/// 返回 `byte_idx` 所在逻辑行的起始字节偏移（UTF-8 字符边界安全）。
fn line_start_at(text: &str, byte_idx: usize) -> usize {
    let idx = clamp_char_boundary(text, byte_idx);
    text[..idx].rfind('\n').map_or(0, |pos| pos + 1)
}

/// 返回 `byte_idx` 所在逻辑行的结束字节偏移（不含 `\n`，UTF-8 字符边界安全）。
fn line_end_at(text: &str, byte_idx: usize) -> usize {
    let idx = clamp_char_boundary(text, byte_idx);
    text[idx..].find('\n').map_or(text.len(), |rel| idx + rel)
}

/// 单个逻辑行（由 `shape_text` 按 `\n` 拆分出的一个 `WrappedLine`）的字节长度与总高度。
#[derive(Clone, Copy, Debug, PartialEq)]
struct LogicalLineMetrics {
    byte_len: usize,
    height: f32,
}

/// 全局字节偏移在多逻辑行列表中的定位结果。
#[derive(Clone, Copy, Debug, PartialEq)]
struct LogicalLineLookup {
    line_idx: usize,
    local_byte_idx: usize,
    y_offset: f32,
}

/// 局部 Y 坐标在多逻辑行列表中的命中结果。
#[derive(Clone, Copy, Debug, PartialEq)]
enum LogicalLineHit {
    BeforeStart,
    Inside {
        line_idx: usize,
        line_start_byte: usize,
        local_y: f32,
    },
    AfterEnd {
        total_byte_len: usize,
    },
}

/// 将全局 UTF-8 字节偏移映射到对应的逻辑行序号、行内局部字节偏移与累计 Y 坐标。
fn locate_byte_in_logical_lines(
    lines: &[LogicalLineMetrics],
    byte_idx: usize,
) -> Option<LogicalLineLookup> {
    if lines.is_empty() {
        return None;
    }
    let mut line_start = 0usize;
    let mut y_offset = 0.0f32;
    let mut last_y = 0.0f32;
    for (line_idx, m) in lines.iter().enumerate() {
        let line_end = line_start + m.byte_len;
        if byte_idx <= line_end {
            return Some(LogicalLineLookup {
                line_idx,
                local_byte_idx: byte_idx - line_start,
                y_offset,
            });
        }
        last_y = y_offset;
        y_offset += m.height;
        // 逻辑行之间间隔 1 字节的 '\n'
        line_start = line_end + 1;
    }
    let last_idx = lines.len() - 1;
    Some(LogicalLineLookup {
        line_idx: last_idx,
        local_byte_idx: lines[last_idx].byte_len,
        y_offset: last_y,
    })
}

/// 按局部 Y 坐标查找命中的逻辑行及行内局部 Y 坐标（钳位避免落在行底边触发 GPUI 越界 wrap 索引）。
fn hit_test_logical_line_y(lines: &[LogicalLineMetrics], local_y: f32) -> LogicalLineHit {
    if lines.is_empty() || local_y < 0.0 {
        return LogicalLineHit::BeforeStart;
    }
    let mut line_start = 0usize;
    let mut y_top = 0.0f32;
    for (line_idx, m) in lines.iter().enumerate() {
        let y_bot = y_top + m.height;
        if local_y < y_bot {
            let clamped_local_y = (local_y - y_top).clamp(0.0, (m.height - 0.5).max(0.0));
            return LogicalLineHit::Inside {
                line_idx,
                line_start_byte: line_start,
                local_y: clamped_local_y,
            };
        }
        y_top = y_bot;
        line_start += m.byte_len + 1;
    }
    LogicalLineHit::AfterEnd {
        total_byte_len: line_start.saturating_sub(1),
    }
}

/// 根据选区起止像素坐标计算多行高亮矩形列表（每项为局部 `(left, top, right, bottom)`）。
fn compute_multiline_selection_rects(
    mut p1: (f32, f32),
    mut p2: (f32, f32),
    width: f32,
    line_height: f32,
) -> Vec<(f32, f32, f32, f32)> {
    if line_height <= 0.5 {
        return Vec::new();
    }
    if (p1.1 - p2.1).abs() < 1.0 {
        let left = p1.0.min(p2.0);
        let right = p1.0.max(p2.0);
        return vec![(left, p1.1, right, p1.1 + line_height)];
    }
    if p1.1 > p2.1 {
        std::mem::swap(&mut p1, &mut p2);
    }
    let mut rects = Vec::new();
    // 首行：从选区起点铺至右边界
    rects.push((p1.0, p1.1, width.max(p1.0), p1.1 + line_height));
    // 中间完整视觉行
    let mut y = p1.1 + line_height;
    while y + 1.0 < p2.1 {
        rects.push((0.0, y, width.max(0.0), y + line_height));
        y += line_height;
    }
    // 末行：从行首铺至选区终点（若终点在 x=0 则跳过零宽矩形）
    if p2.0 > 0.0 {
        rects.push((0.0, p2.1, p2.0, p2.1 + line_height));
    }
    rects
}

/// 从 `WrappedLine` 切片提取各逻辑行字节长度与高度元数据。
fn wrapped_line_metrics(wrapped: &[WrappedLine], line_height: Pixels) -> Vec<LogicalLineMetrics> {
    wrapped
        .iter()
        .map(|wl| LogicalLineMetrics {
            byte_len: wl.len(),
            height: f32::from(wl.size(line_height).height),
        })
        .collect()
}

/// 将全文 UTF-8 字节索引转换为多 `WrappedLine` 布局下的局部像素坐标。
fn wrapped_position_for_index(
    wrapped: &[WrappedLine],
    text: &str,
    idx: usize,
    line_height: Pixels,
) -> Option<Point<Pixels>> {
    let clamped = clamp_char_boundary(text, idx);
    let metrics = wrapped_line_metrics(wrapped, line_height);
    let loc = locate_byte_in_logical_lines(&metrics, clamped)?;
    let wl = wrapped.get(loc.line_idx)?;
    let local_pos = wl
        .position_for_index(loc.local_byte_idx, line_height)
        .unwrap_or_default();
    Some(point(local_pos.x, px(loc.y_offset) + local_pos.y))
}

/// 将多 `WrappedLine` 布局下的局部像素坐标命中转换为全文 UTF-8 字节索引。
fn wrapped_index_for_position(
    wrapped: &[WrappedLine],
    text: &str,
    local: Point<Pixels>,
    line_height: Pixels,
) -> usize {
    if text.is_empty() || wrapped.is_empty() {
        return 0;
    }
    let metrics = wrapped_line_metrics(wrapped, line_height);
    let raw_idx = match hit_test_logical_line_y(&metrics, f32::from(local.y)) {
        LogicalLineHit::BeforeStart => 0,
        LogicalLineHit::AfterEnd { total_byte_len } => total_byte_len,
        LogicalLineHit::Inside {
            line_idx,
            line_start_byte,
            local_y,
        } => {
            let wl = &wrapped[line_idx];
            let in_line =
                match wl.closest_index_for_position(point(local.x, px(local_y)), line_height) {
                    Ok(i) | Err(i) => i.min(wl.len()),
                };
            line_start_byte + in_line
        }
    };
    clamp_char_boundary(text, raw_idx)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum TextInputDragGranularity {
    #[default]
    Char,
    Word {
        anchor_range: Range<usize>,
    },
    Line {
        anchor_range: Range<usize>,
    },
}

pub struct SimpleTextInput {
    pub focus_handle: FocusHandle,
    pub content: SharedString,
    pub placeholder: SharedString,
    pub selected_range: Range<usize>,
    pub selection_reversed: bool,
    pub marked_range: Option<Range<usize>>,
    pub multiline_wrap: bool,
    /// 是否允许通过 `Shift+Enter` 与粘贴保留 `\n` 多行文本（默认关闭，仅表格单元格启用）。
    pub allow_newlines: bool,
    /// 是否向宿主转发 `Up`/`Down`/`Tab`/`Shift+Tab`/`Shift+Enter` 导航事件（默认关闭）。
    pub emit_nav_keys: bool,
    /// 是否拦截多格 TSV/Excel 剪贴板粘贴并通过 `SimpleInputEvent::TabularPaste` 交由表格宿主铺开填充。
    pub intercept_tabular_paste: bool,
    last_layout: Option<ShapedLine>,
    last_wrapped: SmallVec<[WrappedLine; 1]>,
    last_line_height: Pixels,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    drag_granularity: TextInputDragGranularity,
    drag_press_origin: Option<Point<Pixels>>,
    drag_moved: bool,
    accent_color: Hsla,
    text_color: Hsla,
    muted_color: Hsla,
}

impl SimpleTextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: "".into(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            multiline_wrap: false,
            allow_newlines: false,
            emit_nav_keys: false,
            intercept_tabular_paste: false,
            last_layout: None,
            last_wrapped: SmallVec::new(),
            last_line_height: px(20.0),
            last_bounds: None,
            is_selecting: false,
            drag_granularity: TextInputDragGranularity::Char,
            drag_press_origin: None,
            drag_moved: false,
            accent_color: rgba(0x0969DAFF).into(),
            text_color: rgba(0x24292FFF).into(),
            muted_color: rgba(0x6E7781FF).into(),
        }
    }

    /// 配置是否启用 `NavInput` 导航键事件转发。
    pub fn with_nav_keys(mut self, enabled: bool) -> Self {
        self.emit_nav_keys = enabled;
        self
    }

    pub fn set_multiline_wrap(&mut self, wrap: bool) {
        self.multiline_wrap = wrap;
    }

    /// 配置是否允许输入框内插入并保留 `\n` 换行符（默认 `false`，仅表格单元格启用）。
    pub fn set_allow_newlines(&mut self, allow: bool) {
        self.allow_newlines = allow;
    }

    fn is_multiline(&self) -> bool {
        self.multiline_wrap || self.allow_newlines
    }

    pub fn apply_theme(&mut self, theme: &Theme) {
        self.accent_color = theme.colors.accent.gpui();
        self.text_color = theme.colors.text_primary.gpui();
        self.muted_color = theme.colors.text_muted.gpui();
    }

    pub fn text(&self) -> &str {
        self.content.as_ref()
    }

    /// 全选当前输入文本，重置反向选区与 IME 组合态。
    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let s: SharedString = text.into();
        let len = s.len();
        self.content = s;
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    /// 设置输入文本并将折叠光标精准落到 `cursor_byte`（自动钳位至合法 UTF-8 字符边界），
    /// 用于点击表格单元格时直接把光标放到点击字符处。
    pub fn set_text_with_cursor(
        &mut self,
        text: impl Into<SharedString>,
        cursor_byte: usize,
        cx: &mut Context<Self>,
    ) {
        let s: SharedString = text.into();
        let pos = clamp_char_boundary(&s, cursor_byte);
        self.content = s;
        self.selected_range = pos..pos;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    /// Sets input text and pre-selects `0..select_end` (defaults to full text) so
    /// inline file create/rename immediately replaces the default stem on typing.
    pub fn set_text_selected(
        &mut self,
        text: impl Into<SharedString>,
        select_end: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let s: SharedString = text.into();
        let end = clamp_char_boundary(&s, select_end.unwrap_or(s.len()));
        self.content = s;
        self.selected_range = 0..end;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let pos = clamp_char_boundary(&self.content, offset);
        self.selected_range = pos..pos;
        self.selection_reversed = false;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let pos = clamp_char_boundary(&self.content, offset);
        self.selected_range = clamp_byte_range(&self.content, self.selected_range.clone());
        if self.selection_reversed {
            self.selected_range.start = pos;
        } else {
            self.selected_range.end = pos;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify();
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let start = self.offset_from_utf16(range.start);
        let end = self.offset_from_utf16(range.end);
        start.min(end)..start.max(end)
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let Some(bounds) = self.last_bounds.as_ref() else {
            return 0;
        };
        if self.is_multiline() && !self.last_wrapped.is_empty() {
            let local = position - bounds.origin;
            return wrapped_index_for_position(
                &self.last_wrapped,
                &self.content,
                local,
                self.last_line_height,
            );
        }
        if let Some(line) = self.last_layout.as_ref() {
            line.closest_index_for_x(position.x - bounds.left())
        } else {
            0
        }
    }

    fn left(&mut self, _: &InputLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx);
        }
    }

    fn right(&mut self, _: &InputRight, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx);
        }
    }

    fn word_left(&mut self, _: &InputWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        let offset = prev_word_offset(&self.content, self.cursor_offset());
        self.move_to(offset, cx);
    }

    fn word_right(&mut self, _: &InputWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        let offset = next_word_offset(&self.content, self.cursor_offset());
        self.move_to(offset, cx);
    }

    fn select_left(&mut self, _: &InputSelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &InputSelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn select_word_left(
        &mut self,
        _: &InputSelectWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_range = None;
        let offset = prev_word_offset(&self.content, self.cursor_offset());
        self.select_to(offset, cx);
    }

    fn select_word_right(
        &mut self,
        _: &InputSelectWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_range = None;
        let offset = next_word_offset(&self.content, self.cursor_offset());
        self.select_to(offset, cx);
    }

    fn select_all(&mut self, _: &InputSelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(cx);
    }

    fn home(&mut self, _: &InputHome, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        let target = if self.allow_newlines {
            line_start_at(&self.content, self.cursor_offset())
        } else {
            0
        };
        self.move_to(target, cx);
    }

    fn end(&mut self, _: &InputEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        let target = if self.allow_newlines {
            line_end_at(&self.content, self.cursor_offset())
        } else {
            self.content.len()
        };
        self.move_to(target, cx);
    }

    fn select_home(&mut self, _: &InputSelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        let target = if self.allow_newlines {
            line_start_at(&self.content, self.cursor_offset())
        } else {
            0
        };
        self.select_to(target, cx);
    }

    fn select_end(&mut self, _: &InputSelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        let target = if self.allow_newlines {
            line_end_at(&self.content, self.cursor_offset())
        } else {
            self.content.len()
        };
        self.select_to(target, cx);
    }

    fn backspace(&mut self, _: &InputBackspace, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx);
        }
        if !self.selected_range.is_empty() {
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn delete(&mut self, _: &InputDelete, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx);
        }
        if !self.selected_range.is_empty() {
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn delete_word_backward(
        &mut self,
        _: &InputDeleteWordBackward,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_range = None;
        if self.selected_range.is_empty() {
            let offset = prev_word_offset(&self.content, self.cursor_offset());
            self.select_to(offset, cx);
        }
        if !self.selected_range.is_empty() {
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn delete_to_line_start(
        &mut self,
        _: &InputDeleteToLineStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_range = None;
        if self.selected_range.is_empty() {
            let target = if self.allow_newlines {
                line_start_at(&self.content, self.cursor_offset())
            } else {
                0
            };
            self.select_to(target, cx);
        }
        if !self.selected_range.is_empty() {
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn paste(&mut self, _: &InputPaste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            if self.intercept_tabular_paste
                && zeroview_core::parse_tsv_grid_for_cell(&text).is_some()
            {
                self.marked_range = None;
                cx.emit(SimpleInputEvent::TabularPaste(text));
                return;
            }
            // 先清除组合态，避免 replace_text_in_range(None, ...) 优先覆写 marked_range 而非 selected_range
            self.marked_range = None;
            let normalized = normalize_pasted_text(&text, self.allow_newlines);
            self.replace_text_in_range(None, &normalized, window, cx);
        }
    }

    fn copy(&mut self, _: &InputCopy, _: &mut Window, cx: &mut Context<Self>) {
        let range = clamp_byte_range(&self.content, self.selected_range.clone());
        if !range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[range].to_string()));
        }
    }

    fn cut(&mut self, _: &InputCut, window: &mut Window, cx: &mut Context<Self>) {
        let range = clamp_byte_range(&self.content, self.selected_range.clone());
        if !range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[range].to_string()));
            // 先清除组合态，确保剪切删除的文本与写入剪贴板的 selected_range 一致
            self.marked_range = None;
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn submit(&mut self, _: &InputSubmit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SimpleInputEvent::Submitted(self.content.to_string()));
    }

    fn shift_submit(&mut self, _: &InputShiftSubmit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SimpleInputEvent::ShiftSubmitted(self.content.to_string()));
    }

    fn on_insert_newline(
        &mut self,
        _: &InputInsertNewline,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_newlines {
            return;
        }
        // 若正处于 IME 预编辑态，先将预编辑保留并把光标落到预编辑末端，再插入换行
        if let Some(marked) = self.marked_range.take() {
            let end = clamp_char_boundary(&self.content, marked.end);
            self.selected_range = end..end;
            self.selection_reversed = false;
        }
        self.replace_text_in_range(None, "\n", window, cx);
    }

    fn move_up(&mut self, _: &InputUp, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SimpleInputEvent::MoveUp);
    }

    fn move_down(&mut self, _: &InputDown, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SimpleInputEvent::MoveDown);
    }

    fn tab(&mut self, _: &InputTab, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SimpleInputEvent::Tab);
    }

    fn shift_tab(&mut self, _: &InputShiftTab, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SimpleInputEvent::ShiftTab);
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        let idx = self.index_for_mouse_position(event.position);
        self.drag_press_origin = Some(event.position);
        self.drag_moved = false;
        if event.click_count >= 3 {
            // 多行输入框三击选中当前逻辑行并允许继续按行拖选；单行输入框全选整个内容。
            let r = if self.allow_newlines {
                line_start_at(&self.content, idx)..line_end_at(&self.content, idx)
            } else {
                0..self.content.len()
            };
            self.selection_reversed = false;
            self.selected_range = r.clone();
            self.is_selecting = self.allow_newlines;
            self.drag_granularity = if self.allow_newlines {
                TextInputDragGranularity::Line { anchor_range: r }
            } else {
                TextInputDragGranularity::Char
            };
            cx.notify();
            return;
        }
        if event.click_count == 2 {
            // 双击按 UAX#29 词边界（合并下划线标识符）选中整个词，移动超阈值后支持按词续拖。
            let r = word_range_at_str(&self.content, idx);
            self.selection_reversed = false;
            self.selected_range = r.clone();
            self.is_selecting = true;
            self.drag_granularity = TextInputDragGranularity::Word { anchor_range: r };
            cx.notify();
            return;
        }
        self.is_selecting = true;
        self.drag_granularity = TextInputDragGranularity::Char;
        if event.modifiers.shift {
            self.select_to(idx, cx);
        } else {
            self.move_to(idx, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
        self.drag_granularity = TextInputDragGranularity::Char;
        self.drag_press_origin = None;
        self.drag_moved = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.is_selecting {
            return;
        }
        if let Some(origin) = self.drag_press_origin {
            let dx = f32::from(event.position.x - origin.x);
            let dy = f32::from(event.position.y - origin.y);
            if dx * dx + dy * dy > 16.0 {
                self.drag_moved = true;
            }
        }
        let idx = self.index_for_mouse_position(event.position);
        match self.drag_granularity.clone() {
            TextInputDragGranularity::Char => self.select_to(idx, cx),
            TextInputDragGranularity::Word { anchor_range } => {
                if !self.drag_moved {
                    return;
                }
                let target = word_range_at_str(&self.content, idx);
                if idx < anchor_range.start {
                    self.selected_range = target.start.min(anchor_range.start)..anchor_range.end;
                    self.selection_reversed = true;
                } else {
                    self.selected_range = anchor_range.start..target.end.max(anchor_range.end);
                    self.selection_reversed = false;
                }
                cx.notify();
            }
            TextInputDragGranularity::Line { anchor_range } => {
                if !self.drag_moved {
                    return;
                }
                let target = line_start_at(&self.content, idx)..line_end_at(&self.content, idx);
                if idx < anchor_range.start {
                    self.selected_range = target.start.min(anchor_range.start)..anchor_range.end;
                    self.selection_reversed = true;
                } else {
                    self.selected_range = anchor_range.start..target.end.max(anchor_range.end);
                    self.selection_reversed = false;
                }
                cx.notify();
            }
        }
    }
}

impl EntityInputHandler for SimpleTextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = clamp_byte_range(&self.content, self.range_from_utf16(&range_utf16));
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let explicit_range = range_utf16.as_ref().map(|r| self.range_from_utf16(r));
        let updated = apply_text_replacement(
            &self.content,
            explicit_range,
            &mut self.marked_range,
            &mut self.selected_range,
            &mut self.selection_reversed,
            new_text,
        );
        self.content = updated.clone().into();
        cx.emit(SimpleInputEvent::Changed(updated));
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let explicit_range = range_utf16.as_ref().map(|r| self.range_from_utf16(r));
        let updated = apply_marked_text_replacement(
            &self.content,
            explicit_range,
            &mut self.marked_range,
            &mut self.selected_range,
            &mut self.selection_reversed,
            new_text,
            new_selected_range_utf16,
        );
        self.content = updated.clone().into();
        cx.emit(SimpleInputEvent::Changed(updated));
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        if self.is_multiline() {
            let lh = self.last_line_height;
            if self.content.is_empty() || self.last_wrapped.is_empty() {
                return Some(Bounds::new(bounds.origin, size(px(2.0), lh)));
            }
            let p1 = wrapped_position_for_index(&self.last_wrapped, &self.content, range.start, lh)
                .unwrap_or_default();
            let p2 = wrapped_position_for_index(&self.last_wrapped, &self.content, range.end, lh)
                .unwrap_or(p1);
            let end_pt = if f32::from(p1.y - p2.y).abs() < 1.0 {
                point(p2.x.max(p1.x) + px(2.0), p1.y + lh)
            } else {
                point(bounds.size.width.max(p1.x + px(2.0)), p1.y + lh)
            };
            return Some(Bounds::from_corners(
                bounds.origin + p1,
                bounds.origin + end_pt,
            ));
        }
        let last_layout = self.last_layout.as_ref()?;
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(range.start),
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(range.end),
                bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        pt: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let line_pt = self.last_bounds?.localize(&pt)?;
        if self.content.is_empty() {
            return Some(0);
        }
        if self.is_multiline() {
            if self.last_wrapped.is_empty() {
                return None;
            }
            let utf8_idx = wrapped_index_for_position(
                &self.last_wrapped,
                &self.content,
                line_pt,
                self.last_line_height,
            );
            return Some(self.offset_to_utf16(utf8_idx));
        }
        let last_layout = self.last_layout.as_ref()?;
        let utf8_idx = last_layout.index_for_x(line_pt.x)?;
        Some(self.offset_to_utf16(utf8_idx))
    }
}

struct SimpleInputElement {
    input: Entity<SimpleTextInput>,
}

#[derive(Default)]
struct SimpleInputShared {
    wrapped: SmallVec<[WrappedLine; 1]>,
    wrap_width: Option<Pixels>,
}

struct SimpleInputLayoutState {
    multiline: bool,
    is_empty: bool,
    display_text: SharedString,
    runs: Vec<TextRun>,
    font_size: Pixels,
    line_height: Pixels,
    shared: Rc<RefCell<SimpleInputShared>>,
}

struct SimpleInputPrepaint {
    line: Option<ShapedLine>,
    wrapped: SmallVec<[WrappedLine; 1]>,
    line_height: Pixels,
    cursor: Option<PaintQuad>,
    selection_quads: Vec<PaintQuad>,
}

impl IntoElement for SimpleInputElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for SimpleInputElement {
    type RequestLayoutState = SimpleInputLayoutState;
    type PrepaintState = SimpleInputPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let multiline = input.is_multiline();
        let content = input.content.clone();
        let is_empty = content.is_empty();
        let (display_text, text_color) = if is_empty {
            (input.placeholder.clone(), input.muted_color)
        } else {
            (content, input.text_color)
        };
        let marked_range = input.marked_range.clone();
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let run = TextRun {
            len: display_text.len(),
            font: text_style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs: Vec<TextRun> = if !is_empty {
            if let Some(marked) = marked_range.as_ref() {
                let m_start = clamp_char_boundary(&display_text, marked.start);
                let m_end = clamp_char_boundary(&display_text, marked.end).max(m_start);
                vec![
                    TextRun {
                        len: m_start,
                        ..run.clone()
                    },
                    TextRun {
                        len: m_end - m_start,
                        underline: Some(UnderlineStyle {
                            color: Some(run.color),
                            thickness: px(1.),
                            wavy: false,
                        }),
                        ..run.clone()
                    },
                    TextRun {
                        len: display_text.len().saturating_sub(m_end),
                        ..run
                    },
                ]
                .into_iter()
                .filter(|r| r.len > 0)
                .collect()
            } else {
                vec![run]
            }
        } else {
            vec![run]
        };

        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.min_size.width = relative(0.).into();

        let shared = Rc::new(RefCell::new(SimpleInputShared::default()));
        let layout_id = if multiline {
            let shared_clone = shared.clone();
            let dt = display_text.clone();
            let runs_clone = runs.clone();
            window.request_measured_layout(style, move |known_dims, available, window, _| {
                if known_dims.width.is_some_and(|w| w <= px(2.0))
                    || (known_dims.width.is_none()
                        && (available.width == AvailableSpace::MinContent
                            || matches!(available.width, AvailableSpace::Definite(w) if w <= px(2.0))))
                {
                    return size(px(1.0), line_height);
                }
                let wrap_width = known_dims
                    .width
                    .or(match available.width {
                        AvailableSpace::Definite(w) => Some(w),
                        _ => None,
                    })
                    .map(|w| w.max(px(1.0)));

                if dt.is_empty() {
                    return size(wrap_width.unwrap_or(px(1.0)), line_height);
                }

                let wrapped = window
                    .text_system()
                    .shape_text(dt.clone(), font_size, &runs_clone, wrap_width, None)
                    .unwrap_or_default();
                let mut total_h = px(0.0);
                let mut max_w = px(0.0);
                for wl in &wrapped {
                    let lsz = wl.size(line_height);
                    total_h += lsz.height;
                    max_w = max_w.max(lsz.width);
                }
                let final_h = total_h.max(line_height);
                {
                    let mut guard = shared_clone.borrow_mut();
                    guard.wrapped = wrapped;
                    guard.wrap_width = wrap_width;
                }
                size(wrap_width.unwrap_or_else(|| max_w.max(px(1.0))), final_h)
            })
        } else {
            style.size.height = line_height.into();
            window.request_layout(style, [], cx)
        };

        (
            layout_id,
            SimpleInputLayoutState {
                multiline,
                is_empty,
                display_text,
                runs,
                font_size,
                line_height,
                shared,
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let accent_color = input.accent_color;
        let line_height = layout.line_height;

        if layout.multiline {
            let target_w = bounds.size.width.max(px(1.0));
            let (mut wrapped, cached_w) = {
                let mut guard = layout.shared.borrow_mut();
                (std::mem::take(&mut guard.wrapped), guard.wrap_width)
            };
            let width_matches =
                cached_w.is_some_and(|w| (f32::from(w) - f32::from(target_w)).abs() <= 0.5);
            if !layout.display_text.is_empty() && (wrapped.is_empty() || !width_matches) {
                wrapped = window
                    .text_system()
                    .shape_text(
                        layout.display_text.clone(),
                        layout.font_size,
                        &layout.runs,
                        Some(target_w),
                        None,
                    )
                    .unwrap_or_default();
            }

            let mut selection_quads = Vec::new();
            let mut cursor_quad = None;

            if selected_range.is_empty() || layout.is_empty {
                let pos = if !layout.is_empty {
                    wrapped_position_for_index(&wrapped, &layout.display_text, cursor, line_height)
                        .unwrap_or_default()
                } else {
                    Point::default()
                };
                cursor_quad = Some(fill(
                    Bounds::new(
                        point(bounds.left() + pos.x, bounds.top() + pos.y + px(1.5)),
                        size(px(1.5), (line_height - px(3.0)).max(px(12.0))),
                    ),
                    accent_color,
                ));
            } else if !wrapped.is_empty() {
                let p1 = wrapped_position_for_index(
                    &wrapped,
                    &layout.display_text,
                    selected_range.start,
                    line_height,
                )
                .unwrap_or_default();
                let p2 = wrapped_position_for_index(
                    &wrapped,
                    &layout.display_text,
                    selected_range.end,
                    line_height,
                )
                .unwrap_or(p1);
                let sel_bg = accent_color.opacity(0.22);
                for (left, top, right, bottom) in compute_multiline_selection_rects(
                    (f32::from(p1.x), f32::from(p1.y)),
                    (f32::from(p2.x), f32::from(p2.y)),
                    f32::from(bounds.size.width),
                    f32::from(line_height),
                ) {
                    selection_quads.push(fill(
                        Bounds::from_corners(
                            point(bounds.left() + px(left), bounds.top() + px(top)),
                            point(bounds.left() + px(right), bounds.top() + px(bottom)),
                        ),
                        sel_bg,
                    ));
                }
            }

            return SimpleInputPrepaint {
                line: None,
                wrapped,
                line_height,
                cursor: cursor_quad,
                selection_quads,
            };
        }

        let shaped = window.text_system().shape_line(
            layout.display_text.clone(),
            layout.font_size,
            &layout.runs,
            None,
        );
        let cursor_x = if layout.is_empty {
            px(0.)
        } else {
            shaped.x_for_index(cursor)
        };

        let (selection_quads, cursor_quad) = if selected_range.is_empty() || layout.is_empty {
            (
                Vec::new(),
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_x, bounds.top()),
                        size(px(1.5), bounds.bottom() - bounds.top()),
                    ),
                    accent_color,
                )),
            )
        } else {
            (
                vec![fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + shaped.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + shaped.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    accent_color.opacity(0.22),
                )],
                None,
            )
        };

        SimpleInputPrepaint {
            line: Some(shaped),
            wrapped: SmallVec::new(),
            line_height,
            cursor: cursor_quad,
            selection_quads,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        for sel in prepaint.selection_quads.drain(..) {
            window.paint_quad(sel);
        }
        if layout.multiline {
            let mut origin = bounds.origin;
            for wl in &prepaint.wrapped {
                let _ = wl.paint(
                    origin,
                    prepaint.line_height,
                    TextAlign::Left,
                    Some(bounds),
                    window,
                    cx,
                );
                origin.y += wl.size(prepaint.line_height).height;
            }
            if focus_handle.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
            let wrapped = std::mem::take(&mut prepaint.wrapped);
            let lh = prepaint.line_height;
            self.input.update(cx, |input, _| {
                input.last_layout = None;
                input.last_wrapped = wrapped;
                input.last_line_height = lh;
                input.last_bounds = Some(bounds);
            });
        } else if let Some(line) = prepaint.line.take() {
            let _ = line.paint(bounds.origin, prepaint.line_height, window, cx);
            if focus_handle.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
            self.input.update(cx, |input, _| {
                input.last_layout = Some(line);
                input.last_wrapped.clear();
                input.last_line_height = prepaint.line_height;
                input.last_bounds = Some(bounds);
            });
        } else {
            // 正常布局阶段必生成单行 TextLayout；极端情况下安全降级，避免绘制帧 panic 导致闪退。
            log::warn!(
                target: "text_input",
                "单行输入框缺少 prepaint 布局，跳过本次文本绘制"
            );
            if focus_handle.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
        }
    }
}

impl Render for SimpleTextInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(key_context_for_input(
                self.emit_nav_keys,
                self.allow_newlines,
            ))
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_backward))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::submit))
            .when(self.emit_nav_keys, |d| {
                d.on_action(cx.listener(Self::shift_submit))
                    .on_action(cx.listener(Self::move_up))
                    .on_action(cx.listener(Self::move_down))
                    .on_action(cx.listener(Self::tab))
                    .on_action(cx.listener(Self::shift_tab))
            })
            .when(self.allow_newlines && !self.emit_nav_keys, |d| {
                d.on_action(cx.listener(Self::on_insert_newline))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .when(!self.multiline_wrap, |d| {
                d.text_size(px(13.)).line_height(px(20.))
            })
            .child(SimpleInputElement { input: cx.entity() })
    }
}

impl Focusable for SimpleTextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_range_at_merges_underscores_and_respects_cjk_boundaries() {
        let s = "hello foo_bar_baz 中文测试";
        assert_eq!(&s[word_range_at_str(s, 1)], "hello");
        assert_eq!(&s[word_range_at_str(s, 7)], "foo_bar_baz");
        assert_eq!(&s[word_range_at_str(s, 10)], "foo_bar_baz");
        // CJK 按 UAX#29 词元切分，不把整句吞成单块
        let cjk_pos = s.find("中").unwrap();
        let cjk_range = word_range_at_str(s, cjk_pos);
        assert_eq!(&s[cjk_range], "中");
    }

    #[test]
    fn prev_and_next_word_offset_handle_spaces_and_unicode() {
        let s = "alpha  beta 你好";
        assert_eq!(prev_word_offset(s, s.len()), s.find("好").unwrap());
        assert_eq!(
            prev_word_offset(s, s.find("你").unwrap()),
            s.find("beta").unwrap()
        );
        assert_eq!(prev_word_offset(s, s.find("beta").unwrap()), 0);
        assert_eq!(next_word_offset(s, 0), 5);
        assert_eq!(next_word_offset(s, 5), s.find(" ").unwrap() + 6);
    }

    #[test]
    fn resolve_ime_selection_range_uses_relative_utf16_offsets() {
        // 组合范围前存在多字节中文与 Emoji（代理对）
        let prefix = "中文😀";
        let range_start = prefix.len();
        let new_text = "你😀好";
        // new_text 中："你"占 1 UTF-16（3B），"😀"占 2 UTF-16（4B），"好"占 1 UTF-16（3B）
        let (sel, reversed) = resolve_ime_selection_range(range_start, new_text, Some(1..3));
        assert!(!reversed);
        assert_eq!(sel, (range_start + 3)..(range_start + 7));
        assert_eq!(
            &new_text[(sel.start - range_start)..(sel.end - range_start)],
            "😀"
        );

        let (caret, rev2) = resolve_ime_selection_range(range_start, new_text, None);
        assert!(!rev2);
        assert_eq!(
            caret,
            (range_start + new_text.len())..(range_start + new_text.len())
        );

        // 验证越界钳位与反向选区标记
        let (rev_sel, reversed) = resolve_ime_selection_range(
            range_start,
            new_text,
            Some(std::ops::Range { start: 99, end: 1 }),
        );
        assert!(reversed);
        assert_eq!(rev_sel, (range_start + 3)..(range_start + new_text.len()));
    }

    #[test]
    fn clearing_marked_range_before_replacement_targets_selected_range() {
        let mut content = String::from("你好world");
        let mut marked_range = Some(0.."你好".len());
        let mut selected_range = "你好".len()..content.len();
        let mut selection_reversed = false;

        // 存在残留 marked_range 时，None 区间会优先选中 marked_range（这正是 cut/paste 必须先清除它的原因）
        assert_eq!(
            resolve_replacement_range(None, marked_range.as_ref(), &selected_range),
            0.."你好".len()
        );

        // 模拟 cut：先清除 marked_range 再替换为空字符串，应仅删除 selected_range 而保留组合区原文本
        marked_range = None;
        assert_eq!(
            resolve_replacement_range(None, marked_range.as_ref(), &selected_range),
            "你好".len()..content.len()
        );
        content = apply_text_replacement(
            &content,
            None,
            &mut marked_range,
            &mut selected_range,
            &mut selection_reversed,
            "",
        );
        assert_eq!(content, "你好");
        assert_eq!(selected_range, "你好".len().."你好".len());
        assert_eq!(marked_range, None);

        // 模拟 paste：marked_range 位于开头而选区位于末尾时，清除 marked_range 后仅覆写 selected_range
        content = String::from("abc def");
        marked_range = Some(0..3);
        selected_range = 4..7;
        selection_reversed = true;
        assert_eq!(
            resolve_replacement_range(None, marked_range.as_ref(), &selected_range),
            0..3
        );
        marked_range = None;
        content = apply_text_replacement(
            &content,
            None,
            &mut marked_range,
            &mut selected_range,
            &mut selection_reversed,
            "XYZ",
        );
        assert_eq!(content, "abc XYZ");
        assert_eq!(selected_range, 7..7);
        assert!(!selection_reversed);
        assert_eq!(marked_range, None);
    }

    #[test]
    fn word_helpers_handle_empty_and_boundary_inputs() {
        assert_eq!(word_range_at_str("", 0), 0..0);
        assert_eq!(word_range_at_str("_leading_trail_", 100), 0..15);
        assert_eq!(prev_word_offset("", 0), 0);
        assert_eq!(next_word_offset("abc", 99), 3);
    }

    #[test]
    fn nav_input_key_context_and_events_follow_opt_in_flag() {
        assert_eq!(key_context_for_input(false, false), "SimpleInput");
        assert_eq!(key_context_for_input(true, false), "SimpleInput NavInput");

        let events = [
            SimpleInputEvent::ShiftSubmitted("hello".into()),
            SimpleInputEvent::MoveUp,
            SimpleInputEvent::MoveDown,
            SimpleInputEvent::Tab,
            SimpleInputEvent::ShiftTab,
        ];
        assert!(matches!(&events[0], SimpleInputEvent::ShiftSubmitted(s) if s == "hello"));
        assert!(matches!(&events[1], SimpleInputEvent::MoveUp));
        assert!(matches!(&events[2], SimpleInputEvent::MoveDown));
        assert!(matches!(&events[3], SimpleInputEvent::Tab));
        assert!(matches!(&events[4], SimpleInputEvent::ShiftTab));
    }

    #[test]
    fn multiline_input_key_context_and_paste_normalization_stay_isolated() {
        assert_eq!(key_context_for_input(false, false), "SimpleInput");
        assert_eq!(key_context_for_input(true, false), "SimpleInput NavInput");
        // 导航输入框优先保持 NavInput，不被 MultilineInput 劫持 Shift+Enter
        assert_eq!(key_context_for_input(true, true), "SimpleInput NavInput");
        assert_eq!(
            key_context_for_input(false, true),
            "SimpleInput MultilineInput"
        );

        assert_eq!(normalize_pasted_text("a\r\nb\rc\nd", true), "a\nb\nc\nd");
        assert_eq!(normalize_pasted_text("a\r\nb\rc\nd", false), "a  b c d");
    }

    #[test]
    fn logical_line_lookup_and_hit_test_cover_multiline_empty_lines_and_utf8() {
        // 模拟 "中文\n\nabcdef\n"（行 0 占 1 视觉行，行 1 空行占 1 视觉行，行 2 软折为 2 视觉行，行 3 尾随空行占 1 视觉行）
        let lines = [
            LogicalLineMetrics {
                byte_len: "中文".len(), // 6
                height: 20.0,
            },
            LogicalLineMetrics {
                byte_len: 0,
                height: 20.0,
            },
            LogicalLineMetrics {
                byte_len: 6,
                height: 40.0,
            },
            LogicalLineMetrics {
                byte_len: 0,
                height: 20.0,
            },
        ];

        // 行 0: [0, 6]
        assert_eq!(
            locate_byte_in_logical_lines(&lines, 0),
            Some(LogicalLineLookup {
                line_idx: 0,
                local_byte_idx: 0,
                y_offset: 0.0,
            })
        );
        assert_eq!(
            locate_byte_in_logical_lines(&lines, 6),
            Some(LogicalLineLookup {
                line_idx: 0,
                local_byte_idx: 6,
                y_offset: 0.0,
            })
        );
        // 行 1（空行）: [7, 7]
        assert_eq!(
            locate_byte_in_logical_lines(&lines, 7),
            Some(LogicalLineLookup {
                line_idx: 1,
                local_byte_idx: 0,
                y_offset: 20.0,
            })
        );
        // 行 2: [8, 14]
        assert_eq!(
            locate_byte_in_logical_lines(&lines, 10),
            Some(LogicalLineLookup {
                line_idx: 2,
                local_byte_idx: 2,
                y_offset: 40.0,
            })
        );
        // 行 3（尾随空行）: [15, 15]
        assert_eq!(
            locate_byte_in_logical_lines(&lines, 15),
            Some(LogicalLineLookup {
                line_idx: 3,
                local_byte_idx: 0,
                y_offset: 80.0,
            })
        );
        // 越界安全钳位至末行尾
        assert_eq!(
            locate_byte_in_logical_lines(&lines, 999),
            Some(LogicalLineLookup {
                line_idx: 3,
                local_byte_idx: 0,
                y_offset: 80.0,
            })
        );

        // Y 命中测试
        assert_eq!(
            hit_test_logical_line_y(&lines, -5.0),
            LogicalLineHit::BeforeStart
        );
        assert_eq!(
            hit_test_logical_line_y(&lines, 10.0),
            LogicalLineHit::Inside {
                line_idx: 0,
                line_start_byte: 0,
                local_y: 10.0,
            }
        );
        // 恰好落在行边界 y = 20.0 应进入第 1 行而非第 0 行底边越界
        assert_eq!(
            hit_test_logical_line_y(&lines, 20.0),
            LogicalLineHit::Inside {
                line_idx: 1,
                line_start_byte: 7,
                local_y: 0.0,
            }
        );
        // 落在软折 2 行逻辑行的第二视觉行 y = 65.0
        assert_eq!(
            hit_test_logical_line_y(&lines, 65.0),
            LogicalLineHit::Inside {
                line_idx: 2,
                line_start_byte: 8,
                local_y: 25.0,
            }
        );
        // 紧贴超高逻辑行底边时钳位至 height - 0.5，防止浮点 ULP 导致越界 wrap 索引
        let tall = [LogicalLineMetrics {
            byte_len: 10,
            height: 10000.0,
        }];
        assert_eq!(
            hit_test_logical_line_y(&tall, 9999.9),
            LogicalLineHit::Inside {
                line_idx: 0,
                line_start_byte: 0,
                local_y: 9999.5,
            }
        );
        // 超出末行底边 y = 120.0 返回总长度 15
        assert_eq!(
            hit_test_logical_line_y(&lines, 120.0),
            LogicalLineHit::AfterEnd { total_byte_len: 15 }
        );
    }

    #[test]
    fn multiline_selection_rects_and_line_bounds_handle_cross_line_ranges() {
        // 同一行选区
        assert_eq!(
            compute_multiline_selection_rects((10.0, 20.0), (80.0, 20.0), 200.0, 20.0),
            vec![(10.0, 20.0, 80.0, 40.0)]
        );
        // 跨三行选区（首行残段 + 中间整行 + 末行前缀）
        assert_eq!(
            compute_multiline_selection_rects((30.0, 0.0), (50.0, 40.0), 200.0, 20.0),
            vec![
                (30.0, 0.0, 200.0, 20.0),
                (0.0, 20.0, 200.0, 40.0),
                (0.0, 40.0, 50.0, 60.0),
            ]
        );
        // 跨行且末行终点在 x=0 时不产生零宽矩形
        assert_eq!(
            compute_multiline_selection_rects((30.0, 0.0), (0.0, 20.0), 200.0, 20.0),
            vec![(30.0, 0.0, 200.0, 20.0)]
        );

        // 逻辑行首尾计算（含多字节 UTF-8 与越界保护）
        let s = "第一行\n第二行\n第三行";
        let line2_start = "第一行\n".len();
        let line2_end = "第一行\n第二行".len();
        assert_eq!(line_start_at(s, line2_start + 3), line2_start);
        assert_eq!(line_end_at(s, line2_start + 3), line2_end);
        // 非法多字节中间偏移不会 panic
        assert_eq!(line_start_at(s, line2_start + 1), line2_start);
        assert_eq!(line_end_at(s, 999), s.len());
    }

    #[test]
    fn text_and_ime_replacements_clamp_stale_out_of_bounds_and_mid_utf8_ranges() {
        // 1. 残留 marked_range 越界且落在中文字符中间字节时，apply_text_replacement 不 panic
        let content = "中文测试";
        let mut marked_range = Some(1..99);
        let mut selected_range = 0..0;
        let mut selection_reversed = true;
        let updated = apply_text_replacement(
            content,
            None,
            &mut marked_range,
            &mut selected_range,
            &mut selection_reversed,
            "新",
        );
        assert_eq!(updated, "新");
        assert_eq!(marked_range, None);
        assert_eq!(selected_range, "新".len().."新".len());
        assert!(!selection_reversed);

        // 2. 反向或落在多字节中间的显式区间，在预编辑更新时也安全钳位（含 Windows GCS_CURSORPOS 失败的 usize::MAX）
        let mut marked2 = None;
        let mut selected2 = 0..0;
        let mut rev2 = false;
        let updated2 = apply_marked_text_replacement(
            "你好世界",
            Some(std::ops::Range { start: 8, end: 2 }),
            &mut marked2,
            &mut selected2,
            &mut rev2,
            "nihao",
            Some(usize::MAX..usize::MAX),
        );
        // 2 回退到 0，8 回退到 6（"你好" 末尾），替换 "你好" 为 "nihao"
        assert_eq!(updated2, "nihao世界");
        assert_eq!(marked2, Some(0..5));
        assert_eq!(selected2, 5..5);
        assert!(!rev2);

        // 3. 预编辑清空时退出组合态且不越界
        let updated3 = apply_marked_text_replacement(
            &updated2,
            None,
            &mut marked2,
            &mut selected2,
            &mut rev2,
            "",
            None,
        );
        assert_eq!(updated3, "世界");
        assert_eq!(marked2, None);
        assert_eq!(selected2, 0..0);
    }
}
