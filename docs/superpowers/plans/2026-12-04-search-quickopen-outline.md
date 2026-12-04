# ZeroView 子项目 B（搜索、Quick Open 与大纲检索体系）实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 为 ZeroView 全面升级文档内精确查找与正则捕获组替换、Quick Open 模糊匹配与键盘流、工作区全局全文搜索（侧边栏「搜索」页签）以及大纲标题清洗、滚动跟随（Scroll Spy）、稳定折叠与过滤工具栏。

**Architecture:** 坚持无头内核与 UI 严格解耦且零新增外部依赖：`zeroview-core` 承接精确全词边界、正则捕获组替换、纯 Rust 子序列模糊打分、标题 Markdown 剥离、HTML 注释跳过及文档级 `outline_collapsed` 自动偏移维护；`zeroview-workspace` 通过内部依赖 `zeroview-core` 实现优先覆盖未保存内存 `Rope` 快照的可取消全局检索引擎 `workspace_search.rs` 并扩展 `SidebarTab::Search`；`zeroview-app` 在 `text_input.rs`/`actions.rs`/`editor_view.rs`/`app_state.rs`/`panels.rs`/`sidebar.rs` 中完成 `NavInput` 导航转发、正文与代码块精确四层高亮叠加、折叠块自动展开、查找条/Quick Open 键盘闭环、三页签侧边栏全局搜索与大纲 Scroll Spy 联动。

**Tech Stack:** Rust (Edition 2024)、GPUI `0.2.2`、`regex 1`、`ropey 1.6`、`serde 1`、Cargo workspace 单元测试（零新增外部 crate）。

## Global Constraints

- 所有对话、文档、代码注释与面向用户的 UI 文案全部使用中文。
- 保持 `zeroview-core` 与 `zeroview-workspace` 为无头纯 Rust crate，不引入 GPUI 依赖；全期**零新增外部 crate 依赖**（允许 `zeroview-workspace` 依赖内部 `zeroview-core` 与工作区既有 `ropey`）。
- 严禁在 UI 主线程执行工作区磁盘遍历或文件读取，全局搜索统一通过 `run_background_io` + `CancelToken` 异步可取消执行。
- 表格单元格编辑等普通 `SimpleTextInput` 不得被新增导航键拦截破坏，仅 `emit_nav_keys = true` 的输入框挂载 `"NavInput"` 上下文。
- 必须确保 `cargo test --workspace` 全绿、零自研 crate 编译警告且 `cargo clippy --workspace --all-targets` 零错误。
- 所有任务按 TDD 节奏推进：先写失败测试 → 运行确认失败 → 最小化实现通过 → 运行验证 → 独立提交。

---

## 文件结构映射

- Modify: `crates/zeroview-core/src/search.rs` — 新增 `compile_find_regex`、`validate_find_options`、`expand_replacement_for_match`、`replace_all_with_options`、`FuzzyMatch`、`QuickOpenCandidate`、`fuzzy_match_subsequence`、`rank_quick_open_paths`。
- Modify: `crates/zeroview-core/src/outline.rs` — 新增 `strip_inline_markdown`、修复 `locate_heading_tag` 跳过 HTML 注释、新增 `shift_collapsed_offsets`、`remap_collapsed_offsets`、`filter_outline_indices`。
- Modify: `crates/zeroview-core/src/document.rs` — 将 `outline_collapsed: HashSet<usize>` 下沉至 `Document` 并在增量/全量重解析中自动同步；升级单次/全部替换接入捕获组展开。
- Modify: `crates/zeroview-core/src/lib.rs` — 导出新增类型/函数并补充全套无头单元测试。
- Modify: `crates/zeroview-workspace/Cargo.toml` — 引入内部依赖 `zeroview-core = { path = "../zeroview-core" }` 与 `ropey.workspace = true`。
- Modify: `crates/zeroview-workspace/src/config.rs` — 扩展 `SidebarTab::{Files, Outline, Search}`。
- Create: `crates/zeroview-workspace/src/workspace_search.rs` — 实现 `WorkspaceSearchConfig`、`SearchLineHit`、`WorkspaceSearchFileResult`、`WorkspaceSearchOutcome`、`search_workspace_files`。
- Modify: `crates/zeroview-workspace/src/lib.rs` — 导出全局检索类型/函数并补充单元测试。
- Modify: `crates/zeroview-app/src/text_input.rs` — 新增 `emit_nav_keys`、`NavInput` 键上下文与 `SimpleInputEvent::{ShiftSubmitted, MoveUp, MoveDown, Tab, ShiftTab}`。
- Modify: `crates/zeroview-app/src/actions.rs` — 新增 `GlobalSearch`、`FindNext`、`FindPrev`、`ShowSearchTab` 与对应 `ShortcutHint`、原生菜单项与单测。
- Modify: `crates/zeroview-app/src/editor_view.rs` — 实现普通行与代码块精确查找高亮与当前命中区分色、`reveal_block_for_offset`、`jump_to_match_range`、视口驱动 Scroll Spy 与 `EditorEvent::OutlineFocusChanged`。
- Modify: `crates/zeroview-app/src/app_state.rs` — 升级查找替换键盘流与正则报错；升级 Quick Open 模糊打分与键盘导航；接入全局全文搜索状态、防抖异步任务与点击精准跳转（含 `pending_jump_by_doc_id`）；监听 `OutlineFocusChanged` 自动滚入大纲。
- Modify: `crates/zeroview-app/src/panels.rs` — 升级查找条（红框报错、折叠箭头、中文 Tooltip、避让 `conflict-banner`）；升级 Quick Open 模糊高亮与键盘选中样式；同步非 macOS 菜单与关于弹窗快捷键表。
- Modify: `crates/zeroview-app/src/sidebar.rs` — 升级三页签头部（`文件`/`大纲`/`搜索`）；实现「搜索」页签虚拟化分组列表；为「大纲」页签新增过滤框、祖先保留展示与全部展开/折叠按钮。
- Modify: `README.md` — 补充 `⌘⇧F`/`Ctrl+Shift+F` 与 `⌘G`/`F3` 快捷键说明。

---

### Task 1: `zeroview-core` 查找替换内核升级与纯 Rust 模糊匹配打分器

**Files:**
- Modify: `crates/zeroview-core/src/search.rs:1-132`
- Modify: `crates/zeroview-core/src/document.rs:1750-1805`
- Modify: `crates/zeroview-core/src/lib.rs:30-38`
- Modify: `crates/zeroview-app/src/app_state.rs:3335-3345`（同步 `replace_current_in_matches` 签名确保工作区时刻可编译）
- Test: `crates/zeroview-core/src/lib.rs`（测试模块末尾）

**Interfaces:**
- Produces:
  - `zeroview_core::compile_find_regex(options: &FindOptions) -> Result<regex::Regex, String>`
  - `zeroview_core::validate_find_options(options: &FindOptions) -> Result<(), String>`
  - `zeroview_core::expand_replacement_for_match(text: &str, match_range: Range<usize>, options: &FindOptions, replacement: &str) -> Result<String, String>`
  - `zeroview_core::replace_all_with_options(text: &str, options: &FindOptions, replacement: &str) -> Result<Option<(usize, String)>, String>`
  - `zeroview_core::FuzzyMatch { pub score: i32, pub matched_char_indices: Vec<usize> }`
  - `zeroview_core::QuickOpenCandidate { pub path: PathBuf, pub display_name: String, pub rel_dir: String, pub score: i32, pub name_highlights: Vec<usize>, pub dir_highlights: Vec<usize> }`
  - `zeroview_core::fuzzy_match_subsequence(query: &str, target: &str) -> Option<FuzzyMatch>`
  - `zeroview_core::rank_quick_open_paths(query: &str, paths: &[PathBuf], workspace_root: Option<&Path>, recent_files: &[PathBuf], limit: usize) -> Vec<QuickOpenCandidate>`
  - `Document::replace_current_in_matches(&mut self, matches: &[FindMatch], options: &FindOptions, replacement: &str) -> Result<Option<(usize, isize)>, String>`

- [ ] **Step 1: 在 `crates/zeroview-core/src/lib.rs` 编写失败测试**

在 `crates/zeroview-core/src/lib.rs` 测试模块末尾新增：

```rust
    #[test]
    fn whole_word_search_handles_symbols_and_validates_regex() {
        let text = "use C++ and myC++ and foo() and bar_foo()";
        let cpp = FindOptions {
            query: "C++".into(),
            case_sensitive: true,
            whole_word: true,
            use_regex: false,
        };
        let m = find_matches(text, &cpp).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(&text[m[0].range.clone()], "C++");
        assert_eq!(m[0].range.start, 4);

        let call = FindOptions {
            query: "foo()".into(),
            case_sensitive: true,
            whole_word: true,
            use_regex: false,
        };
        let m2 = find_matches(text, &call).unwrap();
        assert_eq!(m2.len(), 1);
        assert_eq!(m2[0].range.start, 22);

        let bad = FindOptions {
            query: "[unclosed".into(),
            use_regex: true,
            ..FindOptions::default()
        };
        assert!(validate_find_options(&bad).is_err());
    }

    #[test]
    fn regex_replacement_expands_capture_groups_for_single_and_all() {
        let opts = FindOptions {
            query: r"(\w+)-(\d+)".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: true,
        };
        let text = "item-12 and box-34";
        let (count, replaced) = replace_all_with_options(text, &opts, "$2:$1").unwrap().unwrap();
        assert_eq!(count, 2);
        assert_eq!(replaced, "12:item and 34:box");

        let mut doc = Document::new(1, text, None);
        let matches = doc.find_all(&opts).unwrap();
        doc.jump_next_match(&matches);
        let (ix, delta) = doc
            .replace_current_in_matches(&matches, &opts, "$2:$1")
            .unwrap()
            .unwrap();
        assert_eq!(ix, 0);
        assert_eq!(delta, 0);
        assert_eq!(doc.buffer.text(), "12:item and box-34");
    }

    #[test]
    fn fuzzy_match_and_quick_open_ranking_prioritize_filename_and_recency() {
        let m = fuzzy_match_subsequence("zvd", "ZeroViewDoc.md").unwrap();
        assert_eq!(m.matched_char_indices, vec![0, 4, 8]);
        assert!(fuzzy_match_subsequence("xyz", "ZeroViewDoc.md").is_none());

        let cn = fuzzy_match_subsequence("笔记", "工作笔记摘要.md").unwrap();
        assert_eq!(cn.matched_char_indices, vec![2, 3]);

        let root = std::path::Path::new("/ws");
        let paths = vec![
            std::path::PathBuf::from("/ws/arch/notes.md"),
            std::path::PathBuf::from("/ws/docs/architecture.md"),
            std::path::PathBuf::from("/ws/docs/arch.md"),
        ];
        let recents = vec![std::path::PathBuf::from("/ws/docs/architecture.md")];
        let ranked = rank_quick_open_paths("arch", &paths, Some(root), &recents, 10);
        assert_eq!(ranked.len(), 3);
        // 文件名命中（docs/arch.md、docs/architecture.md）必须排在仅目录命中（arch/notes.md）之前
        assert_ne!(ranked[0].path, paths[0]);
        assert_eq!(ranked[2].path, paths[0]);
        assert!(!ranked[0].name_highlights.is_empty());
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p zeroview-core whole_word_search_handles_symbols`
Expected: FAIL，提示 `validate_find_options` / `replace_all_with_options` / `fuzzy_match_subsequence` / `rank_quick_open_paths` 未定义。

- [ ] **Step 3: 实现 `crates/zeroview-core/src/search.rs`、`document.rs`、`lib.rs` 并同步 `app_state.rs` 调用点**

1. 在 `crates/zeroview-core/src/search.rs` 中实现：
   - `compile_find_regex(options: &FindOptions) -> Result<Regex, String>`：当 `!options.use_regex && options.whole_word` 时，仅在 `query.chars().next()` 满足 `is_word_char`（`c.is_alphanumeric() || c == '_'`）前置 `\b`，仅在 `query.chars().last()` 满足 `is_word_char` 后置 `\b`。
   - `validate_find_options(options: &FindOptions) -> Result<(), String>`：空串返回 `Ok(())`，否则当 `options.use_regex || options.whole_word || !options.case_sensitive` 时验证 `compile_find_regex(options).map(|_| ())`。
   - `expand_replacement_for_match(text, match_range, options, replacement) -> Result<String, String>`：非正则直接返回 `replacement.to_string()`；正则模式编译 `compile_find_regex(options)?` 并在 `match_range` 上通过 `captures_at(text, match_range.start)`（确保命中区间严格等于 `match_range`）调用 `caps.expand(replacement, &mut expanded)` 展开 `$1`/`$2`/`${name}`/`$$`。
   - `replace_all_with_options(text, options, replacement) -> Result<Option<(usize, String)>, String>`：正则模式单遍 `regex.captures_iter(text)` 展开拼接，非正则模式走 `find_matches` + `replace_all_in_text`；更新 `replace_all_in_rope` 委托调用 `replace_all_with_options`。
   - 实现 `FuzzyMatch`、`QuickOpenCandidate`、`fuzzy_match_subsequence(query, target)`（动态规划寻找最优子序列匹配路径，优先词首边界与连续命中，返回最高分及升序字符索引 `matched_char_indices`）与 `rank_quick_open_paths(query, paths, workspace_root, recent_files, limit)`（文件名命中额外 `+120`、最近文件加权 `+40 - 2*rank`，空查询优先最近打开再按相对路径字典序排序）。
2. 在 `crates/zeroview-core/src/document.rs` 中更新 `replace_current_in_matches` 接收 `options: &FindOptions` 并返回 `Result<Option<(usize, isize)>, String>`，内部通过 `expand_replacement_for_match` 计算展开文本再 `replace_range`；同步更新 `replace_current_match` 与 `replace_all_matches`（调用 `replace_all_with_options`）。
3. 在 `crates/zeroview-core/src/lib.rs` 导出新增类型与函数，并同步修改 `crates/zeroview-app/src/app_state.rs:3337` 传入 `&opts`（处理 `Result`）。

- [ ] **Step 4: 运行测试与全工作区检查**

Run: `cargo test -p zeroview-core && cargo check --workspace --all-targets`
Expected: PASS，零错误零自研 crate 警告。

- [ ] **Step 5: 提交 Task 1**

```bash
git add crates/zeroview-core/src/search.rs crates/zeroview-core/src/document.rs crates/zeroview-core/src/lib.rs crates/zeroview-app/src/app_state.rs
git commit -m "feat(core): 升级精确全词/正则捕获组替换并新增纯 Rust 模糊匹配打分器"
```

---

### Task 2: `zeroview-core` 大纲标题清洗、HTML 注释跳过、折叠偏移自动维护与过滤

**Files:**
- Modify: `crates/zeroview-core/src/outline.rs:1-185`
- Modify: `crates/zeroview-core/src/document.rs:600-665, 1020-1105`
- Modify: `crates/zeroview-core/src/lib.rs:30-35`
- Modify: `crates/zeroview-app/src/editor_view.rs:958-960, 1030-1035, 1094-1100, 1338-1348`（改用 `self.doc.outline_collapsed` 保持全工作区编译通过）
- Modify: `crates/zeroview-app/src/sidebar.rs:922-925`（改读 `ed.doc.outline_collapsed`）
- Test: `crates/zeroview-core/src/outline.rs` & `crates/zeroview-core/src/lib.rs`

**Interfaces:**
- Consumes: `zeroview_core::fuzzy_match_subsequence`（Task 1）、`zeroview_core::markdown::parse_inline_spans`
- Produces:
  - `zeroview_core::strip_inline_markdown(raw: &str) -> String`
  - `zeroview_core::shift_collapsed_offsets(collapsed: &mut HashSet<usize>, affected_range: Range<usize>, byte_delta: isize)`
  - `zeroview_core::remap_collapsed_offsets(collapsed: &mut HashSet<usize>, old_outline: &[OutlineItem], new_outline: &[OutlineItem])`
  - `zeroview_core::OutlineFilterRow { pub outline_index: usize, pub is_direct_match: bool, pub matched_char_indices: Vec<usize> }`
  - `zeroview_core::filter_outline_indices(outline: &[OutlineItem], query: &str) -> Vec<OutlineFilterRow>`
  - `Document.outline_collapsed: HashSet<usize>`
  - `Document::{toggle_outline_collapsed, collapse_all_outline, expand_all_outline}`

- [ ] **Step 1: 在 `crates/zeroview-core/src/outline.rs` 与 `lib.rs` 编写失败测试**

在 `crates/zeroview-core/src/outline.rs` 测试模块新增：

```rust
    #[test]
    fn strip_inline_markdown_removes_formatting_markers_and_urls() {
        assert_eq!(
            strip_inline_markdown("**架构** 与 [设计文档](https://example.com) `v2`"),
            "架构 与 设计文档 v2"
        );
        assert_eq!(
            strip_inline_markdown("<u>下划线</u> ~~旧版~~ ==重点== ![图标](a.png)"),
            "下划线 旧版 重点 图标"
        );
        assert_eq!(
            strip_inline_markdown("**[嵌套*斜体*](https://a.dev)**"),
            "嵌套斜体"
        );
    }

    #[test]
    fn html_heading_locator_skips_commented_headings() {
        let sample = "<div>\n<!-- <h2>Commented</h2> -->\n<h2>Real</h2>\n</div>\n";
        let doc = crate::Document::new(1, sample, None);
        let items = extract_outline(&doc.blocks);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Real");
        assert!(sample[items[0].byte_offset..].starts_with("<h2>Real</h2>"));
    }

    #[test]
    fn filter_outline_indices_preserves_ancestors_of_matches() {
        let md = "# 第一章\n## 架构\n### 存储引擎\n## 附录\n# 第二章\n## 总结\n";
        let doc = crate::Document::new(1, md, None);
        let rows = filter_outline_indices(&doc.outline, "引擎");
        let titles: Vec<(&str, bool)> = rows
            .iter()
            .map(|r| (doc.outline[r.outline_index].title.as_str(), r.is_direct_match))
            .collect();
        assert_eq!(
            titles,
            vec![("第一章", false), ("架构", false), ("存储引擎", true)]
        );
    }
```

并在 `crates/zeroview-core/src/lib.rs` 测试模块末尾新增：

```rust
    #[test]
    fn outline_collapsed_offsets_stay_synced_across_edits_undo_and_full_reparse() {
        let mut doc = Document::new(1, "intro\n# 第一章\n## 细节\n# 第二章\n正文\n", None);
        let h1_off = doc.outline[0].byte_offset;
        assert!(doc.toggle_outline_collapsed(h1_off));
        assert!(doc.outline_collapsed.contains(&h1_off));

        // 在折叠标题上方插入多行文字，增量解析应平移折叠偏移而不展开
        doc.set_cursor(0, false);
        doc.insert_text("前置段落第一行\n前置段落第二行\n");
        let new_h1_off = doc.outline[0].byte_offset;
        assert!(new_h1_off > h1_off);
        assert!(doc.outline_collapsed.contains(&new_h1_off));
        assert_eq!(doc.outline_collapsed.len(), 1);

        // Undo 回去后偏移自动还原
        assert!(doc.undo());
        assert!(doc.outline_collapsed.contains(&h1_off));

        // 全量替换触发全量重解析时按签名重映射保留折叠态
        let opts = FindOptions {
            query: "intro".into(),
            case_sensitive: true,
            ..FindOptions::default()
        };
        assert_eq!(doc.replace_all_matches(&opts, "longer_intro"), 1);
        let mapped_off = doc.outline[0].byte_offset;
        assert!(doc.outline_collapsed.contains(&mapped_off));

        // 全部折叠与全部展开
        doc.expand_all_outline();
        assert!(doc.outline_collapsed.is_empty());
        doc.collapse_all_outline();
        assert!(doc.outline_collapsed.contains(&mapped_off));
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p zeroview-core strip_inline_markdown`
Expected: FAIL，提示 `strip_inline_markdown` / `filter_outline_indices` / `outline_collapsed` 未定义。

- [ ] **Step 3: 实现 `outline.rs`、`document.rs`、`lib.rs` 并同步 `editor_view.rs`/`sidebar.rs` 的 `outline_collapsed` 读写**

1. 在 `crates/zeroview-core/src/outline.rs` 中：
   - 实现 `strip_inline_markdown(raw: &str) -> String`：循环最多 3 轮调用 `crate::markdown::parse_inline_spans(cur, 0)`，将顶层不重叠的 `InlineSpan` 分别替换为其内部内容（`Bold`/`Italic`/`Strikethrough`/`Highlight`/`Underline`/`InlineCode`/`InlineMath`/`Link`/`Image`/`SubSup` 保留 `content_range`，`HtmlHidden` 置空），直到无更多 span；若结果 `.trim()` 为空回退 `raw.trim().to_string()`。
   - 在 `extract_outline_slice` 中对 `BlockKind::Heading` 调用 `strip_inline_markdown(text)`；
   - 修复 `locate_heading_tag`：当 `bytes[i..].starts_with(b"<!--")` 时找到下一个 `b"-->"` 并直接跳至其后（若无闭合则跳至末尾），避免匹配注释内的 `<hN>`；
   - 实现 `shift_collapsed_offsets`、`remap_collapsed_offsets`（按 `(level, title, occurrence_idx)` 签名匹配）与 `filter_outline_indices`（对每条大纲做 `fuzzy_match_subsequence`，命中时标记自身 `is_direct_match = true` 并将当前标题栈上的全部未入列祖先以 `is_direct_match = false` 一并加入结果）。
2. 在 `crates/zeroview-core/src/document.rs` 中：
   - 新增 `pub outline_collapsed: HashSet<usize>` 字段及 `toggle_outline_collapsed`、`collapse_all_outline`、`expand_all_outline`；
   - 在 `reparse_incremental` 中，于 `update_outline_incremental` 之后同步调用 `shift_collapsed_offsets`（并剔除不再存在于 `self.outline` 中的失效偏移）；
   - 在 `reparse`（全量重解析）中，在替换 `self.outline` 前保存 `old_outline` 并在替换后调用 `remap_collapsed_offsets`；在 `replace_with_disk_snapshot` 中清空 `self.outline_collapsed`；
3. 在 `crates/zeroview-core/src/lib.rs` 导出新增项，并将 `editor_view.rs`（移除重复字段 `outline_collapsed`，`toggle_outline_collapsed` 转发至 `self.doc.toggle_outline_collapsed`）与 `sidebar.rs`（改为读取 `ed.doc.outline_collapsed`）同步对齐。

- [ ] **Step 4: 运行测试与全工作区检查**

Run: `cargo test -p zeroview-core && cargo check --workspace --all-targets`
Expected: PASS，零错误零自研 crate 警告。

- [ ] **Step 5: 提交 Task 2**

```bash
git add crates/zeroview-core/src/outline.rs crates/zeroview-core/src/document.rs crates/zeroview-core/src/lib.rs crates/zeroview-app/src/editor_view.rs crates/zeroview-app/src/sidebar.rs
git commit -m "feat(core): 实现大纲标记剥离、HTML 注释跳过、折叠偏移自动同步与过滤"
```

---

### Task 3: `zeroview-workspace` 工作区全局全文检索引擎与 `SidebarTab::Search`

**Files:**
- Modify: `crates/zeroview-workspace/Cargo.toml:7-16`
- Modify: `crates/zeroview-workspace/src/config.rs:6-12`
- Create: `crates/zeroview-workspace/src/workspace_search.rs`
- Modify: `crates/zeroview-workspace/src/lib.rs:1-20`
- Modify: `crates/zeroview-app/src/sidebar.rs:910-915`（为 `SidebarTab::Search` 补齐最小编译占位分支，Task 7 完整替换）
- Test: `crates/zeroview-workspace/src/lib.rs`（测试模块末尾）

**Interfaces:**
- Consumes: `zeroview_core::{FindOptions, decode_markdown_bytes, find_matches, validate_find_options}`（Task 1）、`file_tree::{is_markdown_file, should_ignore_entry}`
- Produces:
  - `zeroview_workspace::SidebarTab::{Files, Outline, Search}`
  - `zeroview_workspace::WorkspaceSearchConfig::{for_local, for_remote}`
  - `zeroview_workspace::SearchLineHit { pub line_number: usize, pub byte_range: Range<usize>, pub preview_text: String, pub highlight_range: Range<usize> }`
  - `zeroview_workspace::WorkspaceSearchFileResult { pub path: PathBuf, pub rel_path: String, pub matches: Vec<SearchLineHit>, pub total_in_file: usize }`
  - `zeroview_workspace::WorkspaceSearchOutcome { pub files: Vec<WorkspaceSearchFileResult>, pub total_matches: usize, pub scanned_files: usize, pub skipped_large_files: usize, pub truncated: bool, pub cancelled: bool }`
  - `zeroview_workspace::search_workspace_files(root: Option<&Path>, open_docs: &[(PathBuf, ropey::Rope)], options: &FindOptions, config: &WorkspaceSearchConfig, cancelled: &AtomicBool) -> Result<WorkspaceSearchOutcome, String>`

- [ ] **Step 1: 更新 `Cargo.toml` / `config.rs` 并在 `crates/zeroview-workspace/src/lib.rs` 编写失败测试**

在 `crates/zeroview-workspace/Cargo.toml` `[dependencies]` 新增：
```toml
ropey.workspace = true
zeroview-core = { path = "../zeroview-core" }
```

在 `crates/zeroview-workspace/src/lib.rs` 测试模块末尾新增：

```rust
    #[test]
    fn workspace_search_prioritizes_unsaved_open_docs_and_ignores_excluded_dirs() {
        let dir = std::env::temp_dir().join(format!("zeroview-ws-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("notes")).unwrap();

        let disk_only = dir.join("notes/alpha.md");
        let opened = dir.join("notes/beta.md");
        let ignored = dir.join(".git/ignored.md");
        std::fs::write(&disk_only, "第一行\n包含目标关键字的中文长句测试\n").unwrap();
        std::fs::write(&opened, "磁盘旧内容\n").unwrap();
        std::fs::write(&ignored, "目标关键字不应被扫到\n").unwrap();

        let open_docs = vec![(
            opened.clone(),
            ropey::Rope::from_str("第一行\n内存中未保存的目标关键字\n"),
        )];
        let opts = zeroview_core::FindOptions {
            query: "目标关键字".into(),
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
        };
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let outcome = search_workspace_files(
            Some(&dir),
            &open_docs,
            &opts,
            &WorkspaceSearchConfig::for_local(),
            &cancelled,
        )
        .unwrap();

        assert!(!outcome.cancelled);
        assert!(!outcome.truncated);
        assert_eq!(outcome.files.len(), 2);
        assert_eq!(outcome.total_matches, 2);
        for file in &outcome.files {
            assert_ne!(file.path, ignored);
            for hit in &file.matches {
                assert_eq!(&hit.preview_text[hit.highlight_range.clone()], "目标关键字");
                assert_eq!(hit.line_number, 2);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_search_respects_size_limit_truncation_and_cancel_token() {
        let dir = std::env::temp_dir().join(format!("zeroview-ws-limits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let big = dir.join("big.md");
        let small = dir.join("small.md");
        std::fs::write(&big, "needle\n".repeat(400)).unwrap();
        std::fs::write(&small, "needle one\nneedle two\nneedle three\n").unwrap();

        let opts = zeroview_core::FindOptions {
            query: "needle".into(),
            ..zeroview_core::FindOptions::default()
        };
        let mut cfg = WorkspaceSearchConfig::for_local();
        cfg.max_file_bytes = 256;
        cfg.max_total_matches = 2;

        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let outcome = search_workspace_files(Some(&dir), &[], &opts, &cfg, &cancelled).unwrap();
        assert_eq!(outcome.skipped_large_files, 1);
        assert_eq!(outcome.total_matches, 2);
        assert!(outcome.truncated);

        // 预先置位取消令牌应立即中止
        cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
        let cancelled_out =
            search_workspace_files(Some(&dir), &[], &opts, &cfg, &cancelled).unwrap();
        assert!(cancelled_out.cancelled);
        assert_eq!(cancelled_out.total_matches, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p zeroview-workspace workspace_search`
Expected: FAIL，提示 `search_workspace_files` / `WorkspaceSearchConfig` 未定义。

- [ ] **Step 3: 实现 `crates/zeroview-workspace/src/workspace_search.rs` 并更新 `config.rs` / `lib.rs` / `sidebar.rs`**

1. 在 `crates/zeroview-workspace/src/config.rs` 为 `SidebarTab` 新增 `Search` 变体。
2. 新建 `crates/zeroview-workspace/src/workspace_search.rs`：
   - 定义 `WorkspaceSearchConfig`（`for_local()` / `for_remote()`）、`SearchLineHit`、`WorkspaceSearchFileResult`、`WorkspaceSearchOutcome`；
   - 实现 `build_line_snippet(line_text: &str, rel_start: usize, rel_end: usize) -> (String, Range<usize>)`：按 UTF-8 字符边界在命中前后各取约 50 字符，超长端拼接 `"…"`，并精确返回摘要内 `highlight_range`（验证 `&preview[highlight_range]` 永不越界或跨 UTF-8 字符边界）；
   - 实现 `search_workspace_files`：先校验 `validate_find_options(options)?`；若 `options.query.is_empty()` 直接返回空结果；若 `cancelled` 已置位直接返回 `cancelled: true`；先收集磁盘有界候选文件（复用 `collect_markdown_files_cancellable`）并去重合并 `open_docs`；优先从 `open_docs` 内存 `Rope` 检索，磁盘文件先检 `metadata().len() <= config.max_file_bytes` 再读盘解码；按单文件上限 `max_matches_per_file` 与全局上限 `max_total_matches` 收集并记录 `truncated` 与 `skipped_large_files`。
3. 在 `crates/zeroview-workspace/src/lib.rs` 导出新模块与类型；在 `crates/zeroview-app/src/sidebar.rs` 的 `match self.config.sidebar_tab` 增加临时 `SidebarTab::Search => div().into_any_element()` 保持工作区时刻可编译。

- [ ] **Step 4: 运行测试与全工作区检查**

Run: `cargo test -p zeroview-workspace && cargo check --workspace --all-targets`
Expected: PASS，零错误零自研 crate 警告。

- [ ] **Step 5: 提交 Task 3**

```bash
git add crates/zeroview-workspace/Cargo.toml crates/zeroview-workspace/src/config.rs crates/zeroview-workspace/src/workspace_search.rs crates/zeroview-workspace/src/lib.rs crates/zeroview-app/src/sidebar.rs
git commit -m "feat(workspace): 新增无头工作区全局全文检索引擎并扩展 SidebarTab::Search"
```

---

### Task 4: `zeroview-app` `NavInput` 导航键转发与搜索快捷键/菜单动作

**Files:**
- Modify: `crates/zeroview-app/src/text_input.rs:17-120, 320-360, 1140-1180`
- Modify: `crates/zeroview-app/src/actions.rs:1-490, 540-955`
- Test: `crates/zeroview-app/src/actions.rs` & `crates/zeroview-app/src/text_input.rs`

**Interfaces:**
- Produces:
  - `SimpleTextInput::with_nav_keys(self, enabled: bool) -> Self`（公开字段 `pub emit_nav_keys: bool`，默认 `false`）
  - `SimpleInputEvent::{Changed(String), Submitted(String), ShiftSubmitted(String), MoveUp, MoveDown, Tab, ShiftTab}`
  - Actions：`GlobalSearch`, `FindNext`, `FindPrev`, `ShowSearchTab`
  - `ShortcutHint::{GlobalSearch, FindNext, FindPrev}`
  - 更新后的 `build_app_menus`（「编辑」菜单补齐「查找下一个」「查找上一个」「全局搜索…」，「视图」菜单补齐「全局搜索视图」）

- [ ] **Step 1: 在 `crates/zeroview-app/src/actions.rs` 编写失败测试**

在 `actions.rs::tests` 中新增测试：

```rust
    #[test]
    fn search_and_global_search_shortcuts_and_menus_are_registered() {
        assert_eq!(shortcut_label_for_platform(ShortcutHint::GlobalSearch, true), "⌘⇧F");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::GlobalSearch, false), "Ctrl+Shift+F");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::FindNext, true), "⌘G");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::FindNext, false), "F3");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::FindPrev, true), "⌘⇧G");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::FindPrev, false), "Shift+F3");

        let themes = builtin_themes();
        let menus = build_app_menus(&themes, "github", &[]);
        let edit = menus.iter().find(|m| m.name.as_ref() == "编辑").unwrap();
        let labels: Vec<&str> = edit
            .items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action { name, .. } => Some(name.as_ref()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&"查找下一个"));
        assert!(labels.contains(&"查找上一个"));
        assert!(labels.contains(&"全局搜索..."));
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p zeroview-app search_and_global_search_shortcuts`
Expected: FAIL，提示 `ShortcutHint::GlobalSearch` / `FindNext` / `FindPrev` 未定义。

- [ ] **Step 3: 实现 `text_input.rs` 的 `"NavInput"` 导航转发与 `actions.rs` 新动作/菜单**

1. 在 `crates/zeroview-app/src/text_input.rs`：
   - 新增 `zv_input` Action：`InputShiftSubmit`, `InputUp`, `InputDown`, `InputTab`, `InputShiftTab`；
   - 在 `bind_simple_input_keys` 中仅针对 `Some("NavInput")` 绑定 `"shift-enter"`, `"up"`, `"down"`, `"tab"`, `"shift-tab"`（绝不绑定在 `"SimpleInput"` 上，避免影响表格单元格 `Tab` 跳格）；
   - 扩展 `SimpleInputEvent` 增加 `ShiftSubmitted(String)`, `MoveUp`, `MoveDown`, `Tab`, `ShiftTab`；
   - `SimpleTextInput` 新增 `pub emit_nav_keys: bool`（默认 `false`）与 `pub fn with_nav_keys(mut self, enabled: bool) -> Self`、`pub fn select_all_text(&mut self, cx: &mut Context<Self>)`；
   - `SimpleTextInput::render` 按 `self.emit_nav_keys` 设置 `.key_context(if self.emit_nav_keys { "SimpleInput NavInput" } else { "SimpleInput" })` 并挂载上述 5 个 Action 处理器发出对应 `SimpleInputEvent`。
2. 在 `crates/zeroview-app/src/actions.rs`：
   - 新增 `GlobalSearch`, `FindNext`, `FindPrev`, `ShowSearchTab`；
   - 在 `bind_keymaps` 绑定：
     - `GlobalSearch`：`{mod_key}-shift-f`（全局 `None`）；
     - `FindNext`：macOS `cmd-g` 与 `f3`，Win/Linux `f3`（全局 `None`）；
     - `FindPrev`：macOS `cmd-shift-g` 与 `shift-f3`，Win/Linux `shift-f3`（全局 `None`）；
   - 在 `ShortcutHint` 新增 `GlobalSearch`、`FindNext`、`FindPrev` 并补全 `shortcut_label_for_platform`；
   - 在 `build_app_menus` 的「编辑」菜单加入「查找下一个」「查找上一个」「全局搜索…」，在「视图」菜单加入「全局搜索」；注意在 Task 6/7 接入前如有暂时未消费的新 Action 保持零警告。

- [ ] **Step 4: 运行测试与全工作区检查**

Run: `cargo test -p zeroview-app && cargo check --workspace --all-targets`
Expected: PASS，零错误零自研 crate 警告。

- [ ] **Step 5: 提交 Task 4**

```bash
git add crates/zeroview-app/src/text_input.rs crates/zeroview-app/src/actions.rs
git commit -m "feat(app): 新增 NavInput 导航转发及全局搜索与查找跳转快捷键菜单"
```

---

### Task 5: `zeroview-app` 编辑器精确查找高亮（正文 + 代码块）、折叠块展开与 Scroll Spy

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs:300-310, 955-1045, 1320-1370, 2840-2910, 6160-6230, 6595-6860`
- Test: `crates/zeroview-app/src/editor_view.rs`（底部 `mod tests`）

**Interfaces:**
- Consumes: Task 2（`Document.outline_collapsed`、`active_outline_index`）、`zeroview_core::split_styled_runs`
- Produces:
  - `EditorEvent::OutlineFocusChanged(Option<usize>)`
  - `MarkdownEditor.viewport_active_outline_idx: Option<usize>`
  - `MarkdownEditor::reveal_block_for_offset(&mut self, offset: usize)`
  - `MarkdownEditor::jump_to_match_range(&mut self, range: Range<usize>, cx: &mut Context<Self>)`
  - `CodeFindHighlight::{None, Match, Active}` 与扩展后的 `split_code_line_highlight_runs`

- [ ] **Step 1: 在 `crates/zeroview-app/src/editor_view.rs` 单元测试区编写失败测试**

在 `editor_view.rs::tests` 中更新/新增测试：

```rust
    #[test]
    fn code_line_runs_layer_syntax_find_active_find_and_ime_underline() {
        let base = gpui::hsla(0.0, 0.0, 0.9, 1.0);
        let kw = gpui::hsla(0.6, 0.8, 0.6, 1.0);
        // "let foo_bar = 1;" (16 bytes): "let" (0..3) 为关键字
        // 普通查找命中 4..7 ("foo")，当前激活查找命中 8..11 ("bar")，IME 组合 6..9 ("o_b")
        let runs = split_code_line_highlight_runs(
            16,
            &[(0..3, kw)],
            base,
            &[4..7, 8..11],
            Some(8..11),
            Some(6..9),
        );
        assert_eq!(runs.iter().map(|r| r.range.len()).sum::<usize>(), 16);
        assert!(runs.iter().any(|r| r.range == (4..6) && r.find_kind == CodeFindHighlight::Match && !r.is_marked));
        assert!(runs.iter().any(|r| r.range == (6..7) && r.find_kind == CodeFindHighlight::Match && r.is_marked));
        assert!(runs.iter().any(|r| r.range == (8..9) && r.find_kind == CodeFindHighlight::Active && r.is_marked));
        assert!(runs.iter().any(|r| r.range == (9..11) && r.find_kind == CodeFindHighlight::Active && !r.is_marked));
    }

    #[test]
    fn scroll_spy_keeps_bottom_heading_when_cursor_is_further_at_doc_bottom() {
        // 顶部块在第 1 个标题（idx=0），但已滚到底部且光标在第 2 个标题（idx=1）时保留 idx=1
        assert_eq!(resolve_scroll_spy_outline_idx(Some(0), Some(1), true), Some(1));
        // 未滚到底部时纯滚轮浏览优先跟随视口顶部标题
        assert_eq!(resolve_scroll_spy_outline_idx(Some(0), Some(1), false), Some(0));
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p zeroview-app code_line_runs_layer_syntax_find`
Expected: FAIL，提示 `CodeFindHighlight` / 新签名 `split_code_line_highlight_runs` / `resolve_scroll_spy_outline_idx` 未定义。

- [ ] **Step 3: 实现精确四层高亮、`reveal_block_for_offset` / `jump_to_match_range` 与 Scroll Spy**

1. **普通行与代码行四层精确高亮**：
   - 为 `LiveLineElement` 新增 `active_find_range: Option<Range<usize>>` 与 `active_find_highlight_bg: Hsla`（取主题 `accent` 以 `0.36` 透明度混合，明显深于普通 `find_highlight_bg`）；在 `make_live_line_opts` 传入当前行的 `active_find_range`（由 `self.active_find_idx.and_then(|i| self.find_matches.get(i))` 与本行 `buffer_range` 求交）；
   - 在 `LiveLineElement::build_runs` 普通支路中将 `self.find_highlights` + `self.marked_range` 合并为切分区间列表传入 `zeroview_core::split_styled_runs`，对每个子 Run 按严格包含判定 `is_active_find` / `has_find` / `is_marked`；
   - 扩展 `split_code_line_highlight_runs` 支持 `find_disp_ranges: &[Range<usize>]`、`active_find_disp: Option<Range<usize>>`、`marked_display_range: Option<Range<usize>>`，返回 `Vec<CodeLineRun>`，在 `LiveLineElement::build_runs` 代码高亮支路叠加背景色与 IME 下划线。
2. **`reveal_block_for_offset` 与 `jump_to_match_range`**：
   - 实现 `pub fn reveal_block_for_offset(&mut self, offset: usize)`：二分定位包含 `offset` 的 `block_ix`：
     - `BlockKind::Frontmatter { .. }` / `BlockKind::HtmlBlock { .. }` → `self.active_source_block = Some(block_ix)`；
     - `BlockKind::CodeBlock { language, .. }`（当 `language.eq_ignore_ascii_case("mermaid")`）→ `self.active_source_block = Some(block_ix)`；
     - `BlockKind::Table { .. }` → 清除 `self.active_table_cell` 并设置 `self.active_table_source = Some(ActiveTableSource { start_line: block.line_range.start, end_line: block.line_range.end })`。
   - 实现 `pub fn jump_to_match_range(&mut self, range: Range<usize>, cx: &mut Context<Self>)`：安全钳位至字符边界 → 提交 IME 预编辑 → 设置选区 `Selection::new(s, e)` → `reveal_block_for_offset(s)` → 同步 `viewport_active_outline_idx = self.doc.active_outline()` → `scroll_to_cursor()` → `cx.notify()`。
3. **Scroll Spy 与 `EditorEvent::OutlineFocusChanged`**：
   - 在 `EditorEvent` 新增 `OutlineFocusChanged(Option<usize>)`；
   - 在 `MarkdownEditor` 新增 `pub viewport_active_outline_idx: Option<usize>`、`last_scroll_spy_y: Cell<f32>`、`scroll_spy_frame_pending: Cell<bool>`；
   - 抽纯函数 `resolve_scroll_spy_outline_idx(top_idx: Option<usize>, cursor_idx: Option<usize>, at_bottom: bool) -> Option<usize>`；
   - 在 `MarkdownEditor::render` 计算 `scrolled` 后，若 `(scrolled - self.last_scroll_spy_y.get()).abs() > 1.0` 则计算 `probe_y = scrolled + 24.0` 对应顶部块 `top_block_ix` 及其大纲索引，结合 `at_bottom` 得出 `next_idx`；仅在 `next_idx != self.viewport_active_outline_idx` 时更新并发出 `EditorEvent::OutlineFocusChanged(next_idx)`；
   - 在 `jump_to_byte`、`finish_cursor_move`、`emit_document_changed` 与 `reset_layout_after_reload` 同步更新 `viewport_active_outline_idx` 与 `last_scroll_spy_y`；在 `editor-scroll` 上挂轻量 `on_scroll_wheel` 调度一帧（去重 `scroll_spy_frame_pending`）检查滚动偏移变化，确保轻滚也能实时触发 Scroll Spy。

- [ ] **Step 4: 运行测试与全工作区检查**

Run: `cargo test -p zeroview-app && cargo check --workspace --all-targets`
Expected: PASS，零错误零自研 crate 警告。

- [ ] **Step 5: 提交 Task 5**

```bash
git add crates/zeroview-app/src/editor_view.rs
git commit -m "feat(editor): 实现正文与代码块精确查找高亮、折叠块自动展开与视口 Scroll Spy"
```

---

### Task 6: `zeroview-app` 查找条交互闭环与 Quick Open 模糊搜索键盘流

**Files:**
- Modify: `crates/zeroview-app/src/app_state.rs:280-390, 3170-3445, 3915-3930, 4040-4160`
- Modify: `crates/zeroview-app/src/panels.rs:674-796, 1138-1315, 2900-3100, 3260-3400`
- Test: `crates/zeroview-app/src/panels.rs`（底部 `mod tests`）

**Interfaces:**
- Consumes:
  - Task 1：`validate_find_options`, `rank_quick_open_paths`, `QuickOpenCandidate`, `Document::replace_current_in_matches`
  - Task 4：`SimpleTextInput::with_nav_keys`, `SimpleInputEvent::{ShiftSubmitted, MoveUp, MoveDown, Tab, ShiftTab}`, `FindNext`, `FindPrev`, `ShortcutHint`
  - Task 5：`MarkdownEditor::reveal_block_for_offset`, `MarkdownEditor::jump_to_match_range`

- [ ] **Step 1: 在 `crates/zeroview-app/src/panels.rs` 测试模块编写失败测试**

在 `panels.rs::tests` 新增纯函数测试：

```rust
    #[test]
    fn find_bar_top_offset_avoids_conflict_banner_overlap() {
        assert_eq!(find_bar_top_offset_px(false), 38.0);
        assert_eq!(find_bar_top_offset_px(true), 74.0);
    }

    #[test]
    fn highlight_segments_split_ascii_and_cjk_matched_indices() {
        let segs = split_text_highlight_segments("工作笔记.md", &[2, 3]);
        assert_eq!(
            segs,
            vec![
                ("工作".to_string(), false),
                ("笔记".to_string(), true),
                (".md".to_string(), false),
            ]
        );
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p zeroview-app find_bar_top_offset`
Expected: FAIL，提示 `find_bar_top_offset_px` / `split_text_highlight_segments` 未定义。

- [ ] **Step 3: 实现查找条闭环与 Quick Open 模糊搜索键盘流**

1. **查找条与替换升级（`app_state.rs` & `panels.rs`）**：
   - `find_input` 与 `replace_input` 改用中文占位符（`"在当前文档中查找..."` / `"替换为..."`）并启用 `.with_nav_keys(true)`；
   - `ZeroViewApp` 新增 `pub find_error: Option<String>`；`refresh_find` 先执行 `validate_find_options(&opts)`（出错时设置 `self.find_error = Some(err)`、清空 `find_matches` 与编辑器高亮，不再 `.unwrap_or_default()` 吞错）；大文档异步分支同样回传 `Result` 处理错误；
   - `open_find` 若当前编辑器存在单行且长度 `<= 256` 字节的非空选区，自动写入 `find_input`；无论是否写入均调用 `select_all_text` 并聚焦；
   - 订阅事件：
     - `find_input`：`Changed` → `refresh_find`，`Submitted` → `find_next`，`ShiftSubmitted` → `find_prev`，`Tab` → 若 `show_replace_row` 为真则聚焦 `replace_input` 并全选；
     - `replace_input`：`Submitted` → `replace_one`，`ShiftTab` → 聚焦 `find_input` 并全选；
   - 挂载全局 `FindNext` / `FindPrev` 动作处理器（在 `show_find_bar` 或 `!find_matches.is_empty()` 时触发 `find_next` / `find_prev`）；在 `find_next`、`find_prev`、`refresh_find` 跳转后统一调用 `e.reveal_block_for_offset(cursor_byte)` 再 `e.scroll_to_cursor()`；
   - 全部替换与单次替换 Toast 全部中文化（`"已替换 {count} 处匹配"`），单次替换调用 `replace_current_in_matches(&matches_snapshot, &opts, &rep)`；
   - `render_find_bar`：
     - 顶部偏移通过 `find_bar_top_offset_px(showing_conflict_banner)` 计算，彻底避让顶部 36px 冲突横幅；
     - 左侧新增替换行折叠/展开箭头按钮（点击切换 `show_replace_row`）；
     - `find_error.is_some()` 时查找输入框边框使用 `c.danger.gpui()`，并在下方渲染单行红色报错信息；
     - 为 `Aa` / `\b` / `.*` / 上一个 / 下一个 / 关闭 / 替换行开关全部补充中文 `.tooltip(...)`。
2. **Quick Open 模糊匹配与完整键盘流（`app_state.rs` & `panels.rs`）**：
   - `quick_open_input` 改为中文占位符 `"输入文件名快速打开..."` 并启用 `.with_nav_keys(true)`；
   - `ZeroViewApp` 新增 `pub quick_open_selected: usize`、`pub quick_open_candidates: Vec<QuickOpenCandidate>`、`pub quick_open_scroll: UniformListScrollHandle`；
   - 新增 `refresh_quick_open_candidates(&mut self, cx: &Context<Self>)`：调用 `rank_quick_open_paths(&query, source_list, self.workspace_tree.root.as_deref(), &self.config.recent_files, 50)`，并将 `quick_open_selected` 钳位至合法范围；
   - `open_quick_open` 聚焦并全选 `quick_open_input`、复位 `quick_open_selected = 0` 并刷新候选；后台索引回调更新 `quick_open_files` 后自动调用 `refresh_quick_open_candidates`；
   - 订阅 `quick_open_input`：
     - `Changed(_)` → 复位 `quick_open_selected = 0` 并刷新候选；
     - `MoveUp` / `MoveDown` → 循环切换 `quick_open_selected` 并调用 `quick_open_scroll.scroll_to_item(sel, ScrollStrategy::Nearest)`；
     - `Submitted(_)` → 若 `quick_open_candidates.get(quick_open_selected)` 存在则立即打开并关闭 Quick Open；
   - 改造 `panels.rs` Quick Open 列表渲染：复用 `split_text_highlight_segments` 对文件名和相对路径中的命中字符着强调色与半粗体；当前选中行带柔和强调背景与左指示条；支持空结果中文提示「未找到匹配的文档」与索引中提示；
   - 同步在非 macOS 自定义「编辑」菜单补齐「查找下一个」「查找上一个」「全局搜索…」，并在关于弹窗快捷键表中补充对应分组项。

- [ ] **Step 4: 运行测试与全工作区检查**

Run: `cargo test -p zeroview-app && cargo check --workspace --all-targets`
Expected: PASS，零错误零自研 crate 警告。

- [ ] **Step 5: 提交 Task 6**

```bash
git add crates/zeroview-app/src/app_state.rs crates/zeroview-app/src/panels.rs
git commit -m "feat(app): 完善查找条键盘流与正则报错、升级 Quick Open 模糊搜索与键盘选择"
```

---

### Task 7: `zeroview-app` 侧边栏「搜索」页签、点击精准跳转与「大纲」过滤/全展开/Scroll Spy 联动

**Files:**
- Modify: `crates/zeroview-app/src/app_state.rs:280-490, 1110-1145, 1680-1785, 3915-3975, 4120-4165`
- Modify: `crates/zeroview-app/src/sidebar.rs:60-185, 910-1105`
- Modify: `README.md:50-75`
- Test: `crates/zeroview-app/src/sidebar.rs`（新增 `mod tests`）

**Interfaces:**
- Consumes:
  - Task 2：`Document::{outline_collapsed, toggle_outline_collapsed, collapse_all_outline, expand_all_outline}`、`filter_outline_indices`
  - Task 3：`SidebarTab::Search`, `WorkspaceSearchConfig`, `WorkspaceSearchOutcome`, `search_workspace_files`
  - Task 4：`GlobalSearch`, `ShowSearchTab`
  - Task 5：`EditorEvent::OutlineFocusChanged`, `MarkdownEditor::{viewport_active_outline_idx, jump_to_match_range}`
  - Task 6：`split_text_highlight_segments`

- [ ] **Step 1: 在 `crates/zeroview-app/src/sidebar.rs` 编写失败测试**

在 `sidebar.rs` 末尾新增测试模块，验证全局搜索结果扁平化行构造与大纲可视行定位：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;
    use zeroview_workspace::{SearchLineHit, WorkspaceSearchFileResult, WorkspaceSearchOutcome};

    #[test]
    fn flatten_global_search_rows_respects_collapsed_files() {
        let p1 = PathBuf::from("/ws/a.md");
        let p2 = PathBuf::from("/ws/b.md");
        let outcome = WorkspaceSearchOutcome {
            files: vec![
                WorkspaceSearchFileResult {
                    path: p1.clone(),
                    rel_path: "a.md".into(),
                    matches: vec![SearchLineHit {
                        line_number: 3,
                        byte_range: 10..15,
                        preview_text: "hello world".into(),
                        highlight_range: 0..5,
                    }],
                    total_in_file: 1,
                },
                WorkspaceSearchFileResult {
                    path: p2.clone(),
                    rel_path: "b.md".into(),
                    matches: vec![SearchLineHit {
                        line_number: 7,
                        byte_range: 20..25,
                        preview_text: "hello again".into(),
                        highlight_range: 0..5,
                    }],
                    total_in_file: 1,
                },
            ],
            total_matches: 2,
            scanned_files: 2,
            skipped_large_files: 0,
            truncated: false,
            cancelled: false,
        };
        let mut collapsed = HashSet::new();
        collapsed.insert(p1.clone());
        let rows = flatten_global_search_rows(&outcome, &collapsed);
        // 文件 a 折叠（仅 1 行文件头），文件 b 展开（1 行文件头 + 1 行命中）
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[0], GlobalSearchRow::FileHeader { file_ix: 0, collapsed: true }));
        assert!(matches!(rows[1], GlobalSearchRow::FileHeader { file_ix: 1, collapsed: false }));
        assert!(matches!(rows[2], GlobalSearchRow::MatchLine { file_ix: 1, hit_ix: 0 }));
    }
}
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p zeroview-app flatten_global_search_rows`
Expected: FAIL，提示 `flatten_global_search_rows` / `GlobalSearchRow` 未定义。

- [ ] **Step 3: 实现全局搜索调度、精准跳转与大纲 Scroll Spy 联动（`app_state.rs`）**

1. 在 `ZeroViewApp` 新增字段：
   - `pub global_search_input: Entity<SimpleTextInput>`（占位符 `"在工作区文档中搜索..."`，`emit_nav_keys = true`）
   - `pub global_search_options: FindOptions`
   - `pub global_search_error: Option<String>`
   - `pub global_search_outcome: Option<WorkspaceSearchOutcome>`
   - `pub global_search_in_flight: bool`
   - `global_search_generation: u64`
   - `global_search_cancel: Option<CancelToken>`
   - `pub global_search_collapsed_files: HashSet<PathBuf>`
   - `pub sidebar_search_scroll: UniformListScrollHandle`
   - `pub outline_filter_input: Entity<SimpleTextInput>`（占位符 `"筛选标题..."`，`emit_nav_keys = false`）
   - `pending_jump_by_doc_id: HashMap<u64, Range<usize>>`
   - 记住在 `sync_config_to_tabs` 中同步 `apply_theme(&theme)` 至 `global_search_input` 与 `outline_filter_input`（避免切换明暗主题时输入框配色不同步！）。
2. 实现 `on_global_search`（`⌘⇧F`/`Ctrl+Shift+F`）与 `on_show_search`（`ShowSearchTab`），注册到 `ZeroViewApp::render` 的 `.on_action(...)` 链中：
   - `on_global_search`：展开侧边栏 → 切至 `SidebarTab::Search` → 若编辑器存在单行选区（`<= 256B`）填入 `global_search_input` → 全选并聚焦 `global_search_input` → 立即触发一次检索；
   - `trigger_global_search(&mut self, immediate: bool, cx: &mut Context<Self>)`：取消旧 `CancelToken`、递增 `global_search_generation`、先做 `validate_find_options`（失败设 `global_search_error` 返回），空查询清空结果；否则创建新 `CancelToken`，在主线程 O(1) 克隆所有带路径已打开标签的 `(PathBuf, Rope)` 快照，经 180ms 防抖（`!immediate`）后在 `run_background_io` 调用 `search_workspace_files`（本地用 `for_local()`，远程盘 `workspace_is_remote` 用 `for_remote()`），回到主线程核对 `generation` 后落盘展示。
3. 实现 `jump_to_global_search_hit(&mut self, path: PathBuf, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>)`：
   - 若 `path` 已在 `tabs` 中打开：切换至该标签并调用 `ed.update(cx, |e, cx| e.jump_to_match_range(range, cx))` 并聚焦编辑器；
   - 若尚未打开：调用异步打开文件（在打开成功创建标签后：若 `!doc.is_loading_full || range.end <= doc.buffer.len_bytes()` 立即 `jump_to_match_range`，否则存入 `pending_jump_by_doc_id` 并在 `finish_staged_load` 完成回调中消费并跳转）；移除标签时清理 `pending_jump_by_doc_id`。
4. 在标签订阅中处理 `EditorEvent::OutlineFocusChanged(next_idx)`：
   - 若 `self.config.sidebar_tab == SidebarTab::Outline` 且 `self.outline_filter_input.read(cx).text().trim().is_empty()`：触发 `cx.notify()`，并计算 `next_idx` 在当前展开大纲中的可视行号 `row_ix`，调用 `self.sidebar_outline_scroll.scroll_to_item(row_ix, gpui::ScrollStrategy::Nearest)`！

- [ ] **Step 4: 升级 `crates/zeroview-app/src/sidebar.rs` 三页签头部、「搜索」面板与「大纲」工具栏，并更新 `README.md`**

1. **三页签头部（`sidebar.rs:62-175`）**：
   - 将侧边栏顶部升级为三等分：**「文件」** / **「大纲」** / **「搜索」** + 收起按钮（`UiIcon::Search` 图标已有！）；切换至「搜索」页签时若存在未搜查询顺手触发一次刷新。
2. **「搜索」页签 UI（`SidebarTab::Search`）**：
   - 顶部紧凑搜索区：`global_search_input`（错误态红框）+ `Aa`/`\b`/`.*` 切换按钮 + 状态汇总栏（显示命中文件数/总命中数、「正在搜索…」、或截断/跳过超大文件提示，正则非法时展示红色错误行）；
   - 结果列表：`GlobalSearchRow::{FileHeader { file_ix, collapsed }, MatchLine { file_ix, hit_ix }}` + `flatten_global_search_rows` + `uniform_list("sb-search-scroll", ...)` 虚拟化滚动；文件头展示折叠箭头 + 文件名 + 相对目录 + 命中计数徽标；命中行展示 1-based 行号 + 高亮命中子串的上下文摘要，点击调用 `jump_to_global_search_hit`。
3. **「大纲」页签升级（`SidebarTab::Outline`）**：
   - 顶部新增紧凑工具栏：`outline_filter_input`（含清空按钮）+ 「全部展开」「全部折叠」两个图标按钮（调用 `ed.doc.expand_all_outline()` / `collapse_all_outline()`，带中文 Tooltip）；
   - 当前高亮项优先读取 `ed.viewport_active_outline_idx.or_else(|| ed.doc.active_outline())`；
   - 过滤非空时通过 `zeroview_core::filter_outline_indices` 构建行列表：祖先父标题以次要色展示、直接命中标题高亮显示匹配字符，点击任意行均精准 `jump_to_byte`。
4. **更新 `README.md`**：在常用快捷键表中补充 `全局全文搜索（⌘⇧F / Ctrl+Shift+F）` 与 `查找下一个/上一个（⌘G / ⌘⇧G / F3 / Shift+F3）`。

- [ ] **Step 5: 运行全工作区测试与 Clippy 零错误检查**

Run: `cargo test --workspace && cargo clippy --workspace --all-targets`
Expected: 全部单元测试绿色通过，零自研 crate 警告，`clippy` exit 0（0 errors）。

- [ ] **Step 6: 提交 Task 7**

```bash
git add crates/zeroview-app/src/app_state.rs crates/zeroview-app/src/sidebar.rs README.md
git commit -m "feat(app): 实现侧边栏全局全文搜索、大纲 Scroll Spy 与过滤折叠工具栏"
```

---

## 最终整体验收检查

- [ ] 运行全量测试与 Clippy：`cargo test --workspace && cargo clippy --workspace --all-targets`
- [ ] 核验无头 crate 跨目标编译：`cargo check -p zeroview-core -p zeroview-workspace --tests --target x86_64-unknown-linux-gnu` 与 `--target x86_64-pc-windows-msvc`（若本机已装目标）
- [ ] 运行 `cargo run -p zeroview-app` 对照规格文档第 5.2 节完成桌面端手工验收
