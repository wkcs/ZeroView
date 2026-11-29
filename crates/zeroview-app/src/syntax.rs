use gpui::{Hsla, rgba};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock};
use syntect::easy::HighlightLines;
use syntect::highlighting::ThemeSet;
use syntect::parsing::SyntaxSet;

#[derive(Clone, Hash, PartialEq, Eq)]
struct SyntaxCacheKey {
    lang: Option<String>,
    theme: String,
    code_hash: u64,
    total_bytes: usize,
    line_count: usize,
}

struct SyntaxCacheEntry {
    lines: Vec<String>,
    highlights: Arc<Vec<Vec<(Range<usize>, Hsla)>>>,
}

/// 高亮缓存上限。大文档里代码块可达上千个，超出时按插入顺序淘汰最旧的条目，
/// 而不是整体清空——整体清空会让当前视口内所有代码块在同一帧里重新高亮。
const HIGHLIGHT_CACHE_LIMIT: usize = 768;

pub struct SyntaxEngine {
    syntax_set: SyntaxSet,
    theme_set: ThemeSet,
    cache: Mutex<HashMap<SyntaxCacheKey, SyntaxCacheEntry>>,
    order: Mutex<VecDeque<SyntaxCacheKey>>,
}

impl SyntaxEngine {
    pub fn global() -> &'static Self {
        static ENGINE: OnceLock<SyntaxEngine> = OnceLock::new();
        ENGINE.get_or_init(|| Self {
            syntax_set: SyntaxSet::load_defaults_newlines(),
            theme_set: ThemeSet::load_defaults(),
            cache: Mutex::new(HashMap::new()),
            order: Mutex::new(VecDeque::new()),
        })
    }

    /// Highlights a block of code lines (without trailing `\n`) into `(byte_range, Hsla)` pairs,
    /// caching repeated unchanged blocks across frames.
    pub fn highlight_block_lines(
        &self,
        lang: Option<&str>,
        lines: &[&str],
        syntect_theme_name: &str,
    ) -> Arc<Vec<Vec<(Range<usize>, Hsla)>>> {
        let mut hasher = DefaultHasher::new();
        let mut total_bytes = 0usize;
        for &line in lines {
            line.hash(&mut hasher);
            total_bytes += line.len();
        }
        let key = SyntaxCacheKey {
            lang: lang.map(str::to_string),
            theme: syntect_theme_name.to_string(),
            code_hash: hasher.finish(),
            total_bytes,
            line_count: lines.len(),
        };

        if let Ok(guard) = self.cache.lock() {
            if let Some(entry) = guard.get(&key) {
                if entry.lines.len() == lines.len()
                    && entry.lines.iter().zip(lines.iter()).all(|(a, b)| a == b)
                {
                    return Arc::clone(&entry.highlights);
                }
            }
        }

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

        let arc = Arc::new(out);
        if let Ok(mut guard) = self.cache.lock() {
            if guard.len() >= HIGHLIGHT_CACHE_LIMIT {
                if let Ok(mut order) = self.order.lock() {
                    while guard.len() >= HIGHLIGHT_CACHE_LIMIT {
                        match order.pop_front() {
                            Some(old) => {
                                guard.remove(&old);
                            }
                            None => {
                                guard.clear();
                                break;
                            }
                        }
                    }
                    order.push_back(key.clone());
                }
            } else if let Ok(mut order) = self.order.lock() {
                order.push_back(key.clone());
            }
            guard.insert(
                key,
                SyntaxCacheEntry {
                    lines: lines.iter().map(|s| (*s).to_string()).collect(),
                    highlights: Arc::clone(&arc),
                },
            );
        }
        arc
    }
}
