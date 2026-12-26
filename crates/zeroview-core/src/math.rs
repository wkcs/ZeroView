#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathTextStyle {
    ItalicVar,
    Number,
    UprightOp,
    Symbol,
    Relation,
    BinaryOp,
    Punctuation,
    Text,
    Bold,
    BoldItalic,
    Blackboard,
    Calligraphic,
    Monospace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccentKind {
    Hat,
    WideHat,
    Bar,
    Overline,
    Underline,
    VecArrow,
    Tilde,
    WideTilde,
    Dot,
    Ddot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixAlign {
    Center,
    Left,
    /// LaTeX `align` / `aligned` / `split` 列对齐：奇数列右对齐、偶数列左对齐（`r l r l`）。
    AlignedPairs,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MathNode {
    Row(Vec<MathNode>),
    Text {
        text: String,
        style: MathTextStyle,
    },
    /// Horizontal space in `em` units.
    Space(f32),
    Frac {
        num: Box<MathNode>,
        den: Box<MathNode>,
        has_bar: bool,
    },
    Sqrt {
        index: Option<Box<MathNode>>,
        body: Box<MathNode>,
    },
    Scripts {
        base: Box<MathNode>,
        sub: Option<Box<MathNode>>,
        sup: Option<Box<MathNode>>,
        limits: bool,
    },
    Delimited {
        left: String,
        right: String,
        body: Box<MathNode>,
    },
    Accent {
        kind: AccentKind,
        body: Box<MathNode>,
    },
    Matrix {
        left: String,
        right: String,
        rows: Vec<Vec<MathNode>>,
        align: MatrixAlign,
    },
    Overset {
        over: Box<MathNode>,
        base: Box<MathNode>,
    },
    Underset {
        under: Box<MathNode>,
        base: Box<MathNode>,
    },
    /// `\boxed{...}` 边框公式。
    Boxed(Box<MathNode>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Command(String),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Caret,
    Underscore,
    Ampersand,
    Tilde,
    Prime,
    Char(char),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SpannedToken {
    token: Token,
    start: usize,
    end: usize,
}

fn tokenize(input: &str) -> Vec<SpannedToken> {
    let mut tokens = Vec::new();
    let mut it = input.char_indices().peekable();
    while let Some((start, c)) = it.next() {
        let mut end = start + c.len_utf8();
        let token = match c {
            '\\' => {
                if let Some(&(next_idx, next)) = it.peek() {
                    if next.is_ascii_alphabetic() {
                        let mut cmd = String::new();
                        while let Some(&(ch_idx, ch)) = it.peek() {
                            if ch.is_ascii_alphabetic() {
                                cmd.push(ch);
                                end = ch_idx + ch.len_utf8();
                                it.next();
                            } else {
                                break;
                            }
                        }
                        Token::Command(cmd)
                    } else {
                        it.next();
                        end = next_idx + next.len_utf8();
                        Token::Command(next.to_string())
                    }
                } else {
                    continue;
                }
            }
            '{' => Token::LBrace,
            '}' => Token::RBrace,
            '[' => Token::LBracket,
            ']' => Token::RBracket,
            '(' => Token::LParen,
            ')' => Token::RParen,
            '^' => Token::Caret,
            '_' => Token::Underscore,
            '&' => Token::Ampersand,
            '~' => Token::Tilde,
            '\'' => Token::Prime,
            ch if ch.is_whitespace() => continue,
            ch => Token::Char(ch),
        };
        tokens.push(SpannedToken { token, start, end });
    }
    tokens
}

/// LaTeX 解析最大嵌套深度：超过后改为迭代跳过，
/// 防止畸形或恶意深层嵌套输入（如数万层花括号、`\sqrt` 链）递归展开导致栈溢出。
/// 取值需兼顾调试构建下较宽的递归栈帧，32 层已覆盖正常排版公式的嵌套层级。
pub const MAX_MATH_PARSE_DEPTH: usize = 32;

pub fn parse_latex_math(input: &str) -> MathNode {
    let tokens = tokenize(input);
    // 顶层多行公式支持：`$$a = 1 \\ b = 2$$`（在 brace/env 深度 0 处按 `\\` 拆分为垂直堆叠行）
    let mut top_rows: Vec<Vec<SpannedToken>> = Vec::new();
    let mut cur: Vec<SpannedToken> = Vec::new();
    let mut brace_depth = 0usize;
    let mut env_depth = 0usize;
    let mut has_top_break = false;
    let mut i = 0usize;
    while i < tokens.len() {
        match &tokens[i].token {
            Token::LBrace => {
                brace_depth += 1;
                cur.push(tokens[i].clone());
            }
            Token::RBrace => {
                brace_depth = brace_depth.saturating_sub(1);
                cur.push(tokens[i].clone());
            }
            Token::Command(c) if c == "begin" => {
                env_depth += 1;
                cur.push(tokens[i].clone());
            }
            Token::Command(c) if c == "end" => {
                env_depth = env_depth.saturating_sub(1);
                cur.push(tokens[i].clone());
            }
            Token::Command(c) if c == "\\" && brace_depth == 0 && env_depth == 0 => {
                has_top_break = true;
                top_rows.push(std::mem::take(&mut cur));
                // 跳过可选行距参数 `[4pt]`
                if matches!(tokens.get(i + 1).map(|t| &t.token), Some(Token::LBracket)) {
                    i += 1;
                    while i < tokens.len() && !matches!(tokens[i].token, Token::RBracket) {
                        i += 1;
                    }
                }
            }
            _ => cur.push(tokens[i].clone()),
        }
        i += 1;
    }
    if has_top_break {
        if !cur.is_empty() {
            top_rows.push(cur);
        }
        let rows: Vec<Vec<MathNode>> = top_rows
            .into_iter()
            .filter(|r| !r.is_empty())
            .map(|row_tokens| {
                let mut p = Parser {
                    tokens: &row_tokens,
                    pos: 0,
                    raw: input,
                    depth: 0,
                };
                vec![p.parse_sequence(StopMode::End)]
            })
            .collect();
        if rows.len() > 1 {
            return MathNode::Matrix {
                left: String::new(),
                right: String::new(),
                rows,
                align: MatrixAlign::Center,
            };
        }
    }

    let mut p = Parser {
        tokens: &tokens,
        pos: 0,
        raw: input,
        depth: 0,
    };
    p.parse_sequence(StopMode::End)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopMode {
    End,
    RBrace,
    RightDelim,
    EndEnv,
}

struct Parser<'a> {
    tokens: &'a [SpannedToken],
    pos: usize,
    raw: &'a str,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos).map(|st| &st.token)
    }

    fn next(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).map(|st| st.token.clone());
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    /// 超过嵌套深度上限时，迭代消费当前分组剩余 token（不再递归展开）。
    fn skip_to_stop(&mut self, stop: StopMode) {
        let mut brace_nesting = 0usize;
        while let Some(tok) = self.peek().cloned() {
            match tok {
                Token::LBrace => {
                    brace_nesting += 1;
                    self.pos += 1;
                }
                Token::RBrace => {
                    self.pos += 1;
                    if stop == StopMode::RBrace {
                        if brace_nesting == 0 {
                            break;
                        }
                        brace_nesting -= 1;
                    }
                }
                Token::Command(ref c)
                    if brace_nesting == 0
                        && ((c == "right" && stop == StopMode::RightDelim)
                            || (c == "end" && stop == StopMode::EndEnv)) =>
                {
                    break;
                }
                Token::Ampersand if brace_nesting == 0 && stop == StopMode::EndEnv => {
                    break;
                }
                Token::Command(ref c)
                    if brace_nesting == 0 && stop == StopMode::EndEnv && c == "\\" =>
                {
                    break;
                }
                _ => self.pos += 1,
            }
        }
    }

    fn parse_sequence(&mut self, stop: StopMode) -> MathNode {
        if self.depth >= MAX_MATH_PARSE_DEPTH {
            self.skip_to_stop(stop);
            return MathNode::Row(Vec::new());
        }
        self.depth += 1;
        let node = self.parse_sequence_inner(stop);
        self.depth -= 1;
        node
    }

    fn parse_sequence_inner(&mut self, stop: StopMode) -> MathNode {
        let mut items: Vec<MathNode> = Vec::new();
        while let Some(tok) = self.peek().cloned() {
            match tok {
                Token::RBrace if stop == StopMode::RBrace => {
                    self.pos += 1;
                    break;
                }
                Token::RBrace => {
                    // 忽略多余未配对的 `}`，避免静默截断后续整段公式。
                    self.pos += 1;
                    continue;
                }
                Token::Command(ref c)
                    if !items.is_empty() && matches!(c.as_str(), "choose" | "over" | "atop") =>
                {
                    let op = c.clone();
                    self.pos += 1;
                    let num = simplify_row(items);
                    let den = self.parse_sequence(stop);
                    let frac = MathNode::Frac {
                        num: Box::new(num),
                        den: Box::new(den),
                        has_bar: op == "over",
                    };
                    return if op == "choose" {
                        MathNode::Delimited {
                            left: "(".into(),
                            right: ")".into(),
                            body: Box::new(frac),
                        }
                    } else {
                        frac
                    };
                }
                Token::Command(ref c) if c == "right" && stop == StopMode::RightDelim => {
                    break;
                }
                Token::Command(ref c) if c == "end" && stop == StopMode::EndEnv => {
                    break;
                }
                Token::Ampersand if stop == StopMode::EndEnv => {
                    break;
                }
                Token::Command(ref c) if c == "\\" && stop == StopMode::EndEnv => {
                    break;
                }
                _ => {}
            }

            let atom = self.parse_atom_with_scripts();
            if let Some(a) = atom {
                items.push(a);
            }
        }
        simplify_row(items)
    }

    fn parse_atom_with_scripts(&mut self) -> Option<MathNode> {
        let mut base = self.parse_atom()?;
        let mut sub: Option<MathNode> = None;
        let mut sup: Option<MathNode> = None;
        let mut prime_count = 0usize;
        let mut limits_override: Option<bool> = None;

        loop {
            match self.peek() {
                Some(Token::Command(c)) if c == "limits" => {
                    self.pos += 1;
                    limits_override = Some(true);
                }
                Some(Token::Command(c)) if c == "nolimits" => {
                    self.pos += 1;
                    limits_override = Some(false);
                }
                Some(Token::Prime) => {
                    self.pos += 1;
                    prime_count += 1;
                }
                Some(Token::Underscore) => {
                    self.pos += 1;
                    let arg = self.parse_script_arg();
                    sub = Some(arg);
                }
                Some(Token::Caret) => {
                    self.pos += 1;
                    let arg = self.parse_script_arg();
                    sup = Some(arg);
                }
                _ => break,
            }
        }

        if prime_count > 0 {
            let primes: String = "′".repeat(prime_count);
            let prime_node = MathNode::Text {
                text: primes,
                style: MathTextStyle::Symbol,
            };
            sup = Some(match sup {
                Some(s) => simplify_row(vec![prime_node, s]),
                None => prime_node,
            });
        }

        if sub.is_some() || sup.is_some() {
            let default_limits = matches!(
                &base,
                MathNode::Text { text, .. }
                    if matches!(
                        text.as_str(),
                        "∑" | "∏" | "∐" | "⋃" | "⋂" | "⋁" | "⋀" | "⨁" | "⨂"
                            | "lim" | "limsup" | "liminf" | "sup" | "inf"
                            | "max" | "min" | "argmax" | "argmin"
                    )
            );
            let limits = limits_override.unwrap_or(default_limits);
            base = MathNode::Scripts {
                base: Box::new(base),
                sub: sub.map(Box::new),
                sup: sup.map(Box::new),
                limits,
            };
        }

        Some(base)
    }

    fn parse_script_arg(&mut self) -> MathNode {
        self.parse_arg().unwrap_or(MathNode::Row(Vec::new()))
    }

    fn parse_arg(&mut self) -> Option<MathNode> {
        match self.peek().cloned() {
            Some(Token::LBrace) => {
                self.pos += 1;
                Some(self.parse_sequence(StopMode::RBrace))
            }
            Some(_) => self.parse_atom(),
            None => None,
        }
    }

    fn parse_raw_group_text(&mut self) -> String {
        match self.peek().cloned() {
            Some(Token::LBrace) => {
                self.pos += 1;
                let mut out = String::new();
                let mut depth = 1usize;
                while let Some(t) = self.next() {
                    match t {
                        Token::LBrace => {
                            depth += 1;
                            out.push('{');
                        }
                        Token::RBrace => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                            out.push('}');
                        }
                        Token::Command(c) => {
                            if let Some(sym) = lookup_symbol(&c) {
                                out.push_str(sym);
                            } else if c == " " || c == "," {
                                out.push(' ');
                            } else {
                                out.push_str(&c);
                            }
                        }
                        Token::LBracket => out.push('['),
                        Token::RBracket => out.push(']'),
                        Token::LParen => out.push('('),
                        Token::RParen => out.push(')'),
                        Token::Tilde => out.push(' '),
                        Token::Prime => out.push('\''),
                        Token::Char(ch) => out.push(ch),
                        Token::Caret => out.push('^'),
                        Token::Underscore => out.push('_'),
                        Token::Ampersand => out.push('&'),
                    }
                }
                out
            }
            Some(Token::Command(c)) => {
                self.pos += 1;
                lookup_symbol(&c).unwrap_or(&c).to_string()
            }
            Some(Token::Char(ch)) => {
                self.pos += 1;
                ch.to_string()
            }
            _ => String::new(),
        }
    }

    fn parse_optional_bracket(&mut self) -> Option<MathNode> {
        if !matches!(self.peek(), Some(Token::LBracket)) {
            return None;
        }
        self.pos += 1;
        let mut items = Vec::new();
        while let Some(tok) = self.peek().cloned() {
            if tok == Token::RBracket {
                self.pos += 1;
                break;
            }
            if let Some(a) = self.parse_atom_with_scripts() {
                items.push(a);
            }
        }
        Some(simplify_row(items))
    }

    fn parse_delimiter(&mut self) -> String {
        match self.next() {
            Some(Token::Char('.')) => String::new(),
            Some(Token::LParen) => "(".to_string(),
            Some(Token::RParen) => ")".to_string(),
            Some(Token::LBracket) => "[".to_string(),
            Some(Token::RBracket) => "]".to_string(),
            Some(Token::Char('|')) => "|".to_string(),
            Some(Token::Char('/')) => "/".to_string(),
            Some(Token::Command(c)) => match c.as_str() {
                "{" | "lbrace" => "{".to_string(),
                "}" | "rbrace" => "}".to_string(),
                "|" | "Vert" | "lVert" | "rVert" => "‖".to_string(),
                "lvert" | "rvert" | "vert" => "|".to_string(),
                "langle" => "⟨".to_string(),
                "rangle" => "⟩".to_string(),
                "lfloor" => "⌊".to_string(),
                "rfloor" => "⌋".to_string(),
                "lceil" => "⌈".to_string(),
                "rceil" => "⌉".to_string(),
                "." => String::new(),
                _ => c,
            },
            Some(Token::Char(ch)) => ch.to_string(),
            _ => String::new(),
        }
    }

    fn parse_atom(&mut self) -> Option<MathNode> {
        if self.depth >= MAX_MATH_PARSE_DEPTH {
            // 超限后消费当前 token 并返回占位节点，由上层循环继续推进，避免无限递归。
            let _ = self.next();
            return Some(MathNode::Text {
                text: "…".into(),
                style: MathTextStyle::Punctuation,
            });
        }
        self.depth += 1;
        let node = self.parse_atom_inner();
        self.depth -= 1;
        node
    }

    fn parse_atom_inner(&mut self) -> Option<MathNode> {
        let tok = self.next()?;
        match tok {
            Token::LBrace => Some(self.parse_sequence(StopMode::RBrace)),
            Token::RBrace => None,
            Token::LBracket => Some(MathNode::Text {
                text: "[".into(),
                style: MathTextStyle::Punctuation,
            }),
            Token::RBracket => Some(MathNode::Text {
                text: "]".into(),
                style: MathTextStyle::Punctuation,
            }),
            Token::LParen => Some(MathNode::Text {
                text: "(".into(),
                style: MathTextStyle::Punctuation,
            }),
            Token::RParen => Some(MathNode::Text {
                text: ")".into(),
                style: MathTextStyle::Punctuation,
            }),
            Token::Tilde => Some(MathNode::Space(0.28)),
            Token::Prime => Some(MathNode::Text {
                text: "′".into(),
                style: MathTextStyle::Symbol,
            }),
            Token::Ampersand => Some(MathNode::Space(0.5)),
            Token::Caret | Token::Underscore => Some(MathNode::Row(Vec::new())),
            Token::Char(ch) => Some(classify_char(ch)),
            Token::Command(cmd) => self.parse_command(&cmd),
        }
    }

    fn parse_command(&mut self, cmd: &str) -> Option<MathNode> {
        match cmd {
            "," => Some(MathNode::Space(0.18)),
            ":" | ">" => Some(MathNode::Space(0.24)),
            ";" => Some(MathNode::Space(0.30)),
            "!" => Some(MathNode::Space(-0.14)),
            " " => Some(MathNode::Space(0.26)),
            "quad" => Some(MathNode::Space(1.0)),
            "qquad" => Some(MathNode::Space(2.0)),
            "\\" | "newline" => Some(MathNode::Space(0.5)),
            "frac" | "dfrac" | "tfrac" => {
                let num = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                let den = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                Some(MathNode::Frac {
                    num: Box::new(num),
                    den: Box::new(den),
                    has_bar: true,
                })
            }
            "binom" | "dbinom" | "tbinom" | "choose" => {
                let num = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                let den = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                Some(MathNode::Delimited {
                    left: "(".into(),
                    right: ")".into(),
                    body: Box::new(MathNode::Frac {
                        num: Box::new(num),
                        den: Box::new(den),
                        has_bar: false,
                    }),
                })
            }
            "sqrt" => {
                let index = self.parse_optional_bracket().map(Box::new);
                let body = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                Some(MathNode::Sqrt {
                    index,
                    body: Box::new(body),
                })
            }
            "left" => {
                let left = self.parse_delimiter();
                let body = self.parse_sequence(StopMode::RightDelim);
                let right = if matches!(self.peek(), Some(Token::Command(c)) if c == "right") {
                    self.pos += 1;
                    self.parse_delimiter()
                } else {
                    String::new()
                };
                Some(MathNode::Delimited {
                    left,
                    right,
                    body: Box::new(body),
                })
            }
            "right" => {
                let right = self.parse_delimiter();
                Some(MathNode::Text {
                    text: right,
                    style: MathTextStyle::Punctuation,
                })
            }
            "bigl" | "Bigl" | "biggl" | "Biggl" | "bigr" | "Bigr" | "biggr" | "Biggr" | "big"
            | "Big" | "bigg" | "Bigg" => {
                let delim = self.parse_delimiter();
                Some(MathNode::Text {
                    text: delim,
                    style: MathTextStyle::Punctuation,
                })
            }
            "begin" => {
                let env = self.parse_raw_group_text();
                let (left, right, align) = match env.as_str() {
                    "pmatrix" => ("(".into(), ")".into(), MatrixAlign::Center),
                    "bmatrix" => ("[".into(), "]".into(), MatrixAlign::Center),
                    "Bmatrix" => ("{".into(), "}".into(), MatrixAlign::Center),
                    "vmatrix" => ("|".into(), "|".into(), MatrixAlign::Center),
                    "Vmatrix" => ("‖".into(), "‖".into(), MatrixAlign::Center),
                    "cases" | "dcases" => ("{".into(), "".into(), MatrixAlign::Left),
                    "rcases" => ("".into(), "}".into(), MatrixAlign::Left),
                    "aligned" | "align" | "align*" | "split" | "eqnarray" | "eqnarray*" => {
                        ("".into(), "".into(), MatrixAlign::AlignedPairs)
                    }
                    "gathered" | "gather" | "gather*" | "multline" | "multline*" | "equation"
                    | "equation*" | "smallmatrix" | "matrix" | "subarray" => {
                        ("".into(), "".into(), MatrixAlign::Center)
                    }
                    "array" => {
                        let col_spec = self.parse_raw_group_text();
                        let align = if col_spec.chars().all(|c| matches!(c, 'l' | '|' | ' '))
                            && col_spec.contains('l')
                        {
                            MatrixAlign::Left
                        } else {
                            MatrixAlign::Center
                        };
                        ("".into(), "".into(), align)
                    }
                    _ => ("".into(), "".into(), MatrixAlign::Center),
                };

                let mut rows: Vec<Vec<MathNode>> = Vec::new();
                let mut cur_row: Vec<MathNode> = Vec::new();
                loop {
                    let cell = self.parse_sequence(StopMode::EndEnv);
                    cur_row.push(cell);
                    match self.peek().cloned() {
                        Some(Token::Ampersand) => {
                            self.pos += 1;
                        }
                        Some(Token::Command(c)) if c == "\\" => {
                            self.pos += 1;
                            let _ = self.parse_optional_bracket();
                            rows.push(cur_row);
                            cur_row = Vec::new();
                        }
                        Some(Token::Command(c)) if c == "end" => {
                            self.pos += 1;
                            let _ = self.parse_raw_group_text();
                            rows.push(cur_row);
                            break;
                        }
                        _ => {
                            rows.push(cur_row);
                            break;
                        }
                    }
                }
                // Drop trailing completely empty row if user ended with `\\`
                if rows.len() > 1 && rows.last().is_some_and(|r| r.iter().all(is_empty_node)) {
                    rows.pop();
                }

                Some(MathNode::Matrix {
                    left,
                    right,
                    rows,
                    align,
                })
            }
            "end" => {
                let _ = self.parse_raw_group_text();
                None
            }
            "hat" => self.wrap_accent(AccentKind::Hat),
            "widehat" => self.wrap_accent(AccentKind::WideHat),
            "bar" => self.wrap_accent(AccentKind::Bar),
            "overline" => self.wrap_accent(AccentKind::Overline),
            "underline" => self.wrap_accent(AccentKind::Underline),
            "vec" | "overrightarrow" => self.wrap_accent(AccentKind::VecArrow),
            "tilde" => self.wrap_accent(AccentKind::Tilde),
            "widetilde" => self.wrap_accent(AccentKind::WideTilde),
            "dot" => self.wrap_accent(AccentKind::Dot),
            "ddot" => self.wrap_accent(AccentKind::Ddot),
            "overset" | "stackrel" => {
                let over = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                let base = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                Some(MathNode::Overset {
                    over: Box::new(over),
                    base: Box::new(base),
                })
            }
            "underset" => {
                let under = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                let base = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                Some(MathNode::Underset {
                    under: Box::new(under),
                    base: Box::new(base),
                })
            }
            "boxed" => {
                let body = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                Some(MathNode::Boxed(Box::new(body)))
            }
            "overbrace" => {
                let body = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                let brace = MathNode::Text {
                    text: "⏞".into(),
                    style: MathTextStyle::Symbol,
                };
                Some(MathNode::Overset {
                    over: Box::new(brace),
                    base: Box::new(body),
                })
            }
            "underbrace" => {
                let body = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                let brace = MathNode::Text {
                    text: "⏟".into(),
                    style: MathTextStyle::Symbol,
                };
                Some(MathNode::Underset {
                    under: Box::new(brace),
                    base: Box::new(body),
                })
            }
            "xrightarrow" | "xleftarrow" => {
                let under = self.parse_optional_bracket();
                let over = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                let arrow = MathNode::Text {
                    text: if cmd == "xrightarrow" {
                        "⟶".into()
                    } else {
                        "⟵".into()
                    },
                    style: MathTextStyle::Relation,
                };
                let mut node = if is_empty_node(&over) {
                    arrow
                } else {
                    MathNode::Overset {
                        over: Box::new(over),
                        base: Box::new(arrow),
                    }
                };
                if let Some(u) = under
                    && !is_empty_node(&u)
                {
                    node = MathNode::Underset {
                        under: Box::new(u),
                        base: Box::new(node),
                    };
                }
                Some(node)
            }
            "pmod" => {
                let arg = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                Some(MathNode::Row(vec![
                    MathNode::Space(0.4),
                    MathNode::Text {
                        text: "(".into(),
                        style: MathTextStyle::Punctuation,
                    },
                    MathNode::Text {
                        text: "mod".into(),
                        style: MathTextStyle::UprightOp,
                    },
                    MathNode::Space(0.22),
                    arg,
                    MathNode::Text {
                        text: ")".into(),
                        style: MathTextStyle::Punctuation,
                    },
                ]))
            }
            "not" => {
                let negated = match self.peek().cloned() {
                    Some(Token::Char('=')) => {
                        self.pos += 1;
                        Some("≠")
                    }
                    Some(Token::Command(c)) => match c.as_str() {
                        "in" => {
                            self.pos += 1;
                            Some("∉")
                        }
                        "subset" => {
                            self.pos += 1;
                            Some("⊄")
                        }
                        "subseteq" => {
                            self.pos += 1;
                            Some("⊈")
                        }
                        "equiv" => {
                            self.pos += 1;
                            Some("≢")
                        }
                        "approx" => {
                            self.pos += 1;
                            Some("≉")
                        }
                        "sim" => {
                            self.pos += 1;
                            Some("≁")
                        }
                        "le" | "leq" => {
                            self.pos += 1;
                            Some("≰")
                        }
                        "ge" | "geq" => {
                            self.pos += 1;
                            Some("≱")
                        }
                        _ => None,
                    },
                    _ => None,
                };
                Some(MathNode::Text {
                    text: negated.unwrap_or("¬").into(),
                    style: MathTextStyle::Relation,
                })
            }
            "tag" => {
                let label = self.parse_raw_group_text();
                Some(MathNode::Row(vec![
                    MathNode::Space(1.2),
                    MathNode::Text {
                        text: format!("({label})"),
                        style: MathTextStyle::Text,
                    },
                ]))
            }
            "text" | "textrm" | "textup" | "mbox" => {
                let s = extract_plain_text_preserves_spaces(self);
                Some(MathNode::Text {
                    text: s,
                    style: MathTextStyle::Text,
                })
            }
            "operatorname" => {
                // 兼容 `\operatorname*{argmin}`（tokenizer 将 `*` 单独切分为 `Token::Char('*')`）
                let is_star = matches!(self.peek(), Some(Token::Char('*')));
                if is_star {
                    self.pos += 1;
                }
                let s = self.parse_raw_group_text();
                Some(MathNode::Text {
                    text: s,
                    style: MathTextStyle::UprightOp,
                })
            }
            "mathrm" | "mathsf" => {
                let inner = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                Some(restyle_math_node(inner, MathTextStyle::UprightOp))
            }
            "bmod" => Some(MathNode::Text {
                text: "mod".to_string(),
                style: MathTextStyle::UprightOp,
            }),
            "mathbf" | "textbf" => {
                let inner = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                Some(restyle_math_node(inner, MathTextStyle::Bold))
            }
            "boldsymbol" | "bm" => {
                let inner = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                Some(restyle_math_node(inner, MathTextStyle::BoldItalic))
            }
            "mathit" | "textit" => {
                let inner = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
                Some(restyle_math_node(inner, MathTextStyle::ItalicVar))
            }
            "mathtt" | "texttt" => {
                let s = self.parse_raw_group_text();
                Some(MathNode::Text {
                    text: s,
                    style: MathTextStyle::Monospace,
                })
            }
            "mathbb" => {
                let s = self.parse_raw_group_text();
                let mapped: String = s.chars().map(to_blackboard_char).collect();
                Some(MathNode::Text {
                    text: mapped,
                    style: MathTextStyle::Blackboard,
                })
            }
            "mathcal" | "mathscr" => {
                let s = self.parse_raw_group_text();
                let mapped: String = s.chars().map(to_calligraphic_char).collect();
                Some(MathNode::Text {
                    text: mapped,
                    style: MathTextStyle::Calligraphic,
                })
            }
            "mathfrak" => {
                let s = self.parse_raw_group_text();
                let mapped: String = s.chars().map(to_fraktur_char).collect();
                Some(MathNode::Text {
                    text: mapped,
                    style: MathTextStyle::Symbol,
                })
            }
            "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle" => None,
            "hspace" => {
                let _ = self.parse_raw_group_text();
                Some(MathNode::Space(0.5))
            }
            "phantom" => {
                let _ = self.parse_arg();
                Some(MathNode::Space(0.5))
            }
            "color" | "textcolor" => {
                let _color = self.parse_raw_group_text();
                if cmd == "textcolor" {
                    self.parse_arg()
                } else {
                    None
                }
            }
            _ => {
                if is_upright_function(cmd) {
                    Some(MathNode::Text {
                        text: cmd.to_string(),
                        style: MathTextStyle::UprightOp,
                    })
                } else if is_relation_cmd(cmd) {
                    Some(MathNode::Text {
                        text: lookup_symbol(cmd).unwrap_or(cmd).to_string(),
                        style: MathTextStyle::Relation,
                    })
                } else if is_binary_cmd(cmd) {
                    Some(MathNode::Text {
                        text: lookup_symbol(cmd).unwrap_or(cmd).to_string(),
                        style: MathTextStyle::BinaryOp,
                    })
                } else if let Some(sym) = lookup_symbol(cmd) {
                    let style = if is_lowercase_greek_cmd(cmd) {
                        MathTextStyle::ItalicVar
                    } else {
                        MathTextStyle::Symbol
                    };
                    Some(MathNode::Text {
                        text: sym.to_string(),
                        style,
                    })
                } else {
                    Some(MathNode::Text {
                        text: format!("\\{cmd}"),
                        style: MathTextStyle::Text,
                    })
                }
            }
        }
    }

    fn wrap_accent(&mut self, kind: AccentKind) -> Option<MathNode> {
        let body = self.parse_arg().unwrap_or(MathNode::Row(Vec::new()));
        Some(MathNode::Accent {
            kind,
            body: Box::new(body),
        })
    }
}

fn extract_plain_text_preserves_spaces(p: &mut Parser<'_>) -> String {
    if !matches!(p.peek(), Some(Token::LBrace)) {
        return p.parse_raw_group_text();
    }
    let open_end = p.tokens[p.pos].end;
    p.pos += 1;
    let mut depth = 1usize;
    let mut close_start = p.raw.len();
    while let Some(st) = p.tokens.get(p.pos) {
        p.pos += 1;
        match st.token {
            Token::LBrace => depth += 1,
            Token::RBrace => {
                depth -= 1;
                if depth == 0 {
                    close_start = st.start;
                    break;
                }
            }
            _ => {}
        }
    }
    if open_end > close_start || close_start > p.raw.len() {
        return String::new();
    }
    decode_latex_text_preserving_spaces(&p.raw[open_end..close_start])
}

/// 解析 `\text{...}` 原始切片，完整保留词间与首尾空格并还原常见 LaTeX 文本转义。
fn decode_latex_text_preserving_spaces(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut it = raw.chars().peekable();
    let mut last_was_space = false;
    while let Some(ch) = it.next() {
        match ch {
            c if c.is_whitespace() => {
                if !last_was_space {
                    out.push(' ');
                    last_was_space = true;
                }
            }
            '~' => {
                out.push(' ');
                last_was_space = true;
            }
            '{' | '}' => {}
            '\\' => {
                if let Some(&next) = it.peek() {
                    if next.is_ascii_alphabetic() {
                        let mut cmd = String::new();
                        while let Some(&c) = it.peek() {
                            if c.is_ascii_alphabetic() {
                                cmd.push(c);
                                it.next();
                            } else {
                                break;
                            }
                        }
                        if let Some(sym) = lookup_symbol(&cmd) {
                            out.push_str(sym);
                            last_was_space = false;
                        } else if matches!(cmd.as_str(), "quad" | "qquad") {
                            out.push(' ');
                            last_was_space = true;
                        } else {
                            out.push_str(&cmd);
                            last_was_space = false;
                        }
                    } else {
                        it.next();
                        match next {
                            ' ' | ',' | ';' | ':' => {
                                out.push(' ');
                                last_was_space = true;
                            }
                            other => {
                                out.push(other);
                                last_was_space = false;
                            }
                        }
                    }
                }
            }
            other => {
                out.push(other);
                last_was_space = false;
            }
        }
    }
    out
}

fn is_empty_node(node: &MathNode) -> bool {
    match node {
        MathNode::Row(items) => items.iter().all(is_empty_node),
        MathNode::Text { text, .. } => text.is_empty(),
        _ => false,
    }
}

fn simplify_row(items: Vec<MathNode>) -> MathNode {
    let mut flat = Vec::with_capacity(items.len());
    for item in items {
        match item {
            MathNode::Row(inner) => flat.extend(inner),
            other => flat.push(other),
        }
    }
    if flat.len() == 1 {
        flat.into_iter().next().unwrap()
    } else {
        MathNode::Row(flat)
    }
}

fn classify_char(ch: char) -> MathNode {
    match ch {
        '0'..='9' => MathNode::Text {
            text: ch.to_string(),
            style: MathTextStyle::Number,
        },
        '=' | '<' | '>' => MathNode::Text {
            text: ch.to_string(),
            style: MathTextStyle::Relation,
        },
        '+' => MathNode::Text {
            text: "+".into(),
            style: MathTextStyle::BinaryOp,
        },
        '-' => MathNode::Text {
            text: "−".into(),
            style: MathTextStyle::BinaryOp,
        },
        '*' => MathNode::Text {
            text: "∗".into(),
            style: MathTextStyle::BinaryOp,
        },
        ',' | ';' | ':' | '.' | '!' | '?' => MathNode::Text {
            text: ch.to_string(),
            style: MathTextStyle::Punctuation,
        },
        '/' | '|' => MathNode::Text {
            text: ch.to_string(),
            style: MathTextStyle::Symbol,
        },
        _ if ch.is_ascii_alphabetic() => MathNode::Text {
            text: ch.to_string(),
            style: MathTextStyle::ItalicVar,
        },
        _ => MathNode::Text {
            text: ch.to_string(),
            style: MathTextStyle::Text,
        },
    }
}

fn to_blackboard_char(c: char) -> char {
    match c {
        'A' => '𝔸',
        'B' => '𝔹',
        'C' => 'ℂ',
        'D' => '𝔻',
        'E' => '𝔼',
        'F' => '𝔽',
        'G' => '𝔾',
        'H' => 'ℍ',
        'I' => '𝕀',
        'J' => '𝕁',
        'K' => '𝕂',
        'L' => '𝕃',
        'M' => '𝕄',
        'N' => 'ℕ',
        'O' => '𝕆',
        'P' => 'ℙ',
        'Q' => 'ℚ',
        'R' => 'ℝ',
        'S' => '𝕊',
        'T' => '𝕋',
        'U' => '𝕌',
        'V' => '𝕍',
        'W' => '𝕎',
        'X' => '𝕏',
        'Y' => '𝕐',
        'Z' => 'ℤ',
        '0' => '𝟘',
        '1' => '𝟙',
        '2' => '𝟚',
        '3' => '𝟛',
        '4' => '𝟜',
        '5' => '𝟝',
        '6' => '𝟞',
        '7' => '𝟟',
        '8' => '𝟠',
        '9' => '𝟡',
        _ => c,
    }
}

fn to_calligraphic_char(c: char) -> char {
    match c {
        'A' => '𝒜',
        'B' => 'ℬ',
        'C' => '𝒞',
        'D' => '𝒟',
        'E' => 'ℰ',
        'F' => 'ℱ',
        'G' => '𝒢',
        'H' => 'ℋ',
        'I' => 'ℐ',
        'J' => '𝒥',
        'K' => '𝒦',
        'L' => 'ℒ',
        'M' => 'ℳ',
        'N' => '𝒩',
        'O' => '𝒪',
        'P' => '𝒫',
        'Q' => '𝒬',
        'R' => 'ℛ',
        'S' => '𝒮',
        'T' => '𝒯',
        'U' => '𝒰',
        'V' => '𝒱',
        'W' => '𝒲',
        'X' => '𝒳',
        'Y' => '𝒴',
        'Z' => '𝒵',
        _ => c,
    }
}

fn is_upright_function(cmd: &str) -> bool {
    matches!(
        cmd,
        "sin"
            | "cos"
            | "tan"
            | "cot"
            | "sec"
            | "csc"
            | "arcsin"
            | "arccos"
            | "arctan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "coth"
            | "log"
            | "ln"
            | "lg"
            | "exp"
            | "lim"
            | "limsup"
            | "liminf"
            | "max"
            | "min"
            | "sup"
            | "inf"
            | "arg"
            | "argmax"
            | "argmin"
            | "det"
            | "dim"
            | "gcd"
            | "hom"
            | "ker"
            | "deg"
            | "mod"
            | "Pr"
    )
}

fn is_lowercase_greek_cmd(cmd: &str) -> bool {
    matches!(
        cmd,
        "alpha"
            | "beta"
            | "gamma"
            | "delta"
            | "epsilon"
            | "varepsilon"
            | "zeta"
            | "eta"
            | "theta"
            | "vartheta"
            | "iota"
            | "kappa"
            | "lambda"
            | "mu"
            | "nu"
            | "xi"
            | "pi"
            | "varpi"
            | "rho"
            | "varrho"
            | "sigma"
            | "varsigma"
            | "tau"
            | "upsilon"
            | "phi"
            | "varphi"
            | "chi"
            | "psi"
            | "omega"
    )
}

fn is_relation_cmd(cmd: &str) -> bool {
    matches!(
        cmd,
        "leq"
            | "le"
            | "geq"
            | "ge"
            | "neq"
            | "ne"
            | "approx"
            | "equiv"
            | "sim"
            | "simeq"
            | "cong"
            | "propto"
            | "ll"
            | "gg"
            | "prec"
            | "succ"
            | "preceq"
            | "succeq"
            | "in"
            | "notin"
            | "ni"
            | "subset"
            | "subseteq"
            | "supset"
            | "supseteq"
            | "nsubseteq"
            | "to"
            | "gets"
            | "rightarrow"
            | "leftarrow"
            | "leftrightarrow"
            | "Rightarrow"
            | "Leftarrow"
            | "Leftrightarrow"
            | "longrightarrow"
            | "longleftarrow"
            | "longleftrightarrow"
            | "Longrightarrow"
            | "Longleftarrow"
            | "Longleftrightarrow"
            | "implies"
            | "iff"
            | "mapsto"
            | "models"
            | "vdash"
            | "perp"
            | "parallel"
            | "mid"
    )
}

fn is_binary_cmd(cmd: &str) -> bool {
    matches!(
        cmd,
        "times"
            | "div"
            | "pm"
            | "mp"
            | "cdot"
            | "ast"
            | "star"
            | "circ"
            | "bullet"
            | "oplus"
            | "otimes"
            | "odot"
            | "cup"
            | "cap"
            | "setminus"
            | "wedge"
            | "land"
            | "vee"
            | "lor"
    )
}

fn lookup_symbol(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        // Escaped punctuation
        "{" => "{",
        "}" => "}",
        "%" => "%",
        "_" => "_",
        "$" => "$",
        "&" => "&",
        "#" => "#",
        "|" | "Vert" => "‖",
        "vert" => "|",
        // Greek lowercase
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" => "ϵ",
        "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "vartheta" => "ϑ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "varpi" => "ϖ",
        "rho" => "ρ",
        "varrho" => "ϱ",
        "sigma" => "σ",
        "varsigma" => "ς",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" => "ϕ",
        "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        // Greek uppercase
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        // Big operators & integrals
        "int" => "∫",
        "iint" => "∬",
        "iiint" => "∭",
        "oint" => "∮",
        "sum" => "∑",
        "prod" => "∏",
        "coprod" => "∐",
        "bigcup" => "⋃",
        "bigcap" => "⋂",
        "bigoplus" => "⨁",
        "bigotimes" => "⨂",
        "bigvee" => "⋁",
        "bigwedge" => "⋀",
        // Arrows & logic
        "to" | "rightarrow" => "→",
        "gets" | "leftarrow" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" => "⇒",
        "Leftarrow" => "⇐",
        "Leftrightarrow" => "⇔",
        "longrightarrow" => "⟶",
        "longleftarrow" => "⟵",
        "longleftrightarrow" => "⟷",
        "Longrightarrow" | "implies" => "⟹",
        "Longleftarrow" => "⟸",
        "Longleftrightarrow" | "iff" => "⟺",
        "mapsto" => "↦",
        "uparrow" => "↑",
        "downarrow" => "↓",
        "updownarrow" => "↕",
        "Uparrow" => "⇑",
        "Downarrow" => "⇓",
        // Relations & sets
        "leq" | "le" => "≤",
        "geq" | "ge" => "≥",
        "neq" | "ne" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "sim" => "∼",
        "simeq" => "≃",
        "cong" => "≅",
        "propto" => "∝",
        "ll" => "≪",
        "gg" => "≫",
        "prec" => "≺",
        "succ" => "≻",
        "preceq" => "⪯",
        "succeq" => "⪰",
        "in" => "∈",
        "notin" => "∉",
        "ni" => "∋",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "supset" => "⊃",
        "supseteq" => "⊇",
        "nsubseteq" => "⊈",
        "cup" => "∪",
        "cap" => "∩",
        "setminus" => "∖",
        "emptyset" | "varnothing" => "∅",
        "forall" => "∀",
        "exists" => "∃",
        "nexists" => "∄",
        "neg" | "lnot" => "¬",
        "wedge" | "land" => "∧",
        "vee" | "lor" => "∨",
        "models" => "⊨",
        "vdash" => "⊢",
        "therefore" => "∴",
        "because" => "∵",
        // Binary operators & misc
        "times" => "×",
        "div" => "÷",
        "pm" => "±",
        "mp" => "∓",
        "cdot" => "·",
        "cdots" => "⋯",
        "ldots" | "dots" => "…",
        "vdots" => "⋮",
        "ddots" => "⋱",
        "ast" => "∗",
        "star" => "⋆",
        "circ" => "∘",
        "bullet" => "•",
        "oplus" => "⊕",
        "otimes" => "⊗",
        "odot" => "⊙",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "hbar" => "ℏ",
        "ell" => "ℓ",
        "Re" => "ℜ",
        "Im" => "ℑ",
        "aleph" => "ℵ",
        "wp" => "℘",
        "angle" => "∠",
        "perp" => "⊥",
        "parallel" => "∥",
        "mid" => "|",
        "triangle" => "△",
        "prime" => "′",
        "langle" => "⟨",
        "rangle" => "⟩",
        "lfloor" => "⌊",
        "rfloor" => "⌋",
        "lceil" => "⌈",
        "rceil" => "⌉",
        "checkmark" => "✓",
        _ => return None,
    })
}

/// Renders a LaTeX math expression into compact Unicode typography for inline `$...$` contexts.
pub fn format_inline_math_unicode(input: &str) -> String {
    let ast = parse_latex_math(input);
    let mut out = String::new();
    render_node_unicode(&ast, &mut out);
    out.trim().to_string()
}

fn render_node_unicode(node: &MathNode, out: &mut String) {
    match node {
        MathNode::Row(items) => {
            for item in items {
                render_node_unicode(item, out);
            }
        }
        MathNode::Text { text, style } => match style {
            MathTextStyle::Relation | MathTextStyle::BinaryOp => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                out.push_str(text);
                out.push(' ');
            }
            _ => out.push_str(text),
        },
        MathNode::Space(em) => {
            if *em > 0.12 && !out.ends_with(' ') {
                out.push(' ');
            }
        }
        MathNode::Frac { num, den, has_bar } => {
            let mut ns = String::new();
            let mut ds = String::new();
            render_node_unicode(num, &mut ns);
            render_node_unicode(den, &mut ds);
            if *has_bar {
                out.push('(');
                out.push_str(ns.trim());
                out.push_str(")/(");
                out.push_str(ds.trim());
                out.push(')');
            } else {
                out.push_str("C(");
                out.push_str(ns.trim());
                out.push_str(", ");
                out.push_str(ds.trim());
                out.push(')');
            }
        }
        MathNode::Sqrt { index, body } => {
            if let Some(ix) = index {
                let mut is = String::new();
                render_node_unicode(ix, &mut is);
                for ch in is.trim().chars() {
                    out.push(to_superscript_char(ch).unwrap_or(ch));
                }
            }
            out.push('√');
            let mut bs = String::new();
            render_node_unicode(body, &mut bs);
            let bt = bs.trim();
            if bt.chars().count() > 1 {
                out.push('(');
                out.push_str(bt);
                out.push(')');
            } else {
                out.push_str(bt);
            }
        }
        MathNode::Scripts { base, sub, sup, .. } => {
            render_node_unicode(base, out);
            if let Some(sb) = sub {
                let mut ss = String::new();
                render_node_unicode(sb, &mut ss);
                let st = ss.trim();
                let mapped: Option<String> = st.chars().map(to_subscript_char).collect();
                if let Some(m) = mapped {
                    out.push_str(&m);
                } else {
                    out.push('_');
                    out.push_str(st);
                }
            }
            if let Some(sp) = sup {
                let mut ss = String::new();
                render_node_unicode(sp, &mut ss);
                let st = ss.trim();
                let mapped: Option<String> = st.chars().map(to_superscript_char).collect();
                if let Some(m) = mapped {
                    out.push_str(&m);
                } else if st.chars().count() > 1 {
                    out.push_str("^(");
                    out.push_str(st);
                    out.push(')');
                } else {
                    out.push('^');
                    out.push_str(st);
                }
            }
        }
        MathNode::Delimited { left, right, body } => {
            out.push_str(left);
            render_node_unicode(body, out);
            out.push_str(right);
        }
        MathNode::Accent { body, .. } => render_node_unicode(body, out),
        MathNode::Matrix {
            left, right, rows, ..
        } => {
            out.push_str(left);
            for (r_ix, row) in rows.iter().enumerate() {
                if r_ix > 0 {
                    out.push_str("; ");
                }
                for (c_ix, cell) in row.iter().enumerate() {
                    if c_ix > 0 {
                        out.push_str(", ");
                    }
                    render_node_unicode(cell, out);
                }
            }
            out.push_str(right);
        }
        MathNode::Overset { over, base } => {
            render_node_unicode(base, out);
            out.push('(');
            render_node_unicode(over, out);
            out.push(')');
        }
        MathNode::Underset { under, base } => {
            render_node_unicode(base, out);
            out.push('_');
            render_node_unicode(under, out);
        }
        MathNode::Boxed(inner) => {
            out.push('[');
            render_node_unicode(inner, out);
            out.push(']');
        }
    }
}

/// 递归将字体修饰（`\mathbf` / `\bm` / `\mathrm` / `\mathit`）应用到 AST 内层文本节点，完整保留嵌套上下标与重音结构。
fn restyle_math_node(node: MathNode, target: MathTextStyle) -> MathNode {
    match node {
        MathNode::Text { text, style } => {
            let next_style = match style {
                MathTextStyle::ItalicVar
                | MathTextStyle::Number
                | MathTextStyle::UprightOp
                | MathTextStyle::Text => target,
                MathTextStyle::Symbol
                    if matches!(target, MathTextStyle::Bold | MathTextStyle::BoldItalic) =>
                {
                    target
                }
                other => other,
            };
            MathNode::Text {
                text,
                style: next_style,
            }
        }
        MathNode::Row(items) => MathNode::Row(
            items
                .into_iter()
                .map(|n| restyle_math_node(n, target))
                .collect(),
        ),
        MathNode::Scripts {
            base,
            sub,
            sup,
            limits,
        } => MathNode::Scripts {
            base: Box::new(restyle_math_node(*base, target)),
            sub,
            sup,
            limits,
        },
        MathNode::Accent { kind, body } => MathNode::Accent {
            kind,
            body: Box::new(restyle_math_node(*body, target)),
        },
        other => other,
    }
}

fn to_fraktur_char(c: char) -> char {
    match c {
        'A' => '𝔄',
        'B' => '𝔅',
        'C' => 'ℭ',
        'D' => '𝔇',
        'E' => '𝔈',
        'F' => '𝔉',
        'G' => '𝔊',
        'H' => 'ℌ',
        'I' => 'ℑ',
        'J' => '𝔍',
        'K' => '𝔎',
        'L' => '𝔏',
        'M' => '𝔐',
        'N' => '𝔑',
        'O' => '𝔒',
        'P' => '𝔓',
        'Q' => '𝔔',
        'R' => 'ℜ',
        'S' => '𝔖',
        'T' => '𝔗',
        'U' => '𝔘',
        'V' => '𝔙',
        'W' => '𝔚',
        'X' => '𝔛',
        'Y' => '𝔜',
        'Z' => 'ℨ',
        'a' => '𝔞',
        'b' => '𝔟',
        'c' => '𝔠',
        'd' => '𝔡',
        'e' => '𝔢',
        'f' => '𝔣',
        'g' => '𝔤',
        'h' => '𝔥',
        'i' => '𝔦',
        'j' => '𝔧',
        'k' => '𝔨',
        'l' => '𝔩',
        'm' => '𝔪',
        'n' => '𝔫',
        'o' => '𝔬',
        'p' => '𝔭',
        'q' => '𝔮',
        'r' => '𝔯',
        's' => '𝔰',
        't' => '𝔱',
        'u' => '𝔲',
        'v' => '𝔳',
        'w' => '𝔴',
        'x' => '𝔵',
        'y' => '𝔶',
        'z' => '𝔷',
        _ => c,
    }
}

/// 判断行内 LaTeX 数学表达式是否需要二维原生盒模型排版（分式、根号、重音、矩阵、大型算符上下限、
/// 同时上下标或含无法无损转为 Unicode 上下标的复杂脚标）。
/// 简单线性表达式（如 `$x$`, `$\alpha + \beta$`, `$x^2 + y^2$`）返回 `false`，继续走零开销原生文本快路径。
pub fn math_needs_box_layout(expr: &str) -> bool {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return false;
    }
    let ast = parse_latex_math(trimmed);
    node_needs_box_layout(&ast)
}

fn node_needs_box_layout(node: &MathNode) -> bool {
    match node {
        MathNode::Row(items) => items.iter().any(node_needs_box_layout),
        MathNode::Space(_) => false,
        MathNode::Text { .. } => false,
        MathNode::Frac { .. }
        | MathNode::Sqrt { .. }
        | MathNode::Delimited { .. }
        | MathNode::Accent { .. }
        | MathNode::Matrix { .. }
        | MathNode::Overset { .. }
        | MathNode::Underset { .. }
        | MathNode::Boxed(_) => true,
        MathNode::Scripts {
            base,
            sub,
            sup,
            limits,
        } => {
            if *limits || (sub.is_some() && sup.is_some()) || node_needs_box_layout(base) {
                return true;
            }
            if let Some(sb) = sub {
                if node_needs_box_layout(sb) {
                    return true;
                }
                let mut s = String::new();
                render_node_unicode(sb, &mut s);
                let t = s.trim();
                if t.is_empty() || !t.chars().all(|c| to_subscript_char(c).is_some()) {
                    return true;
                }
            }
            if let Some(sp) = sup {
                if node_needs_box_layout(sp) {
                    return true;
                }
                let mut s = String::new();
                render_node_unicode(sp, &mut s);
                let t = s.trim();
                // 单引号求导 `f'` / `f''` 可平滑走纯文本，其余无法全转为 Unicode 上标（如 `e^{-x}`, `x^{\alpha}`）则走真盒模型
                let all_primes = !t.is_empty() && t.chars().all(|c| c == '′');
                if !all_primes
                    && (t.is_empty() || !t.chars().all(|c| to_superscript_char(c).is_some()))
                {
                    return true;
                }
            }
            false
        }
    }
}

/// 将解析后的 `MathNode` 渲染为纯离线 HTML + CSS 片段（零外部 CDN/JS 依赖，用于 HTML 导出与浏览器打印 PDF）。
pub fn render_math_to_html(node: &MathNode, display_mode: bool) -> String {
    let mut out = String::with_capacity(64);
    push_math_html(node, display_mode, &mut out);
    out
}

fn push_escaped_math_html(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

fn push_math_html(node: &MathNode, display_mode: bool, out: &mut String) {
    match node {
        MathNode::Row(items) => {
            for item in items {
                push_math_html(item, display_mode, out);
            }
        }
        MathNode::Space(em) => {
            if *em > 0.0 {
                out.push_str(&format!(
                    "<span class=\"zv-math-space\" style=\"width:{em:.2}em\"></span>"
                ));
            }
        }
        MathNode::Text { text, style } => match style {
            MathTextStyle::ItalicVar => {
                out.push_str("<var>");
                push_escaped_math_html(text, out);
                out.push_str("</var>");
            }
            MathTextStyle::Relation => {
                out.push_str("<span class=\"zv-math-rel\">");
                push_escaped_math_html(text, out);
                out.push_str("</span>");
            }
            MathTextStyle::BinaryOp => {
                out.push_str("<span class=\"zv-math-bin\">");
                push_escaped_math_html(text, out);
                out.push_str("</span>");
            }
            MathTextStyle::Bold => {
                out.push_str("<strong class=\"zv-math-bf\">");
                push_escaped_math_html(text, out);
                out.push_str("</strong>");
            }
            MathTextStyle::BoldItalic => {
                out.push_str("<strong class=\"zv-math-bf\"><var>");
                push_escaped_math_html(text, out);
                out.push_str("</var></strong>");
            }
            MathTextStyle::Monospace => {
                out.push_str("<code class=\"zv-math-tt\">");
                push_escaped_math_html(text, out);
                out.push_str("</code>");
            }
            MathTextStyle::UprightOp => {
                out.push_str("<span class=\"zv-math-op\">");
                push_escaped_math_html(text, out);
                out.push_str("</span>");
            }
            _ => push_escaped_math_html(text, out),
        },
        MathNode::Frac { num, den, has_bar } => {
            let cls = if *has_bar {
                "zv-math-frac"
            } else {
                "zv-math-frac zv-math-binom"
            };
            out.push_str(&format!(
                "<span class=\"{cls}\"><span class=\"zv-math-num\">"
            ));
            push_math_html(num, false, out);
            out.push_str("</span><span class=\"zv-math-den\">");
            push_math_html(den, false, out);
            out.push_str("</span></span>");
        }
        MathNode::Sqrt { index, body } => {
            out.push_str("<span class=\"zv-math-sqrt\">");
            if let Some(idx) = index {
                out.push_str("<sup class=\"zv-math-root\">");
                push_math_html(idx, false, out);
                out.push_str("</sup>");
            }
            out.push_str("<span class=\"zv-math-rad\">√</span><span class=\"zv-math-radicand\">");
            push_math_html(body, false, out);
            out.push_str("</span></span>");
        }
        MathNode::Scripts {
            base,
            sub,
            sup,
            limits,
        } => {
            if *limits && display_mode {
                out.push_str("<span class=\"zv-math-limits\">");
                if let Some(sp) = sup {
                    out.push_str("<span class=\"zv-math-lim-sup\">");
                    push_math_html(sp, false, out);
                    out.push_str("</span>");
                }
                out.push_str("<span class=\"zv-math-lim-base\">");
                push_math_html(base, display_mode, out);
                out.push_str("</span>");
                if let Some(sb) = sub {
                    out.push_str("<span class=\"zv-math-lim-sub\">");
                    push_math_html(sb, false, out);
                    out.push_str("</span>");
                }
                out.push_str("</span>");
            } else {
                push_math_html(base, display_mode, out);
                match (sub, sup) {
                    (Some(sb), Some(sp)) => {
                        out.push_str("<span class=\"zv-math-subsup\"><span class=\"zv-math-sup\">");
                        push_math_html(sp, false, out);
                        out.push_str("</span><span class=\"zv-math-sub\">");
                        push_math_html(sb, false, out);
                        out.push_str("</span></span>");
                    }
                    (Some(sb), None) => {
                        out.push_str("<sub>");
                        push_math_html(sb, false, out);
                        out.push_str("</sub>");
                    }
                    (None, Some(sp)) => {
                        out.push_str("<sup>");
                        push_math_html(sp, false, out);
                        out.push_str("</sup>");
                    }
                    (None, None) => {}
                }
            }
        }
        MathNode::Delimited { left, right, body } => {
            out.push_str("<span class=\"zv-math-delim\">");
            if !left.is_empty() {
                out.push_str("<span class=\"zv-math-fence\">");
                push_escaped_math_html(left, out);
                out.push_str("</span>");
            }
            push_math_html(body, display_mode, out);
            if !right.is_empty() {
                out.push_str("<span class=\"zv-math-fence\">");
                push_escaped_math_html(right, out);
                out.push_str("</span>");
            }
            out.push_str("</span>");
        }
        MathNode::Accent { kind, body } => {
            let cls = match kind {
                AccentKind::Bar | AccentKind::Overline => "zv-math-overline",
                AccentKind::Underline => "zv-math-underline",
                _ => "zv-math-accent",
            };
            let mark = match kind {
                AccentKind::Hat | AccentKind::WideHat => Some("̂"),
                AccentKind::VecArrow => Some("⃗"),
                AccentKind::Tilde | AccentKind::WideTilde => Some("̃"),
                AccentKind::Dot => Some("̇"),
                AccentKind::Ddot => Some("̈"),
                _ => None,
            };
            out.push_str(&format!("<span class=\"{cls}\">"));
            push_math_html(body, false, out);
            if let Some(m) = mark {
                out.push_str(m);
            }
            out.push_str("</span>");
        }
        MathNode::Matrix {
            left,
            right,
            rows,
            align,
        } => {
            out.push_str("<span class=\"zv-math-matrix\">");
            if !left.is_empty() {
                out.push_str("<span class=\"zv-math-fence\">");
                push_escaped_math_html(left, out);
                out.push_str("</span>");
            }
            out.push_str("<span class=\"zv-math-grid\">");
            for row in rows {
                out.push_str("<span class=\"zv-math-row\">");
                for (c_ix, cell) in row.iter().enumerate() {
                    let align_cls = match align {
                        MatrixAlign::Center => "zv-mc",
                        MatrixAlign::Left => "zv-ml",
                        MatrixAlign::AlignedPairs => {
                            if c_ix % 2 == 0 {
                                "zv-mr"
                            } else {
                                "zv-ml"
                            }
                        }
                    };
                    out.push_str(&format!("<span class=\"zv-math-cell {align_cls}\">"));
                    push_math_html(cell, display_mode, out);
                    out.push_str("</span>");
                }
                out.push_str("</span>");
            }
            out.push_str("</span>");
            if !right.is_empty() {
                out.push_str("<span class=\"zv-math-fence\">");
                push_escaped_math_html(right, out);
                out.push_str("</span>");
            }
            out.push_str("</span>");
        }
        MathNode::Overset { over, base } => {
            out.push_str("<span class=\"zv-math-limits\"><span class=\"zv-math-lim-sup\">");
            push_math_html(over, false, out);
            out.push_str("</span><span class=\"zv-math-lim-base\">");
            push_math_html(base, display_mode, out);
            out.push_str("</span></span>");
        }
        MathNode::Underset { under, base } => {
            out.push_str("<span class=\"zv-math-limits\"><span class=\"zv-math-lim-base\">");
            push_math_html(base, display_mode, out);
            out.push_str("</span><span class=\"zv-math-lim-sub\">");
            push_math_html(under, false, out);
            out.push_str("</span></span>");
        }
        MathNode::Boxed(inner) => {
            out.push_str("<span class=\"zv-math-boxed\">");
            push_math_html(inner, display_mode, out);
            out.push_str("</span>");
        }
    }
}

fn to_superscript_char(c: char) -> Option<char> {
    Some(match c {
        '0' => '⁰',
        '1' => '¹',
        '2' => '²',
        '3' => '³',
        '4' => '⁴',
        '5' => '⁵',
        '6' => '⁶',
        '7' => '⁷',
        '8' => '⁸',
        '9' => '⁹',
        '+' => '⁺',
        '-' | '−' => '⁻',
        '=' => '⁼',
        '(' => '⁽',
        ')' => '⁾',
        'n' => 'ⁿ',
        'i' => 'ⁱ',
        _ => return None,
    })
}

fn to_subscript_char(c: char) -> Option<char> {
    Some(match c {
        '0' => '₀',
        '1' => '₁',
        '2' => '₂',
        '3' => '₃',
        '4' => '₄',
        '5' => '₅',
        '6' => '₆',
        '7' => '₇',
        '8' => '₈',
        '9' => '₉',
        '+' => '₊',
        '-' | '−' => '₋',
        '=' => '₌',
        '(' => '₍',
        ')' => '₎',
        'a' => 'ₐ',
        'e' => 'ₑ',
        'h' => 'ₕ',
        'i' => 'ᵢ',
        'j' => 'ⱼ',
        'k' => 'ₖ',
        'l' => 'ₗ',
        'm' => 'ₘ',
        'n' => 'ₙ',
        'o' => 'ₒ',
        'p' => 'ₚ',
        'r' => 'ᵣ',
        's' => 'ₛ',
        't' => 'ₜ',
        'u' => 'ᵤ',
        'v' => 'ᵥ',
        'x' => 'ₓ',
        _ => return None,
    })
}
