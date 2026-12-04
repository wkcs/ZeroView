# ZeroView 子项目 A（写作基础手感与安全底线）实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 为 ZeroView 补齐并彻底修复中文 IME 事务会话与精确下划线、双击选词/三击选段与视觉行导航、编码与换行符原样保留、原子写盘、外部冲突持久化警示横幅与自动保存保护、系统回收站两段式删除、以及 macOS 规范快捷键/中文动态原生顶栏菜单/退出重开生命周期。

**Architecture:** 坚持内核与 UI 严格解耦的三层设计：`zeroview-core` 负责事务式 IME 会话（`CompositionSession`）、`utf16_offset_in_str`、通用 `StyledRun` 区间切分（`split_styled_runs`）、选词/选段边界、`FileFormat` 流式编码原子写盘与 `external_conflict` 状态机；`zeroview-workspace` 接入 `trash` 并封装 `DeleteError` 分类；`zeroview-app` 在 `actions.rs`/`text_input.rs`/`editor_view.rs`/`app_state.rs`/`panels.rs`/`main.rs` 中完成平台键位、原生动态中文菜单、编辑交互、冲突横幅与两段式回收站 UI。

**Tech Stack:** Rust (Edition 2024)、GPUI `0.2.2`、`ropey 1.6`、`encoding_rs 0.8`、`unicode-segmentation 1`、`trash 5`、Cargo workspace 单元测试。

## Global Constraints

- 所有对话、文档与代码注释均使用中文。
- 保持 `zeroview-core` 与 `zeroview-workspace` 为无头纯 Rust crate，不引入 GPUI 依赖。
- 新增外部依赖仅限 `trash = "5"`（仅在 `crates/zeroview-workspace` 接入），不引入其他无关依赖。
- 严禁在 UI 主线程执行磁盘写入、重读或回收站/永久删除操作，统一走 `run_blocking_io`。
- 严禁 `auto_save` 在 `doc.disk_missing == true` 或 `doc.external_conflict == true` 时覆写磁盘文件。
- 所有任务按 TDD 节奏推进：先写失败测试 → 运行确认失败 → 最小化实现通过 → 运行验证 → 独立提交。

---

## 文件结构映射

- Modify: `Cargo.toml` — 在 `[workspace.dependencies]` 声明 `trash = "5"`。
- Modify: `crates/zeroview-core/src/buffer.rs` — 新增 `CompositionSession`、`utf16_offset_in_str`、`word_range_at`、`line_select_range`、事务式 IME 底层方法。
- Modify: `crates/zeroview-core/src/instant_render.rs` — 新增通用 `split_styled_runs` 区间切分纯函数。
- Modify: `crates/zeroview-core/src/document.rs` — 封装 IME 组合 API、`delete_word_backward`/`delete_to_line_start`；新增 `FileEncoding`/`LineEnding`/`FileFormat`、流式编码原子写盘 `save_rope_to_disk`、`external_conflict`/`conflict_banner_dismissed` 与 `force_replace_with_disk_snapshot`。
- Modify: `crates/zeroview-core/src/lib.rs` — 导出新增内核类型/函数并补充全套无头单元测试。
- Modify: `crates/zeroview-workspace/Cargo.toml` — 引入 `trash.workspace = true`。
- Modify: `crates/zeroview-workspace/src/file_tree.rs` — 新增 `DeleteError`、`trash_entry`、`permanently_delete_entry`（保留 `delete_entry` 兼容转发）。
- Modify: `crates/zeroview-workspace/src/lib.rs` — 导出回收站删除类型/函数并补充单元测试。
- Modify: `crates/zeroview-app/src/actions.rs` — 新增导航/删除/窗口/参数化菜单 Action，规范 macOS 与 Win/Linux 快捷键，新增 `ShortcutHint`/`shortcut_label` 与 9 组中文动态原生菜单 `build_app_menus` 及单元测试。
- Modify: `crates/zeroview-app/src/text_input.rs` — 修复 UTF-16 相对偏移与 `character_index_for_point` Bug；补齐双击选词/三击全选与跨平台按词/行导航及删除。
- Modify: `crates/zeroview-app/src/editor_view.rs` — 接入事务式 IME、精确 `marked_range` 下划线切分、双击选词/三击选段、软换行视觉行 `move_vertical` 及新增导航/删除 Action。
- Modify: `crates/zeroview-app/src/app_state.rs` — 更新 `save_rope_to_disk` 调用传参、自动保存跳过 `external_conflict`、新增 `ReloadFromDisk`/`pending_reload`、两段式 `DeleteConfirmMode`、动态同步 macOS 原生菜单、多窗安全 `Quit` 与 `Cmd+W` 关空窗。
- Modify: `crates/zeroview-app/src/panels.rs` — 新增冲突警示横幅、重载确认弹窗、两段式回收站/永久删除弹窗；macOS 隐藏窗口内自绘菜单栏；全量替换硬编码 `Ctrl+...` 并扩充关于弹窗快捷键表。
- Modify: `crates/zeroview-app/src/sidebar.rs` — 替换侧边栏 Tooltip 中的硬编码 `Ctrl+...`。
- Modify: `crates/zeroview-app/src/main.rs` — 抽取 `open_main_window`、注册 `cx.on_reopen`、全局安全路由 `Quit` 与窗口/应用级 Action。

---

### Task 1: `zeroview-core` 事务式 IME 组合会话、UTF-16 相对偏移与选词/选段边界

**Files:**
- Modify: `crates/zeroview-core/src/buffer.rs:48-120, 315-465`
- Modify: `crates/zeroview-core/src/document.rs:388-460, 932-1056`
- Modify: `crates/zeroview-core/src/lib.rs:13-20`
- Test: `crates/zeroview-core/src/lib.rs`（测试模块末尾）

**Interfaces:**
- Produces:
  - `zeroview_core::CompositionSession { pub start: usize, pub preedit_len: usize, pub original_text: String, pub before_selection: Selection }`
  - `zeroview_core::utf16_offset_in_str(text: &str, utf16_units: usize) -> usize`
  - `TextBuffer::composition(&self) -> Option<&CompositionSession>`
  - `TextBuffer::composition_range(&self) -> Option<Range<usize>>`
  - `TextBuffer::word_range_at(&self, byte_idx: usize) -> Range<usize>`
  - `TextBuffer::line_select_range(&self, byte_idx: usize) -> Range<usize>`
  - `Document::is_composing(&self) -> bool`
  - `Document::composition_range(&self) -> Option<Range<usize>>`
  - `Document::update_composition(&mut self, target_range: Option<Range<usize>>, preedit: &str) -> Option<Range<usize>>`
  - `Document::commit_composition(&mut self, target_range: Option<Range<usize>>, committed: &str, coalesce: CoalesceKind)`
  - `Document::commit_current_preedit(&mut self)`
  - `Document::delete_word_backward(&mut self)`
  - `Document::delete_to_line_start(&mut self)`

- [ ] **Step 1: 在 `crates/zeroview-core/src/lib.rs` 编写失败测试**

在 `crates/zeroview-core/src/lib.rs` 测试模块末尾新增以下测试用例：

```rust
    #[test]
    fn ime_composition_does_not_pollute_undo_or_redo_and_commits_atomically() {
        let mut doc = Document::new(1, "hello ", None);
        doc.set_cursor(6, false);
        // 先制造一条可重做历史，验证组合态不会清空 redo_stack
        doc.insert_text("world");
        assert!(doc.undo());
        assert!(doc.buffer.can_redo());
        assert!(!doc.dirty);

        // 模拟拼音逐步预编辑：n -> ni -> nih -> nihao
        for pre in ["n", "ni", "nih", "nihao"] {
            let marked = doc.update_composition(None, pre);
            assert_eq!(marked, Some(6..(6 + pre.len())));
            assert!(doc.is_composing());
            assert!(doc.buffer.can_redo(), "组合态不应清空 redo_stack");
            assert!(!doc.dirty, "组合未上屏前不应污染 dirty 标志");
        }

        // 取消组合（预编辑清零且原选区为空）：完全恢复且不入 Undo
        assert_eq!(doc.update_composition(None, ""), None);
        assert!(!doc.is_composing());
        assert_eq!(doc.buffer.text(), "hello ");
        assert!(!doc.dirty);
        assert!(doc.buffer.can_redo());
        assert!(!doc.buffer.can_undo());

        // 再次组合并上屏提交：仅产生 1 条 Undo 记录
        doc.update_composition(None, "ni");
        doc.update_composition(None, "nihao");
        doc.commit_composition(None, "你好", CoalesceKind::None);
        assert!(!doc.is_composing());
        assert_eq!(doc.buffer.text(), "hello 你好");
        assert!(doc.dirty);

        // 仅需一次 Undo 即整词回退，不出现拼音残留
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "hello ");
        assert!(!doc.buffer.can_undo());
    }

    #[test]
    fn ime_composition_replacing_selection_and_clearing_records_single_delete() {
        let mut doc = Document::new(1, "abc def", None);
        doc.selection = Selection::new(0, 3); // 选中 "abc"
        doc.update_composition(None, "n");
        assert_eq!(doc.buffer.text(), "n def");
        // 用户退格删空预编辑：原选中文本已被删，应压入 1 条单次删除记录以便 Undo 找回 "abc"
        assert_eq!(doc.update_composition(None, ""), None);
        assert!(!doc.is_composing());
        assert_eq!(doc.buffer.text(), " def");
        assert!(doc.dirty);
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "abc def");
    }

    #[test]
    fn utf16_offset_in_str_handles_ascii_cjk_and_surrogate_pairs() {
        let s = "A你😀B";
        assert_eq!(utf16_offset_in_str(s, 0), 0);
        assert_eq!(utf16_offset_in_str(s, 1), 1); // 'A' (1 utf16, 1 byte)
        assert_eq!(utf16_offset_in_str(s, 2), 4); // '你' (1 utf16, 3 bytes)
        assert_eq!(utf16_offset_in_str(s, 4), 8); // '😀' (2 utf16, 4 bytes)
        assert_eq!(utf16_offset_in_str(s, 5), 9); // 'B' (1 utf16, 1 byte)
        assert_eq!(utf16_offset_in_str(s, 99), s.len()); // 越界钳位
    }

    #[test]
    fn word_range_and_line_select_and_delete_helpers_work() {
        let buf = TextBuffer::from_str("hello foo_bar  中文!\nsecond");
        // 选中英文与下划线标识符
        let r_hello = buf.word_range_at(2);
        assert_eq!(buf.slice_string(r_hello), "hello");
        let r_ident = buf.word_range_at(9); // 'o' in foo_bar
        assert_eq!(buf.slice_string(r_ident), "foo_bar");
        let r_ws = buf.word_range_at(14); // 连续空白
        assert_eq!(buf.slice_string(r_ws), "  ");
        let r_line = buf.line_select_range(2);
        assert_eq!(buf.slice_string(r_line), "hello foo_bar  中文!");

        let mut doc = Document::new(1, "alpha beta gamma", None);
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.delete_word_backward();
        assert_eq!(doc.buffer.text(), "alpha beta ");
        doc.delete_to_line_start();
        assert_eq!(doc.buffer.text(), "");
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "alpha beta ");
    }
```

- [ ] **Step 2: 运行测试确认编译失败**

Run: `cargo test -p zeroview-core ime_composition`
Expected: FAIL，提示 `update_composition` / `commit_composition` / `utf16_offset_in_str` / `word_range_at` 未定义。

- [ ] **Step 3: 在 `crates/zeroview-core/src/buffer.rs` 实现 `CompositionSession`、`utf16_offset_in_str` 与选词/选段边界**

1. 在 `crates/zeroview-core/src/buffer.rs` 的 `CoalesceKind` 下方新增 `CompositionSession` 结构体与 `utf16_offset_in_str` 函数，并为 `TextBuffer` 增加 `composition: Option<CompositionSession>` 字段（在 `new()` / `from_str()` 中初始化为 `None`）：

```rust
/// 事务式 IME 组合会话状态：预编辑期间不进入撤销栈，仅在提交时合并为单条编辑记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositionSession {
    /// 组合区间在缓冲中的起始字节偏移。
    pub start: usize,
    /// 当前预编辑文本占用的字节长度。
    pub preedit_len: usize,
    /// 进入组合时被替换的原选区文本（若进入时为折叠光标则为空串）。
    pub original_text: String,
    /// 进入组合前的原始选区（用于提交时记录 `before_selection`）。
    pub before_selection: Selection,
}

/// 将相对字符串 `text` 的 UTF-16 码元偏移换算为 UTF-8 字节偏移（超长安全钳位至末尾）。
pub fn utf16_offset_in_str(text: &str, utf16_units: usize) -> usize {
    let mut acc = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if acc >= utf16_units {
            return byte_idx;
        }
        acc += ch.len_utf16();
    }
    text.len()
}
```

2. 在 `impl TextBuffer` 中新增以下公开/包内方法：

```rust
    pub fn composition(&self) -> Option<&CompositionSession> {
        self.composition.as_ref()
    }

    pub fn composition_range(&self) -> Option<Range<usize>> {
        self.composition
            .as_ref()
            .map(|c| c.start..(c.start + c.preedit_len))
    }

    /// 开始或更新预编辑区间（纯原始写盘，不修改 undo/redo 栈）。
    /// 返回 `(被替换的旧字节区间, 新预编辑字节区间)`。
    pub(crate) fn update_composition_raw(
        &mut self,
        range: Range<usize>,
        preedit: &str,
        before_selection: Selection,
    ) -> (Range<usize>, Range<usize>) {
        let clamped = self.clamp_range_to_char_boundary(range);
        if let Some(session) = self.composition.as_mut() {
            let cur_range = session.start..(session.start + session.preedit_len);
            if clamped == cur_range {
                self.replace_raw(cur_range.clone(), preedit);
                session.preedit_len = preedit.len();
                let new_range = session.start..(session.start + session.preedit_len);
                return (cur_range, new_range);
            }
        }
        let original_text = self.slice_string(clamped.clone());
        self.replace_raw(clamped.clone(), preedit);
        let new_range = clamped.start..(clamped.start + preedit.len());
        self.composition = Some(CompositionSession {
            start: clamped.start,
            preedit_len: preedit.len(),
            original_text,
            before_selection,
        });
        (clamped, new_range)
    }

    /// 结束当前组合会话并把缓冲还原回组合前的 `original_text`，返回会话快照供调用方决定是否执行单次 `apply_edit`。
    pub(crate) fn take_and_restore_composition(&mut self) -> Option<CompositionSession> {
        let session = self.composition.take()?;
        let cur_end = (session.start + session.preedit_len).min(self.len_bytes());
        let cur_range = self.clamp_range_to_char_boundary(session.start..cur_end);
        self.replace_raw(cur_range, &session.original_text);
        Some(session)
    }

    /// 计算双击 `byte_idx` 时应选中的词区间：
    /// 基于 UAX#29 词边界，同时合并标识符内相邻的 `_`（如 `foo_bar`）。
    pub fn word_range_at(&self, byte_idx: usize) -> Range<usize> {
        let idx = self.clamp_byte_to_char_boundary(byte_idx);
        let line_idx = self.byte_to_line(idx);
        let line_range = self.line_byte_range(line_idx);
        let line_start = line_range.start;
        let line_end = line_range.end;
        if line_start >= line_end {
            return line_start..line_start;
        }
        let line_text = self.slice_string(line_start..line_end);
        let rel = idx.saturating_sub(line_start).min(line_text.len());

        // 先按 UAX#29 分段，再合并由字母/数字/下划线组成的连续标识符段。
        let mut raw_tokens: Vec<(usize, usize, bool)> = Vec::new();
        for (off, tok) in line_text.split_word_bound_indices() {
            let end = off + tok.len();
            let is_ident = tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if is_ident
                && let Some(last) = raw_tokens.last_mut()
                && last.2
                && last.1 == off
            {
                last.1 = end;
            } else {
                raw_tokens.push((off, end, is_ident));
            }
        }
        if raw_tokens.is_empty() {
            return line_start..line_end;
        }

        // 优先匹配包含 `rel` 的非空白段；点击落在末尾时回退到最后一段。
        for &(s, e, _) in &raw_tokens {
            if rel >= s && rel < e {
                return (line_start + s)..(line_start + e);
            }
        }
        let (s, e, _) = raw_tokens[raw_tokens.len() - 1];
        (line_start + s)..(line_start + e)
    }

    /// 返回当前逻辑行（不含行尾换行符）的字节范围，供三击选行/段使用。
    pub fn line_select_range(&self, byte_idx: usize) -> Range<usize> {
        let idx = self.clamp_byte_to_char_boundary(byte_idx);
        let line_idx = self.byte_to_line(idx);
        self.line_byte_range(line_idx)
    }
```

- [ ] **Step 4: 在 `crates/zeroview-core/src/document.rs` 封装事务式 IME API 与删除辅助，并在 `lib.rs` 导出**

1. 在 `Document` 结构体（`crates/zeroview-core/src/document.rs:408` 附近）新增字段：
```rust
    /// 进入 IME 组合前记录的 `(local_dirty, dirty)`，供取消空组合时还原脏标。
    composition_saved_dirty: Option<(bool, bool)>,
```
并在 `Document::new` 中初始化为 `None`。

2. 在 `impl Document` 中新增方法：
```rust
    pub fn is_composing(&self) -> bool {
        self.buffer.composition().is_some()
    }

    pub fn composition_range(&self) -> Option<Range<usize>> {
        self.buffer.composition_range()
    }

    /// 更新 IME 预编辑文本（不压入 Undo 栈、不清空 Redo 栈、不污染 dirty 标志）。
    /// 返回当前活跃的组合字节区间；若组合已结束/取消则返回 `None`。
    pub fn update_composition(
        &mut self,
        target_range: Option<Range<usize>>,
        preedit: &str,
    ) -> Option<Range<usize>> {
        if self.is_loading_full {
            return None;
        }
        let normalized = if preedit.contains('\r') {
            Cow::Owned(preedit.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            Cow::Borrowed(preedit)
        };
        let preedit_str = normalized.as_ref();

        // 若已在组合中但 OS 传入了组合区之外的新目标区间，先提交旧组合。
        if let (Some(req), Some(cur)) = (target_range.as_ref(), self.buffer.composition_range()) {
            if *req != cur {
                self.commit_current_preedit();
            }
        }

        // 已在组合中且新预编辑为空：视原选区是否为空决定无痕回滚还是单次删除入栈。
        if preedit_str.is_empty() && self.buffer.composition().is_some() {
            let orig_non_empty = self
                .buffer
                .composition()
                .is_some_and(|c| !c.original_text.is_empty());
            if orig_non_empty {
                self.commit_composition(None, "", CoalesceKind::None);
            } else {
                let old_lines = self.buffer.len_lines();
                let old_bytes = self.buffer.len_bytes();
                let region = self
                    .buffer
                    .composition_range()
                    .and_then(|r| self.reparse_region_for(&r));
                if let Some(session) = self.buffer.take_and_restore_composition() {
                    self.selection = session.before_selection;
                    self.selection_reversed = self.selection.head < self.selection.anchor;
                    if let Some((saved_local, saved_dirty)) = self.composition_saved_dirty.take() {
                        self.local_dirty = saved_local;
                        self.dirty = saved_dirty;
                    }
                    match region {
                        Some(region) => self.reparse_incremental(region, old_lines, old_bytes),
                        None => self.reparse(),
                    }
                }
            }
            return None;
        }

        let range = target_range
            .or_else(|| self.buffer.composition_range())
            .unwrap_or_else(|| self.selection.range());
        if preedit_str.is_empty() && range.is_empty() {
            return None;
        }

        if !self.is_composing() {
            self.composition_saved_dirty = Some((self.local_dirty, self.dirty));
        }

        let old_lines = self.buffer.len_lines();
        let old_bytes = self.buffer.len_bytes();
        let region = self.reparse_region_for(&range);
        let (_, new_range) =
            self.buffer
                .update_composition_raw(range, preedit_str, self.selection.clone());
        self.selection = Selection::collapsed(new_range.end);
        self.selection_reversed = false;
        match region {
            Some(region) => self.reparse_incremental(region, old_lines, old_bytes),
            None => self.reparse(),
        }
        Some(new_range)
    }

    /// 上屏提交 IME 组合文本：先还原组合前文本，再一次性写入单条纯净 Undo 记录。
    pub fn commit_composition(
        &mut self,
        target_range: Option<Range<usize>>,
        committed: &str,
        coalesce: CoalesceKind,
    ) {
        if self.is_loading_full {
            return;
        }
        let matches_active = match (target_range.as_ref(), self.buffer.composition_range()) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(req), Some(cur)) => *req == cur,
        };
        if !matches_active {
            if self.is_composing() {
                self.commit_current_preedit();
            }
            let range = target_range.unwrap_or_else(|| self.selection.range());
            self.replace_range(range, committed, coalesce);
            return;
        }

        let old_lines = self.buffer.len_lines();
        let old_bytes = self.buffer.len_bytes();
        let cur_range = self.buffer.composition_range().unwrap_or(0..0);
        let region = self.reparse_region_for(&cur_range);
        let saved_dirty = self.composition_saved_dirty.take();
        let Some(session) = self.buffer.take_and_restore_composition() else {
            return;
        };
        self.selection = session.before_selection.clone();
        self.selection_reversed = self.selection.head < self.selection.anchor;

        if committed == session.original_text {
            if let Some((ld, d)) = saved_dirty {
                self.local_dirty = ld;
                self.dirty = d;
            }
            match region {
                Some(region) => self.reparse_incremental(region, old_lines, old_bytes),
                None => self.reparse(),
            }
            return;
        }

        let orig_range = session.start..(session.start + session.original_text.len());
        self.replace_range(orig_range, committed, coalesce);
    }

    /// 若当前处于 IME 组合态，将当前可见预编辑内容作为单次编辑提交并结束组合。
    pub fn commit_current_preedit(&mut self) {
        let Some(cur_range) = self.buffer.composition_range() else {
            return;
        };
        let preedit = self.buffer.slice_string(cur_range);
        if preedit.is_empty() {
            let _ = self.update_composition(None, "");
        } else {
            self.commit_composition(None, &preedit, CoalesceKind::None);
        }
    }

    /// 向左删除一个词（`Alt+Backspace` / `Ctrl+Backspace`）。
    pub fn delete_word_backward(&mut self) {
        self.commit_current_preedit();
        let range = self.selection.range();
        if !range.is_empty() {
            self.replace_range(range, "", CoalesceKind::None);
            return;
        }
        let head = self.selection.head;
        if head == 0 {
            return;
        }
        let prev = self.buffer.prev_word(head);
        if prev < head {
            self.replace_range(prev..head, "", CoalesceKind::None);
        }
    }

    /// 删除光标至当前逻辑行首的全部内容（macOS `Cmd+Backspace`）。
    pub fn delete_to_line_start(&mut self) {
        self.commit_current_preedit();
        let range = self.selection.range();
        if !range.is_empty() {
            self.replace_range(range, "", CoalesceKind::None);
            return;
        }
        let head = self.selection.head;
        let line_start = self.buffer.line_byte_range(self.cursor_line()).start;
        if head > line_start {
            self.replace_range(line_start..head, "", CoalesceKind::None);
        }
    }
```

3. 在 `Document::undo` 与 `Document::redo` 入口首行均调用 `self.commit_current_preedit();`，确保组合期间撤销/重做不会操作脏状态。
4. 在 `crates/zeroview-core/src/lib.rs:13` 补充导出：
```rust
pub use buffer::{CoalesceKind, CompositionSession, Selection, TextBuffer, utf16_offset_in_str};
```

- [ ] **Step 5: 运行 `zeroview-core` 测试验证通过**

Run: `cargo test -p zeroview-core`
Expected: PASS，全部既有测试与新增 4 个测试均通过。

- [ ] **Step 6: 提交 Task 1**

```bash
git add crates/zeroview-core/src/buffer.rs crates/zeroview-core/src/document.rs crates/zeroview-core/src/lib.rs
git commit -m "feat(core): 实现事务式 IME 组合会话、UTF-16 相对偏移与选词删除边界"
```

---

### Task 2: `zeroview-core` 通用 `StyledRun` 精确切分器

**Files:**
- Modify: `crates/zeroview-core/src/instant_render.rs:315-330`
- Modify: `crates/zeroview-core/src/lib.rs:22-24`
- Test: `crates/zeroview-core/src/lib.rs`（测试模块末尾）

**Interfaces:**
- Produces:
  - `zeroview_core::split_styled_runs(runs: &[StyledRun], overlay_ranges: &[Range<usize>]) -> Vec<StyledRun>`

- [ ] **Step 1: 在 `crates/zeroview-core/src/lib.rs` 编写失败测试**

```rust
    #[test]
    fn split_styled_runs_precisely_slices_by_overlay_ranges() {
        let line = "Hello **world** test";
        let sel = Selection::collapsed(0);
        let proj = ProjectedLine::project_live(line, 100, &sel, None, true);
        // 原始 runs: "Hello " (100..106), "world" (108..113, bold), " test" (115..120)
        // 用跨越第 1 个和第 2 个 run 的 overlay [102..111] 切分
        let split = split_styled_runs(&proj.runs, &[102..111]);
        let slices: Vec<(Range<usize>, &str, bool)> = split
            .iter()
            .map(|r| {
                (
                    r.buffer_range.clone(),
                    &proj.display_text[r.display_range.clone()],
                    r.style.bold,
                )
            })
            .collect();
        assert_eq!(
            slices,
            vec![
                (100..102, "He", false),
                (102..106, "llo ", false),
                (108..111, "wor", true),
                (111..113, "ld", true),
                (115..120, " test", false),
            ]
        );
        for r in &split {
            assert_eq!(r.display_range.len(), r.buffer_range.len());
        }
    }

    #[test]
    fn split_styled_runs_preserves_collapsed_math_runs() {
        let line = "x $a^2$ y";
        let sel = Selection::collapsed(0);
        let proj = ProjectedLine::project_live(line, 0, &sel, None, true);
        // overlay 落在行内公式折叠替换区间中间时，不破坏其非 1:1 映射
        let split = split_styled_runs(&proj.runs, &[3..5]);
        assert!(split.iter().any(|r| r.style.math));
    }
```

- [ ] **Step 2: 运行测试确认编译失败**

Run: `cargo test -p zeroview-core split_styled_runs`
Expected: FAIL，提示 `split_styled_runs` 未定义。

- [ ] **Step 3: 在 `crates/zeroview-core/src/instant_render.rs` 实现 `split_styled_runs` 并在 `lib.rs` 导出**

在 `crates/zeroview-core/src/instant_render.rs` 底部新增：

```rust
/// 按给定的缓冲字节覆盖区间集合（如 IME 组合区间或搜索命中区间）精确细分 `StyledRun`。
/// 仅对 `display_range.len() == buffer_range.len()` 的 1:1 映射 Run 做切分；
/// 对长度发生变化的替换型 Run（如行内公式 Unicode 替换）保持整体不变。
pub fn split_styled_runs(runs: &[StyledRun], overlay_ranges: &[Range<usize>]) -> Vec<StyledRun> {
    if overlay_ranges.is_empty() || runs.is_empty() {
        return runs.to_vec();
    }
    let mut out = Vec::with_capacity(runs.len() + overlay_ranges.len() * 2);
    let mut cuts: Vec<usize> = Vec::new();
    for run in runs {
        let buf_len = run.buffer_range.len();
        let disp_len = run.display_range.len();
        if buf_len == 0 || disp_len == 0 || buf_len != disp_len {
            out.push(run.clone());
            continue;
        }
        cuts.clear();
        cuts.push(run.buffer_range.start);
        cuts.push(run.buffer_range.end);
        for ov in overlay_ranges {
            if ov.start > run.buffer_range.start && ov.start < run.buffer_range.end {
                cuts.push(ov.start);
            }
            if ov.end > run.buffer_range.start && ov.end < run.buffer_range.end {
                cuts.push(ov.end);
            }
        }
        if cuts.len() == 2 {
            out.push(run.clone());
            continue;
        }
        cuts.sort_unstable();
        cuts.dedup();
        for win in cuts.windows(2) {
            let b_start = win[0];
            let b_end = win[1];
            if b_start >= b_end {
                continue;
            }
            let d_start = run.display_range.start + (b_start - run.buffer_range.start);
            let d_end = run.display_range.start + (b_end - run.buffer_range.start);
            out.push(StyledRun {
                display_range: d_start..d_end,
                buffer_range: b_start..b_end,
                style: run.style.clone(),
            });
        }
    }
    out
}
```

在 `crates/zeroview-core/src/lib.rs:22-24` 补充导出 `split_styled_runs`：

```rust
pub use instant_render::{
    DISPLAY_LINE_MAX_BYTES, InlineStyle, OffsetSegment, ProjectedLine, StyledRun,
    split_styled_runs,
};
```

- [ ] **Step 4: 运行测试验证通过**

Run: `cargo test -p zeroview-core split_styled_runs`
Expected: PASS。

- [ ] **Step 5: 提交 Task 2**

```bash
git add crates/zeroview-core/src/instant_render.rs crates/zeroview-core/src/lib.rs
git commit -m "feat(core): 新增通用 StyledRun 精确区间切分器"
```

---

### Task 3: `zeroview-core` 编码与换行符保留、原子写盘与外部冲突状态机

**Files:**
- Modify: `crates/zeroview-core/src/document.rs:145-665, 1398-1425`
- Modify: `crates/zeroview-core/src/lib.rs:14-20, 530-560`
- Modify: `crates/zeroview-app/src/app_state.rs:915-922, 1395-1405, 2590-2600, 2675-2685`（同步 `save_rope_to_disk` 第三参数，确保工作区时刻可编译）
- Test: `crates/zeroview-core/src/lib.rs`（测试模块末尾）

**Interfaces:**
- Produces:
  - `zeroview_core::FileEncoding::{Utf8, Utf8Bom, Utf16Le, Utf16Be, Gb18030}`
  - `zeroview_core::LineEnding::{Lf, Crlf}`
  - `zeroview_core::FileFormat { pub encoding: FileEncoding, pub line_ending: LineEnding }`
  - `zeroview_core::decode_markdown_bytes_with_format(bytes: &[u8]) -> (String, FileFormat)`
  - `zeroview_core::save_rope_to_disk(path: &Path, rope: &ropey::Rope, format: FileFormat) -> std::io::Result<DiskStamp>`
  - `Document.file_format: FileFormat`
  - `Document.external_conflict: bool`
  - `Document.conflict_banner_dismissed: bool`
  - `Document::force_replace_with_disk_snapshot(&mut self, stamp: Option<DiskStamp>, snapshot: ParsedDiskSnapshot)`
  - `AsyncSavePayload.file_format: FileFormat`
  - `ParsedDiskSnapshot.file_format: FileFormat`

- [ ] **Step 1: 在 `crates/zeroview-core/src/lib.rs` 编写失败测试**

更新现有 `crates/zeroview-core/src/lib.rs:540, 553` 中的 `save_rope_to_disk` 调用传入 `payload.file_format` / `payload2.file_format`，并在测试模块末尾新增：

```rust
    #[test]
    fn preserves_all_encodings_and_line_endings_on_save_roundtrip() {
        let dir = std::env::temp_dir().join(format!("zeroview-fmt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let sample = "# 标题 Title\n第二行 🚀\n第三行 end";
        let formats = [
            FileFormat { encoding: FileEncoding::Utf8, line_ending: LineEnding::Lf },
            FileFormat { encoding: FileEncoding::Utf8, line_ending: LineEnding::Crlf },
            FileFormat { encoding: FileEncoding::Utf8Bom, line_ending: LineEnding::Lf },
            FileFormat { encoding: FileEncoding::Utf8Bom, line_ending: LineEnding::Crlf },
            FileFormat { encoding: FileEncoding::Utf16Le, line_ending: LineEnding::Lf },
            FileFormat { encoding: FileEncoding::Utf16Le, line_ending: LineEnding::Crlf },
            FileFormat { encoding: FileEncoding::Utf16Be, line_ending: LineEnding::Lf },
            FileFormat { encoding: FileEncoding::Utf16Be, line_ending: LineEnding::Crlf },
            FileFormat { encoding: FileEncoding::Gb18030, line_ending: LineEnding::Lf },
            FileFormat { encoding: FileEncoding::Gb18030, line_ending: LineEnding::Crlf },
        ];

        for (ix, fmt) in formats.iter().enumerate() {
            let path = dir.join(format!("case_{ix}.md"));
            let rope = ropey::Rope::from_str(sample);
            save_rope_to_disk(&path, &rope, *fmt).unwrap();

            let raw = std::fs::read(&path).unwrap();
            let (decoded, detected) = decode_markdown_bytes_with_format(&raw);
            assert_eq!(detected, *fmt, "case {ix} format mismatch");
            assert_eq!(decoded, sample, "case {ix} content mismatch");

            // 通过 Document::open_file 修改后再保存，验证格式仍保持不变
            let mut doc = Document::open_file(ix as u64 + 1, &path).unwrap();
            assert_eq!(doc.file_format, *fmt);
            doc.set_cursor(doc.buffer.len_bytes(), false);
            doc.insert_text("\n第四行");
            doc.save().unwrap();
            let raw2 = std::fs::read(&path).unwrap();
            let (decoded2, detected2) = decode_markdown_bytes_with_format(&raw2);
            assert_eq!(detected2, *fmt);
            assert_eq!(decoded2, format!("{sample}\n第四行"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_save_leaves_no_temp_files_and_preserves_symlink() {
        let dir = std::env::temp_dir().join(format!("zeroview-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let real_file = dir.join("real.md");
        std::fs::write(&real_file, "v1\n").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&real_file, std::fs::Permissions::from_mode(0o640)).unwrap();
            let link_file = dir.join("link.md");
            std::os::unix::fs::symlink(&real_file, &link_file).unwrap();

            let rope = ropey::Rope::from_str("v2\n");
            save_rope_to_disk(&link_file, &rope, FileFormat::default()).unwrap();

            assert!(std::fs::symlink_metadata(&link_file).unwrap().file_type().is_symlink());
            assert_eq!(std::fs::read_to_string(&real_file).unwrap(), "v2\n");
            let mode = std::fs::metadata(&real_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o640);
        }

        #[cfg(not(unix))]
        {
            let rope = ropey::Rope::from_str("v2\n");
            save_rope_to_disk(&real_file, &rope, FileFormat::default()).unwrap();
            assert_eq!(std::fs::read_to_string(&real_file).unwrap(), "v2\n");
        }

        // 目录中不应残留 .zvtmp. 临时文件
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".zvtmp."))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_conflict_flag_sets_and_clears_properly() {
        let dir = std::env::temp_dir().join(format!("zeroview-conflict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("note.md");
        std::fs::write(&path, "base\n").unwrap();

        let mut doc = Document::open_file(1, &path).unwrap();
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("local\n");
        assert!(doc.dirty);
        assert!(!doc.external_conflict);

        std::fs::write(&path, "external\r\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
        assert!(doc.external_conflict);
        assert!(!doc.conflict_banner_dismissed);

        // 强制重载磁盘版本后，清除冲突标记、恢复磁盘内容并同步新换行格式
        let (stamp, snap) = load_full_disk_snapshot(&path).unwrap();
        doc.force_replace_with_disk_snapshot(stamp, snap);
        assert!(!doc.external_conflict);
        assert!(!doc.dirty);
        assert_eq!(doc.buffer.text(), "external\n");
        assert_eq!(doc.file_format.line_ending, LineEnding::Crlf);

        // 再次制造冲突并通过手动保存清除冲突
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("mine\n");
        std::fs::write(&path, "external2\r\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
        assert!(doc.external_conflict);
        doc.save().unwrap();
        assert!(!doc.external_conflict);
        assert!(!doc.dirty);

        let _ = std::fs::remove_dir_all(&dir);
    }
```

- [ ] **Step 2: 运行测试确认编译失败**

Run: `cargo test -p zeroview-core preserves_all_encodings`
Expected: FAIL，提示 `FileFormat` / `FileEncoding` / `LineEnding` / `decode_markdown_bytes_with_format` 未定义。

- [ ] **Step 3: 在 `crates/zeroview-core/src/document.rs` 实现 `FileFormat`、编码/换行检测、流式原子写盘与冲突状态机**

1. 在 `crates/zeroview-core/src/document.rs` 顶部（`DiskStamp` 附近）新增：
```rust
/// 磁盘源文件的字符编码与 BOM 风格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Gb18030,
}

/// 磁盘源文件的行尾换行符风格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
}

/// 磁盘持久化格式元数据：打开时自动识别，保存时按原格式无损写回。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileFormat {
    pub encoding: FileEncoding,
    pub line_ending: LineEnding,
}
```

2. 为 `ParsedDiskSnapshot`、`AsyncSavePayload` 和 `Document` 新增 `pub file_format: FileFormat` 字段；为 `Document` 新增 `pub external_conflict: bool` 与 `pub conflict_banner_dismissed: bool`（默认值均为 `false`）。

3. 替换 `decode_markdown_bytes` 为 `decode_markdown_bytes_with_format`（保留 `decode_markdown_bytes` 兼容转发）：
```rust
/// 解码磁盘原始字节并同步识别其编码/BOM 与换行符风格，同时将内存正文归一化为 `\n`。
pub fn decode_markdown_bytes_with_format(bytes: &[u8]) -> (String, FileFormat) {
    let (raw_text, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(rest) {
            (s.to_string(), FileEncoding::Utf8Bom)
        } else {
            (String::from_utf8_lossy(rest).into_owned(), FileEncoding::Utf8Bom)
        }
    } else if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (decoded, _, _) = enc.decode(&bytes[bom_len..]);
        let fe = if enc == encoding_rs::UTF_16LE {
            FileEncoding::Utf16Le
        } else if enc == encoding_rs::UTF_16BE {
            FileEncoding::Utf16Be
        } else {
            FileEncoding::Utf8Bom
        };
        (decoded.into_owned(), fe)
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        if let Some(stripped) = s.strip_prefix('\u{FEFF}') {
            (stripped.to_string(), FileEncoding::Utf8Bom)
        } else {
            (s.to_string(), FileEncoding::Utf8)
        }
    } else {
        let (decoded, _, had_errors) = encoding_rs::GB18030.decode(bytes);
        if !had_errors {
            (decoded.into_owned(), FileEncoding::Gb18030)
        } else {
            (String::from_utf8_lossy(bytes).into_owned(), FileEncoding::Utf8)
        }
    };

    let line_ending = if raw_text.contains("\r\n") {
        LineEnding::Crlf
    } else {
        LineEnding::Lf
    };
    let normalized = if raw_text.contains('\r') {
        raw_text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        raw_text
    };
    (
        normalized,
        FileFormat {
            encoding,
            line_ending,
        },
    )
}

pub fn decode_markdown_bytes(bytes: &[u8]) -> String {
    decode_markdown_bytes_with_format(bytes).0
}
```
在 `parse_disk_snapshot_bytes`、`probe_external_file_change`、`open_file`、`open_file_staged` 中统一使用 `decode_markdown_bytes_with_format`，将识别出的 `file_format` 写入 `ParsedDiskSnapshot` 与 `Document`。

4. 替换 `save_rope_to_disk` 为流式编码 + 同目录临时文件原子替换（带软链接解析、Unix 权限保留与只读目录降级）：
```rust
fn write_utf8_chunk_with_line_ending(
    writer: &mut impl Write,
    chunk: &str,
    line_ending: LineEnding,
) -> std::io::Result<()> {
    if line_ending == LineEnding::Lf || !chunk.contains('\n') {
        return writer.write_all(chunk.as_bytes());
    }
    let bytes = chunk.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            if i > start {
                writer.write_all(&bytes[start..i])?;
            }
            writer.write_all(b"\r\n")?;
            start = i + 1;
        }
    }
    if start < bytes.len() {
        writer.write_all(&bytes[start..])?;
    }
    Ok(())
}

fn write_rope_formatted(
    writer: &mut impl Write,
    rope: &ropey::Rope,
    format: FileFormat,
) -> std::io::Result<()> {
    match format.encoding {
        FileEncoding::Utf8 => {
            for chunk in rope.chunks() {
                write_utf8_chunk_with_line_ending(writer, chunk, format.line_ending)?;
            }
        }
        FileEncoding::Utf8Bom => {
            writer.write_all(&[0xEF, 0xBB, 0xBF])?;
            for chunk in rope.chunks() {
                write_utf8_chunk_with_line_ending(writer, chunk, format.line_ending)?;
            }
        }
        FileEncoding::Utf16Le | FileEncoding::Utf16Be => {
            let le = format.encoding == FileEncoding::Utf16Le;
            writer.write_all(if le { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] })?;
            let mut buf = [0u16; 2];
            for chunk in rope.chunks() {
                for ch in chunk.chars() {
                    if ch == '\n' && format.line_ending == LineEnding::Crlf {
                        let cr: u16 = '\r' as u16;
                        writer.write_all(&if le { cr.to_le_bytes() } else { cr.to_be_bytes() })?;
                    }
                    let encoded = ch.encode_utf16(&mut buf);
                    for &unit in encoded.iter() {
                        writer.write_all(&if le {
                            unit.to_le_bytes()
                        } else {
                            unit.to_be_bytes()
                        })?;
                    }
                }
            }
        }
        FileEncoding::Gb18030 => {
            let mut encoder = encoding_rs::GB18030.new_encoder();
            let mut out = vec![0u8; 8192];
            for chunk in rope.chunks() {
                let piece: Cow<'_, str> =
                    if format.line_ending == LineEnding::Crlf && chunk.contains('\n') {
                        Cow::Owned(chunk.replace('\n', "\r\n"))
                    } else {
                        Cow::Borrowed(chunk)
                    };
                let mut src = piece.as_ref();
                while !src.is_empty() {
                    let (res, read, written, _) =
                        encoder.encode_from_utf8(src, &mut out, false);
                    if written > 0 {
                        writer.write_all(&out[..written])?;
                    }
                    src = &src[read..];
                    if matches!(res, encoding_rs::CoderResult::InputEmpty) {
                        break;
                    }
                }
            }
            loop {
                let (res, _, written, _) = encoder.encode_from_utf8("", &mut out, true);
                if written > 0 {
                    writer.write_all(&out[..written])?;
                }
                if matches!(res, encoding_rs::CoderResult::InputEmpty) {
                    break;
                }
            }
        }
    }
    writer.flush()
}

/// 按原文件编码与换行风格流式写入磁盘，优先采用同目录临时文件 + `sync_all` + 原子 `rename`。
pub fn save_rope_to_disk(
    path: &Path,
    rope: &ropey::Rope,
    format: FileFormat,
) -> std::io::Result<DiskStamp> {
    // 若目标是软链接且指向已存在文件，解析真实目标以防 rename 破坏软链接。
    let target = match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        }
        _ => path.to_path_buf(),
    };
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let existing_perms = fs::metadata(&target).ok().map(|m| m.permissions());
    let tmp_name = format!(
        ".{}.zvtmp.{}.{}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("doc"),
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let tmp_path = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join(&tmp_name))
        .unwrap_or_else(|| PathBuf::from(&tmp_name));

    let open_tmp = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path);

    match open_tmp {
        Ok(tmp_file) => {
            let write_res = (|| -> std::io::Result<()> {
                let mut writer = BufWriter::new(tmp_file);
                write_rope_formatted(&mut writer, rope, format)?;
                let file = writer.into_inner().map_err(|e| e.into_error())?;
                file.sync_all()?;
                if let Some(perms) = existing_perms {
                    let _ = file.set_permissions(perms);
                }
                Ok(())
            })();
            if let Err(err) = write_res {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
            if let Err(err) = fs::rename(&tmp_path, &target) {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
        }
        Err(err)
            if target.exists()
                && matches!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
                ) =>
        {
            // 父目录不可创建临时文件但目标文件本身可写时，降级至直写 + sync_all。
            let file = fs::File::create(&target)?;
            let mut writer = BufWriter::new(file);
            write_rope_formatted(&mut writer, rope, format)?;
            let file = writer.into_inner().map_err(|e| e.into_error())?;
            file.sync_all()?;
        }
        Err(err) => return Err(err),
    }

    Ok(disk_stamp(path).unwrap_or(DiskStamp {
        mtime: None,
        len: rope.len_bytes() as u64,
    }))
}
```

5. 在 `Document` 中补齐冲突状态转换与强制重载方法：
- `Document::save`、`finish_async_save`、`mark_saved` 均将 `self.external_conflict = false; self.conflict_banner_dismissed = false;`；
- `Document::apply_disk_probe` 在 `ReloadOutcome::Conflict` 分支设置 `self.external_conflict = true; self.conflict_banner_dismissed = false; self.dirty = true;`；在 `Reloaded` / `Restored` 分支清零两者并同步 `self.file_format = snapshot.file_format`；
- `replace_with_disk_snapshot` 同步 `self.file_format = snapshot.file_format`、`self.external_conflict = false`、`self.conflict_banner_dismissed = false`；
- 新增 `pub fn force_replace_with_disk_snapshot(&mut self, stamp: Option<DiskStamp>, snapshot: ParsedDiskSnapshot)`：更新 `self.disk_stamp = stamp`、`self.disk_missing = false`，调用 `self.replace_with_disk_snapshot(snapshot)`；
- 在 `crates/zeroview-core/src/lib.rs` 导出 `FileEncoding`, `FileFormat`, `LineEnding`, `decode_markdown_bytes_with_format`；
- 在 `crates/zeroview-app/src/app_state.rs` 的 4 处 `save_rope_to_disk` 调用同步传入 `payload.file_format` / `file_format`（另存为场景从对应标签读取 `ed.read(cx).doc.file_format`）。

- [ ] **Step 4: 运行测试与全工作区编译验证**

Run: `cargo test -p zeroview-core && cargo check --workspace`
Expected: PASS，零编译错误。

- [ ] **Step 5: 提交 Task 3**

```bash
git add crates/zeroview-core/src/document.rs crates/zeroview-core/src/lib.rs crates/zeroview-app/src/app_state.rs
git commit -m "feat(core): 实现编码与换行保留、原子写盘及外部冲突状态机"
```

---

### Task 4: `zeroview-workspace` 系统回收站删除与网络盘降级分类

**Files:**
- Modify: `Cargo.toml:16-40`
- Modify: `crates/zeroview-workspace/Cargo.toml:7-15`
- Modify: `crates/zeroview-workspace/src/file_tree.rs:775-795`
- Modify: `crates/zeroview-workspace/src/lib.rs:8-16`
- Test: `crates/zeroview-workspace/src/lib.rs`（测试模块末尾）

**Interfaces:**
- Produces:
  - `zeroview_workspace::DeleteError::{TrashUnsupported(String), Io(std::io::Error)}`（实现 `Display` + `std::error::Error`）
  - `zeroview_workspace::trash_entry(path: &Path) -> Result<(), DeleteError>`
  - `zeroview_workspace::permanently_delete_entry(path: &Path) -> std::io::Result<()>`

- [ ] **Step 1: 声明 `trash = "5"` 并在 `crates/zeroview-workspace/src/lib.rs` 编写失败测试**

在根 `Cargo.toml` `[workspace.dependencies]` 增加 `trash = "5"`，在 `crates/zeroview-workspace/Cargo.toml` `[dependencies]` 增加 `trash.workspace = true`。

在 `crates/zeroview-workspace/src/lib.rs` 测试模块末尾新增：

```rust
    #[test]
    fn trash_entry_rejects_missing_and_root_paths_and_classifies_errors() {
        let missing = std::env::temp_dir().join("zeroview-definitely-missing-file.md");
        let _ = std::fs::remove_file(&missing);
        match trash_entry(&missing) {
            Err(DeleteError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
            other => panic!("expected Io(NotFound), got {other:?}"),
        }

        #[cfg(unix)]
        match trash_entry(Path::new("/")) {
            Err(DeleteError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput),
            other => panic!("expected Io(InvalidInput) for root, got {other:?}"),
        }

        let dir = std::env::temp_dir().join(format!("zeroview-perm-del-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("temp.md");
        std::fs::write(&file, "x").unwrap();
        permanently_delete_entry(&file).unwrap();
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unc_path_trash_error_maps_to_unsupported() {
        assert!(matches!(
            file_tree::classify_trash_error(trash::Error::CouldNotAccess {
                target: "smb://share".into()
            }),
            DeleteError::TrashUnsupported(_)
        ));
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p zeroview-workspace trash_entry`
Expected: FAIL，提示 `trash_entry` / `DeleteError` / `permanently_delete_entry` 未定义。

- [ ] **Step 3: 在 `crates/zeroview-workspace/src/file_tree.rs` 实现 `DeleteError`、`trash_entry` 与 `permanently_delete_entry`**

替换 `crates/zeroview-workspace/src/file_tree.rs:775-793` 为：

```rust
/// 删除文件或目录时的细粒度错误分类。
#[derive(Debug)]
pub enum DeleteError {
    /// 目标所在磁盘（如 SMB/NFS 网络共享或无回收站服务）不支持系统回收站。
    TrashUnsupported(String),
    /// 常规文件系统或参数校验错误。
    Io(std::io::Error),
}

impl std::fmt::Display for DeleteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TrashUnsupported(msg) => write!(f, "{msg}"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for DeleteError {}

pub(crate) fn classify_trash_error(err: trash::Error) -> DeleteError {
    match err {
        trash::Error::CouldNotAccess { .. }
        | trash::Error::Unknown { .. }
        | trash::Error::Os { .. } => DeleteError::TrashUnsupported(err.to_string()),
        other => DeleteError::Io(std::io::Error::other(other.to_string())),
    }
}

/// 优先将文件或目录移入系统废纸篓/回收站；网络盘直接返回 `TrashUnsupported` 以便前端二次确认。
pub fn trash_entry(path: &Path) -> Result<(), DeleteError> {
    if path.parent().is_none() {
        return Err(DeleteError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "无法删除根目录",
        )));
    }
    if !path.exists() {
        return Err(DeleteError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "目标文件或文件夹不存在",
        )));
    }
    if is_remote_filesystem(path) {
        return Err(DeleteError::TrashUnsupported(
            "网络磁盘不支持系统回收站".to_string(),
        ));
    }
    trash::delete(path).map_err(classify_trash_error)
}

/// 永久删除文件或目录（不可撤销，仅在用户二次确认后调用）。
pub fn permanently_delete_entry(path: &Path) -> std::io::Result<()> {
    if path.parent().is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "无法删除根目录",
        ));
    }
    if !path.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "目标文件或文件夹不存在",
        ));
    }
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// 兼容旧名：转发至 `permanently_delete_entry`。
pub fn delete_entry(path: &Path) -> std::io::Result<()> {
    permanently_delete_entry(path)
}
```

在 `crates/zeroview-workspace/src/lib.rs:8-15` 补充导出 `DeleteError`、`permanently_delete_entry`、`trash_entry`。

- [ ] **Step 4: 运行测试验证通过**

Run: `cargo test -p zeroview-workspace`
Expected: PASS。

- [ ] **Step 5: 提交 Task 4**

```bash
git add Cargo.toml Cargo.lock crates/zeroview-workspace/Cargo.toml crates/zeroview-workspace/src/file_tree.rs crates/zeroview-workspace/src/lib.rs
git commit -m "feat(workspace): 接入系统回收站删除并区分不支持降级错误"
```

---

### Task 5: `zeroview-app` 跨平台快捷键规范、平台化文案、动态中文原生菜单与 `SimpleTextInput` 升级

**Files:**
- Modify: `crates/zeroview-app/src/actions.rs:1-302`
- Modify: `crates/zeroview-app/src/text_input.rs:17-65, 220-495`
- Modify: `crates/zeroview-app/src/main.rs:46`（同步 `build_app_menus` 签名调用，确保提交时刻可编译）
- Test: `crates/zeroview-app/src/actions.rs`（新增 `#[cfg(test)] mod tests`）

**Interfaces:**
- Consumes: `zeroview_core::utf16_offset_in_str`（Task 1）
- Produces:
  - 新增无参 Action：`SelectWordLeft`, `SelectWordRight`, `MoveDocumentStart`, `MoveDocumentEnd`, `SelectDocumentStart`, `SelectDocumentEnd`, `PageUp`, `PageDown`, `SelectPageUp`, `SelectPageDown`, `DeleteWordBackward`, `DeleteToLineStart`, `ReloadFromDisk`, `NewWindow`, `MinimizeWindow`, `ZoomWindow`, `HideApp`, `HideOthers`, `ShowAll`, `OpenReadme`, `ClearRecentFiles`
  - 新增参数化 Action：`SelectTheme { pub theme_id: String }`, `OpenRecentFile { pub path: PathBuf }`
  - `ShortcutHint` 枚举与 `shortcut_label(hint: ShortcutHint) -> &'static str` / `shortcut_label_for_platform(hint: ShortcutHint, is_macos: bool) -> &'static str`
  - `build_app_menus(themes: &[zeroview_theme::Theme], active_theme_id: &str, recent_files: &[PathBuf]) -> Vec<Menu>`

- [ ] **Step 1: 在 `crates/zeroview-app/src/actions.rs` 末尾编写失败测试**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use zeroview_theme::builtin_themes;

    #[test]
    fn shortcut_labels_adapt_to_macos_and_windows_linux() {
        assert_eq!(shortcut_label_for_platform(ShortcutHint::Save, true), "⌘S");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::Save, false), "Ctrl+S");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::Replace, true), "⌘⌥F");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::Replace, false), "Ctrl+H");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::InlineCode, true), "⌘⇧`");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::InlineCode, false), "Ctrl+`");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::Blockquote, true), "⌘⌥Q");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::Blockquote, false), "Ctrl+Shift+Q");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::Redo, true), "⌘⇧Z");
        assert_eq!(shortcut_label_for_platform(ShortcutHint::Redo, false), "Ctrl+Y");
    }

    #[test]
    fn build_app_menus_contains_nine_chinese_menus_all_headings_active_theme_and_recents() {
        let themes = builtin_themes();
        let recents = vec![PathBuf::from("/tmp/alpha.md"), PathBuf::from("/tmp/beta.md")];
        let menus = build_app_menus(&themes, "github", &recents);
        let top_names: Vec<&str> = menus.iter().map(|m| m.name.as_ref()).collect();
        assert_eq!(
            top_names,
            vec!["ZeroView", "文件", "编辑", "段落", "格式", "视图", "主题", "窗口", "帮助"]
        );

        // 段落菜单应包含完整 1~6 级标题
        let para = menus.iter().find(|m| m.name.as_ref() == "段落").unwrap();
        let para_labels: Vec<&str> = para
            .items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action { name, .. } => Some(name.as_ref()),
                _ => None,
            })
            .collect();
        for h in ["一级标题", "二级标题", "三级标题", "四级标题", "五级标题", "六级标题"] {
            assert!(para_labels.contains(&h), "段落菜单缺少 {h}");
        }

        // 主题菜单应为当前活动主题标注 ✓
        let theme_menu = menus.iter().find(|m| m.name.as_ref() == "主题").unwrap();
        assert!(theme_menu.items.iter().any(|i| matches!(
            i,
            MenuItem::Action { name, .. } if name.starts_with("✓ ")
        )));

        // 文件 -> 最近打开 子菜单应包含最近文件与清空历史
        let file_menu = menus.iter().find(|m| m.name.as_ref() == "文件").unwrap();
        let recent_sub = file_menu
            .items
            .iter()
            .find_map(|i| match i {
                MenuItem::Submenu(sub) if sub.name.as_ref() == "最近打开" => Some(sub),
                _ => None,
            })
            .expect("缺少最近打开子菜单");
        assert!(recent_sub.items.iter().any(|i| matches!(
            i,
            MenuItem::Action { name, .. } if name.as_ref() == "alpha.md"
        )));
        assert!(recent_sub.items.iter().any(|i| matches!(
            i,
            MenuItem::Action { name, .. } if name.as_ref() == "清空最近记录"
        )));
    }
}
```

- [ ] **Step 2: 运行测试确认编译失败**

Run: `cargo test -p zeroview-app shortcut_labels_adapt`
Expected: FAIL，提示 `ShortcutHint` / `shortcut_label_for_platform` / 新签名 `build_app_menus` 未定义。

- [ ] **Step 3: 升级 `crates/zeroview-app/src/actions.rs` 快捷键表、平台化文案与中文原生菜单**

1. 在 `actions!(zeroview, [...])` 中补充全部无参 Action，并新增两个参数化 Action：
```rust
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = zeroview, no_json)]
pub struct SelectTheme {
    pub theme_id: String,
}

#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = zeroview, no_json)]
pub struct OpenRecentFile {
    pub path: PathBuf,
}
```

2. 新增 `ShortcutHint` 枚举与 `shortcut_label` / `shortcut_label_for_platform`（覆盖文件、编辑、导航、段落、格式、视图全部快捷键，macOS 用 `⌘/⌥/⇧/⌫`，Win/Linux 用 `Ctrl+/Alt+/Shift+`）。

3. 更新 `bind_keymaps(cx)`，严格按平台分别绑定：
- macOS (`#[cfg(target_os = "macos")]`)：
  - `cmd-alt-f` → `Replace`；`cmd-h` → `HideApp`；`cmd-alt-h` → `HideOthers`；`cmd-m` → `MinimizeWindow`；`cmd-shift-n` → `NewWindow`；
  - `cmd-alt-q` → `ToggleBlockquote`；`cmd-shift-\`` → `FormatInlineCode`；
  - `cmd-left` / `cmd-right` → `MoveHome` / `MoveEnd`（`cmd-shift-left` / `cmd-shift-right` → `SelectHome` / `SelectEnd`，保留 `home`/`end`/`shift-home`/`shift-end`）；
  - `alt-left` / `alt-right` → `MoveWordLeft` / `MoveWordRight`；`alt-shift-left` / `alt-shift-right` → `SelectWordLeft` / `SelectWordRight`；
  - `cmd-up` / `cmd-down` → `MoveDocumentStart` / `MoveDocumentEnd`；`cmd-shift-up` / `cmd-shift-down` → `SelectDocumentStart` / `SelectDocumentEnd`；
  - `alt-backspace` → `DeleteWordBackward`；`cmd-backspace` → `DeleteToLineStart`；
  - `pageup` / `pagedown` / `shift-pageup` / `shift-pagedown` → 对应翻页动作；
- Win/Linux (`#[cfg(not(target_os = "macos"))]`)：
  - `ctrl-h` → `Replace`；`ctrl-shift-n` → `NewWindow`；`ctrl-shift-q` → `ToggleBlockquote`；`ctrl-\`` → `FormatInlineCode`；
  - `ctrl-left` / `ctrl-right` → `MoveWordLeft` / `MoveWordRight`；`ctrl-shift-left` / `ctrl-shift-right` → `SelectWordLeft` / `SelectWordRight`；
  - `ctrl-home` / `ctrl-end` → `MoveDocumentStart` / `MoveDocumentEnd`；`ctrl-shift-home` / `ctrl-shift-end` → `SelectDocumentStart` / `SelectDocumentEnd`；
  - `ctrl-backspace` → `DeleteWordBackward`；`pageup` / `pagedown` / `shift-pageup` / `shift-pagedown`。

4. 重写 `build_app_menus(themes: &[Theme], active_theme_id: &str, recent_files: &[PathBuf]) -> Vec<Menu>`：
- 构建完整的 9 组中文菜单：`ZeroView`（含 `MenuItem::os_submenu("服务", SystemMenuType::Services)`、`HideApp`、`HideOthers`、`ShowAll`、`Quit`）、`文件`（含 `NewWindow`、动态 `最近打开` 子菜单最多 10 条 + `ClearRecentFiles`、`ReloadFromDisk`、`DeleteActiveDocument` 文案按 `cfg!(target_os = "macos")` 显示「移至废纸篓…」/「移至回收站…」）、`编辑`（`MenuItem::os_action` 对应 `Undo/Redo/Cut/Copy/Paste/SelectAll`）、`段落`（H1–H6 齐全）、`格式`、`视图`、`主题`（亮色/暗色分组，当前激活项前加 `"✓ "`）、`窗口`（`MinimizeWindow`、`ZoomWindow`）、`帮助`（`OpenReadme`、`ToggleAbout`）。
- 同步在 `crates/zeroview-app/src/main.rs:46` 临时传 `&zeroview_theme::builtin_themes(), "github", &[]` 保持本 Task 可独立编译通过。

- [ ] **Step 4: 升级 `crates/zeroview-app/src/text_input.rs`（IME Bug 修复 + 多击选词 + 跨平台导航删除）**

1. 在 `actions!(zv_input, [...])` 新增 `InputWordLeft`, `InputWordRight`, `InputSelectWordLeft`, `InputSelectWordRight`, `InputSelectHome`, `InputSelectEnd`, `InputDeleteWordBackward`, `InputDeleteToLineStart`，并在 `bind_simple_input_keys` 中按 macOS（`cmd-left/right`、`alt-left/right`、`alt-backspace`、`cmd-backspace`）与 Win/Linux（`ctrl-left/right`、`ctrl-backspace`、`home/end`）正确绑定。
2. 修复 `replace_and_mark_text_in_range`（`text_input.rs:432-436`）：使用 `zeroview_core::utf16_offset_in_str(new_text, r.start)` / `utf16_offset_in_str(new_text, r.end)` 计算相对 `range.start` 的选区偏移。
3. 修复 `character_index_for_point`（`text_input.rs:487`）：改为 `last_layout.index_for_x(line_pt.x)?`。
4. 在 `SimpleTextInput::on_mouse_down` 中清空 `self.marked_range = None`，并支持 `event.click_count == 2`（按词选中，复用 `split_word_bound_indices` + `_` 合并）与 `event.click_count >= 3`（全选 `0..self.content.len()`）。
5. 实现新增的 `SimpleTextInput` 按词移动/扩选、选至行首尾、按词删除与删至行首处理器，并挂到 `SimpleTextInput::render` 的 `.on_action(...)` 链中。

- [ ] **Step 5: 运行测试与编译验证**

Run: `cargo test -p zeroview-app`
Expected: PASS（`actions::tests` 全部通过且整个 crate 编译通过）。

- [ ] **Step 6: 提交 Task 5**

```bash
git add crates/zeroview-app/src/actions.rs crates/zeroview-app/src/text_input.rs crates/zeroview-app/src/main.rs
git commit -m "feat(app): 规范跨平台快捷键、构建中文动态原生菜单并修复输入框 IME 与多击"
```

---

### Task 6: `zeroview-app` 编辑器核心手感升级（IME 事务、精确下划线、多击选词、视觉行导航与新动作）

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs:1835-2065, 2245-2295, 5243-5370, 6085-6140, 6385-6475`

**Interfaces:**
- Consumes:
  - Task 1：`Document::{update_composition, commit_composition, commit_current_preedit, delete_word_backward, delete_to_line_start}`、`TextBuffer::{word_range_at, line_select_range}`、`utf16_offset_in_str`
  - Task 2：`split_styled_runs`
  - Task 5：`SelectWordLeft`, `SelectWordRight`, `MoveDocumentStart`, `MoveDocumentEnd`, `SelectDocumentStart`, `SelectDocumentEnd`, `PageUp`, `PageDown`, `SelectPageUp`, `SelectPageDown`, `DeleteWordBackward`, `DeleteToLineStart`

- [ ] **Step 1: 改造 `EntityInputHandler for MarkdownEditor`（`editor_view.rs:5243-5370`）**

```rust
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.doc.commit_current_preedit();
        self.marked_range = self.doc.composition_range();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16.as_ref().map(|r| self.range_from_utf16(r));
        let coalesce =
            if range.as_ref().is_none_or(|r| r.is_empty())
                && !self.doc.is_composing()
                && new_text.chars().count() == 1
                && !new_text.contains('\n')
            {
                CoalesceKind::InsertWord
            } else {
                CoalesceKind::None
            };
        self.doc.commit_composition(range, new_text, coalesce);
        self.marked_range = self.doc.composition_range();
        self.emit_changed(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16.as_ref().map(|r| self.range_from_utf16(r));
        self.marked_range = self.doc.update_composition(range, new_text);
        if let (Some(marked), Some(sel_u16)) = (&self.marked_range, new_selected_range_utf16) {
            let rel_start = zeroview_core::utf16_offset_in_str(new_text, sel_u16.start);
            let rel_end = zeroview_core::utf16_offset_in_str(new_text, sel_u16.end);
            let s = (marked.start + rel_start).min(self.doc.buffer.len_bytes());
            let e = (marked.start + rel_end).min(self.doc.buffer.len_bytes());
            self.doc.selection = zeroview_core::Selection::new(s, e);
            self.doc.selection_reversed = e < s;
        }
        self.emit_changed(cx);
    }
```

- [ ] **Step 2: 在 `LiveLineElement::build_runs` 接入 `split_styled_runs` 精确绘制 IME 组合下划线（`editor_view.rs:6386-6465`）**

```rust
        let overlay: Vec<Range<usize>> = self.marked_range.iter().cloned().collect();
        let split_runs = zeroview_core::split_styled_runs(&self.projected.runs, &overlay);
        let mut runs = Vec::with_capacity(split_runs.len().max(1));
        for prun in &split_runs {
            // ...保留原有样式与查找逻辑...
            let is_marked = self.marked_range.as_ref().is_some_and(|mr| {
                prun.buffer_range.start >= mr.start
                    && prun.buffer_range.end <= mr.end
                    && !prun.buffer_range.is_empty()
            });
            // ...
        }
```
同时在 `code_syntax_highlights` 支路中，若 `self.marked_range` 落在本代码行内，也将其端点并入高亮区间切片并仅对组合区间施加下划线。

- [ ] **Step 3: 升级 `on_mouse_down` 支持双击选词/三击选段与组合提交（`editor_view.rs:2247-2293`）**

在 `on_mouse_down` 顶部先提交可能存在的未完组合：
```rust
        if self.doc.is_composing() {
            self.doc.commit_current_preedit();
            self.marked_range = None;
        }
```
在计算 `offset` 且非链接点击之后，增加多击分支：
```rust
        if event.click_count == 2 {
            let r = self.doc.buffer.word_range_at(offset);
            self.doc.selection = zeroview_core::Selection::new(r.start, r.end);
            self.doc.selection_reversed = false;
            self.is_selecting = false;
            cx.notify();
            return;
        }
        if event.click_count >= 3 {
            let r = self.doc.buffer.line_select_range(offset);
            self.doc.selection = zeroview_core::Selection::new(r.start, r.end);
            self.doc.selection_reversed = false;
            self.is_selecting = false;
            cx.notify();
            return;
        }
```

- [ ] **Step 4: 改造 `move_vertical` 支持软换行视觉行导航（`editor_view.rs:1836-1875`）**

```rust
    fn move_vertical(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        if self.doc.is_composing() {
            self.doc.commit_current_preedit();
            self.marked_range = None;
        }
        let cur_byte = self.doc.cursor_byte();
        let target_x = if let Some(x) = self.preferred_x {
            x
        } else {
            let x = self.caret_screen_x(cur_byte);
            self.preferred_x = Some(x);
            x
        };

        let cur_line = self.doc.cursor_line();

        // 单步上下移动时，先尝试在当前软换行逻辑行内部相邻视觉行之间移动。
        if delta.abs() == 1 {
            let within_line_offset = {
                let records = self.line_records.borrow();
                records
                    .iter()
                    .find(|r| r.line_index == cur_line)
                    .and_then(|rec| {
                        let wrapped = rec.wrapped_lines.first()?;
                        let total_rows = wrapped.wrap_boundaries().len() + 1;
                        if total_rows <= 1 {
                            return None;
                        }
                        let lh = f32::from(rec.line_height).max(1.0);
                        let disp = rec.projected.buffer_to_display(cur_byte);
                        let pos = wrapped.position_for_index(disp, rec.line_height)?;
                        let cur_row = ((f32::from(pos.y) / lh).floor().max(0.0) as usize)
                            .min(total_rows - 1);
                        let next_row = if delta < 0 {
                            cur_row.checked_sub(1)?
                        } else if cur_row + 1 < total_rows {
                            cur_row + 1
                        } else {
                            return None;
                        };
                        let local = point(
                            (target_x - rec.bounds.left()).max(px(0.0)),
                            px(lh * (next_row as f32 + 0.5)),
                        );
                        let next_disp =
                            match wrapped.closest_index_for_position(local, rec.line_height) {
                                Ok(i) | Err(i) => i,
                            };
                        Some(rec.projected.display_to_buffer(next_disp))
                    })
            };
            if let Some(offset) = within_line_offset {
                self.finish_cursor_move(offset, extend, false, cx);
                return;
            }
        }

        let next_line = if delta < 0 {
            cur_line.saturating_sub((-delta) as usize)
        } else {
            (cur_line + delta as usize).min(self.doc.buffer.len_lines().saturating_sub(1))
        };

        let target_offset = {
            let records = self.line_records.borrow();
            if let Some(rec) = records.iter().find(|r| r.line_index == next_line) {
                if let Some(wrapped) = rec.wrapped_lines.first() {
                    let lh = f32::from(rec.line_height).max(1.0);
                    let total_rows = wrapped.wrap_boundaries().len() + 1;
                    // 向上跨入上一逻辑行时落在该行末条视觉行；向下跨入落在首条视觉行。
                    let entry_row = if delta < 0 { total_rows - 1 } else { 0 };
                    let local = point(
                        (target_x - rec.bounds.left()).max(px(0.0)),
                        px(lh * (entry_row as f32 + 0.5)),
                    );
                    let disp = match wrapped.closest_index_for_position(local, rec.line_height) {
                        Ok(i) | Err(i) => i,
                    };
                    rec.projected.display_to_buffer(disp)
                } else {
                    rec.buffer_range.start
                }
            } else {
                self.doc.buffer.line_byte_range(next_line).start
            }
        };

        self.finish_cursor_move(target_offset, extend, false, cx);
    }
```

- [ ] **Step 5: 补齐新增导航/删除 Action 处理器并在外部重载/撤销前提交组合态**

1. 在 `MarkdownEditor` 中新增处理器并绑定至 `editor-root`（`editor_view.rs:6089-6108`）：
   - `on_select_word_left` / `on_select_word_right`
   - `on_doc_start` / `on_doc_end` / `on_select_doc_start` / `on_select_doc_end`
   - `on_page_up` / `on_page_down` / `on_select_page_up` / `on_select_page_down`（根据视口高度除以行高估算步长，下限 10 行，调用 `move_vertical(±step, extend, cx)`）
   - `on_delete_word_backward`（调用 `self.doc.delete_word_backward(); self.marked_range = None; self.emit_changed(cx);`）
   - `on_delete_to_line_start`（调用 `self.doc.delete_to_line_start(); self.marked_range = None; self.emit_changed(cx);`）
2. 在 `on_undo`、`on_redo`、`on_left`、`on_right` 与 `apply_disk_probe` 入口同步清理 `self.marked_range`（先 `commit_current_preedit()`）。

- [ ] **Step 6: 运行编译与测试验证**

Run: `cargo test -p zeroview-core -p zeroview-app`
Expected: PASS。

- [ ] **Step 7: 提交 Task 6**

```bash
git add crates/zeroview-app/src/editor_view.rs
git commit -m "feat(editor): 接入事务式 IME、精确下划线、多击选词与软换行视觉行导航"
```

---

### Task 7: `zeroview-app` 外部冲突警示横幅、强制重载与两段式回收站删除交互

**Files:**
- Modify: `crates/zeroview-app/src/app_state.rs:105-135, 900-1015, 2385-2505, 3400-3625, 3635-3655, 3725-3765`
- Modify: `crates/zeroview-app/src/panels.rs:1600-1645, 2345-2548`

**Interfaces:**
- Consumes:
  - Task 3：`Document::{external_conflict, conflict_banner_dismissed, force_replace_with_disk_snapshot}`、`load_full_disk_snapshot`
  - Task 4：`DeleteError::{TrashUnsupported, Io}`、`trash_entry`、`permanently_delete_entry`
  - Task 5：`ReloadFromDisk`
- Produces:
  - `DeleteConfirmMode::{Trash, PermanentFallback { reason: String }}`
  - `ReloadConfirm { pub doc_id: u64, pub title: String, pub path: PathBuf }`
  - `ZeroViewApp::force_reload_tab(&mut self, doc_id: u64, cx: &mut Context<Self>)`
  - `ZeroViewApp::on_reload_from_disk(&mut self, _: &ReloadFromDisk, window: &mut Window, cx: &mut Context<Self>)`
  - `ZeroViewApp::render_conflict_banner(&self, ed: &Entity<MarkdownEditor>, cx: &Context<Self>) -> Option<impl IntoElement>`

- [ ] **Step 1: 扩展 `app_state.rs` 数据结构与自动保存防覆盖保护**

1. 在 `app_state.rs:105` 升级 `DeleteConfirm` 并新增 `DeleteConfirmMode` 与 `ReloadConfirm`：
```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteConfirmMode {
    /// 优先移至系统废纸篓/回收站。
    Trash,
    /// 目标位置不支持回收站时的二次永久删除确认。
    PermanentFallback { reason: String },
}

#[derive(Debug, Clone)]
pub struct DeleteConfirm {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub has_dirty_tab: bool,
    pub mode: DeleteConfirmMode,
}

#[derive(Debug, Clone)]
pub struct ReloadConfirm {
    pub doc_id: u64,
    pub title: String,
    pub path: PathBuf,
}
```
在 `ZeroViewApp` 中新增 `pub pending_reload: Option<ReloadConfirm>`（初始化为 `None`，在 `on_escape` 中支持按 `Esc` 关闭）。

2. 在 `trigger_async_auto_save`（`app_state.rs:906`）加入冲突守护条件：
```rust
if !doc.dirty
    || doc.disk_missing
    || doc.external_conflict
    || self.saving_doc_ids.contains(&doc.id)
{
    continue;
}
```

- [ ] **Step 2: 实现 `ReloadFromDisk` 异步强制重载流程（`app_state.rs`）**

```rust
    pub fn on_reload_from_disk(
        &mut self,
        _: &ReloadFromDisk,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let (doc_id, title, path, dirty) = {
            let doc = &ed.read(cx).doc;
            let Some(p) = doc.path.clone() else {
                self.notify_toast("未保存的新建文档无法从磁盘重新加载", cx);
                return;
            };
            (doc.id, doc.title(), p, doc.dirty)
        };
        if dirty {
            self.active_popover = None;
            self.pending_reload = Some(ReloadConfirm { doc_id, title, path });
            cx.notify();
        } else {
            self.force_reload_tab(doc_id, cx);
        }
    }

    pub fn force_reload_tab(&mut self, doc_id: u64, cx: &mut Context<Self>) {
        self.pending_reload = None;
        let Some(ed) = self.tabs.iter().find(|t| t.read(cx).doc.id == doc_id).cloned() else {
            return;
        };
        let Some(path) = ed.read(cx).doc.path.clone() else {
            return;
        };
        let title = ed.read(cx).doc.title();
        cx.spawn(async move |this, cx| {
            let res = run_blocking_io(move || zeroview_core::load_full_disk_snapshot(&path)).await;
            let _ = this.update(cx, |this, cx| match res {
                Ok((stamp, snapshot)) => {
                    if let Some(target) =
                        this.tabs.iter().find(|t| t.read(cx).doc.id == doc_id).cloned()
                    {
                        target.update(cx, |ed, cx| {
                            ed.doc.commit_current_preedit();
                            ed.marked_range = None;
                            ed.doc.force_replace_with_disk_snapshot(stamp, snapshot);
                            ed.reset_layout_after_reload();
                            cx.notify();
                        });
                        if this.show_find_bar {
                            this.refresh_find(cx);
                        }
                        this.notify_toast(format!("已从磁盘重新加载「{title}」"), cx);
                        cx.notify();
                    }
                }
                Err(err) => {
                    this.notify_error_toast(format!("重新加载失败: {err}"), cx);
                }
            });
        })
        .detach();
    }
```
注：在 `editor_view.rs` 补充辅助方法 `pub fn reset_layout_after_reload(&mut self)`（复用既有 `apply_disk_probe` 重载后的滚动/虚拟高度重置逻辑，清空 `active_table_cell` / `active_table_source` / `active_source_block` 并重建虚拟高度索引）。

- [ ] **Step 3: 改造 `confirm_delete_entry` 为“回收站优先 + 不支持时二次确认永久删除”（`app_state.rs:2409-2500`）**

1. `request_delete_entry` 创建 `DeleteConfirm` 时设置 `mode: DeleteConfirmMode::Trash`。
2. `confirm_delete_entry` 按 `confirm.mode` 分发：
   - `DeleteConfirmMode::Trash`：在 `run_blocking_io` 调用 `zeroview_workspace::trash_entry(&del_path)`：
     - `Ok(())`：执行既有标签关闭/历史清理/目录树刷新逻辑，Toast 提示 `if cfg!(target_os = "macos") { format!("已移至废纸篓 {}", confirm.name) } else { format!("已移至回收站 {}", confirm.name) }`；
     - `Err(DeleteError::TrashUnsupported(reason))`：**不丢弃确认状态**，将 `this.pending_delete` 重新设为 `Some(DeleteConfirm { mode: DeleteConfirmMode::PermanentFallback { reason }, ..confirm })` 并 `cx.notify()` 切换为红色永久删除二次确认弹窗；
     - `Err(DeleteError::Io(err))`：`notify_error_toast`。
   - `DeleteConfirmMode::PermanentFallback { .. }`：在 `run_blocking_io` 调用 `zeroview_workspace::permanently_delete_entry(&del_path)`，成功后执行清理并提示 `format!("已永久删除 {}", confirm.name)`。

- [ ] **Step 4: 在 `panels.rs` 渲染冲突警示横幅、重载确认弹窗与两段式删除弹窗，并挂入 `app_state.rs::render`**

1. 在 `panels.rs` 新增 `render_conflict_banner(&self, ed: &Entity<MarkdownEditor>, cx: &Context<Self>)`：当 `doc.external_conflict && !doc.conflict_banner_dismissed` 时渲染 36px 顶部警示条，含三个按钮：
   - `从磁盘重载（放弃本地）` → `this.force_reload_tab(doc_id, cx)`
   - `以本地覆盖保存` → 触发手动保存当前文档（保存成功自动清除 `external_conflict`）
   - `暂不处理` → `ed.update(cx, |ed, cx| { ed.doc.conflict_banner_dismissed = true; cx.notify(); })`
2. 在 `app_state.rs::render` 的 `editor_area` 内（`app_state.rs:3636-3644`）将 `editor_area` 改为 `flex().flex_col()`，顶部挂 `when_some(conflict_banner, ...)`，下方为 `div().flex_1().min_h_0().child(ed)`；注册 `.on_action(cx.listener(Self::on_reload_from_disk))`；挂入 `when_some(self.pending_reload.as_ref(), ...)` 渲染 `render_reload_confirm_modal`。
3. 改造 `panels.rs::render_delete_confirm_modal`（`panels.rs:2346-2547`）：
   - `DeleteConfirmMode::Trash`：标题「移至废纸篓」/「移至回收站」，说明「将把 “{}” 移至废纸篓（回收站），后续可在系统中还原。」，主按钮「移至废纸篓」/「移至回收站」；
   - `DeleteConfirmMode::PermanentFallback { reason }`：红色标题「无法移至回收站」，说明「此位置不支持回收站（{reason}）。是否改为永久删除 “{}”？该操作无法撤销。」，主按钮红色「确认永久删除」。

- [ ] **Step 5: 运行编译与单元测试验证**

Run: `cargo test -p zeroview-core -p zeroview-workspace -p zeroview-app`
Expected: PASS。

- [ ] **Step 6: 提交 Task 7**

```bash
git add crates/zeroview-app/src/app_state.rs crates/zeroview-app/src/panels.rs crates/zeroview-app/src/editor_view.rs
git commit -m "feat(app): 新增外部冲突横幅与强制重载、接入两段式回收站删除"
```

---

### Task 8: `zeroview-app` macOS 标题栏去重、动态原生菜单同步、平台快捷键文案收口与退出/重开生命周期

**Files:**
- Modify: `crates/zeroview-app/src/main.rs:1-72`
- Modify: `crates/zeroview-app/src/app_state.rs:270-375, 1108-1135, 1295-1385, 1800-1925, 3435-3625, 3725-3765`
- Modify: `crates/zeroview-app/src/panels.rs:70-130, 520-565, 1500-2115, 2767-2873`
- Modify: `crates/zeroview-app/src/sidebar.rs:160-170, 880-900`

**Interfaces:**
- Consumes: Task 5（`build_app_menus`、`shortcut_label`、所有新 Action）、Task 7（`ReloadFromDisk`）

- [ ] **Step 1: 重构 `crates/zeroview-app/src/main.rs` 窗口打开、Dock 重开与全局安全退出路由**

```rust
pub(crate) fn open_main_window(initial_paths: Vec<PathBuf>, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);
    let window = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("ZeroView".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| ZeroViewApp::new(initial_paths, window, cx)),
        )
        .expect("failed to open ZeroView window");

    let _ = window.update(cx, |app, window, cx| {
        window.set_rem_size(ui_scale::rem_size());
        app.focus_active_editor(window, cx);
        cx.activate(true);
    });
}

/// 安全路由全局退出：若存在含未保存修改的主窗口，则激活该窗口走确认弹窗；否则直接退出。
pub(crate) fn dispatch_safe_quit(cx: &mut App) {
    let windows = cx.windows();
    for handle in windows {
        if let Some(zv_win) = handle.downcast::<ZeroViewApp>() {
            let has_dirty = zv_win
                .read_with(cx, |app, cx| app.has_unsaved_tabs(cx))
                .unwrap_or(false);
            if has_dirty {
                let _ = zv_win.update(cx, |app, window, cx| {
                    window.activate_window();
                    app.request_quit(window, cx);
                });
                return;
            }
        }
    }
    cx.quit();
}
```
在 `Application::new().run(...)` 中：
- 注册 `cx.on_reopen(|cx| { if cx.windows().is_empty() { open_main_window(Vec::new(), cx); } })`；
- 全局动作注册：
  - `cx.on_action(|_: &Quit, cx| dispatch_safe_quit(cx));`
  - `cx.on_action(|_: &NewWindow, cx| open_main_window(Vec::new(), cx));`
  - `cx.on_action(|_: &HideApp, cx| cx.hide());`
  - `cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());`
  - `cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());`
- 首屏调用 `open_main_window(initial_paths, cx)`。

- [ ] **Step 2: 在 `app_state.rs` 接入动态原生菜单同步、多窗退出辅助、`Cmd+W` 关空窗与新菜单动作**

1. 新增 `pub fn has_unsaved_tabs(&self, cx: &App) -> bool`（检查 `self.tabs` 是否有任意 `doc.dirty`）和 `pub fn sync_native_menus(&self, cx: &mut Context<Self>)`：
```rust
    pub fn sync_native_menus(&self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        cx.set_menus(build_app_menus(
            &self.available_themes,
            &self.theme.id,
            &self.config.recent_files,
        ));
        #[cfg(not(target_os = "macos"))]
        let _ = cx;
    }
```
在 `ZeroViewApp::new` 末尾、切换主题、`refresh_themes_async` 完成、`record_recent_file`、`ClearRecentFiles` 及删除文档更新 `recent_files` 后均调用 `self.sync_native_menus(cx)`。

2. 修复 `on_close_tab`：当 `self.tabs.is_empty()` 时调用 `window.remove_window()` 关闭空窗口。
3. 在 `confirm_close_discard` 与 `save_dirty_then_quit` 的 `CloseScope::Quit` 收尾：若存在其他含未保存文档的 `ZeroViewApp` 窗口，先移除当前已处理干净的窗口并再次调度 `crate::dispatch_safe_quit(cx)`，否则 `cx.quit()`。
4. 在 `ZeroViewApp` 中新增并挂载 Action 处理器：
   - `SelectTheme` → 切换对应主题并同步菜单
   - `OpenRecentFile` → 打开对应最近文件
   - `ClearRecentFiles` → 清空 `config.recent_files`、保存配置并同步菜单
   - `OpenReadme` → 打开内置说明文档
   - `MinimizeWindow` → `window.minimize_window()`
   - `ZoomWindow` → `window.zoom_window()`

- [ ] **Step 3: 瘦身 macOS 标题栏并全面替换硬编码 `"Ctrl+..."`（`panels.rs` & `sidebar.rs`）**

1. `panels.rs::render_titlebar`（`panels.rs:70-127`）：在 `#[cfg(target_os = "macos")]` 下不再渲染窗口内 `menu_group`，仅保留左侧红黄绿灯安全留白、居中文档标题与全宽拖动区；`#[cfg(not(target_os = "macos"))]` 保持自定义中文菜单栏，并补齐：
   - 「文件」菜单新增「从磁盘重新加载」、「新建窗口」以及「移至回收站」文案；
   - 「段落」菜单补齐五级标题（`Heading5`）、六级标题（`Heading6`）。
2. 将 `panels.rs` 与 `sidebar.rs` 中全部硬编码 `"Ctrl+..."` 替换为 `shortcut_label(ShortcutHint::...)`。
3. 升级 `panels.rs::render_about_modal`（`panels.rs:2767-2873`）：按「文件与窗口」「编辑与导航」「段落与格式」「视图与模式」四组展示全部常用快捷键（使用 `shortcut_label` 动态按平台显示）。

- [ ] **Step 4: 运行全工作区测试与构建验证**

Run: `cargo test --workspace`
Expected: PASS，全部 5 个 crate 编译通过且所有单元测试绿色通过。

- [ ] **Step 5: 检查仓库中已无残留面向用户的硬编码 `Ctrl+` 文案**

Run: `grep -rn '"Ctrl+' crates/zeroview-app/src/`
Expected: 仅出现在 `actions.rs` 的 `shortcut_label_for_platform(..., false)` 与测试中，`panels.rs` / `sidebar.rs` 为 0 处。

- [ ] **Step 6: 提交 Task 8**

```bash
git add crates/zeroview-app/src/main.rs crates/zeroview-app/src/app_state.rs crates/zeroview-app/src/panels.rs crates/zeroview-app/src/sidebar.rs
git commit -m "feat(app): 收口 macOS 原生中文顶栏菜单、平台快捷键展示与退出重开生命周期"
```

---

## 最终整体验收检查

- [ ] 运行全量测试：`cargo test --workspace`
- [ ] 启动 GUI 应用：`cargo run -p zeroview-app` 并逐项核验设计规格第 5.2 节的手工验收清单
- [ ] 更新 `README.md` 快捷键表（修正旧版 `Ctrl+U` 为行内代码反引号并补充 macOS 键位说明）
