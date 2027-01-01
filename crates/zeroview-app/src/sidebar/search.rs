//! 侧边栏「搜索」页签：工作区全文检索结果扁平化、状态摘要格式化与虚拟列表渲染。

use crate::app_state::{FontPickTarget, ZeroViewApp};
use crate::design_tokens::{chrome, icon, radius, surface_hover};
use crate::icons::{UiIcon, ui_icon};
use crate::panels::build_highlighted_styled_text;
use crate::theme_ext::RgbaExt;
use crate::ui_scale;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, div, prelude::*, px,
    uniform_list,
};
use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use zeroview_workspace::WorkspaceSearchOutcome;

/// 侧边栏「搜索」页签虚拟列表的轻量行描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GlobalSearchRow {
    FileHeader { file_ix: usize, collapsed: bool },
    MatchLine { file_ix: usize, hit_ix: usize },
}

/// 将工作区全文检索结果按文件折叠状态扁平化为虚拟列表行描述。
pub(super) fn flatten_global_search_rows(
    outcome: &WorkspaceSearchOutcome,
    collapsed: &HashSet<PathBuf>,
) -> Vec<GlobalSearchRow> {
    let mut rows = Vec::with_capacity(outcome.files.len() + outcome.total_matches);
    for (file_ix, file_res) in outcome.files.iter().enumerate() {
        let is_collapsed = collapsed.contains(&file_res.path);
        rows.push(GlobalSearchRow::FileHeader {
            file_ix,
            collapsed: is_collapsed,
        });
        if !is_collapsed {
            for hit_ix in 0..file_res.matches.len() {
                rows.push(GlobalSearchRow::MatchLine { file_ix, hit_ix });
            }
        }
    }
    rows
}

/// 将预览文本中的 UTF-8 字节高亮区间转换为字符下标集合，供 `build_highlighted_styled_text` 复用。
pub(super) fn char_indices_for_byte_range(text: &str, byte_range: Range<usize>) -> Vec<usize> {
    let start = byte_range.start.min(text.len());
    let end = byte_range.end.min(text.len());
    if start >= end || text.is_empty() {
        return Vec::new();
    }
    text.char_indices()
        .enumerate()
        .filter_map(|(char_ix, (byte_ix, ch))| {
            let char_end = byte_ix + ch.len_utf8();
            (char_end > start && byte_ix < end).then_some(char_ix)
        })
        .collect()
}

/// 格式化全局搜索状态摘要文案（含截断与超大文件跳过提示）。
pub(super) fn format_global_search_status(outcome: &WorkspaceSearchOutcome) -> String {
    let base = if outcome.files.is_empty() {
        format!("已扫描 {} 个文件，未找到匹配结果", outcome.scanned_files)
    } else {
        format!(
            "{} 个文件 · {} 处命中",
            outcome.files.len(),
            outcome.total_matches
        )
    };
    match (outcome.truncated, outcome.skipped_large_files > 0) {
        (true, true) => format!(
            "{base}（结果已达上限截断，已跳过 {} 个超大文件）",
            outcome.skipped_large_files
        ),
        (true, false) => format!("{base}（结果已达上限截断）"),
        (false, true) => format!(
            "{base}（已跳过 {} 个超大文件）",
            outcome.skipped_large_files
        ),
        (false, false) => base,
    }
}

/// 将相对路径拆分为 `(文件名, 可选父级目录)`。
pub(super) fn split_rel_path_name_and_dir(rel_path: &str) -> (&str, Option<&str>) {
    let p = Path::new(rel_path);
    let name = p
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(rel_path);
    let dir = p
        .parent()
        .and_then(|d| d.to_str())
        .filter(|s| !s.is_empty());
    (name, dir)
}

impl ZeroViewApp {
    pub(super) fn render_sidebar_search_tab(&self, cx: &Context<Self>) -> AnyElement {
        let c = &self.theme.colors;
        let query_empty = self.global_search.input.read(cx).text().is_empty();
        let has_error = self.global_search.error.is_some();

        let status_el: Option<AnyElement> = if let Some(err) = &self.global_search.error {
            Some(
                div()
                    .id("sb-search-error")
                    .w_full()
                    .truncate()
                    .text_xs()
                    .text_color(c.danger.gpui())
                    .tooltip(self.build_tooltip(err.clone()))
                    .child(err.clone())
                    .into_any_element(),
            )
        } else if self.global_search.in_flight {
            Some(
                div()
                    .w_full()
                    .truncate()
                    .text_xs()
                    .text_color(c.text_muted.gpui())
                    .child("正在搜索…")
                    .into_any_element(),
            )
        } else if let Some(outcome) = &self.global_search.outcome {
            let summary = format_global_search_status(outcome);
            Some(
                div()
                    .id("sb-search-status")
                    .w_full()
                    .truncate()
                    .text_xs()
                    .text_color(c.text_muted.gpui())
                    .tooltip(self.build_tooltip(summary.clone()))
                    .child(summary)
                    .into_any_element(),
            )
        } else {
            None
        };

        let hover_bg = surface_hover(&self.theme);
        let header_controls = div()
            .w_full()
            .px_1()
            .pb(px(6.0))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .w_full()
                    .h(ui_scale::metric(28.0))
                    .px_2()
                    .rounded(px(radius::CONTROL))
                    .bg(c.editor_bg.gpui())
                    .border_1()
                    .border_color(if has_error {
                        c.danger.gpui()
                    } else {
                        c.border.gpui()
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(ui_icon(UiIcon::Search, icon::SM, c.text_muted.gpui()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.global_search.input.clone()),
                    )
                    .when(!query_empty, |d| {
                        d.child(
                            div()
                                .id("sb-search-clear")
                                .w(ui_scale::metric(16.0))
                                .h(ui_scale::metric(16.0))
                                .flex_shrink_0()
                                .rounded(px(radius::KEYCAP))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(self.build_tooltip("清空搜索"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.global_search
                                        .input
                                        .update(cx, |inp, cx| inp.set_text("", cx));
                                    this.trigger_global_search(true, cx);
                                }))
                                .child(ui_icon(UiIcon::Close, icon::SM, c.text_muted.gpui())),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(self.sidebar_flag_btn(
                        "sb-search-case",
                        "Aa",
                        "区分大小写",
                        self.global_search.options.case_sensitive,
                        cx,
                        |o| o.case_sensitive = !o.case_sensitive,
                    ))
                    .child(self.sidebar_flag_btn(
                        "sb-search-word",
                        "\\b",
                        "全词匹配",
                        self.global_search.options.whole_word,
                        cx,
                        |o| o.whole_word = !o.whole_word,
                    ))
                    .child(self.sidebar_flag_btn(
                        "sb-search-regex",
                        ".*",
                        "使用正则表达式",
                        self.global_search.options.use_regex,
                        cx,
                        |o| o.use_regex = !o.use_regex,
                    )),
            )
            .children(status_el);

        let rows = self
            .global_search
            .outcome
            .as_ref()
            .map(|o| flatten_global_search_rows(o, &self.global_search.collapsed_files))
            .unwrap_or_default();

        let results_body: AnyElement = if query_empty && self.global_search.error.is_none() {
            let hint = if self.workspace.tree.root.is_some() {
                "输入关键字搜索工作区 Markdown 文档"
            } else {
                "输入关键字搜索已打开文档（或打开文件夹检索整个工作区）"
            };
            div()
                .flex_1()
                .p_4()
                .text_xs()
                .text_color(c.text_muted.gpui())
                .child(hint)
                .into_any_element()
        } else if rows.is_empty()
            && !self.global_search.in_flight
            && self.global_search.error.is_none()
        {
            div()
                .flex_1()
                .p_4()
                .text_xs()
                .text_color(c.text_muted.gpui())
                .child("未找到匹配内容")
                .into_any_element()
        } else if rows.is_empty() {
            div().flex_1().into_any_element()
        } else {
            let row_count = rows.len();
            uniform_list(
                "sb-search-scroll",
                row_count,
                cx.processor(move |this, range: Range<usize>, window, cx| {
                    let Some(outcome) = this.global_search.outcome.as_ref() else {
                        return Vec::new();
                    };
                    let c = &this.theme.colors;
                    let base_font = window.text_style().font();
                    let mono_font = this.current_font_family(FontPickTarget::Code);
                    let row_h = ui_scale::metric(chrome::SIDEBAR_ROW_H);
                    let accent = c.accent.gpui();
                    let text_primary = c.text_primary.gpui();
                    let text_secondary = c.text_secondary.gpui();
                    let text_muted = c.text_muted.gpui();
                    let hover_bg = surface_hover(&this.theme);

                    let mut items: Vec<AnyElement> =
                        Vec::with_capacity(range.end.saturating_sub(range.start));
                    for row_ix in range {
                        let Some(row) = rows.get(row_ix).copied() else {
                            continue;
                        };
                        match row {
                            GlobalSearchRow::FileHeader { file_ix, collapsed } => {
                                let Some(file_res) = outcome.files.get(file_ix) else {
                                    continue;
                                };
                                let file_path = file_res.path.clone();
                                let rel_path_tip = file_res.rel_path.clone();
                                let (name_str, dir_opt) =
                                    split_rel_path_name_and_dir(&file_res.rel_path);
                                let file_name = name_str.to_string();
                                let rel_dir = dir_opt.map(str::to_string);
                                let has_dir = rel_dir.is_some();
                                let count_label = file_res.total_in_file.to_string();

                                items.push(
                                    div()
                                        .w_full()
                                        .h(row_h)
                                        .px_2()
                                        .py(px(1.0))
                                        .child(
                                            div()
                                                .id(("sb-search-file", file_ix))
                                                .w_full()
                                                .h_full()
                                                .px_2()
                                                .rounded(px(radius::CONTROL))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .text_xs()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_bg))
                                                .tooltip(this.build_tooltip(rel_path_tip))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if !this
                                                        .global_search
                                                        .collapsed_files
                                                        .remove(&file_path)
                                                    {
                                                        this.global_search
                                                            .collapsed_files
                                                            .insert(file_path.clone());
                                                    }
                                                    cx.notify();
                                                }))
                                                .child(ui_icon(
                                                    if collapsed {
                                                        UiIcon::ChevronRight
                                                    } else {
                                                        UiIcon::ChevronDown
                                                    },
                                                    icon::SM,
                                                    text_muted,
                                                ))
                                                .child(ui_icon(
                                                    UiIcon::FileText,
                                                    icon::MD,
                                                    text_secondary,
                                                ))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_row()
                                                        .items_baseline()
                                                        .gap_1()
                                                        .overflow_hidden()
                                                        .child(
                                                            div()
                                                                .when(has_dir, |d| {
                                                                    d.max_w(px(132.0))
                                                                })
                                                                .flex_shrink_0()
                                                                .truncate()
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(text_primary)
                                                                .child(file_name),
                                                        )
                                                        .when_some(rel_dir, |d, dir| {
                                                            d.child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .text_color(text_muted)
                                                                    .child(dir),
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .font_family(mono_font.clone())
                                                        .text_xs()
                                                        .text_color(text_muted)
                                                        .child(count_label),
                                                ),
                                        )
                                        .into_any_element(),
                                );
                            }
                            GlobalSearchRow::MatchLine { file_ix, hit_ix } => {
                                let Some(file_res) = outcome.files.get(file_ix) else {
                                    continue;
                                };
                                let Some(hit) = file_res.matches.get(hit_ix) else {
                                    continue;
                                };
                                let hit_path = file_res.path.clone();
                                let hit_range = hit.byte_range.clone();
                                let line_label = hit.line_number.to_string();
                                let matched_chars = char_indices_for_byte_range(
                                    &hit.preview_text,
                                    hit.highlight_range.clone(),
                                );
                                let snippet_el = build_highlighted_styled_text(
                                    &hit.preview_text,
                                    &matched_chars,
                                    &base_font,
                                    text_secondary,
                                    FontWeight::NORMAL,
                                    accent,
                                );

                                items.push(
                                    div()
                                        .w_full()
                                        .h(row_h)
                                        .px_2()
                                        .py(px(1.0))
                                        .child(
                                            div()
                                                .id(("sb-search-hit", row_ix))
                                                .w_full()
                                                .h_full()
                                                .pl(px(24.0))
                                                .pr_2()
                                                .rounded(px(radius::CONTROL))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(8.0))
                                                .text_xs()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_bg))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.jump_to_global_search_hit(
                                                            hit_path.clone(),
                                                            hit_range.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .min_w(px(24.0))
                                                        .text_right()
                                                        .font_family(mono_font.clone())
                                                        .text_color(text_muted)
                                                        .child(line_label),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .child(snippet_el),
                                                ),
                                        )
                                        .into_any_element(),
                                );
                            }
                        }
                    }
                    items
                }),
            )
            .flex_1()
            .h_full()
            .py_1p5()
            .track_scroll(self.global_search.scroll.clone())
            .into_any_element()
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header_controls)
            .child(results_body)
            .into_any_element()
    }
}
