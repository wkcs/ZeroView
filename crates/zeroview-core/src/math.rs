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
        align_left: bool,
    },
    Overset {
        over: Box<MathNode>,
        base: Box<MathNode>,
    },
    Underset {
        under: Box<MathNode>,
        base: Box<MathNode>,
    },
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

fn tokenize(input: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut it = input.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                if let Some(&next) = it.peek() {
                    if next.is_ascii_alphabetic() {
                        let mut cmd = String::new();
                        while let Some(&ch) = it.peek() {
                            if ch.is_ascii_alphabetic() {
                                cmd.push(ch);
                                it.next();
                            } else {
                                break;
                            }
                        }
                        tokens.push(Token::Command(cmd));
                    } else {
                        it.next();
                        tokens.push(Token::Command(next.to_string()));
                    }
                }
            }
            '{' => tokens.push(Token::LBrace),
            '}' => tokens.push(Token::RBrace),
            '[' => tokens.push(Token::LBracket),
            ']' => tokens.push(Token::RBracket),
            '(' => tokens.push(Token::LParen),
            ')' => tokens.push(Token::RParen),
            '^' => tokens.push(Token::Caret),
            '_' => tokens.push(Token::Underscore),
            '&' => tokens.push(Token::Ampersand),
            '~' => tokens.push(Token::Tilde),
            '\'' => tokens.push(Token::Prime),
            ch if ch.is_whitespace() => {}
            ch => tokens.push(Token::Char(ch)),
        }
    }
    tokens
}

pub fn parse_latex_math(input: &str) -> MathNode {
    let tokens = tokenize(input);
    let mut p = Parser {
        tokens: &tokens,
        pos: 0,
        raw: input,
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
    tokens: &'a [Token],
    pos: usize,
    raw: &'a str,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn parse_sequence(&mut self, stop: StopMode) -> MathNode {
        let mut items: Vec<MathNode> = Vec::new();
        while let Some(tok) = self.peek().cloned() {
            match tok {
                Token::RBrace if stop == StopMode::RBrace => {
                    self.pos += 1;
                    break;
                }
                Token::RBrace if stop != StopMode::RBrace => {
                    self.pos += 1;
                    break;
                }
                Token::Command(ref c) if c == "right" && stop == StopMode::RightDelim => {
                    break;
                }
                Token::Command(ref c) if c == "end" && stop == StopMode::EndEnv => {
                    break;
                }
                Token::Ampersand | Token::Command(_)
                    if stop == StopMode::EndEnv && matches!(tok, Token::Ampersand) =>
                {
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
                        "∑" | "∏" | "∐" | "⋃" | "⋂" | "⋁" | "⋀" | "lim" | "limsup" | "liminf"
                            | "sup" | "inf" | "max" | "min" | "argmax" | "argmin"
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
                let (left, right, align_left) = match env.as_str() {
                    "pmatrix" => ("(".into(), ")".into(), false),
                    "bmatrix" => ("[".into(), "]".into(), false),
                    "Bmatrix" => ("{".into(), "}".into(), false),
                    "vmatrix" => ("|".into(), "|".into(), false),
                    "Vmatrix" => ("‖".into(), "‖".into(), false),
                    "cases" | "dcases" => ("{".into(), "".into(), true),
                    "aligned" | "align" | "align*" | "split" | "gathered" | "gather"
                    | "eqnarray" | "eqnarray*" => ("".into(), "".into(), true),
                    "array" => {
                        let _col_spec = self.parse_raw_group_text();
                        ("".into(), "".into(), false)
                    }
                    _ => ("".into(), "".into(), false),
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
                    align_left,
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
            "text" | "textrm" | "textup" | "mbox" => {
                let s = extract_plain_text_preserves_spaces(self);
                Some(MathNode::Text {
                    text: s,
                    style: MathTextStyle::Text,
                })
            }
            "mathrm" | "operatorname" | "mathsf" => {
                let s = self.parse_raw_group_text();
                Some(MathNode::Text {
                    text: s,
                    style: MathTextStyle::UprightOp,
                })
            }
            "mathbf" | "textbf" | "boldsymbol" | "bm" => {
                let s = self.parse_raw_group_text();
                Some(MathNode::Text {
                    text: s,
                    style: MathTextStyle::Bold,
                })
            }
            "mathit" | "textit" => {
                let s = self.parse_raw_group_text();
                Some(MathNode::Text {
                    text: s,
                    style: MathTextStyle::ItalicVar,
                })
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
            "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle" => None,
            "color" | "textcolor" => {
                let _color = self.parse_raw_group_text();
                if cmd == "textcolor" {
                    self.parse_arg()
                } else {
                    None
                }
            }
            "operatorname*" => {
                let s = self.parse_raw_group_text();
                Some(MathNode::Text {
                    text: s,
                    style: MathTextStyle::UprightOp,
                })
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
                    Some(MathNode::Text {
                        text: sym.to_string(),
                        style: MathTextStyle::Symbol,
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
    // Re-read raw substring if `{ ... }` is balanced so spaces inside `\text{if } x > 0` survive
    let _ = p.raw;
    // Fallback on tokens with clean space preservation between words/commands
    if !matches!(p.peek(), Some(Token::LBrace)) {
        return p.parse_raw_group_text();
    }
    p.pos += 1;
    let mut out = String::new();
    let mut depth = 1usize;
    let mut need_space = false;
    while let Some(t) = p.next() {
        match t {
            Token::LBrace => {
                depth += 1;
                out.push('{');
                need_space = false;
            }
            Token::RBrace => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                out.push('}');
                need_space = false;
            }
            Token::Tilde => {
                out.push(' ');
                need_space = false;
            }
            Token::Command(c) => {
                if let Some(sym) = lookup_symbol(&c) {
                    out.push_str(sym);
                } else if c == " " || c == "," {
                    out.push(' ');
                } else {
                    out.push_str(&c);
                }
                need_space = false;
            }
            Token::Char(ch) => {
                if need_space
                    && ch.is_alphanumeric()
                    && out.chars().last().is_some_and(|l| l == ',')
                {
                    out.push(' ');
                }
                out.push(ch);
                need_space = ch == ',';
            }
            Token::LParen => out.push('('),
            Token::RParen => out.push(')'),
            Token::LBracket => out.push('['),
            Token::RBracket => out.push(']'),
            Token::Prime => out.push('\''),
            Token::Caret => out.push('^'),
            Token::Underscore => out.push('_'),
            Token::Ampersand => out.push('&'),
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
        'C' => 'ℂ',
        'H' => 'ℍ',
        'N' => 'ℕ',
        'P' => 'ℙ',
        'Q' => 'ℚ',
        'R' => 'ℝ',
        'Z' => 'ℤ',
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
            | "bmod"
            | "Pr"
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
        "bigoplus" => "⊕",
        "bigotimes" => "⊗",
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
