use gpui::{
    App, AvailableSpace, Bounds, Element, ElementId, Font, FontStyle, FontWeight, GlobalElementId,
    Hsla, InspectorElementId, IntoElement, LayoutId, PathBuilder, Pixels, ShapedLine, SharedString,
    Style, TextRun, Window, fill, point, px, size,
};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use zeroview_core::{AccentKind, MathNode, MathTextStyle, MatrixAlign, parse_latex_math};

const MATH_AST_CACHE_LIMIT: usize = 512;

struct MathAstCache {
    map: HashMap<String, Arc<MathNode>>,
    order: VecDeque<String>,
}

static MATH_AST_CACHE: LazyLock<Mutex<MathAstCache>> = LazyLock::new(|| {
    Mutex::new(MathAstCache {
        map: HashMap::new(),
        order: VecDeque::new(),
    })
});

/// 带 FIFO 淘汰的 LaTeX 数学 AST 缓存，避免同页滚动或重绘时每帧重复解析公式。
fn cached_math_ast(expr: &str) -> Arc<MathNode> {
    if let Ok(guard) = MATH_AST_CACHE.lock()
        && let Some(hit) = guard.map.get(expr)
    {
        return Arc::clone(hit);
    }
    let parsed = Arc::new(parse_latex_math(expr));
    if let Ok(mut guard) = MATH_AST_CACHE.lock() {
        if !guard.map.contains_key(expr) {
            while guard.map.len() >= MATH_AST_CACHE_LIMIT {
                let Some(old) = guard.order.pop_front() else {
                    guard.map.clear();
                    break;
                };
                guard.map.remove(&old);
            }
            guard.order.push_back(expr.to_string());
        }
        guard.map.insert(expr.to_string(), Arc::clone(&parsed));
    }
    parsed
}

/// Native GPUI baseline-aligned math formula element.
/// Lays out LaTeX AST boxes (fractions, radicals, sub/superscripts, big operators,
/// stretched delimiters, matrices/cases, accents) with exact baseline & math-axis alignment.
pub struct MathElement {
    pub expr: String,
    pub font_size: f32,
    pub color: Hsla,
    pub text_font: Font,
    pub mono_font: Font,
    pub display_mode: bool,
}

impl IntoElement for MathElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

pub fn math_serif_font() -> Font {
    static FONT: OnceLock<Font> = OnceLock::new();
    FONT.get_or_init(|| {
        #[cfg(target_os = "windows")]
        let family = "Cambria";
        #[cfg(target_os = "macos")]
        let family = "Times New Roman";
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let family = "Liberation Serif";
        gpui::font(family)
    })
    .clone()
}

pub fn math_symbol_font() -> Font {
    static FONT: OnceLock<Font> = OnceLock::new();
    FONT.get_or_init(|| {
        #[cfg(target_os = "windows")]
        let family = "Cambria Math";
        #[cfg(target_os = "macos")]
        let family = "STIXGeneral";
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let family = "DejaVu Serif";
        gpui::font(family)
    })
    .clone()
}

/// 供 `LiveLineElement` 行内嵌入式数学排版复用的已布局公式盒模型。
pub struct LaidOutInlineMath {
    laid_out: MathBox,
    color: Hsla,
}

impl LaidOutInlineMath {
    #[inline]
    pub fn width(&self) -> Pixels {
        self.laid_out.width
    }

    #[inline]
    pub fn ascent(&self) -> Pixels {
        self.laid_out.ascent
    }

    #[inline]
    pub fn descent(&self) -> Pixels {
        self.laid_out.descent
    }

    /// 在目标水平起点 `x` 与基线 `baseline_y` 处绘制整棵公式盒树。
    pub fn paint(&self, x: Pixels, baseline_y: Pixels, window: &mut Window, cx: &mut App) {
        paint_content(
            &self.laid_out.content,
            x,
            baseline_y,
            self.color,
            window,
            cx,
        );
    }
}

/// 按紧凑行内 `\textstyle` 排版单条 LaTeX 数学公式；若超出可选 `max_width`，自动温和缩放一次以防溢出窄容器。
pub fn layout_inline_math(
    expr: &str,
    font_size: f32,
    max_width: Option<Pixels>,
    color: Hsla,
    text_font: &Font,
    mono_font: &Font,
    window: &mut Window,
) -> LaidOutInlineMath {
    let ast = cached_math_ast(expr.trim());
    let fonts = LayoutFonts {
        serif: math_serif_font(),
        symbol: math_symbol_font(),
        text: text_font.clone(),
        mono: mono_font.clone(),
        color,
    };
    let mut laid_out = layout_node(&ast, font_size, false, &fonts, window);
    if let Some(limit) = max_width
        && f32::from(limit) > 24.0
        && laid_out.width > limit
    {
        let ratio = (f32::from(limit) / f32::from(laid_out.width)).clamp(0.58, 1.0);
        if ratio < 0.98 {
            laid_out = layout_node(&ast, (font_size * ratio).max(9.5), false, &fonts, window);
        }
    }
    LaidOutInlineMath { laid_out, color }
}

struct LayoutFonts {
    serif: Font,
    symbol: Font,
    text: Font,
    mono: Font,
    color: Hsla,
}

struct PositionedBox {
    x: Pixels,
    /// Offset of this child's baseline relative to the parent's baseline (down is positive).
    baseline_y: Pixels,
    content: BoxContent,
}

struct MathBox {
    width: Pixels,
    ascent: Pixels,
    descent: Pixels,
    content: BoxContent,
}

enum BoxContent {
    Empty,
    Glyph(Box<ShapedLine>),
    Group(Vec<PositionedBox>),
    Rule {
        width: Pixels,
        height: Pixels,
    },
    Radical {
        left_extra: Pixels,
        rad_w: Pixels,
        top_y: Pixels,
        bot_y: Pixels,
        total_w: Pixels,
        stroke_w: Pixels,
        body: Box<PositionedBox>,
        index: Option<Box<PositionedBox>>,
    },
    StretchedDelim {
        delim: String,
        top_y: Pixels,
        bot_y: Pixels,
        width: Pixels,
        stroke_w: Pixels,
    },
    AccentDraw {
        kind: AccentKind,
        body_w: Pixels,
        body_ascent: Pixels,
        body_descent: Pixels,
        stroke_w: Pixels,
    },
    BoxFrame {
        width: Pixels,
        top_y: Pixels,
        bot_y: Pixels,
        stroke_w: Pixels,
    },
}

#[derive(Clone)]
pub struct MathLayoutState {
    laid_out: Rc<RefCell<Option<MathBox>>>,
}

impl Element for MathElement {
    type RequestLayoutState = MathLayoutState;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let ast = cached_math_ast(self.expr.trim());
        let fonts = LayoutFonts {
            serif: math_serif_font(),
            symbol: math_symbol_font(),
            text: self.text_font.clone(),
            mono: self.mono_font.clone(),
            color: self.color,
        };
        let font_sz = self.font_size;
        let display = self.display_mode;
        let laid_out = Rc::new(RefCell::new(None));
        let laid_out_clone = laid_out.clone();
        let ast_for_measure = Arc::clone(&ast);

        let layout_id = window.request_measured_layout(
            Style::default(),
            move |known_dims, available, window, _| {
                if known_dims.width.is_some_and(|w| w <= px(2.0))
                    || (known_dims.width.is_none()
                        && (available.width == AvailableSpace::MinContent
                            || matches!(available.width, AvailableSpace::Definite(w) if w <= px(2.0))))
                {
                    return size(px(1.0), px(font_sz * 1.4));
                }

                let mut guard = laid_out_clone.borrow_mut();
                if guard.is_none() {
                    let b = layout_node(&ast_for_measure, font_sz, display, &fonts, window);
                    *guard = Some(b);
                }
                let b = guard.as_ref().unwrap();
                let total_h = (b.ascent + b.descent).max(px(font_sz * 1.4));
                size(b.width.max(px(8.0)), total_h)
            },
        );

        (layout_id, MathLayoutState { laid_out })
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        layout_state: &mut Self::RequestLayoutState,
        window: &mut Window,
        _: &mut App,
    ) -> Self::PrepaintState {
        if layout_state.laid_out.borrow().is_none() {
            let ast = cached_math_ast(self.expr.trim());
            let fonts = LayoutFonts {
                serif: math_serif_font(),
                symbol: math_symbol_font(),
                text: self.text_font.clone(),
                mono: self.mono_font.clone(),
                color: self.color,
            };
            let b = layout_node(&ast, self.font_size, self.display_mode, &fonts, window);
            *layout_state.laid_out.borrow_mut() = Some(b);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout_state: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let borrow = layout_state.laid_out.borrow();
        let Some(root) = borrow.as_ref() else {
            return;
        };
        let extra_h = (bounds.size.height - (root.ascent + root.descent)).max(px(0.0));
        let root_baseline_y = bounds.top() + extra_h * 0.5 + root.ascent;
        let root_x = bounds.left();
        paint_content(
            &root.content,
            root_x,
            root_baseline_y,
            self.color,
            window,
            cx,
        );
    }
}

fn shape_atom(text: &str, font: Font, font_size: f32, color: Hsla, window: &mut Window) -> MathBox {
    if text.is_empty() {
        return MathBox {
            width: px(0.0),
            ascent: px(font_size * 0.7),
            descent: px(font_size * 0.2),
            content: BoxContent::Empty,
        };
    }
    let runs = [TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    let shaped = window.text_system().shape_line(
        SharedString::from(text.to_string()),
        px(font_size),
        &runs,
        None,
    );
    MathBox {
        width: shaped.width,
        ascent: shaped.ascent,
        descent: shaped.descent,
        content: BoxContent::Glyph(Box::new(shaped)),
    }
}

fn math_axis_offset(font_size: f32) -> Pixels {
    px(font_size * 0.28)
}

fn is_big_operator_glyph(s: &str) -> bool {
    matches!(
        s,
        "∫" | "∬" | "∭" | "∮" | "∑" | "∏" | "∐" | "⋃" | "⋂" | "⋁" | "⋀" | "⨁" | "⨂"
    )
}

fn is_integral_glyph(s: &str) -> bool {
    matches!(s, "∫" | "∬" | "∭" | "∮")
}

fn layout_node(
    node: &MathNode,
    font_size: f32,
    display: bool,
    fonts: &LayoutFonts,
    window: &mut Window,
) -> MathBox {
    let min_fs = font_size.max(9.5);
    match node {
        MathNode::Row(items) => layout_row(items, min_fs, display, fonts, window),
        MathNode::Space(em) => MathBox {
            width: px((*em * min_fs).max(0.0)),
            ascent: px(0.0),
            descent: px(0.0),
            content: BoxContent::Empty,
        },
        MathNode::Text { text, style } => {
            layout_text_node(text, *style, min_fs, display, fonts, window)
        }
        MathNode::Frac { num, den, has_bar } => {
            let child_fs = if display {
                (min_fs * 0.86).max(10.5)
            } else {
                (min_fs * 0.76).max(9.5)
            };
            let n_box = layout_node(num, child_fs, false, fonts, window);
            let d_box = layout_node(den, child_fs, false, fonts, window);
            let pad_x = px(min_fs * 0.18);
            let bar_w = n_box.width.max(d_box.width) + pad_x * 2.0;
            let axis = math_axis_offset(min_fs);
            let bar_h = px((min_fs * 0.058).clamp(1.0, 2.0));
            let gap = px((min_fs * 0.16).max(2.0));

            let num_baseline = -axis - bar_h * 0.5 - gap - n_box.descent;
            let den_baseline = -axis + bar_h * 0.5 + gap + d_box.ascent;
            let num_x = (bar_w - n_box.width) * 0.5;
            let den_x = (bar_w - d_box.width) * 0.5;

            let ascent = (-num_baseline + n_box.ascent).max(px(min_fs * 0.6));
            let descent = (den_baseline + d_box.descent).max(px(min_fs * 0.25));

            let mut children = Vec::with_capacity(3);
            children.push(PositionedBox {
                x: num_x,
                baseline_y: num_baseline,
                content: n_box.content,
            });
            if *has_bar {
                children.push(PositionedBox {
                    x: px(0.0),
                    baseline_y: -axis - bar_h * 0.5,
                    content: BoxContent::Rule {
                        width: bar_w,
                        height: bar_h,
                    },
                });
            }
            children.push(PositionedBox {
                x: den_x,
                baseline_y: den_baseline,
                content: d_box.content,
            });

            MathBox {
                width: bar_w,
                ascent,
                descent,
                content: BoxContent::Group(children),
            }
        }
        MathNode::Scripts {
            base,
            sub,
            sup,
            limits,
        } => layout_scripts(
            base,
            sub.as_deref(),
            sup.as_deref(),
            *limits,
            min_fs,
            display,
            fonts,
            window,
        ),
        MathNode::Sqrt { index, body } => {
            let b_box = layout_node(body, min_fs, display, fonts, window);
            let stroke_w = px((min_fs * 0.062).clamp(1.15, 2.2));
            let rad_w = px((min_fs * 0.56).max(9.0));
            let top_pad = px((min_fs * 0.14).max(2.0));
            let right_pad = px((min_fs * 0.12).max(2.0));
            let top_y = -(b_box.ascent + top_pad);
            let bot_y = b_box.descent.max(px(min_fs * 0.15));

            let idx_box = index.as_ref().map(|ix| {
                let ix_fs = (min_fs * 0.58).max(9.0);
                layout_node(ix, ix_fs, false, fonts, window)
            });
            let left_extra = idx_box
                .as_ref()
                .map(|ib| (ib.width - rad_w * 0.35).max(px(0.0)))
                .unwrap_or(px(0.0));

            let body_pos = PositionedBox {
                x: left_extra + rad_w + px(min_fs * 0.06),
                baseline_y: px(0.0),
                content: b_box.content,
            };
            let total_w = body_pos.x + b_box.width + right_pad;

            let idx_pos = idx_box.map(|ib| {
                let mid_y = top_y + (bot_y - top_y) * 0.42;
                Box::new(PositionedBox {
                    x: (left_extra + rad_w * 0.32 - ib.width).max(px(0.0)),
                    baseline_y: mid_y - ib.descent - px(1.0),
                    content: ib.content,
                })
            });

            MathBox {
                width: total_w,
                ascent: -top_y + stroke_w,
                descent: bot_y + stroke_w * 0.5,
                content: BoxContent::Radical {
                    left_extra,
                    rad_w,
                    top_y,
                    bot_y,
                    total_w,
                    stroke_w,
                    body: Box::new(body_pos),
                    index: idx_pos,
                },
            }
        }
        MathNode::Delimited { left, right, body } => {
            layout_delimited(left, right, body, min_fs, display, fonts, window)
        }
        MathNode::Accent { kind, body } => {
            let b_box = layout_node(body, min_fs, display, fonts, window);
            let stroke_w = px((min_fs * 0.055).clamp(1.0, 2.0));
            let is_xheight_letter = matches!(
                body.as_ref(),
                MathNode::Text { text, .. }
                    if text.chars().count() == 1
                        && text.chars().next().is_some_and(|c| {
                            matches!(
                                c,
                                'a' | 'c' | 'e' | 'g' | 'm' | 'n' | 'o' | 'p' | 'q' | 'r' | 's'
                                    | 'u' | 'v' | 'w' | 'x' | 'y' | 'z' | 'α' | 'γ' | 'ε' | 'η'
                                    | 'ι' | 'κ' | 'μ' | 'ν' | 'π' | 'ρ' | 'σ' | 'τ' | 'υ' | 'φ'
                                    | 'χ' | 'ψ' | 'ω'
                            )
                        })
            );
            let effective_ascent = if is_xheight_letter {
                (b_box.ascent * 0.66).max(px(min_fs * 0.48))
            } else {
                b_box.ascent
            };
            let extra_top = if matches!(kind, AccentKind::Underline) {
                px(0.0)
            } else {
                px((min_fs * 0.24).max(3.5))
            };
            let extra_bot = if matches!(kind, AccentKind::Underline) {
                px((min_fs * 0.22).max(3.5))
            } else {
                px(0.0)
            };
            let w = b_box.width.max(px(min_fs * 0.35));
            let children = vec![
                PositionedBox {
                    x: (w - b_box.width) * 0.5,
                    baseline_y: px(0.0),
                    content: b_box.content,
                },
                PositionedBox {
                    x: px(0.0),
                    baseline_y: px(0.0),
                    content: BoxContent::AccentDraw {
                        kind: *kind,
                        body_w: w,
                        body_ascent: effective_ascent,
                        body_descent: b_box.descent,
                        stroke_w,
                    },
                },
            ];
            MathBox {
                width: w,
                ascent: (effective_ascent + extra_top).max(b_box.ascent),
                descent: b_box.descent + extra_bot,
                content: BoxContent::Group(children),
            }
        }
        MathNode::Matrix {
            left,
            right,
            rows,
            align,
        } => layout_matrix(
            MatrixDelims {
                left,
                right,
                align: *align,
            },
            rows,
            min_fs,
            display,
            fonts,
            window,
        ),
        MathNode::Overset { over, base } => {
            let b_box = layout_node(base, min_fs, display, fonts, window);
            let o_box = layout_node(over, (min_fs * 0.68).max(9.5), false, fonts, window);
            let w = b_box.width.max(o_box.width);
            let gap = px(min_fs * 0.12);
            let o_baseline = -b_box.ascent - gap - o_box.descent;
            let children = vec![
                PositionedBox {
                    x: (w - b_box.width) * 0.5,
                    baseline_y: px(0.0),
                    content: b_box.content,
                },
                PositionedBox {
                    x: (w - o_box.width) * 0.5,
                    baseline_y: o_baseline,
                    content: o_box.content,
                },
            ];
            MathBox {
                width: w,
                ascent: (-o_baseline + o_box.ascent).max(b_box.ascent),
                descent: b_box.descent,
                content: BoxContent::Group(children),
            }
        }
        MathNode::Underset { under, base } => {
            let b_box = layout_node(base, min_fs, display, fonts, window);
            let u_box = layout_node(under, (min_fs * 0.68).max(9.5), false, fonts, window);
            let w = b_box.width.max(u_box.width);
            let gap = px(min_fs * 0.12);
            let u_baseline = b_box.descent + gap + u_box.ascent;
            let children = vec![
                PositionedBox {
                    x: (w - b_box.width) * 0.5,
                    baseline_y: px(0.0),
                    content: b_box.content,
                },
                PositionedBox {
                    x: (w - u_box.width) * 0.5,
                    baseline_y: u_baseline,
                    content: u_box.content,
                },
            ];
            MathBox {
                width: w,
                ascent: b_box.ascent,
                descent: (u_baseline + u_box.descent).max(b_box.descent),
                content: BoxContent::Group(children),
            }
        }
        MathNode::Boxed(inner) => {
            let inner_box = layout_node(inner, min_fs, display, fonts, window);
            let pad_x = px((min_fs * 0.24).max(3.5));
            let pad_y = px((min_fs * 0.18).max(2.5));
            let stroke_w = px((min_fs * 0.055).clamp(1.0, 1.8));
            let total_w = inner_box.width + pad_x * 2.0;
            let top_y = -inner_box.ascent - pad_y;
            let bot_y = inner_box.descent + pad_y;
            let children = vec![
                PositionedBox {
                    x: pad_x,
                    baseline_y: px(0.0),
                    content: inner_box.content,
                },
                PositionedBox {
                    x: px(0.0),
                    baseline_y: px(0.0),
                    content: BoxContent::BoxFrame {
                        width: total_w,
                        top_y,
                        bot_y,
                        stroke_w,
                    },
                },
            ];
            MathBox {
                width: total_w,
                ascent: -top_y + stroke_w,
                descent: bot_y + stroke_w,
                content: BoxContent::Group(children),
            }
        }
    }
}

fn layout_text_node(
    text: &str,
    style: MathTextStyle,
    font_size: f32,
    display: bool,
    fonts: &LayoutFonts,
    window: &mut Window,
) -> MathBox {
    if text.is_empty() {
        return MathBox {
            width: px(0.0),
            ascent: px(font_size * 0.7),
            descent: px(font_size * 0.2),
            content: BoxContent::Empty,
        };
    }

    if style != MathTextStyle::BinaryOp && is_big_operator_glyph(text) {
        let scale = if is_integral_glyph(text) {
            if display { 1.72 } else { 1.28 }
        } else if display {
            1.42
        } else {
            1.15
        };
        let op_fs = font_size * scale;
        let op_box = shape_atom(text, fonts.symbol.clone(), op_fs, fonts.color, window);
        let h = op_box.ascent + op_box.descent;
        let axis = math_axis_offset(font_size);
        // Center the big operator vertically on the math axis
        let shift_y = (op_box.ascent - op_box.descent) * 0.5 - axis;
        return MathBox {
            width: op_box.width + px(font_size * 0.08),
            ascent: h * 0.5 + axis,
            descent: (h * 0.5 - axis).max(px(0.0)),
            content: BoxContent::Group(vec![PositionedBox {
                x: px(font_size * 0.02),
                baseline_y: shift_y,
                content: op_box.content,
            }]),
        };
    }

    let font = match style {
        MathTextStyle::ItalicVar => {
            let mut f = fonts.serif.clone();
            f.style = FontStyle::Italic;
            f
        }
        MathTextStyle::Number | MathTextStyle::UprightOp | MathTextStyle::Punctuation => {
            fonts.serif.clone()
        }
        MathTextStyle::Symbol | MathTextStyle::Relation | MathTextStyle::BinaryOp => {
            fonts.symbol.clone()
        }
        MathTextStyle::Text => fonts.text.clone(),
        MathTextStyle::Bold | MathTextStyle::Blackboard => {
            let mut f = if style == MathTextStyle::Blackboard {
                fonts.symbol.clone()
            } else {
                fonts.serif.clone()
            };
            if style == MathTextStyle::Bold {
                f.weight = FontWeight::BOLD;
            }
            f
        }
        MathTextStyle::BoldItalic => {
            let mut f = fonts.serif.clone();
            f.weight = FontWeight::BOLD;
            f.style = FontStyle::Italic;
            f
        }
        MathTextStyle::Calligraphic => {
            let mut f = fonts.symbol.clone();
            f.style = FontStyle::Italic;
            f
        }
        MathTextStyle::Monospace => fonts.mono.clone(),
    };

    shape_atom(text, font, font_size, fonts.color, window)
}

fn layout_row(
    items: &[MathNode],
    font_size: f32,
    display: bool,
    fonts: &LayoutFonts,
    window: &mut Window,
) -> MathBox {
    let mut children: Vec<PositionedBox> = Vec::with_capacity(items.len());
    let mut x = px(0.0);
    let mut max_ascent = px(font_size * 0.65);
    let mut max_descent = px(font_size * 0.20);
    let mut prev_is_operand = false;
    let mut prev_is_func = false;

    for (ix, item) in items.iter().enumerate() {
        let next_exists = ix + 1 < items.len();
        let next_is_space = matches!(items.get(ix + 1), Some(MathNode::Space(_)));

        let (lead_space, trail_space, is_operand, is_func) = match item {
            MathNode::Space(_) => (px(0.0), px(0.0), false, false),
            MathNode::Text { text, style } => match style {
                MathTextStyle::Relation => {
                    (px(font_size * 0.26), px(font_size * 0.26), false, false)
                }
                MathTextStyle::BinaryOp => {
                    if prev_is_operand {
                        (px(font_size * 0.20), px(font_size * 0.20), false, false)
                    } else {
                        // Unary +/- (e.g. `-\infty`, `-x^2`): tight binding
                        (px(0.0), px(0.0), false, false)
                    }
                }
                MathTextStyle::Punctuation => {
                    let is_open = matches!(text.as_str(), "(" | "[" | "{");
                    let is_comma = matches!(text.as_str(), "," | ";");
                    (
                        px(0.0),
                        if is_comma && next_exists {
                            px(font_size * 0.18)
                        } else {
                            px(0.0)
                        },
                        !is_open && !is_comma,
                        false,
                    )
                }
                MathTextStyle::UprightOp => {
                    let gap = if prev_is_operand {
                        px(font_size * 0.14)
                    } else {
                        px(0.0)
                    };
                    (gap, px(font_size * 0.14), true, true)
                }
                MathTextStyle::Symbol if is_big_operator_glyph(text) => (
                    px(0.0),
                    if next_exists && !next_is_space {
                        px(font_size * 0.16)
                    } else {
                        px(0.0)
                    },
                    false,
                    false,
                ),
                _ => (
                    if prev_is_func {
                        px(font_size * 0.10)
                    } else {
                        px(0.0)
                    },
                    px(0.0),
                    true,
                    false,
                ),
            },
            MathNode::Scripts { base, .. } => {
                let is_big = matches!(
                    base.as_ref(),
                    MathNode::Text { text, .. } if is_big_operator_glyph(text)
                );
                (
                    if prev_is_func {
                        px(font_size * 0.10)
                    } else {
                        px(0.0)
                    },
                    if is_big && next_exists && !next_is_space {
                        px(font_size * 0.18)
                    } else {
                        px(0.0)
                    },
                    true,
                    false,
                )
            }
            _ => (
                if prev_is_func {
                    px(font_size * 0.10)
                } else {
                    px(0.0)
                },
                px(0.0),
                true,
                false,
            ),
        };

        x += lead_space;
        let b = layout_node(item, font_size, display, fonts, window);
        let b_w = b.width;
        max_ascent = max_ascent.max(b.ascent);
        max_descent = max_descent.max(b.descent);
        children.push(PositionedBox {
            x,
            baseline_y: px(0.0),
            content: b.content,
        });
        x += b_w + trail_space;
        prev_is_operand = is_operand;
        prev_is_func = is_func;
    }

    MathBox {
        width: x,
        ascent: max_ascent,
        descent: max_descent,
        content: BoxContent::Group(children),
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_scripts(
    base: &MathNode,
    sub: Option<&MathNode>,
    sup: Option<&MathNode>,
    limits: bool,
    font_size: f32,
    display: bool,
    fonts: &LayoutFonts,
    window: &mut Window,
) -> MathBox {
    let base_box = layout_node(base, font_size, display, fonts, window);
    let script_fs = (font_size * 0.68).max(9.5);
    let sub_box = sub.map(|s| layout_node(s, script_fs, false, fonts, window));
    let sup_box = sup.map(|s| layout_node(s, script_fs, false, fonts, window));

    if limits && display {
        let mut total_w = base_box.width;
        if let Some(sb) = &sub_box {
            total_w = total_w.max(sb.width);
        }
        if let Some(sp) = &sup_box {
            total_w = total_w.max(sp.width);
        }
        let gap = px((font_size * 0.14).max(2.0));
        let mut ascent = base_box.ascent;
        let mut descent = base_box.descent;
        let mut children = vec![PositionedBox {
            x: (total_w - base_box.width) * 0.5,
            baseline_y: px(0.0),
            content: base_box.content,
        }];
        if let Some(sp) = sup_box {
            let sp_base = -base_box.ascent - gap - sp.descent;
            ascent = ascent.max(-sp_base + sp.ascent);
            children.push(PositionedBox {
                x: (total_w - sp.width) * 0.5,
                baseline_y: sp_base,
                content: sp.content,
            });
        }
        if let Some(sb) = sub_box {
            let sb_base = base_box.descent + gap + sb.ascent;
            descent = descent.max(sb_base + sb.descent);
            children.push(PositionedBox {
                x: (total_w - sb.width) * 0.5,
                baseline_y: sb_base,
                content: sb.content,
            });
        }
        return MathBox {
            width: total_w,
            ascent,
            descent,
            content: BoxContent::Group(children),
        };
    }

    let is_int = matches!(
        base,
        MathNode::Text { text, .. } if is_integral_glyph(text)
    );
    let italic_kern = if is_int {
        px(font_size * 0.04)
    } else {
        px(font_size * 0.03)
    };
    let sub_x = if is_int {
        (base_box.width - px(font_size * 0.12)).max(px(font_size * 0.2))
    } else {
        base_box.width + italic_kern
    };
    let sup_x = base_box.width + italic_kern;

    let mut sup_baseline = if is_int {
        -(base_box.ascent - px(font_size * 0.18))
    } else {
        -(base_box.ascent * 0.52).max(px(font_size * 0.34))
    };
    let mut sub_baseline = if is_int {
        (base_box.descent - px(font_size * 0.10)).max(px(font_size * 0.25))
    } else {
        (base_box.descent * 0.55 + px(font_size * 0.22)).max(px(font_size * 0.25))
    };

    // Prevent sub and sup from colliding vertically
    if let (Some(sp), Some(sb)) = (&sup_box, &sub_box) {
        let min_gap = px(font_size * 0.12);
        let overlap = (sup_baseline + sp.descent + min_gap) - (sub_baseline - sb.ascent);
        if overlap > px(0.0) {
            sup_baseline -= overlap * 0.5;
            sub_baseline += overlap * 0.5;
        }
    }

    let mut total_w = base_box.width;
    let mut ascent = base_box.ascent;
    let mut descent = base_box.descent;
    let mut children = vec![PositionedBox {
        x: px(0.0),
        baseline_y: px(0.0),
        content: base_box.content,
    }];

    if let Some(sp) = sup_box {
        total_w = total_w.max(sup_x + sp.width);
        ascent = ascent.max(-sup_baseline + sp.ascent);
        children.push(PositionedBox {
            x: sup_x,
            baseline_y: sup_baseline,
            content: sp.content,
        });
    }
    if let Some(sb) = sub_box {
        total_w = total_w.max(sub_x + sb.width);
        descent = descent.max(sub_baseline + sb.descent);
        children.push(PositionedBox {
            x: sub_x,
            baseline_y: sub_baseline,
            content: sb.content,
        });
    }

    MathBox {
        width: total_w,
        ascent,
        descent,
        content: BoxContent::Group(children),
    }
}

fn layout_delimited(
    left: &str,
    right: &str,
    body: &MathNode,
    font_size: f32,
    display: bool,
    fonts: &LayoutFonts,
    window: &mut Window,
) -> MathBox {
    let body_box = layout_node(body, font_size, display, fonts, window);
    let total_h = body_box.ascent + body_box.descent;
    let use_stretched = total_h > px(font_size * 1.48);

    let l_box = if left.is_empty() {
        None
    } else if use_stretched {
        let w = px(delim_width(left, font_size));
        Some(MathBox {
            width: w,
            ascent: body_box.ascent + px(2.0),
            descent: body_box.descent + px(2.0),
            content: BoxContent::StretchedDelim {
                delim: left.to_string(),
                top_y: -(body_box.ascent + px(2.0)),
                bot_y: body_box.descent + px(2.0),
                width: w,
                stroke_w: px((font_size * 0.058).clamp(1.1, 2.0)),
            },
        })
    } else {
        Some(shape_atom(
            left,
            fonts.serif.clone(),
            font_size,
            fonts.color,
            window,
        ))
    };

    let r_box = if right.is_empty() {
        None
    } else if use_stretched {
        let w = px(delim_width(right, font_size));
        Some(MathBox {
            width: w,
            ascent: body_box.ascent + px(2.0),
            descent: body_box.descent + px(2.0),
            content: BoxContent::StretchedDelim {
                delim: right.to_string(),
                top_y: -(body_box.ascent + px(2.0)),
                bot_y: body_box.descent + px(2.0),
                width: w,
                stroke_w: px((font_size * 0.058).clamp(1.1, 2.0)),
            },
        })
    } else {
        Some(shape_atom(
            right,
            fonts.serif.clone(),
            font_size,
            fonts.color,
            window,
        ))
    };

    let mut x = px(0.0);
    let mut ascent = body_box.ascent;
    let mut descent = body_box.descent;
    let mut children = Vec::with_capacity(3);
    let gap = px(font_size * 0.06);

    if let Some(lb) = l_box {
        ascent = ascent.max(lb.ascent);
        descent = descent.max(lb.descent);
        let lw = lb.width;
        children.push(PositionedBox {
            x,
            baseline_y: px(0.0),
            content: lb.content,
        });
        x += lw + gap;
    }

    let bw = body_box.width;
    children.push(PositionedBox {
        x,
        baseline_y: px(0.0),
        content: body_box.content,
    });
    x += bw;

    if let Some(rb) = r_box {
        x += gap;
        ascent = ascent.max(rb.ascent);
        descent = descent.max(rb.descent);
        let rw = rb.width;
        children.push(PositionedBox {
            x,
            baseline_y: px(0.0),
            content: rb.content,
        });
        x += rw;
    }

    MathBox {
        width: x,
        ascent,
        descent,
        content: BoxContent::Group(children),
    }
}

/// 矩阵布局的左右定界符与对齐配置。
struct MatrixDelims<'a> {
    left: &'a str,
    right: &'a str,
    align: MatrixAlign,
}

fn layout_matrix(
    delims: MatrixDelims<'_>,
    rows: &[Vec<MathNode>],
    font_size: f32,
    display: bool,
    fonts: &LayoutFonts,
    window: &mut Window,
) -> MathBox {
    let MatrixDelims { left, right, align } = delims;
    let cell_fs = if display {
        (font_size * 0.92).max(11.0)
    } else {
        (font_size * 0.80).max(10.0)
    };
    let num_cols = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
    let mut col_widths = vec![px(0.0); num_cols];
    let mut row_boxes: Vec<Vec<MathBox>> = Vec::with_capacity(rows.len());
    let mut row_ascents = Vec::with_capacity(rows.len());
    let mut row_descents = Vec::with_capacity(rows.len());

    for row in rows {
        let mut r_boxes = Vec::with_capacity(row.len());
        let mut ra = px(cell_fs * 0.72);
        let mut rd = px(cell_fs * 0.25);
        for (c_ix, cell) in row.iter().enumerate() {
            let cb = layout_node(cell, cell_fs, display, fonts, window);
            col_widths[c_ix] = col_widths[c_ix].max(cb.width);
            ra = ra.max(cb.ascent);
            rd = rd.max(cb.descent);
            r_boxes.push(cb);
        }
        row_boxes.push(r_boxes);
        row_ascents.push(ra);
        row_descents.push(rd);
    }

    let gap_after_col = |c_ix: usize| -> Pixels {
        match align {
            MatrixAlign::AlignedPairs => {
                if c_ix.is_multiple_of(2) {
                    px(font_size * 0.14)
                } else {
                    px(font_size * 1.05)
                }
            }
            _ => px(font_size * 0.75),
        }
    };
    let row_gap = px(font_size * 0.36);
    let mut grid_w = px(0.0);
    for (c_ix, w) in col_widths.iter().copied().enumerate() {
        grid_w += w;
        if c_ix + 1 < num_cols {
            grid_w += gap_after_col(c_ix);
        }
    }
    let mut total_h = px(0.0);
    for i in 0..row_boxes.len() {
        total_h += row_ascents[i] + row_descents[i];
        if i + 1 < row_boxes.len() {
            total_h += row_gap;
        }
    }

    let axis = math_axis_offset(font_size);
    let top_y = -axis - total_h * 0.5;
    let bot_y = -axis + total_h * 0.5;

    let mut cur_y = top_y;
    let mut grid_children = Vec::new();
    for (r_ix, r_boxes) in row_boxes.into_iter().enumerate() {
        let ra = row_ascents[r_ix];
        let rd = row_descents[r_ix];
        let row_baseline = cur_y + ra;
        let mut cx = px(0.0);
        for (c_ix, cb) in r_boxes.into_iter().enumerate() {
            let cell_x = match align {
                MatrixAlign::Left => cx,
                MatrixAlign::Center => cx + (col_widths[c_ix] - cb.width) * 0.5,
                MatrixAlign::AlignedPairs => {
                    if c_ix.is_multiple_of(2) {
                        cx + (col_widths[c_ix] - cb.width)
                    } else {
                        cx
                    }
                }
            };
            grid_children.push(PositionedBox {
                x: cell_x,
                baseline_y: row_baseline,
                content: cb.content,
            });
            cx += col_widths[c_ix] + gap_after_col(c_ix);
        }
        cur_y += ra + rd + row_gap;
    }

    let pad = px(font_size * 0.14);
    let stroke_w = px((font_size * 0.058).clamp(1.1, 2.0));
    let mut out_children = Vec::new();
    let mut x = px(0.0);

    if !left.is_empty() {
        let lw = px(delim_width(left, font_size));
        out_children.push(PositionedBox {
            x,
            baseline_y: px(0.0),
            content: BoxContent::StretchedDelim {
                delim: left.to_string(),
                top_y: top_y - px(2.0),
                bot_y: bot_y + px(2.0),
                width: lw,
                stroke_w,
            },
        });
        x += lw + pad;
    }

    out_children.push(PositionedBox {
        x,
        baseline_y: px(0.0),
        content: BoxContent::Group(grid_children),
    });
    x += grid_w;

    if !right.is_empty() {
        x += pad;
        let rw = px(delim_width(right, font_size));
        out_children.push(PositionedBox {
            x,
            baseline_y: px(0.0),
            content: BoxContent::StretchedDelim {
                delim: right.to_string(),
                top_y: top_y - px(2.0),
                bot_y: bot_y + px(2.0),
                width: rw,
                stroke_w,
            },
        });
        x += rw;
    }

    MathBox {
        width: x,
        ascent: (-top_y + px(2.0)).max(px(font_size * 0.7)),
        descent: (bot_y + px(2.0)).max(px(font_size * 0.25)),
        content: BoxContent::Group(out_children),
    }
}

fn delim_width(delim: &str, font_size: f32) -> f32 {
    match delim {
        "|" => (font_size * 0.24).max(4.0),
        "‖" => (font_size * 0.40).max(7.0),
        "{" | "}" => (font_size * 0.46).max(8.0),
        _ => (font_size * 0.40).max(7.0),
    }
}

fn paint_content(
    content: &BoxContent,
    x: Pixels,
    baseline_y: Pixels,
    color: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    match content {
        BoxContent::Empty => {}
        BoxContent::Glyph(shaped) => {
            let line_h = shaped.ascent + shaped.descent;
            let origin = point(x, baseline_y - shaped.ascent);
            let _ = shaped.paint(origin, line_h, window, cx);
        }
        BoxContent::Group(children) => {
            for ch in children {
                paint_content(
                    &ch.content,
                    x + ch.x,
                    baseline_y + ch.baseline_y,
                    color,
                    window,
                    cx,
                );
            }
        }
        BoxContent::Rule { width, height } => {
            window.paint_quad(fill(
                Bounds::new(point(x, baseline_y), size(*width, *height)),
                color,
            ));
        }
        BoxContent::Radical {
            left_extra,
            rad_w,
            top_y,
            bot_y,
            total_w,
            stroke_w,
            body,
            index,
        } => {
            let h = *bot_y - *top_y;
            let mut pb = PathBuilder::stroke(*stroke_w);
            let y_top = baseline_y + *top_y + *stroke_w * 0.5;
            let y_bot = baseline_y + *bot_y;
            let rx = x + *left_extra;
            let x0 = rx + px(1.0);
            pb.move_to(point(x0, baseline_y + *top_y + h * 0.58));
            pb.line_to(point(x0 + *rad_w * 0.22, baseline_y + *top_y + h * 0.50));
            pb.line_to(point(x0 + *rad_w * 0.48, y_bot));
            pb.line_to(point(rx + *rad_w, y_top));
            pb.line_to(point(x + *total_w, y_top));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }

            if let Some(ix) = index {
                paint_content(
                    &ix.content,
                    x + ix.x,
                    baseline_y + ix.baseline_y,
                    color,
                    window,
                    cx,
                );
            }
            paint_content(
                &body.content,
                x + body.x,
                baseline_y + body.baseline_y,
                color,
                window,
                cx,
            );
        }
        BoxContent::StretchedDelim {
            delim,
            top_y,
            bot_y,
            width,
            stroke_w,
        } => {
            let yt = baseline_y + *top_y;
            let yb = baseline_y + *bot_y;
            let ym = (yt + yb) * 0.5;
            let mut pb = PathBuilder::stroke(*stroke_w);
            match delim.as_str() {
                "(" => {
                    let xr = x + *width * 0.85;
                    let xl = x + *width * 0.25;
                    pb.move_to(point(xr, yt));
                    pb.curve_to(point(xr, yb), point(xl, ym));
                }
                ")" => {
                    let xl = x + *width * 0.15;
                    let xr = x + *width * 0.75;
                    pb.move_to(point(xl, yt));
                    pb.curve_to(point(xl, yb), point(xr, ym));
                }
                "[" => {
                    let xr = x + *width * 0.85;
                    let xl = x + *width * 0.28;
                    pb.move_to(point(xr, yt));
                    pb.line_to(point(xl, yt));
                    pb.line_to(point(xl, yb));
                    pb.line_to(point(xr, yb));
                }
                "]" => {
                    let xl = x + *width * 0.15;
                    let xr = x + *width * 0.72;
                    pb.move_to(point(xl, yt));
                    pb.line_to(point(xr, yt));
                    pb.line_to(point(xr, yb));
                    pb.line_to(point(xl, yb));
                }
                "{" => {
                    let xr = x + *width * 0.88;
                    let xm = x + *width * 0.50;
                    let xl = x + *width * 0.14;
                    pb.move_to(point(xr, yt));
                    pb.curve_to(point(xm, yt + (ym - yt) * 0.28), point(xm, yt));
                    pb.line_to(point(xm, ym - px(4.0)));
                    pb.curve_to(point(xl, ym), point(xm, ym));
                    pb.curve_to(point(xm, ym + px(4.0)), point(xm, ym));
                    pb.line_to(point(xm, yb - (yb - ym) * 0.28));
                    pb.curve_to(point(xr, yb), point(xm, yb));
                }
                "}" => {
                    let xl = x + *width * 0.12;
                    let xm = x + *width * 0.50;
                    let xr = x + *width * 0.86;
                    pb.move_to(point(xl, yt));
                    pb.curve_to(point(xm, yt + (ym - yt) * 0.28), point(xm, yt));
                    pb.line_to(point(xm, ym - px(4.0)));
                    pb.curve_to(point(xr, ym), point(xm, ym));
                    pb.curve_to(point(xm, ym + px(4.0)), point(xm, ym));
                    pb.line_to(point(xm, yb - (yb - ym) * 0.28));
                    pb.curve_to(point(xl, yb), point(xm, yb));
                }
                "⟨" | "<" => {
                    let xr = x + *width * 0.86;
                    let xl = x + *width * 0.16;
                    pb.move_to(point(xr, yt));
                    pb.line_to(point(xl, ym));
                    pb.line_to(point(xr, yb));
                }
                "⟩" | ">" => {
                    let xl = x + *width * 0.14;
                    let xr = x + *width * 0.84;
                    pb.move_to(point(xl, yt));
                    pb.line_to(point(xr, ym));
                    pb.line_to(point(xl, yb));
                }
                "⌊" => {
                    let xl = x + *width * 0.28;
                    let xr = x + *width * 0.85;
                    pb.move_to(point(xl, yt));
                    pb.line_to(point(xl, yb));
                    pb.line_to(point(xr, yb));
                }
                "⌋" => {
                    let xl = x + *width * 0.15;
                    let xr = x + *width * 0.72;
                    pb.move_to(point(xr, yt));
                    pb.line_to(point(xr, yb));
                    pb.line_to(point(xl, yb));
                }
                "⌈" => {
                    let xl = x + *width * 0.28;
                    let xr = x + *width * 0.85;
                    pb.move_to(point(xr, yt));
                    pb.line_to(point(xl, yt));
                    pb.line_to(point(xl, yb));
                }
                "⌉" => {
                    let xl = x + *width * 0.15;
                    let xr = x + *width * 0.72;
                    pb.move_to(point(xl, yt));
                    pb.line_to(point(xr, yt));
                    pb.line_to(point(xr, yb));
                }
                "/" => {
                    let xl = x + *width * 0.18;
                    let xr = x + *width * 0.82;
                    pb.move_to(point(xr, yt));
                    pb.line_to(point(xl, yb));
                }
                "\\" => {
                    let xl = x + *width * 0.18;
                    let xr = x + *width * 0.82;
                    pb.move_to(point(xl, yt));
                    pb.line_to(point(xr, yb));
                }
                "‖" => {
                    let x1 = x + *width * 0.34;
                    let x2 = x + *width * 0.66;
                    pb.move_to(point(x1, yt));
                    pb.line_to(point(x1, yb));
                    pb.move_to(point(x2, yt));
                    pb.line_to(point(x2, yb));
                }
                _ => {
                    let xm = x + *width * 0.50;
                    pb.move_to(point(xm, yt));
                    pb.line_to(point(xm, yb));
                }
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        }
        BoxContent::AccentDraw {
            kind,
            body_w,
            body_ascent,
            body_descent,
            stroke_w,
        } => {
            let ay = baseline_y - *body_ascent - px(2.5);
            match kind {
                AccentKind::Bar | AccentKind::Overline => {
                    window.paint_quad(fill(
                        Bounds::new(point(x, ay), size(*body_w, *stroke_w)),
                        color,
                    ));
                }
                AccentKind::Underline => {
                    let uy = baseline_y + *body_descent + px(2.0);
                    window.paint_quad(fill(
                        Bounds::new(point(x, uy), size(*body_w, *stroke_w)),
                        color,
                    ));
                }
                AccentKind::Hat | AccentKind::WideHat => {
                    let hw = if matches!(kind, AccentKind::WideHat) {
                        *body_w
                    } else {
                        (*body_w).min(px(12.0))
                    };
                    let sx = x + (*body_w - hw) * 0.5;
                    let mut pb = PathBuilder::stroke(*stroke_w);
                    pb.move_to(point(sx, ay));
                    pb.line_to(point(sx + hw * 0.5, ay - px(3.5)));
                    pb.line_to(point(sx + hw, ay));
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, color);
                    }
                }
                AccentKind::Tilde | AccentKind::WideTilde => {
                    let tw = if matches!(kind, AccentKind::WideTilde) {
                        *body_w
                    } else {
                        (*body_w).min(px(12.0))
                    };
                    let sx = x + (*body_w - tw) * 0.5;
                    let mut pb = PathBuilder::stroke(*stroke_w);
                    pb.move_to(point(sx, ay - px(1.0)));
                    pb.cubic_bezier_to(
                        point(sx + tw, ay - px(1.0)),
                        point(sx + tw * 0.33, ay - px(4.5)),
                        point(sx + tw * 0.66, ay + px(2.5)),
                    );
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, color);
                    }
                }
                AccentKind::VecArrow => {
                    let mut pb = PathBuilder::stroke(*stroke_w);
                    let vy = ay - px(1.5);
                    pb.move_to(point(x, vy));
                    pb.line_to(point(x + *body_w, vy));
                    pb.move_to(point(x + *body_w - px(3.5), vy - px(2.5)));
                    pb.line_to(point(x + *body_w, vy));
                    pb.line_to(point(x + *body_w - px(3.5), vy + px(2.5)));
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, color);
                    }
                }
                AccentKind::Dot => {
                    let r = (*stroke_w * 1.6).max(px(2.0));
                    window.paint_quad(fill(
                        Bounds::new(point(x + *body_w * 0.5 - r * 0.5, ay - r), size(r, r)),
                        color,
                    ));
                }
                AccentKind::Ddot => {
                    let r = (*stroke_w * 1.5).max(px(2.0));
                    let cx = x + *body_w * 0.5;
                    window.paint_quad(fill(
                        Bounds::new(point(cx - r * 1.4, ay - r), size(r, r)),
                        color,
                    ));
                    window.paint_quad(fill(
                        Bounds::new(point(cx + r * 0.4, ay - r), size(r, r)),
                        color,
                    ));
                }
            }
        }
        BoxContent::BoxFrame {
            width,
            top_y,
            bot_y,
            stroke_w,
        } => {
            let yt = baseline_y + *top_y;
            let yb = baseline_y + *bot_y;
            let h = (yb - yt).max(*stroke_w);
            window.paint_quad(fill(
                Bounds::new(point(x, yt), size(*width, *stroke_w)),
                color,
            ));
            window.paint_quad(fill(
                Bounds::new(point(x, yb - *stroke_w), size(*width, *stroke_w)),
                color,
            ));
            window.paint_quad(fill(Bounds::new(point(x, yt), size(*stroke_w, h)), color));
            window.paint_quad(fill(
                Bounds::new(point(x + *width - *stroke_w, yt), size(*stroke_w, h)),
                color,
            ));
        }
    }
}
