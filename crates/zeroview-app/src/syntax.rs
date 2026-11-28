use gpui::{Hsla, rgba};
use std::ops::Range;
use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::ThemeSet;
use syntect::parsing::SyntaxSet;

pub struct SyntaxEngine {
    syntax_set: SyntaxSet,
    theme_set: ThemeSet,
}

impl SyntaxEngine {
    pub fn global() -> &'static Self {
        static ENGINE: OnceLock<SyntaxEngine> = OnceLock::new();
        ENGINE.get_or_init(|| Self {
            syntax_set: SyntaxSet::load_defaults_newlines(),
            theme_set: ThemeSet::load_defaults(),
        })
    }

    /// Highlights a single line of code (without trailing `\n`) into `(byte_range, Hsla)` pairs.
    pub fn highlight_block_lines(
        &self,
        lang: Option<&str>,
        lines: &[&str],
        syntect_theme_name: &str,
    ) -> Vec<Vec<(Range<usize>, Hsla)>> {
        let syntax = lang
            .and_then(|l| self.syntax_set.find_syntax_by_token(l))
            .unwrap_or_else(|| self.syntax_set.find_syntax_plain_text());

        let theme = self
            .theme_set
            .themes
            .get(syntect_theme_name)
            .or_else(|| self.theme_set.themes.get("InspiredGitHub"))
            .unwrap_or_else(|| self.theme_set.themes.values().next().unwrap());

        let mut highlighter = HighlightLines::new(syntax, theme);
        let mut out = Vec::with_capacity(lines.len());

        for &line in lines {
            let mut line_with_nl = String::with_capacity(line.len() + 1);
            line_with_nl.push_str(line);
            line_with_nl.push('\n');

            let mut spans = Vec::new();
            if let Ok(ranges) = highlighter.highlight_line(&line_with_nl, &self.syntax_set) {
                let mut offset = 0usize;
                for (style, text) in ranges {
                    let clean = text.trim_end_matches('\n');
                    let len = clean.len();
                    if len > 0 && offset + len <= line.len() {
                        let fg = style.foreground;
                        let packed = ((fg.r as u32) << 24)
                            | ((fg.g as u32) << 16)
                            | ((fg.b as u32) << 8)
                            | (fg.a as u32);
                        spans.push((offset..(offset + len), rgba(packed).into()));
                    }
                    offset += len;
                }
            }
            out.push(spans);
        }

        out
    }
}
