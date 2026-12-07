use gpui::{Context, Hsla, rgba};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock};
use syntect::easy::HighlightLines;
use syntect::highlighting::ThemeSet;
use syntect::parsing::SyntaxSet;

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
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

/// 超过该行数或字节数的代码块首次未命中缓存时转交后台计算池，避免滚动或首帧掉帧。
pub const ASYNC_HIGHLIGHT_MIN_LINES: usize = 12;
pub const ASYNC_HIGHLIGHT_MIN_BYTES: usize = 512;

/// 后台异步语法高亮任务描述，同时附带缓存键以支持单飞去重。
#[derive(Debug, Clone)]
pub struct HighlightJob {
    key: SyntaxCacheKey,
    lang: Option<String>,
    theme: String,
    lines: Vec<String>,
}

/// 单行代码送入 `syntect` 高亮的最大字节数（4KB），防止压缩单行 JS/JSON 拖慢后台计算池。
const MAX_HIGHLIGHT_LINE_BYTES: usize = 4096;

/// 高亮缓存上限。大文档里代码块可达上千个，超出时按插入顺序淘汰最旧的条目，
/// 而不是整体清空——整体清空会让当前视口内所有代码块在同一帧里重新高亮。
const HIGHLIGHT_CACHE_LIMIT: usize = 768;

pub struct SyntaxEngine {
    syntax_set: &'static SyntaxSet,
    theme_set: &'static ThemeSet,
    cache: Mutex<HashMap<SyntaxCacheKey, SyntaxCacheEntry>>,
    order: Mutex<VecDeque<SyntaxCacheKey>>,
    in_flight: Mutex<HashSet<SyntaxCacheKey>>,
}

impl SyntaxEngine {
    pub fn global() -> &'static Self {
        static ENGINE: OnceLock<SyntaxEngine> = OnceLock::new();
        ENGINE.get_or_init(|| Self {
            syntax_set: zeroview_export::shared_syntax_set(),
            theme_set: zeroview_export::shared_theme_set(),
            cache: Mutex::new(HashMap::new()),
            order: Mutex::new(VecDeque::new()),
            in_flight: Mutex::new(HashSet::new()),
        })
    }

    fn build_key(lang: Option<&str>, lines: &[&str], syntect_theme_name: &str) -> SyntaxCacheKey {
        let mut hasher = DefaultHasher::new();
        let mut total_bytes = 0usize;
        for &line in lines {
            line.hash(&mut hasher);
            total_bytes += line.len();
        }
        SyntaxCacheKey {
            lang: lang.map(str::to_string),
            theme: syntect_theme_name.to_string(),
            code_hash: hasher.finish(),
            total_bytes,
            line_count: lines.len(),
        }
    }

    fn lookup_cached(
        &self,
        key: &SyntaxCacheKey,
        lines: &[&str],
    ) -> Option<Arc<Vec<Vec<(Range<usize>, Hsla)>>>> {
        let guard = self.cache.lock().ok()?;
        let entry = guard.get(key)?;
        if entry.lines.len() == lines.len()
            && entry.lines.iter().zip(lines.iter()).all(|(a, b)| a == b)
        {
            Some(Arc::clone(&entry.highlights))
        } else {
            None
        }
    }

    fn compute_highlights(
        &self,
        lang: Option<&str>,
        lines: &[&str],
        syntect_theme_name: &str,
    ) -> Arc<Vec<Vec<(Range<usize>, Hsla)>>> {
        let syntax = lang
            .and_then(|l| zeroview_export::find_syntax_for_lang(self.syntax_set, l))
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
            if line.len() > MAX_HIGHLIGHT_LINE_BYTES {
                // 超长压缩代码行跳过正则分词高亮，避免单一异常行占满计算线程。
                out.push(Vec::new());
                continue;
            }
            let mut line_with_nl = String::with_capacity(line.len() + 1);
            line_with_nl.push_str(line);
            line_with_nl.push('\n');

            let mut spans = Vec::new();
            if let Ok(ranges) = highlighter.highlight_line(&line_with_nl, self.syntax_set) {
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

        Arc::new(out)
    }

    fn store_cached(
        &self,
        key: SyntaxCacheKey,
        owned_lines: Vec<String>,
        arc: Arc<Vec<Vec<(Range<usize>, Hsla)>>>,
    ) {
        if let Ok(mut guard) = self.cache.lock() {
            let existed = guard.contains_key(&key);
            if !existed {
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
                } else if guard.len() >= HIGHLIGHT_CACHE_LIMIT {
                    guard.clear();
                }
            }
            guard.insert(
                key,
                SyntaxCacheEntry {
                    lines: owned_lines,
                    highlights: arc,
                },
            );
        }
    }

    /// 渲染路径专用快速查询：
    /// - 命中缓存直接返回；
    /// - 短小代码块直接同步完成（零首帧闪烁）；
    /// - 较大的代码块返回 `Err(HighlightJob)`，由渲染末尾统一批量派发给后台计算池。
    pub fn lookup_or_highlight_fast(
        &self,
        lang: Option<&str>,
        lines: &[&str],
        syntect_theme_name: &str,
    ) -> Result<Arc<Vec<Vec<(Range<usize>, Hsla)>>>, HighlightJob> {
        let key = Self::build_key(lang, lines, syntect_theme_name);
        if let Some(hit) = self.lookup_cached(&key, lines) {
            return Ok(hit);
        }
        if lines.len() < ASYNC_HIGHLIGHT_MIN_LINES && key.total_bytes < ASYNC_HIGHLIGHT_MIN_BYTES {
            let arc = self.compute_highlights(lang, lines, syntect_theme_name);
            let owned = lines.iter().map(|s| (*s).to_string()).collect();
            self.store_cached(key, owned, Arc::clone(&arc));
            return Ok(arc);
        }
        Err(HighlightJob {
            key,
            lang: lang.map(str::to_string),
            theme: syntect_theme_name.to_string(),
            lines: lines.iter().map(|s| (*s).to_string()).collect(),
        })
    }

    /// 尝试登记异步高亮任务；若相同内容已在缓存或已在后台计算中，则返回 `false`。
    pub fn try_begin_job(&self, job: &HighlightJob) -> bool {
        let line_refs: Vec<&str> = job.lines.iter().map(String::as_str).collect();
        if self.lookup_cached(&job.key, &line_refs).is_some() {
            return false;
        }
        let Ok(mut in_flight) = self.in_flight.lock() else {
            return false;
        };
        in_flight.insert(job.key.clone())
    }

    /// 在后台计算线程中同步执行高亮任务并写入全局缓存。
    pub fn execute_job_blocking(&self, job: HighlightJob) {
        let line_refs: Vec<&str> = job.lines.iter().map(String::as_str).collect();
        if self.lookup_cached(&job.key, &line_refs).is_none() {
            let arc = self.compute_highlights(job.lang.as_deref(), &line_refs, &job.theme);
            self.store_cached(job.key.clone(), job.lines, arc);
        }
        if let Ok(mut in_flight) = self.in_flight.lock() {
            in_flight.remove(&job.key);
        }
    }

    /// 同步计算或查缓存返回一组代码行的高亮结果，供导出/后台调用使用。
    #[allow(dead_code)]
    pub fn highlight_block_lines(
        &self,
        lang: Option<&str>,
        lines: &[&str],
        syntect_theme_name: &str,
    ) -> Arc<Vec<Vec<(Range<usize>, Hsla)>>> {
        let key = Self::build_key(lang, lines, syntect_theme_name);
        if let Some(hit) = self.lookup_cached(&key, lines) {
            return hit;
        }
        let arc = self.compute_highlights(lang, lines, syntect_theme_name);
        let owned = lines.iter().map(|s| (*s).to_string()).collect();
        self.store_cached(key, owned, Arc::clone(&arc));
        arc
    }
}

/// 批量去重并异步派发渲染帧收集到的未缓存大代码块高亮任务，完成后自动唤醒视图重绘。
pub fn spawn_highlight_jobs<V: 'static>(jobs: Vec<HighlightJob>, cx: &Context<V>) {
    if jobs.is_empty() {
        return;
    }
    let engine = SyntaxEngine::global();
    let mut unique_jobs = Vec::new();
    for job in jobs {
        if engine.try_begin_job(&job) {
            unique_jobs.push(job);
        }
    }
    if unique_jobs.is_empty() {
        return;
    }
    cx.spawn(async move |this, cx| {
        crate::io_pool::run_compute(move || {
            let engine = SyntaxEngine::global();
            for job in unique_jobs {
                engine.execute_job_blocking(job);
            }
        })
        .await;
        let _ = this.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{ASYNC_HIGHLIGHT_MIN_LINES, SyntaxEngine};

    #[test]
    fn small_block_highlights_synchronously_and_large_block_defers_until_executed() {
        let engine = SyntaxEngine::global();
        // 短代码块应直接同步返回高亮结果
        let small = ["fn main() {", "    println!(\"hi\");", "}"];
        assert!(
            engine
                .lookup_or_highlight_fast(Some("rust"), &small, "InspiredGitHub")
                .is_ok()
        );

        // 超过阈值的大代码块首次应返回后台任务，执行后再查询必命中缓存
        let large_owned: Vec<String> = (0..(ASYNC_HIGHLIGHT_MIN_LINES + 4))
            .map(|i| format!("let value_{i}: usize = {i} * 2 + 1; // unique_async_test_line"))
            .collect();
        let large_refs: Vec<&str> = large_owned.iter().map(String::as_str).collect();
        let job = match engine.lookup_or_highlight_fast(Some("rust"), &large_refs, "InspiredGitHub")
        {
            Ok(_) => panic!("未缓存的大代码块首次查询应返回异步任务"),
            Err(job) => job,
        };
        assert!(engine.try_begin_job(&job));
        assert!(!engine.try_begin_job(&job), "同内容重复登记应被单飞去重");
        engine.execute_job_blocking(job);
        let hit = engine
            .lookup_or_highlight_fast(Some("rust"), &large_refs, "InspiredGitHub")
            .expect("后台执行后应命中全局高亮缓存");
        assert_eq!(hit.len(), large_refs.len());
    }

    #[test]
    fn ultra_long_minified_code_line_skips_token_highlighting() {
        let engine = SyntaxEngine::global();
        let minified = "const a=1;".repeat(600); // 6KB > MAX_HIGHLIGHT_LINE_BYTES (4KB)
        let lines = ["let x = 42;", minified.as_str(), "let y = 7;"];
        let res = engine.highlight_block_lines(Some("javascript"), &lines, "InspiredGitHub");
        assert_eq!(res.len(), 3);
        assert!(!res[0].is_empty(), "正常代码行应照常输出高亮 span");
        assert!(res[1].is_empty(), "超长压缩单行应跳过逐 token 高亮保护性能");
        assert!(!res[2].is_empty(), "后续正常代码行应恢复高亮");
    }

    #[test]
    fn syntax_engine_shares_export_sets_and_highlights_modern_languages() {
        use std::collections::HashSet;

        let engine = SyntaxEngine::global();
        // 验证零重复内存分配：直接复用 zeroview-export 的进程唯一共享 SyntaxSet 与 ThemeSet
        assert!(std::ptr::eq(
            engine.syntax_set,
            zeroview_export::shared_syntax_set()
        ));
        assert!(std::ptr::eq(
            engine.theme_set,
            zeroview_export::shared_theme_set()
        ));

        let cases: &[(&str, &[&str])] = &[
            (
                "tsx",
                &["const App = (): JSX.Element => <div className=\"a\">{42}</div>;"],
            ),
            (
                "toml",
                &["[package]", "name = \"zeroview\"", "edition = \"2024\""],
            ),
            (
                "dockerfile",
                &[
                    "FROM rust:1.85-slim",
                    "WORKDIR /app",
                    "RUN cargo build --release",
                ],
            ),
            (
                "rust,no_run",
                &["pub fn answer(x: usize) -> usize { x + 42 }"],
            ),
        ];

        for &(lang, lines) in cases {
            let highlighted = engine.highlight_block_lines(Some(lang), lines, "InspiredGitHub");
            assert_eq!(highlighted.len(), lines.len());
            let unique_colors: HashSet<(u32, u32, u32)> = highlighted
                .iter()
                .flatten()
                .map(|(_, c)| {
                    (
                        (c.h * 1000.0).round() as u32,
                        (c.s * 1000.0).round() as u32,
                        (c.l * 1000.0).round() as u32,
                    )
                })
                .collect();
            assert!(
                unique_colors.len() >= 2,
                "现代语言 `{lang}` 应生成多种彩色语法高亮区间，实际颜色数: {}",
                unique_colors.len()
            );
        }

        // plain / text 走纯文本语法，不会产生多种语法高亮色
        let plain_res = engine.highlight_block_lines(
            Some("plain"),
            &["const x: number = 42;"],
            "InspiredGitHub",
        );
        let plain_colors: HashSet<(u32, u32, u32)> = plain_res
            .iter()
            .flatten()
            .map(|(_, c)| {
                (
                    (c.h * 1000.0).round() as u32,
                    (c.s * 1000.0).round() as u32,
                    (c.l * 1000.0).round() as u32,
                )
            })
            .collect();
        assert!(
            plain_colors.len() <= 1,
            "plain 标识不应输出多种语法着色，实际: {}",
            plain_colors.len()
        );
    }
}
