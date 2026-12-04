use regex::{Regex, RegexBuilder};
use ropey::Rope;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

const FUZZY_BASE_MATCH: i32 = 10;
const FUZZY_CONSECUTIVE_BONUS: i32 = 16;
const FUZZY_WORD_START_BONUS: i32 = 14;
const FUZZY_FIRST_CHAR_BONUS: i32 = 4;
const FUZZY_GAP_PENALTY: i32 = 1;
const FUZZY_DP_MAX_TARGET_CHARS: usize = 512;
const FUZZY_DP_MAX_QUERY_CHARS: usize = 64;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FindOptions {
    pub query: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindMatch {
    pub range: Range<usize>,
}

/// 单个字符串的模糊子序列匹配结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub score: i32,
    /// 命中字符在目标字符串中的字符下标（按升序排列）
    pub matched_char_indices: Vec<usize>,
}

/// Quick Open 排序后的文件候选条目及命中高亮坐标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickOpenCandidate {
    pub path: PathBuf,
    pub display_name: String,
    pub rel_dir: String,
    pub score: i32,
    pub name_highlights: Vec<usize>,
    pub dir_highlights: Vec<usize>,
}

#[inline]
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 按查找选项编译正则表达式。
///
/// 非正则全词模式下，仅在首/尾字符本身属于单词字符（字母、数字或下划线）时
/// 才补全对应的 `\b` 边界，避免对 `C++`、`foo()`、`->` 等含符号词组误加词界导致 0 命中。
pub fn compile_find_regex(options: &FindOptions) -> Result<Regex, String> {
    if options.query.is_empty() {
        return Err("查找内容不能为空".to_string());
    }

    let pattern = if options.use_regex {
        if options.whole_word {
            format!(r"\b(?:{})\b", options.query)
        } else {
            options.query.clone()
        }
    } else {
        let escaped = regex::escape(&options.query);
        if options.whole_word {
            let prefix = if options.query.chars().next().is_some_and(is_word_char) {
                r"\b"
            } else {
                ""
            };
            let suffix = if options.query.chars().last().is_some_and(is_word_char) {
                r"\b"
            } else {
                ""
            };
            format!("{prefix}{escaped}{suffix}")
        } else {
            escaped
        }
    };

    RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .multi_line(true)
        .build()
        .map_err(|err| err.to_string())
}

/// 校验查找选项是否合法；空串直接返回 `Ok(())`，正则或需走正则引擎的模式校验能否成功编译。
pub fn validate_find_options(options: &FindOptions) -> Result<(), String> {
    if options.query.is_empty() {
        return Ok(());
    }
    if options.use_regex || options.whole_word || !options.case_sensitive {
        compile_find_regex(options).map(|_| ())
    } else {
        Ok(())
    }
}

pub fn find_matches(text: &str, options: &FindOptions) -> Result<Vec<FindMatch>, String> {
    if options.query.is_empty() {
        return Ok(Vec::new());
    }

    // 高频场景快路径：纯字面量且大小写敏感、非全词匹配时直接用字节子串匹配，避免编译 Regex。
    if !options.use_regex && options.case_sensitive && !options.whole_word {
        return Ok(text
            .match_indices(&options.query)
            .map(|(start, s)| FindMatch {
                range: start..(start + s.len()),
            })
            .collect());
    }

    let regex = compile_find_regex(options)?;

    Ok(regex
        .find_iter(text)
        .filter(|m| m.start() < m.end())
        .map(|m| FindMatch {
            range: m.start()..m.end(),
        })
        .collect())
}

/// 面向后台计算线程的 Rope 全文查找：主线程只需 O(1) 克隆 `Rope` 即可脱手计算。
pub fn find_matches_rope(rope: &Rope, options: &FindOptions) -> Result<Vec<FindMatch>, String> {
    if options.query.is_empty() {
        return Ok(Vec::new());
    }
    let text = rope.to_string();
    find_matches(&text, options)
}

fn validate_match_range(text: &str, match_range: &Range<usize>) -> Result<(), String> {
    if match_range.start > match_range.end
        || match_range.end > text.len()
        || !text.is_char_boundary(match_range.start)
        || !text.is_char_boundary(match_range.end)
    {
        return Err("无效的匹配区间".to_string());
    }
    Ok(())
}

/// 内部展开 helper：当匹配区间在 `text` 上精确命中时返回 `Ok(Some(展开文本))`，未命中返回 `Ok(None)`。
pub(crate) fn try_expand_replacement_for_match(
    text: &str,
    match_range: Range<usize>,
    options: &FindOptions,
    replacement: &str,
) -> Result<Option<String>, String> {
    validate_match_range(text, &match_range)?;
    if !options.use_regex || options.query.is_empty() {
        return Ok(Some(replacement.to_string()));
    }

    let regex = compile_find_regex(options)?;
    if let Some(caps) = regex.captures_at(text, match_range.start)
        && let Some(m0) = caps.get(0)
        && m0.start() == match_range.start
        && m0.end() == match_range.end
    {
        let mut expanded = String::with_capacity(replacement.len());
        caps.expand(replacement, &mut expanded);
        return Ok(Some(expanded));
    }
    Ok(None)
}

/// 校验 `text` 中 `match_range` 是否精确满足非正则查找选项（含大小写敏感与全词边界语义）。
pub(crate) fn is_literal_match_at(
    text: &str,
    match_range: Range<usize>,
    options: &FindOptions,
) -> Result<bool, String> {
    if options.query.is_empty()
        || match_range.start >= match_range.end
        || match_range.end > text.len()
        || !text.is_char_boundary(match_range.start)
        || !text.is_char_boundary(match_range.end)
    {
        return Ok(false);
    }
    if options.case_sensitive && !options.whole_word {
        return Ok(text[match_range] == options.query);
    }
    let regex = compile_find_regex(options)?;
    Ok(regex
        .find_at(text, match_range.start)
        .is_some_and(|m| m.start() == match_range.start && m.end() == match_range.end))
}

/// 按查找选项为单个匹配区间展开替换文本（正则模式支持 `$1`/`$2`/`${name}`/`$$` 捕获组）。
pub fn expand_replacement_for_match(
    text: &str,
    match_range: Range<usize>,
    options: &FindOptions,
    replacement: &str,
) -> Result<String, String> {
    match try_expand_replacement_for_match(text, match_range, options, replacement)? {
        Some(expanded) => Ok(expanded),
        None => Ok(replacement.to_string()),
    }
}

/// 单遍线性 O(N) 构造全部替换后的文本，彻底规避反复 `String::replace_range` 的 O(K·N) 平方退化。
pub fn replace_all_in_text(text: &str, matches: &[FindMatch], replacement: &str) -> String {
    if matches.is_empty() {
        return text.to_string();
    }
    let matched_bytes: usize = matches.iter().map(|m| m.range.len()).sum();
    let new_len = text
        .len()
        .saturating_sub(matched_bytes)
        .saturating_add(matches.len().saturating_mul(replacement.len()));
    let mut out = String::with_capacity(new_len);
    let mut cursor = 0usize;
    for m in matches {
        if m.range.start >= cursor && m.range.end <= text.len() {
            out.push_str(&text[cursor..m.range.start]);
            out.push_str(replacement);
            cursor = m.range.end;
        }
    }
    if cursor <= text.len() {
        out.push_str(&text[cursor..]);
    }
    out
}

/// 按查找选项单遍线性 O(N) 替换全文所有非空匹配（正则模式直接展开捕获组）。
/// 返回 `Ok(Some((替换次数, 新文本)))`；若无有效匹配则返回 `Ok(None)`；选项非法返回 `Err`。
pub fn replace_all_with_options(
    text: &str,
    options: &FindOptions,
    replacement: &str,
) -> Result<Option<(usize, String)>, String> {
    if options.query.is_empty() {
        return Ok(None);
    }
    if !options.use_regex {
        let matches = find_matches(text, options)?;
        if matches.is_empty() {
            return Ok(None);
        }
        let count = matches.len();
        let replaced = replace_all_in_text(text, &matches, replacement);
        return Ok(Some((count, replaced)));
    }

    let regex = compile_find_regex(options)?;
    let mut count = 0usize;
    let mut out: Option<String> = None;
    let mut cursor = 0usize;
    for caps in regex.captures_iter(text) {
        let Some(m0) = caps.get(0) else {
            continue;
        };
        if m0.start() >= m0.end() || m0.start() < cursor {
            continue;
        }
        let buf = out.get_or_insert_with(|| String::with_capacity(text.len()));
        buf.push_str(&text[cursor..m0.start()]);
        caps.expand(replacement, buf);
        cursor = m0.end();
        count += 1;
    }

    match out {
        Some(mut buf) if count > 0 => {
            buf.push_str(&text[cursor..]);
            Ok(Some((count, buf)))
        }
        _ => Ok(None),
    }
}

/// 面向后台计算线程的 Rope 全部替换：返回 `Ok(Some((替换次数, 新文本)))`，无匹配则返回 `Ok(None)`。
pub fn replace_all_in_rope(
    rope: &Rope,
    options: &FindOptions,
    replacement: &str,
) -> Result<Option<(usize, String)>, String> {
    if options.query.is_empty() {
        return Ok(None);
    }
    let text = rope.to_string();
    replace_all_with_options(&text, options, replacement)
}

/// 查找 `cursor_byte` 之后的首个匹配项（O(log N) 二分，越界回绕到第 0 项）。
pub fn next_match_index(matches: &[FindMatch], cursor_byte: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let pos = matches.partition_point(|m| m.range.start < cursor_byte);
    Some(if pos < matches.len() { pos } else { 0 })
}

/// 查找严格位于 `cursor_byte` 之前的最后一个匹配项（O(log N) 二分，无则回绕到末项）。
pub fn prev_match_index(matches: &[FindMatch], cursor_byte: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let pos = matches.partition_point(|m| m.range.start < cursor_byte);
    Some(if pos > 0 { pos - 1 } else { matches.len() - 1 })
}

#[inline]
fn is_fuzzy_word_start(t_orig: &[char], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let cur = t_orig[idx];
    let prev = t_orig[idx - 1];
    if matches!(prev, '/' | '\\' | '-' | '_' | '.' | ' ' | ':' | '\t') {
        return true;
    }
    cur.is_uppercase()
        && (!prev.is_uppercase()
            || t_orig
                .get(idx + 1)
                .is_some_and(|next| next.is_lowercase()))
}

fn fuzzy_match_greedy_fallback(
    q_chars: &[char],
    t_lower: &[char],
    word_starts: &[bool],
) -> Option<FuzzyMatch> {
    let mut indices = Vec::with_capacity(q_chars.len());
    let mut qi = 0usize;
    let mut score = 0i32;
    let mut prev_ix: Option<usize> = None;
    for (j, &tc) in t_lower.iter().enumerate() {
        if tc == q_chars[qi] {
            score += FUZZY_BASE_MATCH;
            if word_starts[j] {
                score += FUZZY_WORD_START_BONUS;
            }
            if j == 0 && qi == 0 {
                score += FUZZY_FIRST_CHAR_BONUS;
            }
            if let Some(p) = prev_ix {
                if j == p + 1 {
                    score += FUZZY_CONSECUTIVE_BONUS;
                } else {
                    score -= ((j - p - 1) as i32) * FUZZY_GAP_PENALTY;
                }
            }
            indices.push(j);
            prev_ix = Some(j);
            qi += 1;
            if qi == q_chars.len() {
                break;
            }
        }
    }
    if qi == q_chars.len() {
        Some(FuzzyMatch {
            score: score - (t_lower.len() as i32),
            matched_char_indices: indices,
        })
    } else {
        None
    }
}

/// 纯 Rust 动态规划子序列模糊匹配打分器：
/// 优先命中词首边界（分隔符后/驼峰大写/首字符）与连续字符段，并返回最高分及升序字符索引。
pub fn fuzzy_match_subsequence(query: &str, target: &str) -> Option<FuzzyMatch> {
    if query.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            matched_char_indices: Vec::new(),
        });
    }

    let q_chars: Vec<char> = query
        .chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect();
    let m = q_chars.len();

    // 在分配 t_orig / t_lower 之前先对 target.chars() 做零堆分配流式子序列预检，未命中直接返回 None。
    let mut qi = 0usize;
    let mut n = 0usize;
    for tc in target.chars() {
        n += 1;
        if qi < m {
            let tc_lower = tc.to_lowercase().next().unwrap_or(tc);
            if tc_lower == q_chars[qi] {
                qi += 1;
            }
        }
    }
    if qi < m || n < m {
        return None;
    }

    let mut t_orig: Vec<char> = Vec::with_capacity(n);
    let mut t_lower: Vec<char> = Vec::with_capacity(n);
    for c in target.chars() {
        t_orig.push(c);
        t_lower.push(c.to_lowercase().next().unwrap_or(c));
    }

    let word_starts: Vec<bool> = (0..n).map(|j| is_fuzzy_word_start(&t_orig, j)).collect();
    if n > FUZZY_DP_MAX_TARGET_CHARS || m > FUZZY_DP_MAX_QUERY_CHARS {
        return fuzzy_match_greedy_fallback(&q_chars, &t_lower, &word_starts);
    }

    let mut dp_prev: Vec<Option<i32>> = vec![None; n];
    let mut dp_curr: Vec<Option<i32>> = vec![None; n];
    let mut back: Vec<i32> = vec![-1; m * n];

    for j in 0..n {
        if t_lower[j] == q_chars[0] {
            let bonus = if word_starts[j] {
                FUZZY_WORD_START_BONUS
            } else {
                0
            } + if j == 0 {
                FUZZY_FIRST_CHAR_BONUS
            } else {
                0
            };
            dp_prev[j] = Some(FUZZY_BASE_MATCH + bonus);
        }
    }

    for (i, &qc) in q_chars.iter().enumerate().skip(1) {
        dp_curr.fill(None);
        // 维护前缀最优转移值 `dp_prev[p] + p * GAP_PENALTY`，实现 O(m·n) 线性转移。
        let mut best_shifted: Option<(i32, usize)> = None;
        for j in 0..n {
            if t_lower[j] == qc {
                let word_bonus = if word_starts[j] {
                    FUZZY_WORD_START_BONUS
                } else {
                    0
                };
                let mut best_for_j: Option<(i32, usize)> = None;
                if let Some((bs_val, bs_p)) = best_shifted {
                    let cand = bs_val - ((j as i32 - 1) * FUZZY_GAP_PENALTY)
                        + FUZZY_BASE_MATCH
                        + word_bonus;
                    best_for_j = Some((cand, bs_p));
                }
                if j > 0
                    && let Some(prev_adj) = dp_prev[j - 1]
                {
                    let consec =
                        prev_adj + FUZZY_BASE_MATCH + FUZZY_CONSECUTIVE_BONUS + word_bonus;
                    if best_for_j.is_none_or(|(best_val, _)| consec >= best_val) {
                        best_for_j = Some((consec, j - 1));
                    }
                }
                if let Some((score, prev_j)) = best_for_j {
                    dp_curr[j] = Some(score);
                    back[i * n + j] = prev_j as i32;
                }
            }
            if let Some(pv) = dp_prev[j] {
                let shifted = pv + (j as i32) * FUZZY_GAP_PENALTY;
                if best_shifted.is_none_or(|(v, _)| shifted > v) {
                    best_shifted = Some((shifted, j));
                }
            }
        }
        std::mem::swap(&mut dp_prev, &mut dp_curr);
    }

    let mut best_end: Option<(i32, usize)> = None;
    for (j, val) in dp_prev.iter().enumerate() {
        if let Some(score) = *val
            && best_end.is_none_or(|(best_s, _)| score > best_s)
        {
            best_end = Some((score, j));
        }
    }
    let (raw_score, end_j) = best_end?;
    let mut matched_char_indices = Vec::with_capacity(m);
    let mut cur = end_j as i32;
    for i in (0..m).rev() {
        if cur < 0 {
            return None;
        }
        let idx = cur as usize;
        matched_char_indices.push(idx);
        cur = back[i * n + idx];
    }
    matched_char_indices.reverse();

    Some(FuzzyMatch {
        score: raw_score - (n as i32),
        matched_char_indices,
    })
}

fn split_display_and_rel_dir(path: &Path, workspace_root: Option<&Path>) -> (String, String) {
    let display_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let rel_dir = match workspace_root.and_then(|root| path.strip_prefix(root).ok()) {
        Some(rel) => rel
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        None => path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    (display_name, rel_dir)
}

/// 对 Quick Open 候选文件列表执行相关性排序与高亮索引提取。
///
/// - 文件名独立命中额外 `+120` 权重，确保文件名命中永远排在仅目录命中之前；
/// - 最近打开文件追加 `+40 - 2*rank` 加权；
/// - 空查询时按最近打开优先，其次按相对路径字典序返回前 `limit` 项。
pub fn rank_quick_open_paths(
    query: &str,
    paths: &[PathBuf],
    workspace_root: Option<&Path>,
    recent_files: &[PathBuf],
    limit: usize,
) -> Vec<QuickOpenCandidate> {
    if limit == 0 || paths.is_empty() {
        return Vec::new();
    }

    let mut recent_ranks: HashMap<&Path, usize> = HashMap::with_capacity(recent_files.len());
    for (idx, p) in recent_files.iter().enumerate() {
        recent_ranks.entry(p.as_path()).or_insert(idx);
    }

    let trimmed = query.trim();
    if trimmed.is_empty() {
        let mut items: Vec<(Option<usize>, String, QuickOpenCandidate)> = paths
            .iter()
            .map(|p| {
                let (display_name, rel_dir) = split_display_and_rel_dir(p, workspace_root);
                let rel_key = if rel_dir.is_empty() {
                    display_name.clone()
                } else {
                    format!("{rel_dir}/{display_name}")
                };
                let recent_rank = recent_ranks.get(p.as_path()).copied();
                let score = recent_rank.map_or(0, |rank| (40_i32 - (rank as i32) * 2).max(1));
                let cand = QuickOpenCandidate {
                    path: p.clone(),
                    display_name,
                    rel_dir,
                    score,
                    name_highlights: Vec::new(),
                    dir_highlights: Vec::new(),
                };
                (recent_rank, rel_key, cand)
            })
            .collect();

        items.sort_by(|a, b| match (a.0, b.0) {
            (Some(ra), Some(rb)) => ra.cmp(&rb).then_with(|| a.1.cmp(&b.1)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.1.cmp(&b.1),
        });
        items.truncate(limit);
        return items.into_iter().map(|(_, _, c)| c).collect();
    }

    let mut scored: Vec<(i32, usize, String, QuickOpenCandidate)> = Vec::new();
    for p in paths {
        let (display_name, rel_dir) = split_display_and_rel_dir(p, workspace_root);
        let recent_bonus = recent_ranks
            .get(p.as_path())
            .copied()
            .map_or(0, |rank| (40_i32 - (rank as i32) * 2).max(0));

        let (base_score, name_highlights, dir_highlights) =
            if let Some(name_match) = fuzzy_match_subsequence(trimmed, &display_name) {
                (
                    name_match.score + 120,
                    name_match.matched_char_indices,
                    Vec::new(),
                )
            } else if !rel_dir.is_empty() {
                let full_rel = format!("{rel_dir}/{display_name}");
                let Some(full_match) = fuzzy_match_subsequence(trimmed, &full_rel) else {
                    continue;
                };
                let dir_char_len = rel_dir.chars().count();
                let mut dir_hl = Vec::new();
                let mut name_hl = Vec::new();
                for ix in full_match.matched_char_indices {
                    if ix < dir_char_len {
                        dir_hl.push(ix);
                    } else if ix > dir_char_len {
                        name_hl.push(ix - dir_char_len - 1);
                    }
                }
                let partial_name_bonus = if !name_hl.is_empty() { 30 } else { 0 };
                (full_match.score + partial_name_bonus, name_hl, dir_hl)
            } else {
                continue;
            };

        let total_score = base_score + recent_bonus;
        let name_len = display_name.chars().count();
        let rel_key = if rel_dir.is_empty() {
            display_name.clone()
        } else {
            format!("{rel_dir}/{display_name}")
        };
        scored.push((
            total_score,
            name_len,
            rel_key,
            QuickOpenCandidate {
                path: p.clone(),
                display_name,
                rel_dir,
                score: total_score,
                name_highlights,
                dir_highlights,
            },
        ));
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    scored.truncate(limit);
    scored.into_iter().map(|(_, _, _, c)| c).collect()
}
