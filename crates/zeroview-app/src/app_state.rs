use crate::actions::*;
use crate::editor_view::{
    CodeLangPickerRequest, DocumentChangeMeta, EditorContextMenuRequest, EditorEvent,
    HeadingLevelPickerRequest, MarkdownEditor,
};
use crate::io_pool::{
    CancelToken, WatcherCmd, WatcherEvent, run_background_io, run_blocking_io, run_compute,
    run_interactive_io, spawn_watcher_service,
};
use crate::text_input::{SimpleInputEvent, SimpleTextInput};
use crate::theme_ext::RgbaExt;
use gpui::{
    Action, AnyView, App, Bounds, BoxShadow, Context, CursorStyle, Entity, ExternalPaths,
    FocusHandle, Focusable, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, ScrollHandle, ScrollStrategy, SharedString, Subscription, Timer,
    UniformListScrollHandle, Window, deferred, div, hsla, point, prelude::*, px,
};
use std::cell::Cell;
#[cfg(not(target_os = "macos"))]
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use zeroview_core::search::{next_match_index, prev_match_index};
use zeroview_core::{
    Document, FindMatch, FindOptions, OutlineDropPosition, QuickOpenCandidate, ReloadOutcome,
    STATS_ASYNC_THRESHOLD_BYTES, StagedOpenResult, ViewMode, find_matches_rope, format_open_error,
    is_outline_item_draggable, outline_subtree_end, parse_disk_snapshot_bytes,
    preview_outline_section_move, probe_external_file_change, rank_quick_open_paths,
    read_disk_bytes_with_stamp, replace_all_in_rope, save_rope_to_disk, validate_find_options,
};
use zeroview_export::{
    PandocFormat, export_html_file, export_pdf_file, export_with_pandoc, is_image_path,
    pandoc_available,
};
use zeroview_theme::{Theme, all_themes, builtin_themes};
use zeroview_workspace::{
    AppConfig, DeleteError, SidebarTab, WatchMode, WatchSignal, WorkspaceSearchConfig,
    WorkspaceSearchOutcome, WorkspaceTree, collect_markdown_files_cancellable, create_folder,
    create_markdown_file, is_markdown_file, is_remote_filesystem, move_entry,
    next_available_folder_name, next_available_markdown_name, permanently_delete_entry,
    rename_entry, scan_visible_tree, search_workspace_files, trash_entry,
};

#[cfg(not(target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopMenuKind {
    File,
    Edit,
    Paragraph,
    Format,
    View,
    Theme,
    Help,
}

#[cfg(not(target_os = "macos"))]
impl TopMenuKind {
    pub const ALL: &'static [Self] = &[
        Self::File,
        Self::Edit,
        Self::Paragraph,
        Self::Format,
        Self::View,
        Self::Theme,
        Self::Help,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::File => "文件",
            Self::Edit => "编辑",
            Self::Paragraph => "段落",
            Self::Format => "格式",
            Self::View => "视图",
            Self::Theme => "主题",
            Self::Help => "帮助",
        }
    }
}

/// 偏好设置中正在展开的字体选择器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontPickTarget {
    Body,
    Code,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ActivePopover {
    #[cfg(not(target_os = "macos"))]
    TopMenu(TopMenuKind),
    TreeContext {
        target: PathBuf,
        is_dir: bool,
        is_root: bool,
        position: Point<Pixels>,
    },
    TabContext {
        tab_index: usize,
        path: PathBuf,
        position: Point<Pixels>,
    },
    EditorContext(EditorContextMenuRequest),
    CodeLangPicker(CodeLangPickerRequest),
    HeadingLevelPicker(HeadingLevelPickerRequest),
    Themes,
    WordCount,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarInlineEdit {
    CreateFile { parent_dir: PathBuf },
    CreateFolder { parent_dir: PathBuf },
    Rename { target: PathBuf, is_dir: bool },
}

/// 删除确认弹窗阶段：优先尝试系统回收站，不支持时降级为永久删除二次确认。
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

/// 从磁盘强制重新加载前的未保存修改丢失确认信息。
#[derive(Debug, Clone)]
pub struct ReloadConfirm {
    pub doc_id: u64,
    pub title: String,
    pub path: PathBuf,
}

/// 关闭范围：单个标签页、一组标签页、当前窗口或整个应用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseScope {
    Tab(usize),
    Tabs(Vec<usize>),
    Window,
    Quit,
}

/// 关闭未保存文档前的确认信息。
#[derive(Debug, Clone)]
pub struct CloseConfirm {
    pub scope: CloseScope,
    pub titles: Vec<String>,
}

/// 另存为成功后需要继续执行的收尾动作。
#[derive(Debug, Clone, PartialEq, Eq)]
enum SaveAfter {
    Nothing,
    CloseTab,
    CloseTabs(Vec<usize>),
    CloseWindow,
    Quit,
}

#[derive(Debug, Clone)]
pub struct SidebarDragEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

/// 当前计算出的有效大纲投放目标（携带渲染所需的目标父下标、空槽位下标、语义投放位置与新级别）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutlineDropTarget {
    /// 目标标题在 `doc.outline` 中的原始下标（用于在 `Inside` 时高亮目标父行）。
    pub target_outline_idx: usize,
    /// 腾出的落位空槽在重排槽位表中的下标（`0..drag_rows.len()`）。
    pub gap_slot: usize,
    pub position: OutlineDropPosition,
    pub new_root_level: u8,
}

/// 正在进行中的大纲栏章节拖动会话（整行按下阈值激活 + 类表格实时挤压让位）。
#[derive(Clone, Debug)]
pub(crate) struct OutlineDrag {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub src_outline_idx: usize,
    pub src_subtree_end_idx: usize,
    pub src_level: u8,
    pub title: String,
    pub child_count: usize,
    /// 按下左键时的窗口坐标（用于区分轻点跳转与拖动激活）。
    pub press: Point<Pixels>,
    /// 指针相对被抓行顶沿的纵向偏移，保证悬浮条紧贴抓点不跳动。
    pub grab_offset_y: f32,
    pub pointer: Point<Pixels>,
    /// 是否已移动超过激活阈值进入真正拖动挤压态。
    pub activated: bool,
    /// 起拖激活时冻结的折叠后拖动行快照（已将源子树自身可见子项收拢进悬浮条）。
    pub drag_rows: Vec<crate::sidebar::VisibleOutlineRow>,
    /// 源章节在 `drag_rows` 中的原始槽位下标。
    pub src_drag_row: usize,
    /// 当前落位空槽在重排槽位表中的下标（无效/取消态回到 `src_drag_row`）。
    pub gap_slot: usize,
    pub target: Option<OutlineDropTarget>,
    /// 其余让位行的实时垂直缓动位移（按 `outline_index` 索引，逐帧衰减归零）。
    pub row_shifts: HashMap<usize, f32>,
}

/// 松手后的大纲行平滑落位过渡（与表格 `TableSettle` 同构）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct OutlineSettle {
    pub doc_id: u64,
    pub outline_idx: usize,
    /// 相对最终槽位的剩余垂直位移（px），逐帧衰减至 0。
    pub offset: f32,
}

/// 落盘前校验大纲拖动会话是否仍与当前文档、修订号及交互模式一致。
pub(crate) fn should_commit_outline_drag(
    drag_doc_id: u64,
    drag_edit_revision: u64,
    active_doc_id: u64,
    active_edit_revision: u64,
    is_loading_full: bool,
    is_filtering: bool,
) -> bool {
    !is_loading_full
        && !is_filtering
        && drag_doc_id == active_doc_id
        && drag_edit_revision == active_edit_revision
}

pub struct AppTooltip {
    pub text: SharedString,
    pub bg: Hsla,
    pub border: Hsla,
    pub fg: Hsla,
}

impl gpui::Render for AppTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(4.0))
            .bg(self.bg)
            .border_1()
            .border_color(self.border)
            .shadow_md()
            .text_xs()
            .text_color(self.fg)
            .child(self.text.clone())
    }
}

#[derive(Debug, Clone)]
pub struct ToastNotice {
    pub text: String,
    pub is_error: bool,
    pub created_at: Instant,
    pub duration: Duration,
}

/// 订阅回调无法直接拿到 `Window` 时，通过轻量待聚焦标记在下一帧 `render` 中完成输入框聚焦与全选。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingFocusTarget {
    Find,
    Replace,
    CodeLangPicker,
    HeadingLevelPicker,
}

const BUILTIN_README_MD: &str = include_str!("../../../README.md");

pub struct ZeroViewApp {
    pub tabs: Vec<Entity<MarkdownEditor>>,
    /// 与 `tabs` 一一对应的事件订阅，关闭标签页时同步清理避免长期会话累积。
    tab_subs: Vec<Subscription>,
    pub active_tab: usize,
    pub next_doc_id: u64,
    pub config: AppConfig,
    pub theme: Theme,
    pub workspace_tree: WorkspaceTree,
    /// 发往后台文件系统监听服务线程的指令通道。
    watcher_tx: smol::channel::Sender<WatcherCmd>,
    watcher_mode: WatchMode,
    watcher_generation: u64,
    workspace_is_remote: bool,
    tree_scan_in_flight: bool,
    tree_scan_pending: bool,
    tree_scan_generation: u64,
    last_tree_reconcile_at: Instant,
    last_tree_scan_duration: Duration,
    doc_sync_in_flight: bool,
    last_doc_sync_at: Instant,
    last_doc_sync_duration: Duration,
    /// 按 `doc.id` 缓存其所在文件系统是否为远程挂载盘，避免主线程查询。
    doc_remote_flags: HashMap<u64, bool>,
    /// 正在异步写盘中的文档 id，防止并发重复保存及外部变更误报。
    saving_doc_ids: HashSet<u64>,
    /// 正在异步从磁盘强制重载中的文档 id，防止重入及写盘竞态。
    reloading_doc_ids: HashSet<u64>,
    /// 正在异步打开中的文件路径，防止双击/连点重复打开。
    opening_paths: HashSet<PathBuf>,
    /// 大文件两阶段加载的在飞取消令牌（按 `doc.id` 索引），关闭标签页时立即中止后台读盘/解析。
    staged_load_cancels: HashMap<u64, CancelToken>,
    /// Quick Open 后台扫描索引状态（`render()` 仅做纯内存过滤，不碰磁盘）。
    pub quick_open_root: Option<PathBuf>,
    pub quick_open_files: Vec<PathBuf>,
    pub quick_open_indexing: bool,
    quick_open_generation: u64,
    /// Quick Open 在飞后台扫描取消令牌（关闭弹窗或切换工作区时协作中止 Samba 遍历）。
    quick_open_cancel: Option<CancelToken>,
    pub quick_open_selected: usize,
    pub quick_open_candidates: Vec<QuickOpenCandidate>,
    pub quick_open_scroll: UniformListScrollHandle,
    pub show_find_bar: bool,
    pub show_replace_row: bool,
    pub find_input: Entity<SimpleTextInput>,
    pub replace_input: Entity<SimpleTextInput>,
    pub find_options: FindOptions,
    pub find_matches: Vec<FindMatch>,
    pub current_match_idx: Option<usize>,
    pub find_error: Option<String>,
    /// 异步全文搜索代际号，每次输入变更或清空时递增以丢弃过期后台结果。
    find_generation: u64,
    /// 查找替换主动改写文档后记录本次变更元数据，避免 `DocumentChanged` 订阅重复全量重搜或冲掉原地偏移更新。
    suppress_find_refresh_change: Option<DocumentChangeMeta>,
    /// 防抖异步配置落盘代际号，合并连续配置变更并在专用 I/O 池写盘。
    config_save_generation: u64,
    pub show_quick_open: bool,
    pub quick_open_input: Entity<SimpleTextInput>,
    pub sidebar_inline_edit: Option<SidebarInlineEdit>,
    pub sidebar_inline_input: Entity<SimpleTextInput>,
    pub sidebar_inline_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub hovered_tree_path: Option<PathBuf>,
    pub selected_tree_dir: Option<PathBuf>,
    pub pending_delete: Option<DeleteConfirm>,
    pub pending_close: Option<CloseConfirm>,
    pub pending_reload: Option<ReloadConfirm>,
    pub pending_focus_editor: bool,
    pub(crate) pending_focus_input: Option<PendingFocusTarget>,
    pub show_about: bool,
    pub show_preferences: bool,
    /// 偏好设置里展开的字体选择器；关闭偏好设置时一并收起。
    pub font_picker: Option<FontPickTarget>,
    /// 字体选择器的搜索过滤输入。
    pub font_filter_input: Entity<SimpleTextInput>,
    /// 偏好设置中的图片保存目录输入框。
    pub image_folder_input: Entity<SimpleTextInput>,
    /// 代码块语言下拉选择器的搜索输入框（启用上下键导航）。
    pub code_lang_input: Entity<SimpleTextInput>,
    /// 代码块语言下拉选择器当前键盘高亮项索引。
    pub code_lang_selected: usize,
    /// 代码块语言下拉选择器虚拟列表滚动句柄。
    pub code_lang_scroll: UniformListScrollHandle,
    /// 标题级别选择器的焦点句柄，用于承接 `1–6`/`0`/`↑`/`↓`/`Enter`/`Space` 键盘快选。
    pub(crate) heading_picker_focus: FocusHandle,
    /// 标题级别选择器当前键盘高亮项索引。
    pub(crate) heading_picker_selected: usize,
    /// 系统已安装字族，按字典序排序去重，供字体选择器过滤（启动后后台异步填充，零首帧阻塞）。
    pub font_families: Vec<String>,
    /// 已缓存的内置+自定义主题列表（启动先用内置主题零 I/O 渲染，后台异步加载自定义主题目录）。
    pub available_themes: Vec<Theme>,
    pub active_popover: Option<ActivePopover>,
    #[cfg(not(target_os = "macos"))]
    pub top_menu_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    pub toast: Option<ToastNotice>,
    pub is_resizing_sidebar: bool,
    pub sidebar_resize_start_x: Pixels,
    pub sidebar_resize_start_w: f32,
    pub sidebar_anim_progress: f32,
    pub sidebar_anim_start: f32,
    pub sidebar_anim_target: f32,
    pub sidebar_anim_started_at: Option<Instant>,
    /// 当前会话的侧栏开关状态。双击文件启动时为专注阅读而隐藏，
    /// 但不会覆盖配置里保存的侧栏偏好。
    pub sidebar_open: bool,
    pub focus_handle: FocusHandle,
    /// 标签栏的横向滚动状态：标签页过多时用来保证当前标签始终可见。
    pub tab_scroll: ScrollHandle,
    /// 上一次已滚动到可视区域的标签索引，避免滚动抢夺用户的手动滚动。
    pub tab_scroll_revealed: Cell<Option<usize>>,
    /// 侧边栏文件树与大纲的虚拟列表滚动句柄。
    pub sidebar_files_scroll: UniformListScrollHandle,
    pub sidebar_outline_scroll: UniformListScrollHandle,
    /// 正在进行中的大纲栏章节拖动会话。
    pub(crate) outline_drag: Option<OutlineDrag>,
    /// 松手后的大纲行平滑落位过渡。
    pub(crate) outline_settle: Option<OutlineSettle>,
    /// 大纲拖动挤压缓动、松手滑入与边缘自动滚动的下一帧回调是否已排期。
    outline_drag_frame_pending: bool,
    /// 激活拖动刚结束时抑制紧随其后的行点击跳转。
    pub(crate) suppress_outline_click: bool,
    /// 侧边栏「大纲」标题筛选输入框。
    pub outline_filter_input: Entity<SimpleTextInput>,
    /// 侧边栏「搜索」页签状态（全后台可取消检索 + 防抖 + 虚拟化列表）。
    pub global_search_input: Entity<SimpleTextInput>,
    pub global_search_options: FindOptions,
    pub global_search_error: Option<String>,
    pub global_search_outcome: Option<WorkspaceSearchOutcome>,
    pub global_search_in_flight: bool,
    global_search_generation: u64,
    global_search_cancel: Option<CancelToken>,
    pub global_search_collapsed_files: HashSet<PathBuf>,
    pub sidebar_search_scroll: UniformListScrollHandle,
    /// 跨文件跳转尚未完成打开/二阶段加载时的待跳字节区间。
    pending_jump_by_path: HashMap<PathBuf, Range<usize>>,
    pending_jump_by_doc_id: HashMap<u64, Range<usize>>,
    _subs: Vec<Subscription>,
}

impl ZeroViewApp {
    pub fn new(initial_paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // 后台计算池静默预热语法高亮引擎与 Mermaid 系统字体库，避免首次打开带代码块/图表的文档掉帧。
        cx.spawn(async move |_, _| {
            run_compute(|| {
                let _ = crate::syntax::SyntaxEngine::global();
                crate::mermaid::warmup_font_db();
            })
            .await;
        })
        .detach();

        let config = AppConfig::load();
        // 启动首帧先零磁盘 I/O 使用内置主题，避免自定义主题目录扫描阻塞首屏；随后后台异步合并自定义主题。
        let available_themes = builtin_themes();
        let theme = available_themes
            .iter()
            .find(|t| t.id.eq_ignore_ascii_case(&config.theme_id))
            .cloned()
            .unwrap_or_else(|| available_themes[0].clone());

        let find_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("在当前文档中查找...", cx).with_nav_keys(true);
            inp.apply_theme(&theme);
            inp
        });
        let replace_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("替换为...", cx).with_nav_keys(true);
            inp.apply_theme(&theme);
            inp
        });
        let quick_open_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("输入文件名快速打开...", cx).with_nav_keys(true);
            inp.apply_theme(&theme);
            inp
        });
        let sidebar_inline_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("输入名称...", cx);
            inp.apply_theme(&theme);
            inp
        });
        let font_filter_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("搜索字体...", cx);
            inp.apply_theme(&theme);
            inp
        });
        let global_search_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("在工作区文档中搜索...", cx).with_nav_keys(true);
            inp.apply_theme(&theme);
            inp
        });
        let outline_filter_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("筛选标题...", cx);
            inp.apply_theme(&theme);
            inp
        });
        let code_lang_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("搜索或输入语言…", cx).with_nav_keys(true);
            inp.apply_theme(&theme);
            inp
        });
        let image_folder_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("./assets 或 ${filename}.assets", cx);
            inp.apply_theme(&theme);
            inp.set_text(config.image_save_folder.clone(), cx);
            inp
        });
        // 系统字体枚举推迟到后台计算线程完成，避免启动首帧被数百种系统字体扫描拖慢。
        let text_system_bg = cx.text_system().clone();
        cx.spawn(async move |this, cx| {
            let families = run_compute(move || {
                let mut names = text_system_bg.all_font_names();
                names.retain(|name| !name.is_empty() && !name.starts_with('.'));
                names.sort_by_key(|name| name.to_lowercase());
                names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
                names
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.font_families = families;
                if this.show_preferences {
                    cx.notify();
                }
            });
        })
        .detach();
        let font_families = Vec::new();

        let s1 = cx.subscribe(&find_input, |this, _, event, cx| match event {
            SimpleInputEvent::Changed(_) => this.refresh_find(cx),
            SimpleInputEvent::Submitted(text) => {
                if *text != this.find_options.query {
                    this.refresh_find(cx);
                }
                this.find_next(cx);
            }
            SimpleInputEvent::ShiftSubmitted(text) => {
                if *text != this.find_options.query {
                    this.refresh_find(cx);
                }
                this.find_prev(cx);
            }
            SimpleInputEvent::Tab if this.show_replace_row => {
                this.pending_focus_input = Some(PendingFocusTarget::Replace);
                cx.notify();
            }
            _ => {}
        });
        let s2 = cx.subscribe(&replace_input, |this, _, event, cx| match event {
            SimpleInputEvent::Submitted(_) => this.replace_one(cx),
            SimpleInputEvent::ShiftTab => {
                this.pending_focus_input = Some(PendingFocusTarget::Find);
                cx.notify();
            }
            _ => {}
        });
        let s3 = cx.subscribe(&quick_open_input, |this, _, event, cx| {
            if !this.show_quick_open {
                return;
            }
            match event {
                SimpleInputEvent::Changed(_) => {
                    this.quick_open_selected = 0;
                    this.refresh_quick_open_candidates(cx);
                    this.quick_open_scroll
                        .scroll_to_item(0, ScrollStrategy::Top);
                }
                SimpleInputEvent::MoveUp => {
                    if let Some((next, wrapped)) = step_cyclic_selection(
                        this.quick_open_selected,
                        this.quick_open_candidates.len(),
                        false,
                    ) {
                        this.quick_open_selected = next;
                        let strategy = if wrapped {
                            ScrollStrategy::Bottom
                        } else {
                            ScrollStrategy::Top
                        };
                        this.quick_open_scroll.scroll_to_item(next, strategy);
                    }
                }
                SimpleInputEvent::MoveDown => {
                    if let Some((next, wrapped)) = step_cyclic_selection(
                        this.quick_open_selected,
                        this.quick_open_candidates.len(),
                        true,
                    ) {
                        this.quick_open_selected = next;
                        let strategy = if wrapped {
                            ScrollStrategy::Top
                        } else {
                            ScrollStrategy::Bottom
                        };
                        this.quick_open_scroll.scroll_to_item(next, strategy);
                    }
                }
                SimpleInputEvent::Submitted(_) => {
                    if let Some(cand) = this
                        .quick_open_candidates
                        .get(this.quick_open_selected)
                        .cloned()
                    {
                        this.close_quick_open();
                        this.pending_focus_editor = true;
                        this.open_path_impl(cand.path, true, cx);
                    }
                }
                _ => {}
            }
            cx.notify();
        });
        let s4 = cx.subscribe(&sidebar_inline_input, |this, _, event, cx| {
            if let SimpleInputEvent::Submitted(_) = event {
                this.commit_sidebar_inline_edit_with_window(None, cx);
            }
        });
        let s5 = cx.subscribe(&font_filter_input, |_, _, _, cx| {
            cx.notify();
        });
        let s6 = cx.subscribe(&global_search_input, |this, _, event, cx| match event {
            SimpleInputEvent::Changed(_) => this.trigger_global_search(false, cx),
            SimpleInputEvent::Submitted(_) => this.trigger_global_search(true, cx),
            _ => {}
        });
        let s7 = cx.subscribe(&outline_filter_input, |this, _, event, cx| {
            if let SimpleInputEvent::Changed(_) = event {
                this.outline_drag = None;
                this.sidebar_outline_scroll
                    .scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
        });
        let s8 = cx.subscribe(&code_lang_input, |this, _, event, cx| {
            let Some(ActivePopover::CodeLangPicker(req)) = this.active_popover.clone() else {
                return;
            };
            match event {
                SimpleInputEvent::Changed(_) => {
                    this.code_lang_selected = 0;
                    this.code_lang_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
                SimpleInputEvent::MoveUp => {
                    let query = this.code_lang_input.read(cx).text().to_string();
                    let items =
                        crate::panels::build_code_lang_picker_items(&query, &req.current_lang);
                    if let Some((next, wrapped)) =
                        step_cyclic_selection(this.code_lang_selected, items.len(), false)
                    {
                        this.code_lang_selected = next;
                        let strategy = if wrapped {
                            ScrollStrategy::Bottom
                        } else {
                            ScrollStrategy::Top
                        };
                        this.code_lang_scroll.scroll_to_item(next, strategy);
                        cx.notify();
                    }
                }
                SimpleInputEvent::MoveDown => {
                    let query = this.code_lang_input.read(cx).text().to_string();
                    let items =
                        crate::panels::build_code_lang_picker_items(&query, &req.current_lang);
                    if let Some((next, wrapped)) =
                        step_cyclic_selection(this.code_lang_selected, items.len(), true)
                    {
                        this.code_lang_selected = next;
                        let strategy = if wrapped {
                            ScrollStrategy::Top
                        } else {
                            ScrollStrategy::Bottom
                        };
                        this.code_lang_scroll.scroll_to_item(next, strategy);
                        cx.notify();
                    }
                }
                SimpleInputEvent::Submitted(_) => {
                    let query = this.code_lang_input.read(cx).text().to_string();
                    let items =
                        crate::panels::build_code_lang_picker_items(&query, &req.current_lang);
                    let chosen_ix = this.code_lang_selected.min(items.len().saturating_sub(1));
                    if let Some(item) = items.get(chosen_ix) {
                        this.apply_code_lang_picker_choice(&req, &item.lang_id, None, cx);
                    }
                }
                _ => {}
            }
        });
        let s9 = cx.subscribe(&image_folder_input, |this, _, event, cx| {
            if let SimpleInputEvent::Changed(text) = event {
                let normalized = normalize_image_save_folder(text);
                if normalized != this.config.image_save_folder {
                    this.config.image_save_folder = normalized;
                    this.sync_config_to_tabs(cx);
                }
            }
        });

        // 纯路径形态启发式判断：若启动参数看起来只有 Markdown 文件而无目录，直接先按专注阅读隐藏侧栏，
        // 避免在启动主线程同步执行 is_file()/is_dir() syscall 阻塞网络盘。
        let has_initial_args = !initial_paths.is_empty();
        let looks_like_file_only = has_initial_args
            && initial_paths
                .iter()
                .all(|p| is_markdown_file(p) || p.extension().is_some());
        let initial_sidebar_open = config.show_sidebar && !looks_like_file_only;
        let init_sidebar_progress = if initial_sidebar_open { 1.0 } else { 0.0 };

        let (watcher_tx, watcher_ev_rx) = spawn_watcher_service();
        let restore_workspace = if !has_initial_args {
            config.last_workspace.clone()
        } else {
            None
        };

        let mut app = Self {
            tabs: Vec::new(),
            tab_subs: Vec::new(),
            active_tab: 0,
            next_doc_id: 1,
            config,
            theme,
            workspace_tree: WorkspaceTree::default(),
            watcher_tx,
            watcher_mode: WatchMode::PollingOnly,
            watcher_generation: 0,
            workspace_is_remote: false,
            tree_scan_in_flight: false,
            tree_scan_pending: false,
            tree_scan_generation: 0,
            last_tree_reconcile_at: Instant::now(),
            last_tree_scan_duration: Duration::ZERO,
            doc_sync_in_flight: false,
            last_doc_sync_at: Instant::now(),
            last_doc_sync_duration: Duration::ZERO,
            doc_remote_flags: HashMap::new(),
            saving_doc_ids: HashSet::new(),
            reloading_doc_ids: HashSet::new(),
            opening_paths: HashSet::new(),
            staged_load_cancels: HashMap::new(),
            quick_open_root: None,
            quick_open_files: Vec::new(),
            quick_open_indexing: false,
            quick_open_generation: 0,
            quick_open_cancel: None,
            quick_open_selected: 0,
            quick_open_candidates: Vec::new(),
            quick_open_scroll: UniformListScrollHandle::new(),
            show_find_bar: false,
            show_replace_row: false,
            find_input,
            replace_input,
            find_options: FindOptions::default(),
            find_matches: Vec::new(),
            current_match_idx: None,
            find_error: None,
            find_generation: 0,
            suppress_find_refresh_change: None,
            config_save_generation: 0,
            show_quick_open: false,
            quick_open_input,
            sidebar_inline_edit: None,
            sidebar_inline_input,
            sidebar_inline_bounds: Rc::new(Cell::new(None)),
            hovered_tree_path: None,
            selected_tree_dir: None,
            pending_delete: None,
            pending_close: None,
            pending_reload: None,
            pending_focus_editor: false,
            pending_focus_input: None,
            show_about: false,
            show_preferences: false,
            font_picker: None,
            font_filter_input,
            image_folder_input,
            code_lang_input,
            code_lang_selected: 0,
            code_lang_scroll: UniformListScrollHandle::new(),
            heading_picker_focus: cx.focus_handle(),
            heading_picker_selected: 0,
            font_families,
            available_themes,
            active_popover: None,
            #[cfg(not(target_os = "macos"))]
            top_menu_bounds: Rc::new(RefCell::new(Vec::new())),
            toast: None,
            is_resizing_sidebar: false,
            sidebar_resize_start_x: px(0.0),
            sidebar_resize_start_w: 256.0,
            sidebar_anim_progress: init_sidebar_progress,
            sidebar_anim_start: init_sidebar_progress,
            sidebar_anim_target: init_sidebar_progress,
            sidebar_anim_started_at: None,
            sidebar_open: initial_sidebar_open,
            focus_handle: cx.focus_handle(),
            tab_scroll: ScrollHandle::new(),
            tab_scroll_revealed: Cell::new(None),
            sidebar_files_scroll: UniformListScrollHandle::new(),
            sidebar_outline_scroll: UniformListScrollHandle::new(),
            outline_drag: None,
            outline_settle: None,
            outline_drag_frame_pending: false,
            suppress_outline_click: false,
            outline_filter_input,
            global_search_input,
            global_search_options: FindOptions::default(),
            global_search_error: None,
            global_search_outcome: None,
            global_search_in_flight: false,
            global_search_generation: 0,
            global_search_cancel: None,
            global_search_collapsed_files: HashSet::new(),
            sidebar_search_scroll: UniformListScrollHandle::new(),
            pending_jump_by_path: HashMap::new(),
            pending_jump_by_doc_id: HashMap::new(),
            _subs: vec![s1, s2, s3, s4, s5, s6, s7, s8, s9],
        };

        app.start_watcher_event_loop(watcher_ev_rx, cx);
        app.refresh_themes_async(cx);

        if has_initial_args {
            app.handle_initial_paths_async(initial_paths, window, cx);
        } else if let Some(root) = restore_workspace {
            app.restore_last_workspace_async(root, cx);
        }

        // 首次启动用内置 README 做引导；之后启动不再自动创建空白文档，
        // 主区域交给空状态提示引导用户打开 Markdown。
        if !has_initial_args && app.tabs.is_empty() && !app.config.welcome_shown {
            let doc = Document::new(app.alloc_doc_id(), BUILTIN_README_MD, None)
                .with_virtual_title("README.md");
            app.push_tab(doc, false, cx);
            app.config.welcome_shown = true;
            app.schedule_config_save(cx);
        }

        // 后台周期任务：toast 过期、仅激活 Tab 自动同步、异步自动保存、仅展开可见目录树巡检
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                loop {
                    Timer::after(Duration::from_millis(1200)).await;
                    let alive = cx
                        .update(|_, cx| {
                            if let Some(entity) = weak.upgrade() {
                                entity.update(cx, |this, cx| this.background_tick(cx));
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                }
            })
            .detach();

        // 点击窗口关闭按钮 / Alt+F4 时先检查未保存的修改，由弹窗决定是否继续关闭。
        let weak_self = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| match weak_self.upgrade() {
            Some(entity) => entity.update(cx, |this, cx| this.should_allow_window_close(cx)),
            None => true,
        });

        // 窗口重新获得焦点时同步原生菜单栏，并仅异步核对可见文件树与当前激活文档的外部变更。
        let activation_sub = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.sync_native_menus(cx);
                if this.sidebar_open
                    && this.config.sidebar_tab == SidebarTab::Files
                    && this.workspace_tree.root.is_some()
                {
                    this.request_workspace_refresh_async(cx);
                }
                this.sync_active_document_async(cx);
            }
        });
        app._subs.push(activation_sub);
        app.sync_native_menus(cx);

        app
    }

    fn alloc_doc_id(&mut self) -> u64 {
        let id = self.next_doc_id;
        self.next_doc_id += 1;
        id
    }

    /// 消费后台 `WatcherService` 发来的模式更新与文件系统变更信号，做 150ms/400ms 窗口防抖。
    /// 只对当前激活 Tab 与已展开且可见的文件目录树做按需刷新。
    fn start_watcher_event_loop(
        &self,
        rx: smol::channel::Receiver<WatcherEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            const DEBOUNCE_WINDOW: Duration = Duration::from_millis(150);
            const MAX_BATCH_WAIT: Duration = Duration::from_millis(400);
            loop {
                let Ok(first) = rx.recv().await else {
                    break;
                };
                let mut mode_update: Option<(u64, WatchMode)> = None;
                let mut need_tree_refresh = false;
                let mut sync_any_active = false;
                let mut changed_paths: Vec<PathBuf> = Vec::new();

                Self::fold_watcher_event(
                    first,
                    &mut mode_update,
                    &mut need_tree_refresh,
                    &mut sync_any_active,
                    &mut changed_paths,
                );

                let batch_start = Instant::now();
                loop {
                    let elapsed = batch_start.elapsed();
                    if elapsed >= MAX_BATCH_WAIT {
                        break;
                    }
                    let wait = DEBOUNCE_WINDOW.min(MAX_BATCH_WAIT - elapsed);
                    let next = smol::future::race(async { rx.recv().await.ok() }, async {
                        Timer::after(wait).await;
                        None
                    })
                    .await;
                    match next {
                        Some(ev) => {
                            Self::fold_watcher_event(
                                ev,
                                &mut mode_update,
                                &mut need_tree_refresh,
                                &mut sync_any_active,
                                &mut changed_paths,
                            );
                            while let Ok(more) = rx.try_recv() {
                                Self::fold_watcher_event(
                                    more,
                                    &mut mode_update,
                                    &mut need_tree_refresh,
                                    &mut sync_any_active,
                                    &mut changed_paths,
                                );
                            }
                        }
                        None => break,
                    }
                }

                let ok = this
                    .update(cx, |this, cx| {
                        if let Some((epoch, mode)) = mode_update
                            && epoch == this.watcher_generation
                        {
                            this.watcher_mode = mode;
                        }
                        if need_tree_refresh
                            && this.sidebar_open
                            && this.config.sidebar_tab == SidebarTab::Files
                            && this.workspace_tree.root.is_some()
                        {
                            this.request_workspace_refresh_async(cx);
                        }
                        // 只同步当前正在查看的激活文档；未激活标签页和未打开文件一概不刷新。
                        let should_sync_active = sync_any_active
                            || this.active_editor().is_some_and(|ed| {
                                ed.read(cx).doc.path.as_ref().is_some_and(|active_p| {
                                    changed_paths.iter().any(|p| {
                                        p == active_p || p.file_name() == active_p.file_name()
                                    })
                                })
                            });
                        if should_sync_active {
                            this.sync_active_document_async(cx);
                        }
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        })
        .detach();
    }

    fn fold_watcher_event(
        ev: WatcherEvent,
        mode_update: &mut Option<(u64, WatchMode)>,
        need_tree_refresh: &mut bool,
        sync_any_active: &mut bool,
        changed_paths: &mut Vec<PathBuf>,
    ) {
        match ev {
            WatcherEvent::ModeUpdated { generation, mode } => {
                *mode_update = Some((generation, mode));
            }
            WatcherEvent::Signal(sig) => match sig {
                WatchSignal::TreeChanged | WatchSignal::Rescan => {
                    *need_tree_refresh = true;
                    *sync_any_active = true;
                }
                WatchSignal::ContentChanged(path) => {
                    changed_paths.push(path);
                }
            },
        }
    }

    /// 异步处理启动命令行路径，不在主线程执行 `is_dir`/`is_file` syscall。
    fn handle_initial_paths_async(
        &self,
        initial_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let classified = run_blocking_io(move || {
                    initial_paths
                        .into_iter()
                        .filter_map(|p| {
                            if p.is_dir() {
                                Some((true, p))
                            } else if p.is_file() {
                                Some((false, p))
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                })
                .await;

                let _ = cx.update(|window, cx| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |this, cx| {
                            for (is_dir, p) in classified {
                                if is_dir {
                                    this.set_workspace_root(p, cx);
                                } else {
                                    this.open_path(p, window, cx);
                                }
                            }
                        });
                    }
                });
            })
            .detach();
    }

    /// 异步恢复上次打开的工作区目录（避免启动时同步阻塞在失联的网络盘上）。
    fn restore_last_workspace_async(&self, root: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let probe = run_blocking_io(move || {
                let exists = root.is_dir();
                let is_remote = if exists {
                    is_remote_filesystem(&root)
                } else {
                    false
                };
                (root, exists, is_remote)
            })
            .await;

            let (root, exists, is_remote) = probe;
            if !exists {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                // 若用户在恢复期间已打开了其他文件夹，放弃旧恢复结果。
                if this.workspace_tree.root.is_some() {
                    return;
                }
                this.apply_workspace_root_probed(root, is_remote, false, cx);
            });
        })
        .detach();
    }

    /// 按需向后台 `WatcherService` 同步监听目标：
    /// - 仅在侧边栏打开且位于「文件」Tab 时纳入已展开的可见目录；
    /// - 始终纳入当前激活文档的父目录（本地盘时监听单文档变更）。
    pub fn sync_watcher_targets(&mut self, cx: &App) {
        let mut dirs = Vec::new();
        if self.workspace_tree.root.is_some() {
            if self.sidebar_open && self.config.sidebar_tab == SidebarTab::Files {
                dirs.extend(self.workspace_tree.visible_watch_dirs());
            }
            if !self.workspace_is_remote
                && let Some(active_parent) = self.active_editor().and_then(|ed| {
                    ed.read(cx)
                        .doc
                        .path
                        .as_ref()
                        .and_then(|p| p.parent().map(Path::to_path_buf))
                })
                && !dirs.contains(&active_parent)
            {
                dirs.push(active_parent);
            }
            let _ = self.watcher_tx.try_send(WatcherCmd::SyncDirs {
                generation: self.watcher_generation,
                watch_dirs: dirs,
            });
            return;
        }

        // 无工作区打开时，只监听当前激活文档所在目录（若为远程文件则停止原生监听）。
        let active_target = self.active_editor().and_then(|ed| {
            let r = ed.read(cx);
            let is_remote = self
                .doc_remote_flags
                .get(&r.doc.id)
                .copied()
                .unwrap_or(false);
            let parent = r.doc.path.as_ref()?.parent()?.to_path_buf();
            Some((parent, is_remote))
        });
        self.watcher_generation = self.watcher_generation.wrapping_add(1);
        match active_target {
            Some((parent, is_remote)) => {
                let _ = self.watcher_tx.try_send(WatcherCmd::SetRoot {
                    generation: self.watcher_generation,
                    root: Some(parent.clone()),
                    is_remote,
                    watch_dirs: vec![parent],
                });
            }
            None => {
                self.watcher_mode = WatchMode::PollingOnly;
                let _ = self.watcher_tx.try_send(WatcherCmd::SetRoot {
                    generation: self.watcher_generation,
                    root: None,
                    is_remote: false,
                    watch_dirs: Vec::new(),
                });
            }
        }
    }

    /// 异步触发可见目录树扫描：同一时刻最多允许 1 个扫描任务在飞，新请求自动单飞合并。
    pub fn request_workspace_refresh_async(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.workspace_tree.root.clone() else {
            return;
        };
        if self.tree_scan_in_flight {
            self.tree_scan_pending = true;
            return;
        }

        self.tree_scan_in_flight = true;
        self.last_tree_reconcile_at = Instant::now();
        let generation = self.tree_scan_generation;
        let expanded_dirs = self.workspace_tree.expanded_dirs.clone();
        let missing_since = self.workspace_tree.missing_expanded_since.clone();
        let is_remote = self.workspace_is_remote;

        cx.spawn(async move |this, cx| {
            let snapshot = run_background_io(move || {
                scan_visible_tree(
                    &root,
                    &expanded_dirs,
                    &missing_since,
                    Instant::now(),
                    Duration::from_millis(1500),
                    is_remote,
                )
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                this.tree_scan_in_flight = false;
                if generation == this.tree_scan_generation {
                    this.last_tree_reconcile_at = Instant::now();
                    this.last_tree_scan_duration = snapshot.elapsed;
                    let changed = this.workspace_tree.apply_scan_snapshot(snapshot);
                    if changed {
                        this.sync_watcher_targets(cx);
                        if this
                            .selected_tree_dir
                            .as_ref()
                            .is_some_and(|dir| !this.workspace_tree.is_known_dir(dir))
                        {
                            this.selected_tree_dir = this.workspace_tree.root.clone();
                        }
                        if this
                            .hovered_tree_path
                            .as_ref()
                            .is_some_and(|p| !this.workspace_tree.contains_visible_path(p))
                        {
                            this.hovered_tree_path = None;
                        }
                        cx.notify();
                    }
                    if let Some(msg) = this
                        .sidebar_inline_edit
                        .as_ref()
                        .and_then(|edit| stale_inline_edit_notice(edit, &this.workspace_tree))
                    {
                        this.sidebar_inline_edit = None;
                        this.sidebar_inline_bounds.set(None);
                        this.notify_toast(msg, cx);
                    }
                }
                if this.tree_scan_pending {
                    this.tree_scan_pending = false;
                    this.request_workspace_refresh_async(cx);
                }
            });
        })
        .detach();
    }

    pub fn toggle_workspace_dir(&mut self, dir: &Path, cx: &mut Context<Self>) {
        self.selected_tree_dir = Some(dir.to_path_buf());
        // 纯内存乐观切换：折叠立即生效且不碰磁盘，展开时立即更新箭头并在后台扫盘。
        let expanded = self.workspace_tree.toggle_dir_optimistic(dir);
        self.sync_watcher_targets(cx);
        cx.notify();
        if expanded {
            self.request_workspace_refresh_async(cx);
        }
    }

    /// 异步触发当前工作区可见目录树刷新（供手动刷新按钮与外部事件调用）。
    pub fn refresh_workspace_from_fs(&mut self, cx: &mut Context<Self>) -> bool {
        if self.workspace_tree.root.is_none() {
            return false;
        }
        self.request_workspace_refresh_async(cx);
        true
    }

    fn background_tick(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = &self.toast
            && t.created_at.elapsed() >= t.duration
        {
            self.toast = None;
            cx.notify();
        }

        // 1. 仅同步当前正在查看的激活文档，未激活标签页不轮询，避免对 Samba 产生 N 倍请求。
        let active_is_remote = self
            .active_editor()
            .and_then(|ed| self.doc_remote_flags.get(&ed.read(cx).doc.id).copied())
            .unwrap_or(self.workspace_is_remote);
        let doc_interval = adaptive_doc_sync_interval(
            self.watcher_mode,
            active_is_remote,
            self.last_doc_sync_duration,
        );
        if self.last_doc_sync_at.elapsed() >= doc_interval {
            self.sync_active_document_async(cx);
        }

        // 2. 异步自动保存：主线程仅做 O(1) Rope 引用计数克隆，写盘由专用 I/O 线程流式完成。
        if self.config.auto_save && self.pending_close.is_none() {
            self.trigger_async_auto_save(cx);
        }

        // 3. 仅当侧边栏打开且处于「文件」标签页时才对已展开目录执行自适应兜底巡检。
        if self.sidebar_open
            && self.config.sidebar_tab == SidebarTab::Files
            && self.workspace_tree.root.is_some()
        {
            let reconcile_interval = adaptive_tree_reconcile_interval(
                self.watcher_mode,
                self.workspace_is_remote,
                self.last_tree_scan_duration,
            );
            if self.last_tree_reconcile_at.elapsed() >= reconcile_interval {
                self.request_workspace_refresh_async(cx);
            }
        }
    }

    /// 对存在未保存改动且未处于保存中/重载中/外部冲突/IME组合态的文档发起异步 Rope 快照流式写盘。
    fn trigger_async_auto_save(&mut self, cx: &mut Context<Self>) {
        let pending_reload_doc_id = self.pending_reload.as_ref().map(|r| r.doc_id);
        for tab in &self.tabs {
            let (doc_id, payload) = {
                let r = tab.read(cx);
                let doc = &r.doc;
                if should_skip_auto_save(
                    doc,
                    &self.saving_doc_ids,
                    pending_reload_doc_id,
                    self.reloading_doc_ids.contains(&doc.id),
                ) {
                    continue;
                }
                (doc.id, doc.prepare_async_save())
            };
            let Some(payload) = payload else {
                continue;
            };
            self.saving_doc_ids.insert(doc_id);
            cx.spawn(async move |this, cx| {
                let res = run_blocking_io(move || {
                    let stamp =
                        save_rope_to_disk(&payload.path, &payload.rope, payload.file_format);
                    (
                        payload.revision,
                        payload.saved_len,
                        payload.saved_hash,
                        stamp,
                    )
                })
                .await;

                let (rev, saved_len, saved_hash, stamp_res) = res;
                let _ = this.update(cx, |this, cx| {
                    this.saving_doc_ids.remove(&doc_id);
                    if let Ok(stamp) = stamp_res
                        && let Some(ed) = this
                            .tabs
                            .iter()
                            .find(|t| t.read(cx).doc.id == doc_id)
                            .cloned()
                    {
                        ed.update(cx, |ed, _| {
                            ed.doc
                                .finish_async_save(rev, saved_len, saved_hash, Some(stamp));
                        });
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// 异步检测并同步**当前激活展示的标签页**的外部磁盘变更（不扫描后台未展示标签页）。
    pub(crate) fn sync_active_document_async(&mut self, cx: &mut Context<Self>) {
        if self.pending_close.is_some() || self.pending_reload.is_some() || self.doc_sync_in_flight
        {
            return;
        }
        let Some(ed) = self.active_editor() else {
            return;
        };
        let (doc_id, probe_args) = {
            let r = ed.read(cx);
            (r.doc.id, r.doc.disk_probe_args())
        };
        if self.saving_doc_ids.contains(&doc_id) || self.reloading_doc_ids.contains(&doc_id) {
            return;
        }
        let Some((path, known_stamp, was_missing)) = probe_args else {
            return;
        };

        self.doc_sync_in_flight = true;
        let started = Instant::now();
        cx.spawn(async move |this, cx| {
            let probe = run_background_io(move || {
                probe_external_file_change(&path, known_stamp, was_missing)
            })
            .await;
            let elapsed = started.elapsed();

            let _ = this.update(cx, |this, cx| {
                this.doc_sync_in_flight = false;
                this.last_doc_sync_at = Instant::now();
                this.last_doc_sync_duration = elapsed;

                if this.reloading_doc_ids.contains(&doc_id) {
                    return;
                }

                let Some(target_ed) = this
                    .tabs
                    .iter()
                    .find(|t| t.read(cx).doc.id == doc_id)
                    .cloned()
                else {
                    return;
                };
                let (outcome, title) = target_ed.update(cx, |ed, cx| {
                    let outcome = ed.apply_disk_probe(probe, cx);
                    (outcome, ed.doc.title())
                });
                match outcome {
                    ReloadOutcome::Reloaded => {
                        this.dismiss_doc_bound_picker_if_matches(Some(doc_id), cx);
                        if this.show_find_bar
                            && this
                                .active_editor()
                                .is_some_and(|active| active.read(cx).doc.id == doc_id)
                        {
                            this.refresh_find_matches_only(cx);
                        }
                        this.notify_toast(format!("已同步「{title}」的磁盘内容"), cx);
                    }
                    ReloadOutcome::Conflict => {
                        this.notify_error_toast(
                            format!("「{title}」已被外部修改，但有未保存的编辑，已保留本地版本"),
                            cx,
                        );
                    }
                    ReloadOutcome::Missing => {
                        this.notify_error_toast(
                            format!(
                                "「{title}」已在磁盘上被删除或移走，已保留当前内容并标为未保存"
                            ),
                            cx,
                        );
                    }
                    ReloadOutcome::Restored => {
                        this.notify_toast(format!("「{title}」已在磁盘恢复"), cx);
                    }
                    ReloadOutcome::NoFile | ReloadOutcome::Unchanged => {}
                }
            });
        })
        .detach();
    }

    /// 供手动刷新按钮调用：同步当前激活标签页的外部变化。
    pub(crate) fn sync_external_changes(&mut self, cx: &mut Context<Self>) {
        self.sync_active_document_async(cx);
    }

    pub fn notify_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast = Some(ToastNotice {
            text: msg.into(),
            is_error: false,
            created_at: Instant::now(),
            duration: Duration::from_secs(3),
        });
        cx.notify();
    }

    pub fn notify_error_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast = Some(ToastNotice {
            text: msg.into(),
            is_error: true,
            created_at: Instant::now(),
            duration: Duration::from_secs(10),
        });
        cx.notify();
    }

    pub fn active_editor(&self) -> Option<Entity<MarkdownEditor>> {
        self.tabs.get(self.active_tab).cloned()
    }

    /// 统一取消大纲拖动与当前活动编辑器的正文块拖动状态（供切/关标签页、弹窗及退出清理）。
    fn clear_all_drag_sessions(&mut self, cx: &mut Context<Self>) {
        if self.outline_drag.take().is_some() {
            cx.notify();
        }
        if let Some(ed) = self.active_editor() {
            ed.update(cx, |e, cx| {
                if e.clear_block_drag_state() {
                    cx.notify();
                }
            });
        }
    }

    pub fn focus_active_editor(&self, window: &mut Window, cx: &App) {
        match self.active_editor() {
            Some(ed) => window.focus(&ed.read(cx).focus_handle),
            // 没有文档时把焦点交还窗口主体，空状态下快捷键依然可用。
            None => window.focus(&self.focus_handle),
        }
    }

    /// 关闭最后一个文档后的收尾：回到空状态页，不再补一个空白文档。
    fn enter_empty_state(&mut self, cx: &mut Context<Self>) {
        self.outline_drag = None;
        self.dismiss_active_popover(cx);
        self.active_tab = 0;
        self.show_find_bar = false;
        self.show_replace_row = false;
        self.find_matches.clear();
        self.current_match_idx = None;
        self.find_error = None;
        self.pending_focus_input = None;
        self.pending_jump_by_doc_id.clear();
    }

    /// 当大纲处于未过滤状态且当前文档存在活跃标题时，将其滚动到侧边栏视口中心。
    pub(crate) fn scroll_outline_to_active(&self, cx: &App) {
        if !self.outline_filter_input.read(cx).text().trim().is_empty() {
            return;
        }
        let Some(ed) = self.active_editor() else {
            return;
        };
        let ed_ref = ed.read(cx);
        let active_idx = ed_ref
            .viewport_active_outline_idx()
            .or_else(|| ed_ref.doc.active_outline());
        let Some(target_idx) = active_idx else {
            return;
        };
        let rows = crate::sidebar::build_visible_outline_rows(
            &ed_ref.doc.outline,
            &ed_ref.doc.outline_collapsed,
        );
        if let Some(row_ix) = crate::sidebar::visible_outline_row_for_index(&rows, target_idx) {
            self.sidebar_outline_scroll
                .scroll_to_item(row_ix, ScrollStrategy::Center);
        }
    }

    fn push_tab(&mut self, doc: Document, is_remote: bool, cx: &mut Context<Self>) {
        let doc_id = doc.id;
        let theme = self.theme.clone();
        let config = self.config.clone();
        let editor = cx.new(|cx| MarkdownEditor::new(doc, theme, config, cx));
        let sub = cx.subscribe(&editor, |this, ed, event, cx| match event {
            EditorEvent::DocumentChanged(meta) => {
                this.dismiss_doc_bound_picker_if_matches(Some(meta.doc_id), cx);
                if should_refresh_find_on_doc_change(
                    this.show_find_bar,
                    &mut this.suppress_find_refresh_change,
                    *meta,
                ) {
                    this.refresh_find_matches_only(cx);
                }
                cx.notify();
            }
            EditorEvent::OpenExternalFile(path) => {
                this.open_path_no_window(path.clone(), cx);
            }
            EditorEvent::Notify(msg) => {
                this.notify_toast(msg.clone(), cx);
            }
            EditorEvent::OutlineFocusChanged(next_idx) => {
                if this.active_editor().as_ref() == Some(&ed)
                    && this.config.sidebar_tab == SidebarTab::Outline
                {
                    if let Some(target_idx) = *next_idx
                        && this.outline_filter_input.read(cx).text().trim().is_empty()
                    {
                        let doc = &ed.read(cx).doc;
                        let rows = crate::sidebar::build_visible_outline_rows(
                            &doc.outline,
                            &doc.outline_collapsed,
                        );
                        if let Some(row_ix) =
                            crate::sidebar::visible_outline_row_for_index(&rows, target_idx)
                        {
                            this.sidebar_outline_scroll
                                .scroll_to_item(row_ix, ScrollStrategy::Center);
                        }
                    }
                    cx.notify();
                }
            }
            EditorEvent::OpenContextMenu(req) => {
                if this.active_editor().as_ref() == Some(&ed) {
                    this.set_active_popover(Some(ActivePopover::EditorContext(req.clone())), cx);
                    cx.notify();
                }
            }
            EditorEvent::OpenCodeLangPicker(req) => {
                if this.active_editor().as_ref() == Some(&ed) {
                    this.code_lang_input
                        .update(cx, |inp, cx| inp.set_text("", cx));
                    this.code_lang_selected = 0;
                    this.code_lang_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    this.set_active_popover(Some(ActivePopover::CodeLangPicker(req.clone())), cx);
                    this.pending_focus_editor = false;
                    this.pending_focus_input = Some(PendingFocusTarget::CodeLangPicker);
                    cx.notify();
                }
            }
            EditorEvent::OpenHeadingLevelPicker(req) => {
                if this.active_editor().as_ref() == Some(&ed) {
                    let item_count = crate::panels::HEADING_PICKER_ITEMS.len();
                    this.heading_picker_selected = (req.current_level.saturating_sub(1) as usize)
                        .min(item_count.saturating_sub(1));
                    this.set_active_popover(
                        Some(ActivePopover::HeadingLevelPicker(req.clone())),
                        cx,
                    );
                    this.pending_focus_editor = false;
                    this.pending_focus_input = Some(PendingFocusTarget::HeadingLevelPicker);
                    cx.notify();
                }
            }
        });
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        self.doc_remote_flags.insert(doc_id, is_remote);
        self.tab_subs.push(sub);
        self.tabs.push(editor);
        self.active_tab = self.tabs.len() - 1;
        self.sync_watcher_targets(cx);
        cx.notify();
    }

    /// 切换或打开文档并完成可选跳转后，同步刷新查找高亮（不移动光标）与大纲滚动位置。
    fn sync_find_and_outline_after_tab_change(&mut self, cx: &mut Context<Self>) {
        if self.show_find_bar {
            self.refresh_find_matches_only(cx);
        }
        self.scroll_outline_to_active(cx);
    }

    /// 切换至已打开的标签页并执行可选跳转，保持跳转光标不被后续查找刷新拉走。
    fn switch_to_existing_tab_with_jump(
        &mut self,
        existing: usize,
        focus_after: bool,
        jump_range: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        self.active_tab = existing;
        if focus_after {
            self.pending_focus_editor = true;
        }
        if let Some(range) = jump_range {
            self.apply_or_queue_jump_on_tab(existing, range, cx);
        }
        self.sync_find_and_outline_after_tab_change(cx);
        self.sync_watcher_targets(cx);
        self.sync_active_document_async(cx);
        cx.notify();
    }

    pub fn new_empty_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc = Document::new(self.alloc_doc_id(), "", None);
        self.push_tab(doc, false, cx);
        if self.show_find_bar {
            self.refresh_find_matches_only(cx);
        }
        self.focus_active_editor(window, cx);
    }

    pub fn switch_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix < self.tabs.len() {
            self.clear_all_drag_sessions(cx);
            self.dismiss_active_popover(cx);
            self.active_tab = ix;
            self.focus_active_editor(window, cx);
            self.sync_watcher_targets(cx);
            if self.show_find_bar {
                self.refresh_find_matches_only(cx);
            }
            if self.config.sidebar_tab == SidebarTab::Outline {
                self.scroll_outline_to_active(cx);
            }
            // 切换到另一篇文档时立即按需检查一次外部磁盘变动。
            self.sync_active_document_async(cx);
            cx.notify();
        }
    }

    /// 关闭标签页：存在未保存修改时先弹出保存确认。
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        if self.tabs[ix].read(cx).doc.dirty {
            let title = self.tabs[ix].read(cx).doc.title();
            self.clear_all_drag_sessions(cx);
            self.dismiss_active_popover(cx);
            self.pending_close = Some(CloseConfirm {
                scope: CloseScope::Tab(ix),
                titles: vec![title],
            });
            cx.notify();
            return;
        }
        self.close_tab_now(ix, window, cx);
    }

    fn close_tab_now(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.clear_all_drag_sessions(cx);
        self.remove_tab_at(ix, cx);
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    /// 防抖异步持久化应用配置：合并 200ms 内的连续修改并交由后台 I/O 池写盘，主线程零磁盘阻塞。
    pub fn schedule_config_save(&mut self, cx: &mut Context<Self>) {
        self.config_save_generation = self.config_save_generation.wrapping_add(1);
        let save_gen = self.config_save_generation;
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(200)).await;
            let cfg = this
                .read_with(cx, |this, _| {
                    (this.config_save_generation == save_gen).then(|| this.config.clone())
                })
                .ok()
                .flatten();
            let Some(cfg) = cfg else {
                return;
            };
            run_background_io(move || {
                let _ = cfg.save();
            })
            .await;
        })
        .detach();
    }

    /// 移除指定标签页并修正活动标签索引（不负责焦点与重绘）。
    fn remove_tab_at(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.clear_all_drag_sessions(cx);
        self.tabs[ix].update(cx, |e, _| e.clear_block_drag_state());
        self.dismiss_active_popover(cx);
        let (doc_id, closed_readme) = {
            let r = self.tabs[ix].read(cx);
            (
                r.doc.id,
                r.doc.virtual_title.as_deref() == Some("README.md"),
            )
        };
        if closed_readme && !self.config.welcome_shown {
            self.config.welcome_shown = true;
            self.schedule_config_save(cx);
        }
        self.tabs.remove(ix);
        if ix < self.tab_subs.len() {
            let _ = self.tab_subs.remove(ix);
        }
        self.doc_remote_flags.remove(&doc_id);
        self.saving_doc_ids.remove(&doc_id);
        self.reloading_doc_ids.remove(&doc_id);
        self.pending_jump_by_doc_id.remove(&doc_id);
        if self
            .pending_reload
            .as_ref()
            .is_some_and(|r| r.doc_id == doc_id)
        {
            self.pending_reload = None;
        }
        if let Some(cancel) = self.staged_load_cancels.remove(&doc_id) {
            cancel.cancel();
        }
        if self.tabs.is_empty() {
            self.enter_empty_state(cx);
        } else if ix < self.active_tab {
            self.active_tab -= 1;
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        if self.show_find_bar && !self.tabs.is_empty() {
            self.refresh_find_matches_only(cx);
        }
        self.sync_watcher_targets(cx);
    }

    /// 一次性关闭多个标签页：按下标从后往前移除，避免索引错位。
    fn close_tabs_now(&mut self, indices: &[usize], window: &mut Window, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        let mut sorted = indices.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        for &ix in sorted.iter().rev() {
            self.remove_tab_at(ix, cx);
        }
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    /// 批量关闭：目标都干净时直接关闭，否则汇总脏文档弹窗确认。
    fn request_close_tabs(
        &mut self,
        targets: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_all_drag_sessions(cx);
        let mut targets: Vec<usize> = targets
            .into_iter()
            .filter(|ix| *ix < self.tabs.len())
            .collect();
        targets.sort_unstable();
        targets.dedup();
        if targets.is_empty() {
            return;
        }
        let dirty_titles: Vec<String> = targets
            .iter()
            .filter(|ix| self.tabs[**ix].read(cx).doc.dirty)
            .map(|ix| self.tabs[*ix].read(cx).doc.title())
            .collect();
        if dirty_titles.is_empty() {
            self.close_tabs_now(&targets, window, cx);
            return;
        }
        self.dismiss_active_popover(cx);
        self.pending_close = Some(CloseConfirm {
            scope: CloseScope::Tabs(targets),
            titles: dirty_titles,
        });
        cx.notify();
    }

    /// 关闭除 `keep_ix` 之外的所有标签页。
    pub fn close_other_tabs(
        &mut self,
        keep_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if keep_ix >= self.tabs.len() || self.tabs.len() <= 1 {
            self.notify_toast("没有其他标签页可关闭", cx);
            return;
        }
        let targets = (0..self.tabs.len()).filter(|&ix| ix != keep_ix).collect();
        self.request_close_tabs(targets, window, cx);
    }

    /// 关闭所有没有未保存修改的标签页；有未保存修改的标签页保留。
    pub fn close_saved_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.notify_toast("没有可关闭的标签页", cx);
            return;
        }
        let targets: Vec<usize> = (0..self.tabs.len())
            .filter(|&ix| !self.tabs[ix].read(cx).doc.dirty)
            .collect();
        if targets.is_empty() {
            self.notify_toast("没有已保存的标签页可关闭", cx);
            return;
        }
        self.close_tabs_now(&targets, window, cx);
    }

    /// 关闭全部标签页。
    pub fn close_all_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets: Vec<usize> = (0..self.tabs.len()).collect();
        if targets.is_empty() {
            self.notify_toast("没有可关闭的标签页", cx);
            return;
        }
        self.request_close_tabs(targets, window, cx);
    }

    // --- 关闭与退出时的保存确认 ---

    /// 收集所有存在未保存修改的标签页。
    fn dirty_tab_indices(&self, cx: &App) -> Vec<usize> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.read(cx).doc.dirty)
            .map(|(ix, _)| ix)
            .collect()
    }

    /// 检查当前窗口是否存在未保存修改的标签页。
    pub fn has_unsaved_tabs(&self, cx: &App) -> bool {
        self.tabs.iter().any(|tab| tab.read(cx).doc.dirty)
    }

    /// 同步 macOS 原生顶栏菜单（主题选中状态与最近打开文件列表）。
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

    /// 检查除当前窗口外，是否还有其他 `ZeroViewApp` 窗口存在未保存修改。
    fn has_other_dirty_windows(&self, window: &Window, cx: &App) -> bool {
        let current_id = window.window_handle().window_id();
        cx.windows().into_iter().any(|handle| {
            if handle.window_id() == current_id {
                return false;
            }
            handle
                .downcast::<ZeroViewApp>()
                .and_then(|zv_win| {
                    zv_win
                        .read_with(cx, |app, cx| app.has_unsaved_tabs(cx))
                        .ok()
                })
                .unwrap_or(false)
        })
    }

    /// 多窗口安全退出收尾：若还有其他含未保存文档的窗口，关闭当前窗口并续派全局安全退出；否则直接退出。
    fn finish_quit_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_other_dirty_windows(window, cx) {
            window.remove_window();
            cx.defer(crate::dispatch_safe_quit);
        } else {
            cx.quit();
        }
    }

    fn build_close_confirm(&self, scope: CloseScope, cx: &App) -> CloseConfirm {
        let titles = self
            .tabs
            .iter()
            .filter(|tab| tab.read(cx).doc.dirty)
            .map(|tab| tab.read(cx).doc.title())
            .collect();
        CloseConfirm { scope, titles }
    }

    /// 退出整个应用（菜单 / Cmd+Q / Ctrl+Q）：有未保存修改时先询问。
    pub fn request_quit(&mut self, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        if self.pending_close.is_some() {
            return;
        }
        if !self.dirty_tab_indices(cx).is_empty() {
            self.dismiss_active_popover(cx);
            self.pending_close = Some(self.build_close_confirm(CloseScope::Quit, cx));
            cx.notify();
            return;
        }
        // 当前窗口无未保存改动时，通过 defer 归还实体借用后再交由全局路由检查其余窗口。
        cx.defer(crate::dispatch_safe_quit);
    }

    /// 由 `on_window_should_close` 调用：返回 false 可阻止当前窗口关闭。
    pub fn should_allow_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        self.clear_all_drag_sessions(cx);
        if self.pending_close.is_some() {
            return false;
        }
        if self.dirty_tab_indices(cx).is_empty() {
            return true;
        }
        self.dismiss_active_popover(cx);
        self.pending_close = Some(self.build_close_confirm(CloseScope::Window, cx));
        cx.notify();
        false
    }

    pub fn cancel_pending_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_close = None;
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    /// “保存并关闭 / 保存并退出”（全部通过后台 I/O 池异步落盘，绝不卡死主线程）。
    pub fn confirm_close_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.pending_close.clone() else {
            return;
        };
        self.pending_close = None;
        match confirm.scope {
            CloseScope::Tab(ix) if ix < self.tabs.len() => {
                let ed = self.tabs[ix].clone();
                let (doc_id, title) = {
                    let doc = &ed.read(cx).doc;
                    (doc.id, doc.title())
                };
                if self.reloading_doc_ids.contains(&doc_id) {
                    self.notify_toast(format!("「{title}」正在从磁盘重新加载，请稍后再保存"), cx);
                    return;
                }
                Self::commit_editor_preedit(&ed, cx);
                if let Some(payload) = ed.read(cx).doc.prepare_async_save() {
                    if !self.saving_doc_ids.insert(doc_id) {
                        return;
                    }
                    self.run_async_save_batch(
                        vec![(doc_id, payload)],
                        window,
                        cx,
                        move |this, window, cx| {
                            if let Some(cur_ix) =
                                this.tabs.iter().position(|t| t.read(cx).doc.id == doc_id)
                            {
                                this.close_tab_now(cur_ix, window, cx);
                            }
                        },
                    );
                } else {
                    // 未命名的文档先另存为，保存成功后再关闭。
                    self.save_tab_as_then(ix, SaveAfter::CloseTab, window, cx);
                }
            }
            CloseScope::Tab(_) => {}
            CloseScope::Tabs(targets) => self.save_dirty_then_close_tabs(targets, window, cx),
            CloseScope::Window => self.save_dirty_then_finish(false, window, cx),
            CloseScope::Quit => self.save_dirty_then_finish(true, window, cx),
        }
    }

    /// “不保存”。
    pub fn confirm_close_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.pending_close.take() else {
            return;
        };
        match confirm.scope {
            CloseScope::Tab(ix) if ix < self.tabs.len() => self.close_tab_now(ix, window, cx),
            CloseScope::Tab(_) => {}
            CloseScope::Tabs(targets) => self.close_tabs_now(&targets, window, cx),
            CloseScope::Window => window.remove_window(),
            CloseScope::Quit => self.finish_quit_scope(window, cx),
        }
    }

    /// 通用批量异步写盘管道：将多个文档的 `AsyncSavePayload` 交给后台 I/O 池流式落盘，
    /// 全部成功后在主线程提交保存基线并执行后续回调。
    fn run_async_save_batch(
        &mut self,
        jobs: Vec<(u64, zeroview_core::AsyncSavePayload)>,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_all_saved: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let wh = window.window_handle();
        let job_ids: Vec<u64> = jobs.iter().map(|(id, _)| *id).collect();
        cx.spawn(async move |this, cx| {
            let results = run_blocking_io(move || {
                let mut done = Vec::with_capacity(jobs.len());
                for (doc_id, payload) in jobs {
                    match save_rope_to_disk(&payload.path, &payload.rope, payload.file_format) {
                        Ok(stamp) => done.push((
                            doc_id,
                            payload.revision,
                            payload.saved_len,
                            payload.saved_hash,
                            stamp,
                        )),
                        Err(err) => return Err((done, err)),
                    }
                }
                Ok(done)
            })
            .await;
            let _ = cx.update_window(wh, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    for id in &job_ids {
                        this.saving_doc_ids.remove(id);
                    }
                    let (saved, err_opt) = match results {
                        Ok(done) => (done, None),
                        Err((done, err)) => (done, Some(err)),
                    };
                    for (doc_id, rev, saved_len, saved_hash, stamp) in saved {
                        if let Some(tab) = this
                            .tabs
                            .iter()
                            .find(|t| t.read(cx).doc.id == doc_id)
                            .cloned()
                        {
                            tab.update(cx, |e, _| {
                                e.doc
                                    .finish_async_save(rev, saved_len, saved_hash, Some(stamp));
                            });
                        }
                    }
                    if let Some(err) = err_opt {
                        this.notify_error_toast(format!("保存失败：{err}"), cx);
                        return;
                    }
                    on_all_saved(this, window, cx);
                });
            });
        })
        .detach();
    }

    /// 批量关闭前异步保存所有已命名脏文档；未命名的文档逐个弹出另存为。
    fn save_dirty_then_close_tabs(
        &mut self,
        targets: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if targets.iter().any(|&ix| {
            self.tabs
                .get(ix)
                .is_some_and(|t| self.reloading_doc_ids.contains(&t.read(cx).doc.id))
        }) {
            self.notify_toast("有文档正在从磁盘重新加载，请稍后再保存关闭", cx);
            return;
        }
        let target_doc_ids: Vec<u64> = targets
            .iter()
            .filter_map(|&ix| self.tabs.get(ix).map(|t| t.read(cx).doc.id))
            .collect();
        let mut jobs = Vec::new();
        for &ix in &targets {
            let Some(ed) = self.tabs.get(ix).cloned() else {
                continue;
            };
            Self::commit_editor_preedit(&ed, cx);
            let doc = &ed.read(cx).doc;
            if doc.dirty
                && let Some(payload) = doc.prepare_async_save()
                && self.saving_doc_ids.insert(doc.id)
            {
                jobs.push((doc.id, payload));
            }
        }
        let finish = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let cur_targets: Vec<usize> = this
                .tabs
                .iter()
                .enumerate()
                .filter_map(|(ix, t)| target_doc_ids.contains(&t.read(cx).doc.id).then_some(ix))
                .collect();
            let unnamed = cur_targets.iter().copied().find(|&ix| {
                let doc = &this.tabs[ix].read(cx).doc;
                doc.dirty && doc.path.is_none()
            });
            match unnamed {
                Some(ix) => {
                    this.save_tab_as_then(ix, SaveAfter::CloseTabs(cur_targets), window, cx)
                }
                None => this.close_tabs_now(&cur_targets, window, cx),
            }
        };
        if jobs.is_empty() {
            finish(self, window, cx);
        } else {
            self.run_async_save_batch(jobs, window, cx, finish);
        }
    }

    /// 关闭窗口或退出前异步保存所有已命名脏文档；未命名的文档逐个弹出另存为。
    fn save_dirty_then_finish(
        &mut self,
        is_quit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dirty_indices = self.dirty_tab_indices(cx);
        if dirty_indices.iter().any(|&ix| {
            self.reloading_doc_ids
                .contains(&self.tabs[ix].read(cx).doc.id)
        }) {
            let msg = if is_quit {
                "有文档正在从磁盘重新加载，请稍后再保存退出"
            } else {
                "有文档正在从磁盘重新加载，请稍后再保存关闭"
            };
            self.notify_toast(msg, cx);
            return;
        }
        let mut jobs = Vec::new();
        for ix in dirty_indices {
            let ed = self.tabs[ix].clone();
            Self::commit_editor_preedit(&ed, cx);
            let doc = &ed.read(cx).doc;
            if let Some(payload) = doc.prepare_async_save()
                && self.saving_doc_ids.insert(doc.id)
            {
                jobs.push((doc.id, payload));
            }
        }
        let finish = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let unnamed = this
                .dirty_tab_indices(cx)
                .into_iter()
                .find(|ix| this.tabs[*ix].read(cx).doc.path.is_none());
            match unnamed {
                Some(ix) => this.save_tab_as_then(
                    ix,
                    if is_quit {
                        SaveAfter::Quit
                    } else {
                        SaveAfter::CloseWindow
                    },
                    window,
                    cx,
                ),
                None if is_quit => this.finish_quit_scope(window, cx),
                None => window.remove_window(),
            }
        };
        if jobs.is_empty() {
            finish(self, window, cx);
        } else {
            self.run_async_save_batch(jobs, window, cx, finish);
        }
    }

    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_path_impl(path, true, cx);
        self.focus_active_editor(window, cx);
    }

    fn open_path_no_window(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.open_path_impl(path, false, cx);
    }

    fn open_path_impl(&mut self, path: PathBuf, focus_after: bool, cx: &mut Context<Self>) {
        self.open_path_with_jump(path, focus_after, None, cx);
    }

    /// 针对目标标签页执行精确字节区间跳转；若大文件仍在二阶段加载且目标超出预览区，则暂存待二阶段完成后自动跳转。
    fn apply_or_queue_jump_on_tab(
        &mut self,
        tab_ix: usize,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = self.tabs.get(tab_ix).cloned() else {
            return;
        };
        let (doc_id, can_jump_now) = {
            let doc = &ed.read(cx).doc;
            (
                doc.id,
                !doc.is_loading_full || range.end <= doc.buffer.len_bytes(),
            )
        };
        if can_jump_now {
            self.pending_jump_by_doc_id.remove(&doc_id);
            ed.update(cx, |e, cx| e.jump_to_match_range(range, cx));
        } else {
            self.pending_jump_by_doc_id.insert(doc_id, range);
        }
    }

    /// 阶段 1 打开完成后统一创建标签、应用待定跳转并同步查找与大纲状态。
    fn finish_staged_open_tab(
        &mut self,
        doc: Document,
        path: &Path,
        is_remote: bool,
        focus_after: bool,
        pending_range: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        self.config.record_recent_file(path);
        self.schedule_config_save(cx);
        self.sync_native_menus(cx);
        if focus_after {
            self.pending_focus_editor = true;
        }
        // 打开单个文件只打开文件本身，不再自动把所在文件夹作为工作区打开。
        self.push_tab(doc, is_remote, cx);
        if let Some(range) = pending_range {
            self.apply_or_queue_jump_on_tab(self.active_tab, range, cx);
        }
        self.sync_find_and_outline_after_tab_change(cx);
    }

    fn open_path_with_jump(
        &mut self,
        path: PathBuf,
        focus_after: bool,
        jump_range: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let path = if path.is_relative() {
            std::env::current_dir()
                .map(|cwd| cwd.join(&path))
                .unwrap_or(path)
        } else {
            path
        };
        if let Some(existing) = self
            .tabs
            .iter()
            .position(|e| e.read(cx).doc.path.as_ref() == Some(&path))
        {
            self.switch_to_existing_tab_with_jump(existing, focus_after, jump_range, cx);
            return;
        }
        if let Some(range) = jump_range {
            self.pending_jump_by_path.insert(path.clone(), range);
        } else {
            self.pending_jump_by_path.remove(&path);
        }
        if !self.opening_paths.insert(path.clone()) {
            return;
        }
        let id = self.alloc_doc_id();
        cx.spawn(async move |this, cx| {
            let path_bg = path.clone();
            // 阶段 1 走高优交互 I/O 池：小文件直接完整打开；>=4MB 大文件仅读前 256KB 秒开首屏预览。
            let result = run_interactive_io(move || {
                let res = Document::open_file_staged(id, &path_bg);
                let is_remote = if res.is_ok() {
                    is_remote_filesystem(&path_bg)
                } else {
                    false
                };
                (res, is_remote)
            })
            .await;

            let (res, is_remote) = result;
            let _ = this.update(cx, |this, cx| {
                this.opening_paths.remove(&path);
                let pending_range = this.pending_jump_by_path.remove(&path);
                if let Some(existing) = this
                    .tabs
                    .iter()
                    .position(|e| e.read(cx).doc.path.as_ref() == Some(&path))
                {
                    this.switch_to_existing_tab_with_jump(existing, focus_after, pending_range, cx);
                    return;
                }
                match res {
                    Ok(StagedOpenResult::Complete(doc)) => {
                        this.finish_staged_open_tab(
                            doc,
                            &path,
                            is_remote,
                            focus_after,
                            pending_range,
                            cx,
                        );
                    }
                    Ok(StagedOpenResult::Preview { doc, total_bytes }) => {
                        let doc_id = doc.id;
                        this.finish_staged_open_tab(
                            doc,
                            &path,
                            is_remote,
                            focus_after,
                            pending_range,
                            cx,
                        );
                        this.spawn_staged_full_load(doc_id, path.clone(), total_bytes, cx);
                    }
                    Err(err) => {
                        this.notify_error_toast(format_open_error(&path, &err), cx);
                    }
                }
            });
        })
        .detach();
    }

    /// 两阶段大文件打开的第二阶段：
    /// 低优 I/O 池读取完整字节 → 校验取消令牌 → CPU 计算池解析全量块/大纲/统计 → 主线程 O(1) 无缝切换。
    fn spawn_staged_full_load(
        &mut self,
        doc_id: u64,
        path: PathBuf,
        total_bytes: u64,
        cx: &mut Context<Self>,
    ) {
        let cancel = CancelToken::new();
        if let Some(old) = self.staged_load_cancels.insert(doc_id, cancel.clone()) {
            old.cancel();
        }
        cx.spawn(async move |this, cx| {
            let cancel_io = cancel.clone();
            let path_io = path.clone();
            let read_res = run_background_io(move || {
                if cancel_io.is_cancelled() {
                    return Ok(None);
                }
                read_disk_bytes_with_stamp(&path_io).map(Some)
            })
            .await;

            let (stamp, raw_bytes) = match read_res {
                Ok(Some(pair)) => pair,
                Ok(None) => return,
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        this.staged_load_cancels.remove(&doc_id);
                        this.pending_jump_by_doc_id.remove(&doc_id);
                        if !cancel.is_cancelled() {
                            this.notify_error_toast(
                                format!("大文件后台全文加载失败（保持只读预览以防截断）：{err}"),
                                cx,
                            );
                        }
                    });
                    return;
                }
            };

            if cancel.is_cancelled() {
                return;
            }
            let cancel_cpu = cancel.clone();
            let snapshot = run_compute(move || {
                if cancel_cpu.is_cancelled() {
                    return None;
                }
                Some(parse_disk_snapshot_bytes(&raw_bytes))
            })
            .await;

            let Some(snapshot) = snapshot else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.staged_load_cancels.remove(&doc_id);
                if cancel.is_cancelled() {
                    return;
                }
                if let Some(target_ed) = this
                    .tabs
                    .iter()
                    .find(|t| t.read(cx).doc.id == doc_id)
                    .cloned()
                {
                    target_ed.update(cx, |ed, cx| {
                        ed.finish_staged_load(stamp, snapshot, cx);
                    });
                    if let Some(pending_range) = this.pending_jump_by_doc_id.remove(&doc_id) {
                        target_ed.update(cx, |ed, cx| {
                            ed.jump_to_match_range(pending_range, cx);
                        });
                    }
                    if this
                        .active_editor()
                        .is_some_and(|active| active.read(cx).doc.id == doc_id)
                    {
                        this.sync_find_and_outline_after_tab_change(cx);
                    }
                    this.sync_watcher_targets(cx);
                    let mb = (total_bytes as f64) / (1024.0 * 1024.0);
                    this.notify_toast(format!("已完整加载大文件（{mb:.1} MB）"), cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn set_workspace_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.set_workspace_root_async(root, true, cx);
    }

    fn set_workspace_root_async(
        &mut self,
        root: PathBuf,
        update_ui_state: bool,
        cx: &mut Context<Self>,
    ) {
        self.workspace_tree.set_root_pending(root);
        let Some(norm_root) = self.workspace_tree.root.clone() else {
            return;
        };
        self.selected_tree_dir = Some(norm_root.clone());
        self.tree_scan_generation = self.tree_scan_generation.wrapping_add(1);
        self.tree_scan_in_flight = false;
        self.tree_scan_pending = false;
        self.quick_open_root = None;
        self.quick_open_files.clear();
        self.quick_open_candidates.clear();
        self.quick_open_selected = 0;
        self.quick_open_indexing = false;
        self.quick_open_generation = self.quick_open_generation.wrapping_add(1);
        if let Some(cancel) = self.quick_open_cancel.take() {
            cancel.cancel();
        }
        self.global_search_generation = self.global_search_generation.wrapping_add(1);
        self.global_search_in_flight = false;
        self.global_search_error = None;
        self.global_search_outcome = None;
        self.global_search_collapsed_files.clear();
        if let Some(cancel) = self.global_search_cancel.take() {
            cancel.cancel();
        }

        if update_ui_state {
            self.config.record_recent_folder(&norm_root);
            self.set_sidebar_open(true);
            self.config.sidebar_tab = SidebarTab::Files;
            self.schedule_config_save(cx);
        }
        cx.notify();

        let scan_gen = self.tree_scan_generation;
        cx.spawn(async move |this, cx| {
            let probe_root = norm_root.clone();
            let is_remote = run_blocking_io(move || is_remote_filesystem(&probe_root)).await;
            let _ = this.update(cx, |this, cx| {
                if this.tree_scan_generation != scan_gen {
                    return;
                }
                this.apply_workspace_root_probed(norm_root, is_remote, false, cx);
            });
        })
        .detach();
    }

    fn apply_workspace_root_probed(
        &mut self,
        root: PathBuf,
        is_remote: bool,
        update_ui_state: bool,
        cx: &mut Context<Self>,
    ) {
        if self.workspace_tree.root.as_ref() != Some(&root) {
            self.workspace_tree.set_root_pending(root.clone());
            self.selected_tree_dir = Some(root.clone());
            self.tree_scan_generation = self.tree_scan_generation.wrapping_add(1);
        }
        self.workspace_is_remote = is_remote;
        self.watcher_generation = self.watcher_generation.wrapping_add(1);
        self.watcher_mode = WatchMode::PollingOnly;

        if update_ui_state {
            self.config.record_recent_folder(&root);
            self.set_sidebar_open(true);
            self.config.sidebar_tab = SidebarTab::Files;
            self.schedule_config_save(cx);
        }

        let mut watch_dirs = if self.sidebar_open && self.config.sidebar_tab == SidebarTab::Files {
            self.workspace_tree.visible_watch_dirs()
        } else {
            Vec::new()
        };
        if !is_remote
            && let Some(active_parent) = self.active_editor().and_then(|ed| {
                ed.read(cx)
                    .doc
                    .path
                    .as_ref()
                    .and_then(|p| p.parent().map(Path::to_path_buf))
            })
            && !watch_dirs.contains(&active_parent)
        {
            watch_dirs.push(active_parent);
        }

        let _ = self.watcher_tx.try_send(WatcherCmd::SetRoot {
            generation: self.watcher_generation,
            root: Some(root),
            is_remote,
            watch_dirs,
        });
        self.request_workspace_refresh_async(cx);
        if self.config.sidebar_tab == SidebarTab::Search
            && !self.global_search_input.read(cx).text().is_empty()
        {
            self.trigger_global_search(true, cx);
        }
        cx.notify();
    }

    /// 后台异步扫描自定义主题目录并刷新内存缓存，绝不阻塞 UI 渲染或启动首帧。
    pub fn refresh_themes_async(&mut self, cx: &mut Context<Self>) {
        let custom_dir = AppConfig::custom_themes_dir();
        cx.spawn(async move |this, cx| {
            let themes = run_background_io(move || all_themes(Some(&custom_dir))).await;
            let _ = this.update(cx, |this, cx| {
                this.available_themes = themes;
                // 若用户配置指向自定义主题，后台加载完成后立即生效
                if !this.theme.id.eq_ignore_ascii_case(&this.config.theme_id)
                    && let Some(matched) = this
                        .available_themes
                        .iter()
                        .find(|t| t.id.eq_ignore_ascii_case(&this.config.theme_id))
                        .cloned()
                {
                    this.theme = matched;
                    this.sync_config_to_tabs(cx);
                    this.sync_native_menus(cx);
                    return;
                }
                this.sync_native_menus(cx);
                #[cfg(not(target_os = "macos"))]
                let is_theme_popover = matches!(
                    this.active_popover,
                    Some(ActivePopover::Themes | ActivePopover::TopMenu(TopMenuKind::Theme))
                );
                #[cfg(target_os = "macos")]
                let is_theme_popover = matches!(this.active_popover, Some(ActivePopover::Themes));
                if is_theme_popover {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn apply_theme_by_id(&mut self, id: &str, cx: &mut Context<Self>) {
        let theme = self
            .available_themes
            .iter()
            .find(|t| t.id.eq_ignore_ascii_case(id))
            .cloned()
            .or_else(|| self.available_themes.first().cloned())
            .unwrap_or_else(|| builtin_themes().into_iter().next().unwrap());
        self.theme = theme.clone();
        self.config.theme_id = theme.id.clone();
        self.sync_config_to_tabs(cx);
        self.sync_native_menus(cx);
    }

    pub fn set_font_override(
        &mut self,
        target: FontPickTarget,
        family: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let family = family.filter(|name| !name.trim().is_empty());
        match target {
            FontPickTarget::Body => self.config.body_font = family,
            FontPickTarget::Code => self.config.code_font = family,
        }
        self.close_font_picker(cx);
        self.sync_config_to_tabs(cx);
    }

    pub fn close_font_picker(&mut self, cx: &mut Context<Self>) {
        self.font_picker = None;
        self.font_filter_input
            .update(cx, |inp, cx| inp.set_text("", cx));
    }

    /// 用户自选的字族；`None` 表示跟随主题。
    pub fn font_override(&self, target: FontPickTarget) -> Option<&str> {
        match target {
            FontPickTarget::Body => self.config.body_font.as_deref(),
            FontPickTarget::Code => self.config.code_font.as_deref(),
        }
        .filter(|name| !name.is_empty())
    }

    pub fn theme_font_family(&self, target: FontPickTarget) -> &str {
        match target {
            FontPickTarget::Body => &self.theme.sans_font,
            FontPickTarget::Code => &self.theme.mono_font,
        }
    }

    /// 偏好设置里展示的当前字族（已选字体或主题默认值）。
    pub fn current_font_family(&self, target: FontPickTarget) -> String {
        self.font_override(target)
            .unwrap_or_else(|| self.theme_font_family(target))
            .to_string()
    }

    /// 导出时把用户自选字族写进主题，保证导出件与编辑器观感一致。
    pub fn export_theme(&self) -> Theme {
        let mut theme = self.theme.clone();
        if let Some(family) = self.font_override(FontPickTarget::Body) {
            theme.sans_font = family.to_string();
        }
        if let Some(family) = self.font_override(FontPickTarget::Code) {
            theme.mono_font = family.to_string();
        }
        theme
    }

    pub fn sync_config_to_tabs(&mut self, cx: &mut Context<Self>) {
        self.schedule_config_save(cx);
        let theme = self.theme.clone();
        let cfg = self.config.clone();
        for tab in &self.tabs {
            tab.update(cx, |ed, cx| {
                ed.apply_theme(theme.clone(), cfg.clone(), cx);
                cx.notify();
            });
        }
        self.find_input.update(cx, |i, _| i.apply_theme(&theme));
        self.replace_input.update(cx, |i, _| i.apply_theme(&theme));
        self.quick_open_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.sidebar_inline_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.font_filter_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.global_search_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.outline_filter_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.code_lang_input.update(cx, |i, cx| {
            i.apply_theme(&theme);
            cx.notify();
        });
        self.image_folder_input.update(cx, |i, cx| {
            i.apply_theme(&theme);
            cx.notify();
        });
        cx.notify();
    }

    /// 统一设置/替换当前顶层浮层，自动同步标题 `Hx` 激活态并清理失效的挂起焦点目标。
    pub(crate) fn set_active_popover(
        &mut self,
        next: Option<ActivePopover>,
        cx: &mut Context<Self>,
    ) {
        if next.is_some() {
            self.clear_all_drag_sessions(cx);
        }
        let prev_heading = match &self.active_popover {
            Some(ActivePopover::HeadingLevelPicker(req)) => Some((req.doc_id, req.line_idx)),
            _ => None,
        };
        let next_heading = match &next {
            Some(ActivePopover::HeadingLevelPicker(req)) => Some((req.doc_id, req.line_idx)),
            _ => None,
        };

        self.active_popover = next;

        if !matches!(self.active_popover, Some(ActivePopover::CodeLangPicker(_)))
            && self.pending_focus_input == Some(PendingFocusTarget::CodeLangPicker)
        {
            self.pending_focus_input = None;
        }
        if !matches!(
            self.active_popover,
            Some(ActivePopover::HeadingLevelPicker(_))
        ) && self.pending_focus_input == Some(PendingFocusTarget::HeadingLevelPicker)
        {
            self.pending_focus_input = None;
        }

        if prev_heading != next_heading {
            if let Some((old_doc_id, _)) = prev_heading {
                for tab in &self.tabs {
                    if tab.read(cx).doc.id == old_doc_id
                        && tab.read(cx).heading_picker_line().is_some()
                    {
                        tab.update(cx, |ed, cx| {
                            ed.set_heading_picker_line(None);
                            cx.notify();
                        });
                    }
                }
            }
            if let Some((new_doc_id, line_idx)) = next_heading {
                for tab in &self.tabs {
                    if tab.read(cx).doc.id == new_doc_id
                        && tab.read(cx).heading_picker_line() != Some(line_idx)
                    {
                        tab.update(cx, |ed, cx| {
                            ed.set_heading_picker_line(Some(line_idx));
                            cx.notify();
                        });
                    }
                }
            }
        }
    }

    /// 关闭当前活动顶层浮层，并同步清理挂起焦点与标题 `Hx` 高亮态。
    pub(crate) fn dismiss_active_popover(&mut self, cx: &mut Context<Self>) {
        self.set_active_popover(None, cx);
    }

    /// 仅当当前活动浮层为文档绑定型选择器（代码语言 / 标题级别）且匹配可选 `doc_id` 时关闭之，
    /// 并同步清理关联文档已失效的拖动会话状态。
    fn dismiss_doc_bound_picker_if_matches(&mut self, doc_id: Option<u64>, cx: &mut Context<Self>) {
        if self
            .outline_drag
            .as_ref()
            .is_some_and(|d| doc_id.is_none_or(|id| d.doc_id == id))
        {
            self.outline_drag = None;
            cx.notify();
        }
        for tab in &self.tabs {
            let matches = doc_id.is_none_or(|id| tab.read(cx).doc.id == id);
            if matches {
                tab.update(cx, |e, cx| {
                    if e.clear_stale_block_drag() {
                        cx.notify();
                    }
                });
            }
        }
        let should_dismiss = match &self.active_popover {
            Some(ActivePopover::CodeLangPicker(req)) => doc_id.is_none_or(|id| req.doc_id == id),
            Some(ActivePopover::HeadingLevelPicker(req)) => {
                doc_id.is_none_or(|id| req.doc_id == id)
            }
            _ => false,
        };
        if should_dismiss {
            self.dismiss_active_popover(cx);
        }
    }

    /// 打开偏好设置弹窗并回填当前图片保存目录至输入框。
    pub fn open_preferences(&mut self, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        self.show_preferences = true;
        let folder = self.config.image_save_folder.clone();
        self.image_folder_input
            .update(cx, |inp, cx| inp.set_text(folder, cx));
        cx.notify();
    }

    /// 应用代码块语言下拉选择器的选定语言，关闭弹窗并将焦点交还活动编辑器。
    ///
    /// 仅当活动文档的 `doc_id`、`edit_revision` 与弹窗打开时一致且非大文件只读态时才执行修改，
    /// 避免切标签、后台编辑或磁盘重载后误改错误文档/陈旧块索引。
    pub fn apply_code_lang_picker_choice(
        &mut self,
        req: &CodeLangPickerRequest,
        lang_id: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        if let Some(ed) = self.active_editor() {
            let can_apply = {
                let doc = &ed.read(cx).doc;
                should_apply_code_lang_picker_choice(
                    req.doc_id,
                    req.edit_revision,
                    doc.id,
                    doc.edit_revision,
                    doc.is_loading_full,
                )
            };
            if can_apply {
                let block_index = req.block_index;
                let lang = lang_id.to_string();
                ed.update(cx, |editor, cx| {
                    editor.set_code_block_language(block_index, &lang, cx);
                });
            }
        }
        if let Some(w) = window {
            self.pending_focus_editor = false;
            self.focus_active_editor(w, cx);
        } else {
            self.pending_focus_editor = true;
        }
        cx.notify();
    }

    /// 应用标题级别选择器的选定级别，关闭浮层并将焦点交还活动编辑器。
    pub fn apply_heading_level_picker_choice(
        &mut self,
        req: &HeadingLevelPickerRequest,
        level: u8,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        if let Some(ed) = self.active_editor() {
            let can_apply = {
                let doc = &ed.read(cx).doc;
                should_apply_heading_level_picker_choice(
                    req.doc_id,
                    req.edit_revision,
                    doc.id,
                    doc.edit_revision,
                    doc.is_loading_full,
                )
            };
            if can_apply {
                let line_idx = req.line_idx;
                ed.update(cx, |editor, cx| {
                    editor.set_heading_at_line(line_idx, level, cx);
                });
            }
        }
        if let Some(w) = window {
            self.pending_focus_editor = false;
            self.focus_active_editor(w, cx);
        } else {
            self.pending_focus_editor = true;
        }
        cx.notify();
    }

    pub fn toggle_popover(&mut self, target: ActivePopover, cx: &mut Context<Self>) {
        if self.active_popover.as_ref() == Some(&target) {
            self.dismiss_active_popover(cx);
        } else {
            #[cfg(not(target_os = "macos"))]
            let needs_theme_refresh = matches!(
                target,
                ActivePopover::Themes | ActivePopover::TopMenu(TopMenuKind::Theme)
            );
            #[cfg(target_os = "macos")]
            let needs_theme_refresh = matches!(target, ActivePopover::Themes);
            self.set_active_popover(Some(target), cx);
            if needs_theme_refresh {
                self.refresh_themes_async(cx);
            }
        }
        cx.notify();
    }

    pub fn open_tree_context_menu(
        &mut self,
        target: PathBuf,
        is_dir: bool,
        is_root: bool,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.set_active_popover(
            Some(ActivePopover::TreeContext {
                target,
                is_dir,
                is_root,
                position,
            }),
            cx,
        );
        cx.notify();
    }

    pub fn open_tab_context_menu(
        &mut self,
        tab_index: usize,
        path: PathBuf,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.set_active_popover(
            Some(ActivePopover::TabContext {
                tab_index,
                path,
                position,
            }),
            cx,
        );
        cx.notify();
    }

    pub fn copy_path_to_clipboard(&mut self, path: &Path, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.display().to_string()));
        self.notify_toast("已复制完整路径", cx);
    }

    pub fn reveal_in_file_manager(&mut self, path: &Path, cx: &mut Context<Self>) {
        let path_owned = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let res = run_blocking_io(move || reveal_path_in_file_manager(&path_owned)).await;
            if let Err(err) = res {
                let _ = this.update(cx, |this, cx| {
                    this.notify_error_toast(format!("打开所在文件夹失败: {err}"), cx);
                });
            }
        })
        .detach();
    }

    pub fn dispatch_editor_action<A: Action>(
        &mut self,
        action: A,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        if let Some(ed) = self.active_editor() {
            let fh = ed.read(cx).focus_handle.clone();
            window.focus(&fh);
            fh.dispatch_action(&action, window, &mut *cx);
        }
        cx.notify();
    }

    pub fn open_builtin_readme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self
            .tabs
            .iter()
            .position(|t| t.read(cx).doc.virtual_title.as_deref() == Some("README.md"))
        {
            self.switch_tab(ix, window, cx);
            return;
        }
        let doc = Document::new(self.alloc_doc_id(), BUILTIN_README_MD, None)
            .with_virtual_title("README.md");
        self.push_tab(doc, false, cx);
        self.sync_find_and_outline_after_tab_change(cx);
        self.focus_active_editor(window, cx);
    }

    fn ensure_files_sidebar_visible(&mut self, cx: &mut Context<Self>) {
        if !self.sidebar_open {
            self.set_sidebar_open(true);
        }
        self.config.sidebar_tab = SidebarTab::Files;
        self.schedule_config_save(cx);
        cx.notify();
    }

    pub fn workspace_create_target_dir(&self, cx: &App) -> Option<PathBuf> {
        let root = self.workspace_tree.root.as_ref()?;
        if let Some(sel_dir) = self.selected_tree_dir.as_ref()
            && sel_dir.starts_with(root)
            && self.workspace_tree.is_known_dir(sel_dir)
        {
            return Some(sel_dir.clone());
        }
        if let Some(parent) = self.active_editor().and_then(|e| {
            e.read(cx)
                .doc
                .path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf))
        }) && parent.starts_with(root)
        {
            return Some(parent);
        }
        Some(root.clone())
    }

    pub fn build_tooltip(
        &self,
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let text = text.into();
        let bg = self.theme.colors.popup_bg.gpui();
        let border = self.theme.colors.border.gpui();
        let fg = self.theme.colors.text_primary.gpui();
        move |_, cx| {
            cx.new(|_| AppTooltip {
                text: text.clone(),
                bg,
                border,
                fg,
            })
            .into()
        }
    }

    pub fn has_active_overlay(&self) -> bool {
        self.active_popover.is_some()
            || self.show_quick_open
            || self.show_preferences
            || self.pending_delete.is_some()
            || self.pending_close.is_some()
            || self.pending_reload.is_some()
            || self.show_about
    }

    pub fn move_workspace_entry(
        &mut self,
        from: PathBuf,
        is_dir: bool,
        target_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        cx.spawn(async move |this, cx| {
            let from_bg = from.clone();
            let target_bg = target_dir.clone();
            let res = run_blocking_io(move || move_entry(&from_bg, &target_bg)).await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(dest) => {
                        this.sync_paths_after_rename(&from, &dest, is_dir, cx);
                        if this.selected_tree_dir.as_ref() == Some(&from) && is_dir {
                            this.selected_tree_dir = Some(dest.clone());
                        }
                        this.workspace_tree.expanded_dirs.insert(target_dir.clone());
                        this.request_workspace_refresh_async(cx);
                        this.sync_watcher_targets(cx);
                        let item_name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("文件");
                        let dir_name = target_dir
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("文件夹");
                        this.notify_toast(format!("已将 {item_name} 移动至 {dir_name}"), cx);
                    }
                    Err(err) => {
                        this.notify_error_toast(format!("移动失败: {err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn next_available_name_in_tree(
        &self,
        parent_dir: &Path,
        stem: &str,
        ext: Option<&str>,
    ) -> String {
        let existing: HashSet<&str> = self
            .workspace_tree
            .visible_nodes
            .iter()
            .filter(|n| n.path.parent() == Some(parent_dir))
            .map(|n| n.name.as_str())
            .collect();
        for i in 1..1000 {
            let candidate = match (i, ext) {
                (1, Some(e)) => format!("{stem}.{e}"),
                (_, Some(e)) => format!("{stem}-{i}.{e}"),
                (1, None) => stem.to_string(),
                (_, None) => format!("{stem}-{i}"),
            };
            if !existing.contains(candidate.as_str()) {
                return candidate;
            }
        }
        match ext {
            Some(e) => format!("{stem}-new.{e}"),
            None => format!("{stem}-new"),
        }
    }

    pub fn start_create_doc_in_dir(
        &mut self,
        parent_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        self.ensure_files_sidebar_visible(cx);
        let expanded_new = self.workspace_tree.expanded_dirs.insert(parent_dir.clone());
        if expanded_new {
            self.request_workspace_refresh_async(cx);
            self.sync_watcher_targets(cx);
        }

        let default_name = if self.workspace_tree.is_known_dir(&parent_dir) {
            self.next_available_name_in_tree(&parent_dir, "Note", Some("md"))
        } else {
            next_available_markdown_name(&parent_dir, "Note")
        };
        let stem_len = default_name
            .strip_suffix(".md")
            .map(|s| s.len())
            .unwrap_or(default_name.len());
        self.sidebar_inline_bounds.set(None);
        self.sidebar_inline_input.update(cx, |inp, cx| {
            inp.set_text_selected(default_name, Some(stem_len), cx);
        });
        self.sidebar_inline_edit = Some(SidebarInlineEdit::CreateFile { parent_dir });
        window.focus(&self.sidebar_inline_input.read(cx).focus_handle);
        cx.notify();
    }

    pub fn start_create_folder_in_dir(
        &mut self,
        parent_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        self.ensure_files_sidebar_visible(cx);
        let expanded_new = self.workspace_tree.expanded_dirs.insert(parent_dir.clone());
        if expanded_new {
            self.request_workspace_refresh_async(cx);
            self.sync_watcher_targets(cx);
        }

        let default_name = if self.workspace_tree.is_known_dir(&parent_dir) {
            self.next_available_name_in_tree(&parent_dir, "新建文件夹", None)
        } else {
            next_available_folder_name(&parent_dir, "新建文件夹")
        };
        self.sidebar_inline_bounds.set(None);
        self.sidebar_inline_input.update(cx, |inp, cx| {
            inp.set_text_selected(default_name, None, cx);
        });
        self.sidebar_inline_edit = Some(SidebarInlineEdit::CreateFolder { parent_dir });
        window.focus(&self.sidebar_inline_input.read(cx).focus_handle);
        cx.notify();
    }

    pub fn start_rename_entry(
        &mut self,
        target: PathBuf,
        is_dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        if self.workspace_tree.root.as_ref() == Some(&target) {
            self.notify_toast("不支持重命名当前工作区根目录", cx);
            return;
        }
        self.ensure_files_sidebar_visible(cx);
        let cur_name = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let select_end = if !is_dir {
            target.file_stem().and_then(|s| s.to_str()).map(|s| s.len())
        } else {
            None
        };
        self.sidebar_inline_bounds.set(None);
        self.sidebar_inline_input.update(cx, |inp, cx| {
            inp.set_text_selected(cur_name, select_end, cx);
        });
        self.sidebar_inline_edit = Some(SidebarInlineEdit::Rename { target, is_dir });
        window.focus(&self.sidebar_inline_input.read(cx).focus_handle);
        cx.notify();
    }

    pub fn cancel_sidebar_inline_edit(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_inline_bounds.set(None);
        if self.sidebar_inline_edit.take().is_some() {
            if let Some(w) = window {
                self.focus_active_editor(w, cx);
            }
            cx.notify();
        }
    }

    pub fn commit_sidebar_inline_edit_with_window(
        &mut self,
        _window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.sidebar_inline_edit.clone() else {
            return;
        };
        let raw_name = self.sidebar_inline_input.read(cx).text().to_string();
        if raw_name.trim().is_empty() {
            self.notify_error_toast("名称不能为空", cx);
            return;
        }

        cx.spawn(async move |this, cx| match edit {
            SidebarInlineEdit::CreateFile { parent_dir } => {
                let pd = parent_dir.clone();
                let name = raw_name.clone();
                let res = run_blocking_io(move || create_markdown_file(&pd, &name)).await;
                let _ = this.update(cx, |this, cx| {
                    match res {
                        Ok(path) => {
                            this.sidebar_inline_edit = None;
                            this.sidebar_inline_bounds.set(None);
                            this.workspace_tree.expanded_dirs.insert(parent_dir);
                            this.request_workspace_refresh_async(cx);
                            this.sync_watcher_targets(cx);
                            this.open_path_impl(path.clone(), true, cx);
                            this.pending_focus_editor = true;
                            let file_label =
                                path.file_name().and_then(|n| n.to_str()).unwrap_or("文档");
                            this.notify_toast(format!("已新建文档 {file_label}"), cx);
                        }
                        Err(err) => {
                            this.notify_error_toast(format!("新建文档失败: {err}"), cx);
                        }
                    }
                    cx.notify();
                });
            }
            SidebarInlineEdit::CreateFolder { parent_dir } => {
                let pd = parent_dir.clone();
                let name = raw_name.clone();
                let res = run_blocking_io(move || create_folder(&pd, &name)).await;
                let _ = this.update(cx, |this, cx| {
                    match res {
                        Ok(dir_path) => {
                            this.sidebar_inline_edit = None;
                            this.sidebar_inline_bounds.set(None);
                            this.workspace_tree.expanded_dirs.insert(parent_dir);
                            this.workspace_tree.expanded_dirs.insert(dir_path.clone());
                            this.request_workspace_refresh_async(cx);
                            this.sync_watcher_targets(cx);
                            this.pending_focus_editor = true;
                            let dir_label = dir_path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("文件夹");
                            this.notify_toast(format!("已新建文件夹 {dir_label}"), cx);
                        }
                        Err(err) => {
                            this.notify_error_toast(format!("新建文件夹失败: {err}"), cx);
                        }
                    }
                    cx.notify();
                });
            }
            SidebarInlineEdit::Rename { target, is_dir } => {
                let tgt = target.clone();
                let name = raw_name.clone();
                let res = run_blocking_io(move || rename_entry(&tgt, &name)).await;
                let _ = this.update(cx, |this, cx| {
                    match res {
                        Ok(dest) => {
                            this.sidebar_inline_edit = None;
                            this.sidebar_inline_bounds.set(None);
                            this.sync_paths_after_rename(&target, &dest, is_dir, cx);
                            this.request_workspace_refresh_async(cx);
                            this.sync_watcher_targets(cx);
                            this.pending_focus_editor = true;
                            let new_label =
                                dest.file_name().and_then(|n| n.to_str()).unwrap_or("文件");
                            this.notify_toast(format!("已重命名为 {new_label}"), cx);
                        }
                        Err(err) => {
                            this.notify_error_toast(format!("重命名失败: {err}"), cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn sync_paths_after_rename(
        &mut self,
        from: &Path,
        to: &Path,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) {
        if is_dir {
            let old_dirs: Vec<PathBuf> =
                self.workspace_tree.expanded_dirs.iter().cloned().collect();
            let mut next_dirs = HashSet::new();
            for dir in old_dirs {
                if let Ok(rel) = dir.strip_prefix(from) {
                    next_dirs.insert(to.join(rel));
                } else {
                    next_dirs.insert(dir);
                }
            }
            self.workspace_tree.expanded_dirs = next_dirs;
        }

        for tab in &self.tabs {
            tab.update(cx, |ed, cx| {
                let updated = ed.doc.path.as_ref().and_then(|cur| {
                    if !is_dir && cur == from {
                        Some(to.to_path_buf())
                    } else if is_dir {
                        cur.strip_prefix(from).ok().map(|rel| to.join(rel))
                    } else {
                        None
                    }
                });
                if let Some(new_path) = updated {
                    ed.doc.path = Some(new_path);
                    cx.notify();
                }
            });
        }

        for recent in &mut self.config.recent_files {
            if !is_dir && recent == from {
                *recent = to.to_path_buf();
            } else if is_dir && let Ok(rel) = recent.strip_prefix(from) {
                *recent = to.join(rel);
            }
        }
        self.schedule_config_save(cx);
        self.sync_native_menus(cx);
    }

    pub fn request_delete_entry(&mut self, target: PathBuf, is_dir: bool, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        if self.workspace_tree.root.as_ref() == Some(&target) {
            self.notify_toast("不支持删除工作区根目录", cx);
            return;
        }
        let name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("文档")
            .to_string();
        let has_dirty_tab = self.tabs.iter().any(|tab| {
            let doc = &tab.read(cx).doc;
            doc.dirty
                && doc.path.as_ref().is_some_and(|p| {
                    if is_dir {
                        p.starts_with(&target)
                    } else {
                        p == &target
                    }
                })
        });
        self.pending_delete = Some(DeleteConfirm {
            path: target,
            name,
            is_dir,
            has_dirty_tab,
            mode: DeleteConfirmMode::Trash,
        });
        cx.notify();
    }

    /// 确认删除目录项：首段优先移至回收站；若目标磁盘不支持回收站则降级为永久删除二次确认。
    pub fn confirm_delete_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.pending_delete.take() else {
            return;
        };
        let _ = window;
        let del_path = confirm.path.clone();
        let mode = confirm.mode.clone();
        cx.spawn(async move |this, cx| {
            let res: Result<(), DeleteError> = match mode {
                DeleteConfirmMode::Trash => run_blocking_io(move || trash_entry(&del_path)).await,
                DeleteConfirmMode::PermanentFallback { .. } => {
                    run_blocking_io(move || permanently_delete_entry(&del_path))
                        .await
                        .map_err(DeleteError::Io)
                }
            };
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        let toast_msg = delete_success_toast_for_platform(
                            &confirm.name,
                            &confirm.mode,
                            cfg!(target_os = "macos"),
                        );
                        this.finish_delete_entry_cleanup(&confirm, toast_msg, cx);
                    }
                    Err(DeleteError::TrashUnsupported(reason)) => {
                        // 目标位置不支持回收站时保留上下文，切换为红色永久删除二次确认弹窗。
                        this.pending_delete = Some(DeleteConfirm {
                            mode: DeleteConfirmMode::PermanentFallback { reason },
                            ..confirm
                        });
                    }
                    Err(DeleteError::Io(err)) => {
                        this.notify_error_toast(format!("删除失败: {err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_delete_entry_cleanup(
        &mut self,
        confirm: &DeleteConfirm,
        toast_msg: String,
        cx: &mut Context<Self>,
    ) {
        self.clear_all_drag_sessions(cx);
        if this_inline_edit_affected(self.sidebar_inline_edit.as_ref(), &confirm.path) {
            self.sidebar_inline_edit = None;
        }
        if confirm.is_dir {
            self.workspace_tree
                .expanded_dirs
                .retain(|d| !d.starts_with(&confirm.path));
        }

        let mut ix = self.tabs.len();
        while ix > 0 {
            ix -= 1;
            let (matches, doc_id) = {
                let doc = &self.tabs[ix].read(cx).doc;
                let m = doc.path.as_ref().is_some_and(|p| {
                    if confirm.is_dir {
                        p.starts_with(&confirm.path)
                    } else {
                        p == &confirm.path
                    }
                });
                (m, doc.id)
            };
            if matches {
                // 移除标签页前先关闭绑定该文档的浮层并同步清理标题 `Hx` 高亮态与正文块拖动状态。
                self.dismiss_doc_bound_picker_if_matches(Some(doc_id), cx);
                self.tabs[ix].update(cx, |e, _| e.clear_block_drag_state());
                self.tabs.remove(ix);
                if ix < self.tab_subs.len() {
                    let _ = self.tab_subs.remove(ix);
                }
                self.doc_remote_flags.remove(&doc_id);
                self.saving_doc_ids.remove(&doc_id);
                self.reloading_doc_ids.remove(&doc_id);
                self.pending_jump_by_doc_id.remove(&doc_id);
                if self
                    .pending_reload
                    .as_ref()
                    .is_some_and(|r| r.doc_id == doc_id)
                {
                    self.pending_reload = None;
                }
                if let Some(cancel) = self.staged_load_cancels.remove(&doc_id) {
                    cancel.cancel();
                }
                if ix < self.active_tab {
                    self.active_tab = self.active_tab.saturating_sub(1);
                }
            }
        }
        if self.tabs.is_empty() {
            self.enter_empty_state(cx);
        } else {
            if self.active_tab >= self.tabs.len() {
                self.active_tab = self.tabs.len() - 1;
            }
            if self.show_find_bar {
                self.refresh_find_matches_only(cx);
            }
        }

        self.config.recent_files.retain(|p| {
            if confirm.is_dir {
                !p.starts_with(&confirm.path)
            } else {
                p != &confirm.path
            }
        });
        self.pending_jump_by_path.retain(|p, _| {
            if confirm.is_dir {
                !p.starts_with(&confirm.path)
            } else {
                p != &confirm.path
            }
        });
        self.schedule_config_save(cx);
        self.sync_native_menus(cx);
        self.request_workspace_refresh_async(cx);
        self.sync_watcher_targets(cx);
        self.pending_focus_editor = true;
        self.notify_toast(toast_msg, cx);
    }

    // --- File Dialogs ---

    pub fn prompt_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start_dir = self
            .active_editor()
            .and_then(|e| {
                e.read(cx)
                    .doc
                    .path
                    .as_ref()
                    .and_then(|p| p.parent().map(Path::to_path_buf))
            })
            .or_else(|| self.workspace_tree.root.clone());
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .set_title("Open Markdown File")
                    .add_filter("Markdown", &["md", "markdown", "mdown", "mkd", "txt"])
                    .add_filter("All Files", &["*"]);
                if let Some(dir) = start_dir {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(files) = dialog.pick_files().await {
                    let paths: Vec<PathBuf> =
                        files.into_iter().map(|f| f.path().to_path_buf()).collect();
                    let _ = cx.update(|window, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |this, cx| {
                                for p in paths {
                                    this.open_path(p, window, cx);
                                }
                            });
                        }
                    });
                }
            })
            .detach();
    }

    pub fn prompt_open_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start_dir = self.workspace_tree.root.clone();
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let mut dialog = rfd::AsyncFileDialog::new().set_title("Open Workspace Folder");
                if let Some(dir) = start_dir {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(folder) = dialog.pick_folder().await {
                    let dir = folder.path().to_path_buf();
                    let _ = cx.update(|_, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |this, cx| {
                                this.set_workspace_root(dir, cx);
                            });
                        }
                    });
                }
            })
            .detach();
    }

    /// 手动写盘前提交活跃 IME 预编辑，避免漏写或保留过期组合区间。
    fn commit_editor_preedit(ed: &Entity<MarkdownEditor>, cx: &mut Context<Self>) {
        ed.update(cx, |ed, cx| {
            let _ = ed.commit_composition_before_save(cx);
        });
    }

    pub fn save_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        self.save_editor_tab(ed, window, cx);
    }

    /// 按文档 ID 触发手动保存（供外部冲突警示横幅「以本地覆盖保存」按钮复用）。
    pub fn save_tab_by_doc_id(&mut self, doc_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self
            .tabs
            .iter()
            .find(|t| t.read(cx).doc.id == doc_id)
            .cloned()
        else {
            return;
        };
        self.save_editor_tab(ed, window, cx);
    }

    fn save_editor_tab(
        &mut self,
        ed: Entity<MarkdownEditor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (doc_id, title, is_loading_full) = {
            let doc = &ed.read(cx).doc;
            (doc.id, doc.title(), doc.is_loading_full)
        };
        if is_loading_full {
            self.notify_toast("大文件全文仍在后台加载中，加载完成后即可保存", cx);
            return;
        }
        if self.reloading_doc_ids.contains(&doc_id) {
            self.notify_toast(format!("「{title}」正在从磁盘重新加载，请稍后再保存"), cx);
            return;
        }
        Self::commit_editor_preedit(&ed, cx);
        let (was_missing, payload) = {
            let r = ed.read(cx);
            (r.doc.disk_missing, r.doc.prepare_async_save())
        };
        let Some(payload) = payload else {
            if let Some(ix) = self.tabs.iter().position(|t| t.read(cx).doc.id == doc_id) {
                self.save_tab_as_then(ix, SaveAfter::Nothing, window, cx);
            }
            return;
        };
        if !self.saving_doc_ids.insert(doc_id) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let res = run_blocking_io(move || {
                let stamp = save_rope_to_disk(&payload.path, &payload.rope, payload.file_format);
                (
                    payload.revision,
                    payload.saved_len,
                    payload.saved_hash,
                    stamp,
                )
            })
            .await;

            let (rev, saved_len, saved_hash, stamp_res) = res;
            let _ = this.update(cx, |this, cx| {
                this.saving_doc_ids.remove(&doc_id);
                match stamp_res {
                    Ok(stamp) => {
                        if let Some(target_ed) = this
                            .tabs
                            .iter()
                            .find(|t| t.read(cx).doc.id == doc_id)
                            .cloned()
                        {
                            target_ed.update(cx, |e, _| {
                                e.doc
                                    .finish_async_save(rev, saved_len, saved_hash, Some(stamp));
                            });
                        }
                        if was_missing {
                            this.request_workspace_refresh_async(cx);
                        }
                        this.notify_toast("Saved", cx);
                    }
                    Err(err) => this.notify_error_toast(format!("Save failed: {err}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn prompt_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.active_tab;
        self.save_tab_as_then(ix, SaveAfter::Nothing, window, cx);
    }

    /// 为指定标签页弹出另存为对话框，保存成功后继续执行 `after`。
    fn save_tab_as_then(
        &mut self,
        ix: usize,
        after: SaveAfter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = self.tabs.get(ix).cloned() else {
            return;
        };
        let (doc_id, title, is_loading_full) = {
            let doc = &ed.read(cx).doc;
            (doc.id, doc.title(), doc.is_loading_full)
        };
        if is_loading_full {
            self.notify_toast("大文件全文仍在后台加载中，加载完成后即可另存为", cx);
            return;
        }
        if self.reloading_doc_ids.contains(&doc_id) {
            self.notify_toast(format!("「{title}」正在从磁盘重新加载，请稍后再保存"), cx);
            return;
        }
        Self::commit_editor_preedit(&ed, cx);
        let (doc_id, dir, title, rope, rev, saved_len, file_format) = {
            let r = ed.read(cx);
            let dir = r
                .doc
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
                .or_else(|| self.workspace_tree.root.clone());
            (
                r.doc.id,
                dir,
                r.doc.title(),
                r.doc.buffer.rope_snapshot(),
                r.doc.edit_revision,
                r.doc.buffer.len_bytes(),
                r.doc.file_format,
            )
        };
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .set_title("Save Markdown As")
                    .set_file_name(&title)
                    .add_filter("Markdown", &["md", "markdown"])
                    .add_filter("All Files", &["*"]);
                if let Some(d) = dir {
                    dialog = dialog.set_directory(d);
                }
                if let Some(file) = dialog.save_file().await {
                    let dest = file.path().to_path_buf();
                    let dest_bg = dest.clone();
                    let (stamp_res, is_remote) = run_blocking_io(move || {
                        let res = save_rope_to_disk(&dest_bg, &rope, file_format);
                        let remote = if res.is_ok() {
                            is_remote_filesystem(&dest_bg)
                        } else {
                            false
                        };
                        (res, remote)
                    })
                    .await;
                    let _ = cx.update(|window, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |this, cx| match stamp_res {
                                Ok(stamp) => {
                                    ed.update(cx, |e, _| {
                                        e.doc.path = Some(dest.clone());
                                        e.doc.finish_async_save(rev, saved_len, 0, Some(stamp));
                                    });
                                    this.doc_remote_flags.insert(doc_id, is_remote);
                                    this.config.record_recent_file(&dest);
                                    this.schedule_config_save(cx);
                                    this.sync_native_menus(cx);
                                    this.request_workspace_refresh_async(cx);
                                    this.sync_watcher_targets(cx);
                                    this.notify_toast(format!("Saved {}", dest.display()), cx);
                                    this.run_save_after(ix, after, window, cx);
                                }
                                Err(err) => {
                                    this.notify_error_toast(format!("Save failed: {err}"), cx);
                                }
                            });
                        }
                    });
                }
            })
            .detach();
    }

    fn run_save_after(
        &mut self,
        ix: usize,
        after: SaveAfter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match after {
            SaveAfter::Nothing => {}
            SaveAfter::CloseTab => {
                if ix < self.tabs.len() {
                    self.close_tab_now(ix, window, cx);
                }
            }
            SaveAfter::CloseTabs(targets) => {
                self.save_dirty_then_close_tabs(targets, window, cx);
            }
            SaveAfter::CloseWindow => self.save_dirty_then_finish(false, window, cx),
            SaveAfter::Quit => self.save_dirty_then_finish(true, window, cx),
        }
    }

    // --- Export Actions ---

    pub fn export_html_action(
        &mut self,
        _: &ExportHtml,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let (title, md, dir, suggested) = {
            let r = ed.read(cx);
            let dir = r
                .doc
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
                .or_else(|| self.workspace_tree.root.clone());
            let stem = r.doc.title().trim_end_matches(".md").to_string();
            (
                r.doc.title(),
                r.doc.buffer.text(),
                dir,
                format!("{stem}.html"),
            )
        };
        let theme = self.export_theme();
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .set_title("Export HTML")
                    .set_file_name(&suggested)
                    .add_filter("HTML Document", &["html", "htm"]);
                if let Some(d) = dir {
                    dialog = dialog.set_directory(d);
                }
                if let Some(file) = dialog.save_file().await {
                    let dest = file.path().to_path_buf();
                    let dest_bg = dest.clone();
                    let res =
                        run_blocking_io(move || export_html_file(&dest_bg, &title, &md, &theme))
                            .await;
                    let _ = cx.update(|_, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |this, cx| match res {
                                Ok(()) => this
                                    .notify_toast(format!("Exported HTML: {}", dest.display()), cx),
                                Err(err) => this.notify_toast(format!("Export error: {err}"), cx),
                            });
                        }
                    });
                }
            })
            .detach();
    }

    pub fn export_pdf_action(
        &mut self,
        _: &ExportPdf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let doc_clone = ed.read(cx).doc.clone();
        let dir = doc_clone
            .path
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .or_else(|| self.workspace_tree.root.clone());
        let suggested = format!("{}.pdf", doc_clone.title().trim_end_matches(".md"));
        let theme = self.export_theme();
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .set_title("Export PDF")
                    .set_file_name(&suggested)
                    .add_filter("PDF Document", &["pdf"]);
                if let Some(d) = dir {
                    dialog = dialog.set_directory(d);
                }
                if let Some(file) = dialog.save_file().await {
                    let dest = file.path().to_path_buf();
                    let dest_bg = dest.clone();
                    let res =
                        run_blocking_io(move || export_pdf_file(&dest_bg, &doc_clone, &theme))
                            .await;
                    let _ = cx.update(|_, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |this, cx| match res {
                                Ok(info) => this.notify_toast(
                                    format!(
                                        "Exported PDF ({:?}, {} bytes)",
                                        info.backend, info.bytes_written
                                    ),
                                    cx,
                                ),
                                Err(err) => {
                                    this.notify_toast(format!("PDF export failed: {err}"), cx)
                                }
                            });
                        }
                    });
                }
            })
            .detach();
    }

    pub fn export_pandoc_format(
        &mut self,
        fmt: PandocFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !pandoc_available() {
            self.notify_toast("Pandoc is not installed in PATH", cx);
            return;
        }
        let Some(ed) = self.active_editor() else {
            return;
        };
        let (md, dir, suggested) = {
            let r = ed.read(cx);
            let dir = r
                .doc
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
                .or_else(|| self.workspace_tree.root.clone());
            let suggested = format!(
                "{}.{}",
                r.doc.title().trim_end_matches(".md"),
                fmt.extension()
            );
            (r.doc.buffer.text(), dir, suggested)
        };
        let ext = fmt.extension();
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .set_title("Export via Pandoc")
                    .set_file_name(&suggested)
                    .add_filter("Document", &[ext]);
                if let Some(d) = dir {
                    dialog = dialog.set_directory(d);
                }
                if let Some(file) = dialog.save_file().await {
                    let dest = file.path().to_path_buf();
                    let dest_bg = dest.clone();
                    let res = run_blocking_io(move || {
                        let tmp_md = std::env::temp_dir()
                            .join(format!("zeroview_pandoc_{}.md", std::process::id()));
                        let res = std::fs::write(&tmp_md, md)
                            .map_err(|e| e.to_string())
                            .and_then(|_| export_with_pandoc(&tmp_md, &dest_bg, fmt));
                        let _ = std::fs::remove_file(&tmp_md);
                        res
                    })
                    .await;
                    let _ = cx.update(|_, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |this, cx| match res {
                                Ok(()) => {
                                    this.notify_toast(format!("Exported {}", dest.display()), cx)
                                }
                                Err(err) => this.notify_toast(format!("Pandoc error: {err}"), cx),
                            });
                        }
                    });
                }
            })
            .detach();
    }

    // --- Find & Replace ---

    pub fn open_find(&mut self, with_replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        // 空状态下没有可搜索的文档，保持空状态页不弹出查找条。
        let Some(ed) = self.active_editor() else {
            return;
        };
        let selected_seed = {
            let doc = &ed.read(cx).doc;
            let range = doc.selection.range();
            if !range.is_empty() && range.len() <= 256 {
                let text = doc.buffer.slice_string(range);
                is_valid_find_seed(&text).then_some(text)
            } else {
                None
            }
        };
        self.dismiss_active_popover(cx);
        self.show_find_bar = true;
        self.show_replace_row = with_replace;
        self.pending_focus_editor = false;
        self.pending_focus_input = None;
        self.find_input.update(cx, |inp, cx| {
            if let Some(seed) = selected_seed {
                inp.set_text_selected(seed, None, cx);
            } else {
                inp.select_all_text(cx);
            }
        });
        window.focus(&self.find_input.read(cx).focus_handle);
        self.refresh_find(cx);
        cx.notify();
    }

    pub fn clear_find_highlights(&mut self, cx: &mut Context<Self>) {
        self.find_generation = self.find_generation.wrapping_add(1);
        self.find_error = None;
        self.find_matches.clear();
        self.current_match_idx = None;
        if let Some(ed) = self.active_editor() {
            ed.update(cx, |e, cx| {
                e.clear_find_matches();
                cx.notify();
            });
        }
        cx.notify();
    }

    fn apply_find_results_on_editor(
        &mut self,
        ed: &Entity<MarkdownEditor>,
        matches: Vec<FindMatch>,
        jump_to_next: bool,
        cx: &mut Context<Self>,
    ) {
        self.find_error = None;
        self.find_matches = matches.clone();
        let idx = ed.update(cx, |e, cx| {
            let idx = if jump_to_next {
                find_match_index_for_selection(&matches, e.doc.selection.range(), false)
            } else {
                e.active_find_idx().filter(|&i| i < matches.len())
            };
            e.set_find_matches(matches, idx);
            if jump_to_next && let Some(ix) = idx {
                let range = e.find_matches()[ix].range.clone();
                e.jump_to_match_range(range, cx);
            } else {
                cx.notify();
            }
            idx
        });
        self.current_match_idx = idx;
        cx.notify();
    }

    fn clear_editor_find_on_error(
        &mut self,
        ed: &Entity<MarkdownEditor>,
        err: String,
        cx: &mut Context<Self>,
    ) {
        self.find_error = Some(err);
        self.find_matches.clear();
        self.current_match_idx = None;
        ed.update(cx, |e, cx| {
            e.clear_find_matches();
            cx.notify();
        });
        cx.notify();
    }

    pub fn refresh_find(&mut self, cx: &mut Context<Self>) {
        self.refresh_find_impl(true, cx);
    }

    fn refresh_find_matches_only(&mut self, cx: &mut Context<Self>) {
        self.refresh_find_impl(false, cx);
    }

    fn refresh_find_impl(&mut self, jump_to_next: bool, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let query = self.find_input.read(cx).text().to_string();
        self.find_options.query = query;
        self.find_generation = self.find_generation.wrapping_add(1);
        let find_gen = self.find_generation;

        if self.find_options.query.is_empty() {
            self.find_error = None;
            self.find_matches.clear();
            self.current_match_idx = None;
            ed.update(cx, |e, cx| {
                e.clear_find_matches();
                cx.notify();
            });
            cx.notify();
            return;
        }

        let opts = self.find_options.clone();
        if let Err(err) = validate_find_options(&opts) {
            self.clear_editor_find_on_error(&ed, err, cx);
            return;
        }
        self.find_error = None;

        let (doc_id, doc_rev, doc_bytes) = {
            let doc = &ed.read(cx).doc;
            (doc.id, doc.edit_revision, doc.buffer.len_bytes())
        };

        if doc_bytes < STATS_ASYNC_THRESHOLD_BYTES {
            match ed.read(cx).doc.find_all(&opts) {
                Ok(matches) => self.apply_find_results_on_editor(&ed, matches, jump_to_next, cx),
                Err(err) => self.clear_editor_find_on_error(&ed, err, cx),
            }
            return;
        }

        // 大文档（>= 128KB）：进入 60ms 防抖异步搜索前先清空旧查询匹配，防止窗口期内替换/跳转误用旧区间。
        self.find_matches.clear();
        self.current_match_idx = None;
        ed.update(cx, |e, cx| {
            e.clear_find_matches();
            cx.notify();
        });
        cx.notify();

        let rope = ed.read(cx).doc.buffer.rope_snapshot();
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(60)).await;
            let still_current = this
                .read_with(cx, |this, cx| {
                    this.find_generation == find_gen
                        && this.active_editor().is_some_and(|active| {
                            let doc = &active.read(cx).doc;
                            doc.id == doc_id && doc.edit_revision == doc_rev
                        })
                })
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let result = run_compute(move || find_matches_rope(&rope, &opts)).await;
            let _ = this.update(cx, |this, cx| {
                if this.find_generation != find_gen {
                    return;
                }
                let Some(active) = this.active_editor() else {
                    return;
                };
                let matches_doc = {
                    let doc = &active.read(cx).doc;
                    doc.id == doc_id && doc.edit_revision == doc_rev
                };
                if !matches_doc {
                    return;
                }
                match result {
                    Ok(matches) => {
                        this.apply_find_results_on_editor(&active, matches, jump_to_next, cx)
                    }
                    Err(err) => this.clear_editor_find_on_error(&active, err, cx),
                }
            });
        })
        .detach();
    }

    fn jump_find_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let idx = ed.update(cx, |e, cx| {
            let idx = if forward {
                find_match_index_for_selection(e.find_matches(), e.doc.selection.range(), true)
            } else {
                prev_match_index(e.find_matches(), e.doc.selection.range().start)
            };
            e.set_active_find_idx(idx);
            if let Some(ix) = idx {
                let range = e.find_matches()[ix].range.clone();
                e.jump_to_match_range(range, cx);
            } else {
                cx.notify();
            }
            idx
        });
        self.current_match_idx = idx;
        cx.notify();
    }

    pub fn find_next(&mut self, cx: &mut Context<Self>) {
        self.jump_find_match(true, cx);
    }

    pub fn find_prev(&mut self, cx: &mut Context<Self>) {
        self.jump_find_match(false, cx);
    }

    pub fn replace_one(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        self.find_options.query = self.find_input.read(cx).text().to_string();
        let opts = self.find_options.clone();
        if opts.query.is_empty() {
            return;
        }
        if let Err(err) = validate_find_options(&opts) {
            self.clear_editor_find_on_error(&ed, err.clone(), cx);
            self.notify_error_toast(format!("替换失败: {err}"), cx);
            return;
        }
        self.find_error = None;
        let rep = self.replace_input.read(cx).text().to_string();
        let (doc_bytes, is_loading_full) = {
            let doc = &ed.read(cx).doc;
            (doc.buffer.len_bytes(), doc.is_loading_full)
        };
        if is_loading_full {
            self.notify_toast("大文件正在后台加载中，请稍候再替换", cx);
            return;
        }

        if !self.find_matches.is_empty() {
            let matches_snapshot = self.find_matches.clone();
            let replaced = ed.update(cx, |e, cx| {
                let res = e
                    .doc
                    .replace_current_in_matches(&matches_snapshot, &opts, &rep);
                let meta = if matches!(res, Ok(Some(_))) {
                    Some(e.finish_external_doc_edit(false, cx))
                } else {
                    None
                };
                (res, meta)
            });
            match replaced {
                (Ok(Some((removed_ix, delta))), meta) => {
                    self.suppress_find_refresh_change = meta;
                    self.notify_toast("已替换 1 处匹配", cx);
                    if doc_bytes < STATS_ASYNC_THRESHOLD_BYTES {
                        self.refresh_find(cx);
                        return;
                    }
                    // 大文档原地更新剩余匹配区间偏移量，零主线程全文搜索并瞬间跳到下一处匹配。
                    let mut updated = self.find_matches.clone();
                    if removed_ix < updated.len() {
                        updated.remove(removed_ix);
                        if delta != 0 {
                            for m in &mut updated[removed_ix..] {
                                m.range.start = (m.range.start as isize + delta).max(0) as usize;
                                m.range.end = (m.range.end as isize + delta).max(0) as usize;
                            }
                        }
                    }
                    self.apply_find_results_on_editor(&ed, updated, true, cx);
                    return;
                }
                (Ok(None), _) => {}
                (Err(err), _) => {
                    self.clear_editor_find_on_error(&ed, err.clone(), cx);
                    self.notify_error_toast(format!("替换失败: {err}"), cx);
                    return;
                }
            }
        }
        let replaced_meta = ed.update(cx, |e, cx| {
            let ok = e.doc.replace_current_match(&opts, &rep);
            if ok {
                Some(e.finish_external_doc_edit(false, cx))
            } else {
                None
            }
        });
        if let Some(meta) = replaced_meta {
            self.suppress_find_refresh_change = Some(meta);
            self.notify_toast("已替换 1 处匹配", cx);
            self.refresh_find(cx);
        } else {
            self.notify_toast("已替换 0 处匹配", cx);
        }
    }

    pub fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        self.find_options.query = self.find_input.read(cx).text().to_string();
        let opts = self.find_options.clone();
        if opts.query.is_empty() {
            return;
        }
        if let Err(err) = validate_find_options(&opts) {
            self.clear_editor_find_on_error(&ed, err.clone(), cx);
            self.notify_error_toast(format!("替换失败: {err}"), cx);
            return;
        }
        self.find_error = None;
        let rep = self.replace_input.read(cx).text().to_string();
        let (doc_id, doc_rev, doc_bytes, is_loading_full) = {
            let doc = &ed.read(cx).doc;
            (
                doc.id,
                doc.edit_revision,
                doc.buffer.len_bytes(),
                doc.is_loading_full,
            )
        };
        if is_loading_full {
            self.notify_toast("大文件正在后台加载中，请稍候再替换", cx);
            return;
        }
        if doc_bytes < STATS_ASYNC_THRESHOLD_BYTES {
            let (count, replaced_meta) = ed.update(cx, |e, cx| {
                let c = e.doc.replace_all_matches(&opts, &rep);
                let meta = if c > 0 {
                    Some(e.finish_external_doc_edit(false, cx))
                } else {
                    None
                };
                (c, meta)
            });
            if let Some(meta) = replaced_meta {
                self.suppress_find_refresh_change = Some(meta);
            }
            self.notify_toast(format!("已替换 {count} 处匹配"), cx);
            self.refresh_find(cx);
            return;
        }

        // 大文档（>= 128KB）：在专用 CPU 计算池单遍 O(N) 构造替换文本，避免主线程冻结。
        let rope = ed.read(cx).doc.buffer.rope_snapshot();
        cx.spawn(async move |this, cx| {
            let result = run_compute(move || replace_all_in_rope(&rope, &opts, &rep)).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Some((count, replaced))) => {
                    let Some(active) = this.active_editor() else {
                        return;
                    };
                    let applied_meta = active.update(cx, |e, cx| {
                        if e.doc.id != doc_id {
                            return None;
                        }
                        let ok = e.doc.apply_replaced_full_text(doc_rev, &replaced);
                        if ok {
                            Some(e.finish_external_doc_edit(false, cx))
                        } else {
                            None
                        }
                    });
                    if let Some(meta) = applied_meta {
                        this.suppress_find_refresh_change = Some(meta);
                        this.notify_toast(format!("已替换 {count} 处匹配"), cx);
                        this.refresh_find(cx);
                    }
                }
                Ok(None) => {
                    this.notify_toast("已替换 0 处匹配", cx);
                }
                Err(err) => {
                    this.find_error = Some(err.clone());
                    this.notify_error_toast(format!("替换失败: {err}"), cx);
                }
            });
        })
        .detach();
    }

    // --- Top-level Action Handlers ---

    pub fn sidebar_width_clamped(&self, window: &Window) -> f32 {
        let max_w = (f32::from(window.viewport_size().width) * 0.48).clamp(320.0, 640.0);
        self.config.sidebar_width.clamp(160.0, max_w)
    }

    /// 取消当前大纲拖动会话。
    pub(crate) fn cancel_outline_drag(&mut self, cx: &mut Context<Self>) {
        self.suppress_outline_click = false;
        let had_settle = self.outline_settle.take().is_some();
        if self.outline_drag.take().is_some() || had_settle {
            cx.notify();
        }
    }

    /// 在大纲任意可拖动行按下左键时记录抓取起点（移动超过阈值后才切入拖动挤压态，轻点仍正常跳转）。
    pub(crate) fn begin_outline_drag(
        &mut self,
        src_outline_idx: usize,
        src_vis_row: usize,
        press: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.suppress_outline_click = false;
        self.outline_settle = None;
        if self.config.sidebar_tab != SidebarTab::Outline
            || !self.outline_filter_input.read(cx).text().trim().is_empty()
        {
            return;
        }
        let Some(ed) = self.active_editor() else {
            return;
        };
        if ed.read(cx).has_active_block_drag() {
            return;
        }

        let (list_bounds, scroll_offset) = {
            let state = self.sidebar_outline_scroll.0.borrow();
            (state.base_handle.bounds(), state.base_handle.offset())
        };
        let row_h = f32::from(crate::ui_scale::metric(
            crate::sidebar::OUTLINE_ROW_BASE_HEIGHT,
        ));
        let row_top = f32::from(list_bounds.top())
            + f32::from(scroll_offset.y)
            + (src_vis_row as f32) * row_h;
        let grab_offset_y = (f32::from(press.y) - row_top).clamp(0.0, row_h);

        let drag = {
            let ed_ref = ed.read(cx);
            let doc = &ed_ref.doc;
            if doc.is_loading_full
                || !is_outline_item_draggable(&doc.blocks, &doc.outline, src_outline_idx)
            {
                return;
            }
            let item = &doc.outline[src_outline_idx];
            let subtree_end = outline_subtree_end(&doc.outline, src_outline_idx);
            OutlineDrag {
                doc_id: doc.id,
                edit_revision: doc.edit_revision,
                src_outline_idx,
                src_subtree_end_idx: subtree_end,
                src_level: item.level,
                title: item.title.clone(),
                child_count: subtree_end.saturating_sub(src_outline_idx + 1),
                press,
                grab_offset_y,
                pointer: press,
                activated: false,
                drag_rows: Vec::new(),
                src_drag_row: src_vis_row,
                gap_slot: src_vis_row,
                target: None,
                row_shifts: HashMap::new(),
            }
        };
        self.outline_drag = Some(drag);
    }

    /// 指针移动超过拖动阈值时正式激活拖动：收口编辑器临时态、收拢源子树子项并启动让位缓动。
    fn activate_outline_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((src_outline_idx, drag_doc_id)) = self
            .outline_drag
            .as_ref()
            .filter(|d| !d.activated)
            .map(|d| (d.src_outline_idx, d.doc_id))
        else {
            return self.outline_drag.as_ref().is_some_and(|d| d.activated);
        };
        if self.config.sidebar_tab != SidebarTab::Outline
            || !self.outline_filter_input.read(cx).text().trim().is_empty()
        {
            self.outline_drag = None;
            return false;
        }
        self.dismiss_active_popover(cx);
        let Some(ed) = self.active_editor() else {
            self.outline_drag = None;
            return false;
        };
        ed.update(cx, |e, cx| e.prepare_for_outline_drag(cx));

        let row_h = f32::from(crate::ui_scale::metric(
            crate::sidebar::OUTLINE_ROW_BASE_HEIGHT,
        ));
        let activated_data = {
            let ed_ref = ed.read(cx);
            let doc = &ed_ref.doc;
            if doc.id != drag_doc_id
                || doc.is_loading_full
                || !is_outline_item_draggable(&doc.blocks, &doc.outline, src_outline_idx)
            {
                None
            } else {
                let item = &doc.outline[src_outline_idx];
                let subtree_end = outline_subtree_end(&doc.outline, src_outline_idx);
                let visible_rows = crate::sidebar::build_visible_outline_rows(
                    &doc.outline,
                    &doc.outline_collapsed,
                );
                let (drag_rows, src_drag_row) = crate::sidebar::fold_dragged_subtree_rows(
                    &visible_rows,
                    src_outline_idx,
                    subtree_end,
                );
                src_drag_row.map(|src_row| {
                    // 源章节有展开子项时，为下方顺移上来的行注入初始位移，避免收拢瞬间跳变。
                    let pre_slots: Vec<crate::sidebar::OutlineDragSlot> = visible_rows
                        .iter()
                        .copied()
                        .map(crate::sidebar::OutlineDragSlot::Row)
                        .collect();
                    let init_slots =
                        crate::sidebar::build_outline_drag_slots(&drag_rows, src_row, src_row);
                    let mut shifts = HashMap::new();
                    crate::sidebar::update_outline_row_shifts_for_transition(
                        &pre_slots,
                        &init_slots,
                        row_h,
                        &mut shifts,
                    );
                    (
                        doc.edit_revision,
                        subtree_end,
                        item.level,
                        item.title.clone(),
                        subtree_end.saturating_sub(src_outline_idx + 1),
                        drag_rows,
                        src_row,
                        shifts,
                    )
                })
            }
        };

        let Some((rev, subtree_end, level, title, child_count, drag_rows, src_row, shifts)) =
            activated_data
        else {
            self.outline_drag = None;
            return false;
        };

        let has_shifts = !shifts.is_empty();
        if let Some(drag) = self.outline_drag.as_mut() {
            drag.edit_revision = rev;
            drag.src_subtree_end_idx = subtree_end;
            drag.src_level = level;
            drag.title = title;
            drag.child_count = child_count;
            drag.drag_rows = drag_rows;
            drag.src_drag_row = src_row;
            drag.gap_slot = src_row;
            drag.row_shifts = shifts;
            drag.activated = true;
        }
        if has_shifts {
            self.schedule_outline_drag_frames(window, cx);
        }
        true
    }

    /// 根据当前悬浮条中线与 `drag_rows` 原始快照槽位重算投放目标，并在空槽位变化时触发挤压缓动。
    fn recompute_outline_drag_target(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some((
            drag_doc_id,
            drag_rev,
            src_outline_idx,
            src_drag_row,
            old_gap_slot,
            grab_offset_y,
            pointer,
            drag_rows,
        )) = self.outline_drag.as_ref().filter(|d| d.activated).map(|d| {
            (
                d.doc_id,
                d.edit_revision,
                d.src_outline_idx,
                d.src_drag_row,
                d.gap_slot,
                d.grab_offset_y,
                d.pointer,
                d.drag_rows.clone(),
            )
        })
        else {
            return;
        };
        let is_filtering = !self.outline_filter_input.read(cx).text().trim().is_empty();
        let Some(ed) = self.active_editor() else {
            self.outline_drag = None;
            return;
        };
        let ed_ref = ed.read(cx);
        let doc = &ed_ref.doc;
        if self.config.sidebar_tab != SidebarTab::Outline
            || !should_commit_outline_drag(
                drag_doc_id,
                drag_rev,
                doc.id,
                doc.edit_revision,
                doc.is_loading_full,
                is_filtering,
            )
        {
            self.outline_drag = None;
            return;
        }

        let (list_bounds, scroll_offset) = {
            let state = self.sidebar_outline_scroll.0.borrow();
            (state.base_handle.bounds(), state.base_handle.offset())
        };
        let row_h = f32::from(crate::ui_scale::metric(
            crate::sidebar::OUTLINE_ROW_BASE_HEIGHT,
        ));
        // 与表格拖动一致：用被拖悬浮条的中线判定命中槽位，抓在行边沿时也能顺畅越界挤压。
        let lifted_center_y = f32::from(pointer.y) - grab_offset_y + row_h * 0.5;
        let hit = crate::sidebar::hit_test_outline_drop_zone(
            f32::from(pointer.x),
            lifted_center_y,
            f32::from(list_bounds.left()),
            f32::from(list_bounds.right()),
            f32::from(list_bounds.top()),
            f32::from(list_bounds.bottom()),
            f32::from(scroll_offset.y),
            0.0,
            row_h,
            drag_rows.len(),
            |row_ix| {
                drag_rows
                    .get(row_ix)
                    .and_then(|r| doc.outline.get(r.outline_index))
                    .map(|item| item.level)
                    .unwrap_or(1)
            },
        );

        let next_target = hit.and_then(|(target_drag_row, zone)| {
            let target_outline_idx = drag_rows.get(target_drag_row)?.outline_index;
            let position = match zone {
                crate::sidebar::OutlineRowHitZone::Before => {
                    OutlineDropPosition::Before(target_outline_idx)
                }
                crate::sidebar::OutlineRowHitZone::Inside => {
                    OutlineDropPosition::Inside(target_outline_idx)
                }
                crate::sidebar::OutlineRowHitZone::After => {
                    OutlineDropPosition::After(target_outline_idx)
                }
            };
            let preview = preview_outline_section_move(
                &doc.buffer,
                &doc.blocks,
                &doc.outline,
                src_outline_idx,
                position,
            )?;
            let gap_slot = crate::sidebar::compute_outline_gap_slot(
                &drag_rows,
                &doc.outline,
                src_drag_row,
                target_drag_row,
                position,
            );
            Some(OutlineDropTarget {
                target_outline_idx,
                gap_slot,
                position,
                new_root_level: preview.new_root_level,
            })
        });

        let next_gap_slot = next_target.map_or(src_drag_row, |t| t.gap_slot);
        let mut need_frame = false;
        if let Some(drag) = self.outline_drag.as_mut() {
            if next_gap_slot != old_gap_slot {
                let old_slots = crate::sidebar::build_outline_drag_slots(
                    &drag.drag_rows,
                    drag.src_drag_row,
                    old_gap_slot,
                );
                let new_slots = crate::sidebar::build_outline_drag_slots(
                    &drag.drag_rows,
                    drag.src_drag_row,
                    next_gap_slot,
                );
                crate::sidebar::update_outline_row_shifts_for_transition(
                    &old_slots,
                    &new_slots,
                    row_h,
                    &mut drag.row_shifts,
                );
                drag.gap_slot = next_gap_slot;
                need_frame = !drag.row_shifts.is_empty();
            }
            drag.target = next_target;
        }
        if need_frame && let Some(win) = window {
            self.schedule_outline_drag_frames(win, cx);
        }
    }

    /// 计算当前大纲拖动的边缘自动滚动单帧增量（未激活、不在水平容差内或处于取消区时返回 `0.0`）。
    fn current_outline_drag_autoscroll_delta(&self) -> f32 {
        let Some(drag) = self.outline_drag.as_ref().filter(|d| d.activated) else {
            return 0.0;
        };
        let (list_bounds, scroll_offset, max_offset) = {
            let state = self.sidebar_outline_scroll.0.borrow();
            (
                state.base_handle.bounds(),
                state.base_handle.offset(),
                state.base_handle.max_offset(),
            )
        };
        let px_x = f32::from(drag.pointer.x);
        if px_x < f32::from(list_bounds.left()) - 24.0
            || px_x > f32::from(list_bounds.right()) + 48.0
        {
            return 0.0;
        }
        crate::sidebar::compute_outline_autoscroll_delta(
            f32::from(drag.pointer.y),
            f32::from(list_bounds.top()),
            f32::from(list_bounds.bottom()),
            f32::from(scroll_offset.y),
            f32::from(max_offset.height),
        )
    }

    /// 计算当前激活拖动悬浮条在窗口坐标系中的纵坐标（与渲染位置严格一致，供松手滑入动画使用）。
    fn current_outline_ghost_y(&self, drag: &OutlineDrag, row_h: f32) -> f32 {
        let list_bounds = self.sidebar_outline_scroll.0.borrow().base_handle.bounds();
        let raw_y = f32::from(drag.pointer.y) - drag.grab_offset_y;
        let lo = f32::from(list_bounds.top()) - 2.0;
        let hi = (f32::from(list_bounds.bottom()) - row_h + 2.0).max(lo);
        raw_y.clamp(lo, hi)
    }

    /// 统一帧动画循环：同时推进大纲边缘自动滚动、其余行挤压让位缓动与松手滑入过渡。
    fn schedule_outline_drag_frames(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.outline_drag_frame_pending {
            return;
        }
        self.outline_drag_frame_pending = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.outline_drag_frame_pending = false;
            let mut alive = false;

            // 1. 边缘自动滚动
            let delta = this.current_outline_drag_autoscroll_delta();
            if delta.abs() >= 0.01 {
                {
                    let state = this.sidebar_outline_scroll.0.borrow();
                    let cur = state.base_handle.offset();
                    let max_y = f32::from(state.base_handle.max_offset().height).max(0.0);
                    let next_y = (f32::from(cur.y) + delta).clamp(-max_y, 0.0);
                    state.base_handle.set_offset(point(cur.x, px(next_y)));
                }
                this.recompute_outline_drag_target(None, cx);
                if this.current_outline_drag_autoscroll_delta().abs() >= 0.01 {
                    alive = true;
                }
            }

            // 2. 其余让位行的挤压缓动
            if let Some(drag) = this.outline_drag.as_mut()
                && drag.activated
                && crate::sidebar::advance_outline_shifts(&mut drag.row_shifts)
            {
                alive = true;
            }

            // 3. 松手后的滑入过渡
            if let Some(settle) = this.outline_settle.as_mut() {
                settle.offset *= 0.62;
                if settle.offset.abs() < 0.5 {
                    this.outline_settle = None;
                } else {
                    alive = true;
                }
            }

            cx.notify();
            if alive {
                this.schedule_outline_drag_frames(window, cx);
            }
        });
    }

    /// 鼠标松手结束大纲拖动：未达激活阈值按普通点击处理；激活态校验通过则提交原子搬移并启动滑入动画。
    fn finish_outline_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.outline_drag.take() else {
            return;
        };
        if !drag.activated {
            return;
        }
        self.suppress_outline_click = true;

        let row_h = f32::from(crate::ui_scale::metric(
            crate::sidebar::OUTLINE_ROW_BASE_HEIGHT,
        ));
        let ghost_y = self.current_outline_ghost_y(&drag, row_h);
        let (list_bounds, scroll_offset) = {
            let state = self.sidebar_outline_scroll.0.borrow();
            (state.base_handle.bounds(), state.base_handle.offset())
        };
        let is_filtering = !self.outline_filter_input.read(cx).text().trim().is_empty();
        let mut committed = false;

        if let (Some(target), Some(ed)) = (drag.target, self.active_editor()) {
            let can_commit = {
                let doc = &ed.read(cx).doc;
                self.config.sidebar_tab == SidebarTab::Outline
                    && should_commit_outline_drag(
                        drag.doc_id,
                        drag.edit_revision,
                        doc.id,
                        doc.edit_revision,
                        doc.is_loading_full,
                        is_filtering,
                    )
            };
            if can_commit {
                let outcome = ed.update(cx, |e, cx| {
                    e.move_outline_section(drag.src_outline_idx, target.position, cx)
                });
                if let Some(outcome) = outcome {
                    committed = true;
                    let landed_vis_row = {
                        let doc = &ed.read(cx).doc;
                        let rows = crate::sidebar::build_visible_outline_rows(
                            &doc.outline,
                            &doc.outline_collapsed,
                        );
                        crate::sidebar::visible_outline_row_for_index(
                            &rows,
                            outcome.new_outline_idx,
                        )
                    };
                    if let Some(vis_row) = landed_vis_row {
                        let landed_y = f32::from(list_bounds.top())
                            + f32::from(scroll_offset.y)
                            + (vis_row as f32) * row_h;
                        let in_view = landed_y >= f32::from(list_bounds.top()) - 2.0
                            && landed_y + row_h <= f32::from(list_bounds.bottom()) + 2.0;
                        if in_view {
                            let delta = (ghost_y - landed_y).clamp(-160.0, 160.0);
                            if delta.abs() >= 1.0 {
                                self.outline_settle = Some(OutlineSettle {
                                    doc_id: drag.doc_id,
                                    outline_idx: outcome.new_outline_idx,
                                    offset: delta,
                                });
                                self.schedule_outline_drag_frames(window, cx);
                            }
                        } else {
                            self.scroll_outline_to_active(cx);
                        }
                    } else {
                        self.scroll_outline_to_active(cx);
                    }
                    self.focus_active_editor(window, cx);
                }
            }
        }

        if !committed {
            // 取消拖动时也从悬浮条位置平滑滑回原槽位，保持与表格拖动一致的物理手感。
            let home_y = f32::from(list_bounds.top())
                + f32::from(scroll_offset.y)
                + (drag.src_drag_row as f32) * row_h;
            let delta = (ghost_y - home_y).clamp(-160.0, 160.0);
            if delta.abs() >= 1.0 {
                self.outline_settle = Some(OutlineSettle {
                    doc_id: drag.doc_id,
                    outline_idx: drag.src_outline_idx,
                    offset: delta,
                });
                self.schedule_outline_drag_frames(window, cx);
            }
        }
        cx.notify();
    }

    /// 渲染贴合大纲列宽、类表格悬浮样式的大纲拖动实体条（顶层绝对定位，不拦截鼠标事件）。
    fn render_outline_drag_ghost(&self, drag: &OutlineDrag, window: &Window) -> impl IntoElement {
        let c = &self.theme.colors;
        let vp = window.viewport_size();
        let row_h = f32::from(crate::ui_scale::metric(
            crate::sidebar::OUTLINE_ROW_BASE_HEIGHT,
        ));
        let list_bounds = self.sidebar_outline_scroll.0.borrow().base_handle.bounds();
        let list_left = f32::from(list_bounds.left());
        let list_right = f32::from(list_bounds.right());
        let list_top = f32::from(list_bounds.top());
        let list_bottom = f32::from(list_bounds.bottom());
        let px_x = f32::from(drag.pointer.x);
        let lifted_center_y = f32::from(drag.pointer.y) - drag.grab_offset_y + row_h * 0.5;
        let in_cancel_zone = px_x < list_left - 24.0
            || px_x > list_right + 48.0
            || lifted_center_y < list_top - 40.0
            || lifted_center_y > list_bottom + 40.0;

        let bar_w = (f32::from(list_bounds.size.width) - 12.0).clamp(150.0, 420.0);
        let (gx, gy) = if in_cancel_zone {
            let max_x = (f32::from(vp.width) - bar_w - 8.0).max(8.0);
            let max_y = (f32::from(vp.height) - row_h - 8.0).max(8.0);
            (
                (px_x - bar_w * 0.35).clamp(8.0, max_x),
                (f32::from(drag.pointer.y) - drag.grab_offset_y).clamp(8.0, max_y),
            )
        } else {
            (list_left + 6.0, self.current_outline_ghost_y(drag, row_h))
        };

        let display_level = drag
            .target
            .map(|t| t.new_root_level)
            .unwrap_or(drag.src_level);
        let indent = px((display_level.saturating_sub(1) as f32) * 12.0 + 2.0);
        let drag_shadow = vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, 0.18),
            offset: point(px(0.0), px(5.0)),
            blur_radius: px(16.0),
            spread_radius: px(0.0),
        }];

        let (badge_text, badge_bg, badge_fg, badge_border) = if in_cancel_zone {
            (
                "松手取消".to_string(),
                c.border_subtle.gpui(),
                c.text_muted.gpui(),
                c.border.gpui(),
            )
        } else {
            match drag.target {
                Some(t) if matches!(t.position, OutlineDropPosition::Inside(_)) => (
                    format!("子级 → H{}", t.new_root_level),
                    c.accent.gpui(),
                    c.editor_bg.gpui(),
                    c.accent.gpui(),
                ),
                Some(t) if t.new_root_level != drag.src_level => (
                    format!("H{} → H{}", drag.src_level, t.new_root_level),
                    c.accent.gpui(),
                    c.editor_bg.gpui(),
                    c.accent.gpui(),
                ),
                Some(t) => (
                    format!("H{}", t.new_root_level),
                    c.accent_soft.gpui(),
                    c.accent.gpui(),
                    c.accent.gpui(),
                ),
                None => (
                    format!("原位 · H{}", drag.src_level),
                    c.border_subtle.gpui(),
                    c.text_muted.gpui(),
                    c.border.gpui(),
                ),
            }
        };

        deferred(
            div()
                .absolute()
                .left(px(gx))
                .top(px(gy))
                .w(px(bar_w))
                .h(px(row_h))
                .pr_1p5()
                .rounded(px(5.0))
                .bg(c.popup_bg.gpui())
                .border_1()
                .border_color(if in_cancel_zone {
                    c.border.gpui()
                } else {
                    c.accent.gpui()
                })
                .when(in_cancel_zone, |d| d.opacity(0.76))
                .shadow(drag_shadow)
                .flex()
                .flex_row()
                .items_center()
                .text_xs()
                .text_color(c.text_primary.gpui())
                .child(
                    div()
                        .w(px(14.0))
                        .h_full()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w(px(3.0))
                                .h(px(14.0))
                                .rounded_full()
                                .bg(if in_cancel_zone {
                                    c.text_muted.gpui()
                                } else {
                                    c.accent.gpui()
                                }),
                        ),
                )
                .child(div().w(indent).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(drag.title.clone()),
                )
                .when(drag.child_count > 0, |d| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .ml_1()
                            .px_1()
                            .rounded(px(3.0))
                            .bg(c.border_subtle.gpui())
                            .text_color(c.text_muted.gpui())
                            .child(format!("+{} 节", drag.child_count)),
                    )
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .ml_1()
                        .px_1()
                        .rounded(px(3.0))
                        .bg(badge_bg)
                        .border_1()
                        .border_color(badge_border)
                        .text_color(badge_fg)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(badge_text),
                ),
        )
        .with_priority(2)
    }

    fn on_app_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_resizing_sidebar {
            let max_w = (f32::from(window.viewport_size().width) * 0.48).clamp(320.0, 640.0);
            let delta = f32::from(event.position.x - self.sidebar_resize_start_x);
            self.config.sidebar_width = (self.sidebar_resize_start_w + delta).clamp(160.0, max_w);
            cx.notify();
            return;
        }
        if self.outline_drag.is_some() {
            let need_activate = self.outline_drag.as_ref().is_some_and(|d| {
                if d.activated {
                    false
                } else {
                    let dx = f32::from(event.position.x - d.press.x);
                    let dy = f32::from(event.position.y - d.press.y);
                    (dx * dx + dy * dy).sqrt() >= crate::sidebar::OUTLINE_DRAG_ACTIVATE_DISTANCE
                }
            });
            if let Some(drag) = self.outline_drag.as_mut() {
                drag.pointer = event.position;
            }
            if need_activate && !self.activate_outline_drag(window, cx) {
                cx.notify();
                return;
            }
            if self.outline_drag.as_ref().is_some_and(|d| d.activated) {
                self.recompute_outline_drag_target(Some(window), cx);
                if self.current_outline_drag_autoscroll_delta().abs() >= 0.01 {
                    self.schedule_outline_drag_frames(window, cx);
                }
                cx.notify();
            }
            return;
        }
        if let Some(ed) = self.active_editor() {
            let block_drag_handled = ed.update(cx, |e, cx| {
                e.handle_block_drag_move(event.position, window, cx)
            });
            if block_drag_handled {
                return;
            }
            ed.update(cx, |e, cx| {
                e.clear_block_hover_if_outside(event.position, cx);
                let _ = e.handle_scrollbar_drag_move(event.position.y, cx);
            });
        }
    }

    fn on_app_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_resizing_sidebar {
            self.is_resizing_sidebar = false;
            self.schedule_config_save(cx);
            cx.notify();
        }
        if self.outline_drag.is_some() {
            if let Some(drag) = self.outline_drag.as_mut()
                && drag.activated
                && drag.target.is_some()
            {
                drag.pointer = event.position;
                self.recompute_outline_drag_target(None, cx);
            }
            self.finish_outline_drag(window, cx);
        }
        if let Some(ed) = self.active_editor() {
            ed.update(cx, |e, cx| {
                e.finish_block_drag(event.position, window, cx);
                e.end_scrollbar_drag(cx);
            });
        }
    }

    fn current_sidebar_progress(&self) -> f32 {
        let Some(started) = self.sidebar_anim_started_at else {
            return self.sidebar_anim_target;
        };
        let duration_secs = 0.22_f32;
        let t = (started.elapsed().as_secs_f32() / duration_secs).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        self.sidebar_anim_start + (self.sidebar_anim_target - self.sidebar_anim_start) * eased
    }

    fn set_sidebar_open(&mut self, open: bool) {
        if !open {
            self.outline_drag = None;
        }
        let cur = self.current_sidebar_progress();
        self.sidebar_open = open;
        self.config.show_sidebar = open;
        self.sidebar_anim_start = cur;
        self.sidebar_anim_progress = cur;
        self.sidebar_anim_target = if open { 1.0 } else { 0.0 };
        if (self.sidebar_anim_target - cur).abs() > 0.001 {
            self.sidebar_anim_started_at = Some(Instant::now());
        } else {
            self.sidebar_anim_progress = self.sidebar_anim_target;
            self.sidebar_anim_started_at = None;
        }
    }

    fn step_sidebar_animation(&mut self, window: &Window) -> f32 {
        if let Some(started) = self.sidebar_anim_started_at {
            let duration_secs = 0.22_f32;
            let raw_t = (started.elapsed().as_secs_f32() / duration_secs).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - raw_t).powi(3);
            let val = self.sidebar_anim_start
                + (self.sidebar_anim_target - self.sidebar_anim_start) * eased;
            self.sidebar_anim_progress = val;
            if raw_t < 1.0 {
                window.request_animation_frame();
            } else {
                self.sidebar_anim_progress = self.sidebar_anim_target;
                self.sidebar_anim_started_at = None;
            }
            self.sidebar_anim_progress
        } else {
            self.sidebar_anim_target
        }
    }

    pub fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        let next_open = !self.sidebar_open;
        self.set_sidebar_open(next_open);
        self.schedule_config_save(cx);
        self.sync_watcher_targets(cx);
        if next_open {
            match self.config.sidebar_tab {
                SidebarTab::Files => self.request_workspace_refresh_async(cx),
                SidebarTab::Outline => self.scroll_outline_to_active(cx),
                SidebarTab::Search => {}
            }
        }
        cx.notify();
    }

    pub fn toggle_source_mode(
        &mut self,
        _: &ToggleSourceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_doc_bound_picker_if_matches(None, cx);
        if let Some(ed) = self.active_editor() {
            let label = ed.update(cx, |e, cx| {
                e.toggle_view_mode(window, cx);
                match e.doc.view_mode {
                    ViewMode::LivePreview => "Live Preview Mode",
                    ViewMode::Source => "Source Code Mode",
                }
            });
            self.notify_toast(label, cx);
        }
    }

    pub fn toggle_focus_mode(
        &mut self,
        _: &ToggleFocusMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.config.focus_mode = !self.config.focus_mode;
        let on = self.config.focus_mode;
        self.sync_config_to_tabs(cx);
        self.notify_toast(
            if on {
                "Focus Mode: On"
            } else {
                "Focus Mode: Off"
            },
            cx,
        );
    }

    pub fn toggle_typewriter_mode(
        &mut self,
        _: &ToggleTypewriterMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.config.typewriter_mode = !self.config.typewriter_mode;
        let on = self.config.typewriter_mode;
        self.sync_config_to_tabs(cx);
        if on && let Some(ed) = self.active_editor() {
            ed.update(cx, |e, cx| e.request_typewriter_center(cx));
        }
        self.notify_toast(
            if on {
                "Typewriter Mode: On"
            } else {
                "Typewriter Mode: Off"
            },
            cx,
        );
    }

    fn on_new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.new_empty_tab(window, cx);
    }
    fn on_new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.new_empty_tab(window, cx);
    }
    fn on_new_workspace_doc(
        &mut self,
        _: &NewWorkspaceDoc,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dir) = self.workspace_create_target_dir(cx) {
            self.start_create_doc_in_dir(dir, window, cx);
        } else {
            self.prompt_open_folder(window, cx);
            self.notify_toast("请先打开一个文件夹后再在文件夹内新建文档", cx);
        }
    }
    fn on_new_workspace_folder(
        &mut self,
        _: &NewWorkspaceFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dir) = self.workspace_create_target_dir(cx) {
            self.start_create_folder_in_dir(dir, window, cx);
        } else {
            self.prompt_open_folder(window, cx);
            self.notify_toast("请先打开一个文件夹", cx);
        }
    }
    fn on_rename_active_doc(
        &mut self,
        _: &RenameActiveDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_inline_edit.is_some() {
            return;
        }
        let Some(path) = self
            .active_editor()
            .and_then(|e| e.read(cx).doc.path.clone())
        else {
            self.notify_toast("当前文档尚未保存到磁盘，请先使用“另存为”", cx);
            return;
        };
        if let Some(parent) = path.parent()
            && self
                .workspace_tree
                .root
                .as_ref()
                .is_some_and(|r| path.starts_with(r))
        {
            self.workspace_tree
                .expanded_dirs
                .insert(parent.to_path_buf());
            self.request_workspace_refresh_async(cx);
            self.sync_watcher_targets(cx);
        }
        self.start_rename_entry(path, false, window, cx);
    }
    fn on_delete_active_doc(
        &mut self,
        _: &DeleteActiveDocument,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self
            .active_editor()
            .and_then(|e| e.read(cx).doc.path.clone())
        else {
            self.notify_toast("未保存的临时文档无磁盘文件可删除", cx);
            return;
        };
        self.request_delete_entry(path, false, cx);
    }
    fn on_toggle_about(&mut self, _: &ToggleAbout, _: &mut Window, cx: &mut Context<Self>) {
        if !self.show_about {
            self.clear_all_drag_sessions(cx);
            self.dismiss_active_popover(cx);
        }
        self.show_about = !self.show_about;
        cx.notify();
    }
    fn on_open_file(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_open_file(window, cx);
    }
    fn on_open_folder(&mut self, _: &OpenFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_open_folder(window, cx);
    }
    fn on_save_file(&mut self, _: &SaveFile, window: &mut Window, cx: &mut Context<Self>) {
        self.save_active(window, cx);
    }
    fn on_save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_save_as(window, cx);
    }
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
        if self.reloading_doc_ids.contains(&doc_id) {
            return;
        }
        if dirty {
            self.clear_all_drag_sessions(cx);
            self.dismiss_active_popover(cx);
            self.pending_reload = Some(ReloadConfirm {
                doc_id,
                title,
                path,
            });
            cx.notify();
        } else {
            self.force_reload_tab(doc_id, cx);
        }
    }

    /// 异步从磁盘强制全量重载指定标签页，覆盖内存内容并清理冲突标记。
    pub fn force_reload_tab(&mut self, doc_id: u64, cx: &mut Context<Self>) {
        self.pending_reload = None;
        self.dismiss_doc_bound_picker_if_matches(Some(doc_id), cx);
        let Some(ed) = self
            .tabs
            .iter()
            .find(|t| t.read(cx).doc.id == doc_id)
            .cloned()
        else {
            return;
        };
        ed.update(cx, |e, cx| {
            if e.clear_block_drag_state() {
                cx.notify();
            }
        });
        let (path, title) = {
            let doc = &ed.read(cx).doc;
            let Some(path) = doc.path.clone() else {
                return;
            };
            (path, doc.title())
        };
        if self.saving_doc_ids.contains(&doc_id) {
            self.notify_toast(format!("「{title}」正在保存，请稍后再重新加载"), cx);
            return;
        }
        if !self.reloading_doc_ids.insert(doc_id) {
            return;
        }
        if let Some(cancel) = self.staged_load_cancels.remove(&doc_id) {
            cancel.cancel();
        }
        self.pending_jump_by_doc_id.remove(&doc_id);
        cx.spawn(async move |this, cx| {
            let res = run_blocking_io(move || zeroview_core::load_full_disk_snapshot(&path)).await;
            let _ = this.update(cx, |this, cx| {
                this.reloading_doc_ids.remove(&doc_id);
                match res {
                    Ok((stamp, snapshot)) => {
                        if let Some(target) = this
                            .tabs
                            .iter()
                            .find(|t| t.read(cx).doc.id == doc_id)
                            .cloned()
                        {
                            target.update(cx, |ed, cx| {
                                let _ = ed.commit_composition_before_save(cx);
                                ed.doc.force_replace_with_disk_snapshot(stamp, snapshot);
                                ed.doc.is_loading_full = false;
                                ed.doc.loading_total_bytes = None;
                                ed.reset_layout_after_reload();
                                cx.notify();
                            });
                            this.dismiss_doc_bound_picker_if_matches(Some(doc_id), cx);
                            if this.show_find_bar
                                && this
                                    .active_editor()
                                    .is_some_and(|active| active.read(cx).doc.id == doc_id)
                            {
                                this.refresh_find_matches_only(cx);
                            }
                            this.pending_focus_editor = true;
                            this.notify_toast(format!("已从磁盘重新加载「{title}」"), cx);
                        }
                    }
                    Err(err) => {
                        this.pending_focus_editor = true;
                        this.notify_error_toast(format!("重新加载失败: {err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn on_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            window.remove_window();
            return;
        }
        self.close_tab(self.active_tab, window, cx);
    }
    fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        self.request_quit(cx);
    }
    fn on_select_theme(&mut self, action: &SelectTheme, _: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_active_popover(cx);
        self.apply_theme_by_id(&action.theme_id, cx);
    }
    fn on_open_recent_file(
        &mut self,
        action: &OpenRecentFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        self.open_path(action.path.clone(), window, cx);
    }
    fn on_clear_recent_files(
        &mut self,
        _: &ClearRecentFiles,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 空态占位菜单项也绑定了 ClearRecentFiles，列表为空时静默忽略以免误弹提示。
        if self.config.recent_files.is_empty() {
            return;
        }
        self.config.recent_files.clear();
        self.schedule_config_save(cx);
        self.sync_native_menus(cx);
        self.notify_toast("已清空最近打开记录", cx);
        cx.notify();
    }
    fn on_open_readme(&mut self, _: &OpenReadme, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_active_popover(cx);
        self.open_builtin_readme(window, cx);
    }
    fn on_minimize_window(
        &mut self,
        _: &MinimizeWindow,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.minimize_window();
    }
    fn on_zoom_window(&mut self, _: &ZoomWindow, window: &mut Window, _: &mut Context<Self>) {
        window.zoom_window();
    }
    fn on_export_docx(&mut self, _: &ExportDocx, window: &mut Window, cx: &mut Context<Self>) {
        self.export_pandoc_format(PandocFormat::Docx, window, cx);
    }
    fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(false, window, cx);
    }
    fn on_find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        if self.show_find_bar || !self.find_matches.is_empty() {
            self.find_next(cx);
        }
    }
    fn on_find_prev(&mut self, _: &FindPrev, _: &mut Window, cx: &mut Context<Self>) {
        if self.show_find_bar || !self.find_matches.is_empty() {
            self.find_prev(cx);
        }
    }
    fn on_replace(&mut self, _: &Replace, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(true, window, cx);
    }

    /// 触发全工作区（含未保存已打开文档）后台可取消检索。
    pub fn trigger_global_search(&mut self, immediate: bool, cx: &mut Context<Self>) {
        if let Some(cancel) = self.global_search_cancel.take() {
            cancel.cancel();
        }
        self.global_search_generation = self.global_search_generation.wrapping_add(1);
        let search_gen = self.global_search_generation;

        let query = self.global_search_input.read(cx).text().to_string();
        self.global_search_options.query = query;

        if self.global_search_options.query.is_empty() {
            self.global_search_in_flight = false;
            self.global_search_error = None;
            self.global_search_outcome = None;
            self.global_search_collapsed_files.clear();
            cx.notify();
            return;
        }

        let opts = self.global_search_options.clone();
        if let Err(err) = validate_find_options(&opts) {
            self.global_search_in_flight = false;
            self.global_search_error = Some(err);
            self.global_search_outcome = None;
            cx.notify();
            return;
        }

        self.global_search_error = None;
        self.global_search_in_flight = true;
        let cancel = CancelToken::new();
        self.global_search_cancel = Some(cancel.clone());
        let root = self.workspace_tree.root.clone();
        let search_cfg = if self.workspace_is_remote {
            WorkspaceSearchConfig::for_remote()
        } else {
            WorkspaceSearchConfig::for_local()
        };
        // 在主线程做 O(1) Rope 引用快照，保证未保存修改优先于磁盘且不阻塞 UI 线程。
        let open_docs: Vec<_> = self
            .tabs
            .iter()
            .filter_map(|ed| {
                let doc = &ed.read(cx).doc;
                doc.path
                    .as_ref()
                    .map(|p| (p.clone(), doc.buffer.rope_snapshot()))
            })
            .collect();
        cx.notify();

        cx.spawn(async move |this, cx| {
            if !immediate {
                Timer::after(Duration::from_millis(180)).await;
                let still_current = this
                    .read_with(cx, |this, _| {
                        this.global_search_generation == search_gen && !cancel.is_cancelled()
                    })
                    .unwrap_or(false);
                if !still_current {
                    return;
                }
            }
            let cancel_bg = cancel.clone();
            let result = run_background_io(move || {
                search_workspace_files(
                    root.as_deref(),
                    &open_docs,
                    &opts,
                    &search_cfg,
                    cancel_bg.flag(),
                )
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if this.global_search_generation != search_gen || cancel.is_cancelled() {
                    return;
                }
                this.global_search_cancel = None;
                this.global_search_in_flight = false;
                match result {
                    Ok(outcome) => {
                        if outcome.cancelled {
                            return;
                        }
                        this.global_search_error = None;
                        let valid_paths: HashSet<&PathBuf> =
                            outcome.files.iter().map(|f| &f.path).collect();
                        this.global_search_collapsed_files
                            .retain(|p| valid_paths.contains(p));
                        this.global_search_outcome = Some(outcome);
                        this.sidebar_search_scroll
                            .scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(err) => {
                        this.global_search_error = Some(err);
                        this.global_search_outcome = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 点击全局搜索命中行后切换或打开目标文档并精准跳转到对应字节区间。
    pub fn jump_to_global_search_hit(
        &mut self,
        path: PathBuf,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let norm_path = if path.is_relative() {
            std::env::current_dir()
                .map(|cwd| cwd.join(&path))
                .unwrap_or(path)
        } else {
            path
        };
        if let Some(existing) = self
            .tabs
            .iter()
            .position(|e| e.read(cx).doc.path.as_ref() == Some(&norm_path))
        {
            self.switch_to_existing_tab_with_jump(existing, false, Some(range), cx);
            self.focus_active_editor(window, cx);
            return;
        }
        self.open_path_with_jump(norm_path, true, Some(range), cx);
    }

    pub fn on_global_search(
        &mut self,
        _: &GlobalSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        self.close_quick_open();
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Search;
        self.schedule_config_save(cx);
        self.sync_watcher_targets(cx);
        self.pending_focus_editor = false;

        let selected_seed = self.active_editor().and_then(|ed| {
            let doc = &ed.read(cx).doc;
            let range = doc.selection.range();
            if !range.is_empty() && range.len() <= 256 {
                let text = doc.buffer.slice_string(range);
                is_valid_find_seed(&text).then_some(text)
            } else {
                None
            }
        });
        self.global_search_input.update(cx, |inp, cx| {
            if let Some(seed) = selected_seed {
                inp.set_text_selected(seed, None, cx);
            } else {
                inp.select_all_text(cx);
            }
        });
        window.focus(&self.global_search_input.read(cx).focus_handle);
        self.trigger_global_search(true, cx);
        cx.notify();
    }

    pub fn refresh_quick_open_candidates(&mut self, cx: &Context<Self>) {
        let query = self.quick_open_input.read(cx).text().to_string();
        let source_list: &[PathBuf] = if self.workspace_tree.root.is_some() {
            &self.quick_open_files
        } else {
            &self.config.recent_files
        };
        self.quick_open_candidates = rank_quick_open_paths(
            &query,
            source_list,
            self.workspace_tree.root.as_deref(),
            &self.config.recent_files,
            50,
        );
        if self.quick_open_candidates.is_empty() {
            self.quick_open_selected = 0;
        } else {
            self.quick_open_selected = self
                .quick_open_selected
                .min(self.quick_open_candidates.len() - 1);
        }
    }

    pub fn open_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        self.show_quick_open = true;
        self.quick_open_selected = 0;
        self.pending_focus_editor = false;
        self.pending_focus_input = None;
        self.ensure_quick_open_index_async(cx);
        self.refresh_quick_open_candidates(cx);
        self.quick_open_scroll
            .scroll_to_item(0, ScrollStrategy::Top);
        self.quick_open_input
            .update(cx, |inp, cx| inp.select_all_text(cx));
        window.focus(&self.quick_open_input.read(cx).focus_handle);
        cx.notify();
    }

    /// 异步构建工作区 Markdown 文件列表索引，确保 Quick Open 打开与输入时完全零磁盘阻塞。
    fn ensure_quick_open_index_async(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.workspace_tree.root.clone() else {
            return;
        };
        let need_refresh = self.quick_open_root.as_ref() != Some(&root)
            || (!self.quick_open_indexing && self.quick_open_files.is_empty());
        if !need_refresh || self.quick_open_indexing {
            return;
        }
        self.quick_open_root = Some(root.clone());
        // 先用已展开节点做瞬时首屏预填
        self.quick_open_files = self.workspace_tree.cached_markdown_files();
        self.quick_open_indexing = true;
        self.quick_open_generation = self.quick_open_generation.wrapping_add(1);
        let qo_gen = self.quick_open_generation;
        let cancel = CancelToken::new();
        if let Some(old) = self.quick_open_cancel.replace(cancel.clone()) {
            old.cancel();
        }
        let (max_files, max_depth) = if self.workspace_is_remote {
            (800, 6)
        } else {
            (4000, 16)
        };

        cx.spawn(async move |this, cx| {
            let cancel_bg = cancel.clone();
            let files = run_background_io(move || {
                collect_markdown_files_cancellable(&root, max_files, max_depth, cancel_bg.flag())
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.quick_open_generation != qo_gen || cancel.is_cancelled() {
                    return;
                }
                this.quick_open_cancel = None;
                this.quick_open_files = files;
                this.quick_open_indexing = false;
                this.refresh_quick_open_candidates(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 关闭 Quick Open 弹窗；若后台索引尚未完成，立即协作取消以释放低优 I/O 线程与 Samba 带宽。
    pub(crate) fn close_quick_open(&mut self) {
        self.show_quick_open = false;
        if self.quick_open_indexing {
            self.quick_open_indexing = false;
            self.quick_open_root = None;
            self.quick_open_generation = self.quick_open_generation.wrapping_add(1);
            if let Some(cancel) = self.quick_open_cancel.take() {
                cancel.cancel();
            }
        }
    }

    fn on_quick_open(&mut self, _: &QuickOpen, window: &mut Window, cx: &mut Context<Self>) {
        if !self.show_quick_open {
            self.open_quick_open(window, cx);
        } else {
            self.close_quick_open();
            self.focus_active_editor(window, cx);
            cx.notify();
        }
    }
    fn on_toggle_prefs(
        &mut self,
        _: &TogglePreferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.show_preferences {
            self.show_preferences = false;
            self.close_font_picker(cx);
            self.focus_active_editor(window, cx);
            cx.notify();
        } else {
            self.open_preferences(cx);
        }
    }
    pub fn on_show_files(&mut self, _: &ShowFilesTab, _: &mut Window, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Files;
        self.schedule_config_save(cx);
        self.sync_watcher_targets(cx);
        self.request_workspace_refresh_async(cx);
        cx.notify();
    }
    pub fn on_show_outline(&mut self, _: &ShowOutlineTab, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Outline;
        self.schedule_config_save(cx);
        self.sync_watcher_targets(cx);
        self.scroll_outline_to_active(cx);
        cx.notify();
    }
    pub fn on_show_search(
        &mut self,
        _: &ShowSearchTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        self.close_quick_open();
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Search;
        self.schedule_config_save(cx);
        self.sync_watcher_targets(cx);
        self.pending_focus_editor = false;
        self.global_search_input
            .update(cx, |inp, cx| inp.select_all_text(cx));
        window.focus(&self.global_search_input.read(cx).focus_handle);
        if !self.global_search_input.read(cx).text().is_empty() {
            self.trigger_global_search(true, cx);
        }
        cx.notify();
    }
    pub fn on_zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        for t in &self.tabs {
            t.update(cx, |e, cx| {
                e.zoom_scale = (e.zoom_scale + 0.1).min(2.0);
                cx.notify();
            });
        }
    }
    pub fn on_zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        for t in &self.tabs {
            t.update(cx, |e, cx| {
                e.zoom_scale = (e.zoom_scale - 0.1).max(0.7);
                cx.notify();
            });
        }
    }
    pub fn on_zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        for t in &self.tabs {
            t.update(cx, |e, cx| {
                e.zoom_scale = 1.0;
                cx.notify();
            });
        }
    }
    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.outline_drag.take().is_some() {
            self.suppress_outline_click = false;
            self.outline_settle = None;
            cx.notify();
            return;
        }
        if let Some(ed) = self.active_editor()
            && ed.update(cx, |e, cx| e.cancel_block_drag(cx))
        {
            return;
        }
        if self.pending_reload.is_some() {
            self.pending_reload = None;
            self.focus_active_editor(window, cx);
        } else if self.pending_close.is_some() {
            self.pending_close = None;
            self.focus_active_editor(window, cx);
        } else if self.pending_delete.is_some() {
            self.pending_delete = None;
            self.focus_active_editor(window, cx);
        } else if self.show_about {
            self.show_about = false;
            self.focus_active_editor(window, cx);
        } else if self.show_preferences {
            // 字体选择器展开时，Esc 先收起选择器，再按一次才关弹窗。
            if self.font_picker.is_some() {
                self.close_font_picker(cx);
            } else {
                self.show_preferences = false;
                self.focus_active_editor(window, cx);
            }
        } else if self.show_quick_open {
            self.close_quick_open();
            self.focus_active_editor(window, cx);
        } else if self.active_popover.is_some() {
            self.dismiss_active_popover(cx);
            self.focus_active_editor(window, cx);
        } else if self.sidebar_inline_edit.is_some() {
            self.cancel_sidebar_inline_edit(Some(window), cx);
        } else if self.show_find_bar {
            self.show_find_bar = false;
            self.pending_focus_input = None;
            self.clear_find_highlights(cx);
            self.focus_active_editor(window, cx);
        } else if self
            .global_search_input
            .read(cx)
            .focus_handle
            .is_focused(window)
            || self
                .outline_filter_input
                .read(cx)
                .focus_handle
                .is_focused(window)
        {
            self.focus_active_editor(window, cx);
        } else if let Some(ed) = self.active_editor() {
            let cleared = ed.update(cx, |e, _| e.clear_active_edit_modes());
            if cleared {
                self.focus_active_editor(window, cx);
            }
        }
        cx.notify();
    }
}

impl Focusable for ZeroViewApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ZeroViewApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_focus_editor {
            self.pending_focus_editor = false;
            self.focus_active_editor(window, cx);
        }
        if let Some(target) = self.pending_focus_input.take() {
            match target {
                PendingFocusTarget::Find => {
                    self.find_input
                        .update(cx, |inp, cx| inp.select_all_text(cx));
                    window.focus(&self.find_input.read(cx).focus_handle);
                }
                PendingFocusTarget::Replace => {
                    self.replace_input
                        .update(cx, |inp, cx| inp.select_all_text(cx));
                    window.focus(&self.replace_input.read(cx).focus_handle);
                }
                PendingFocusTarget::CodeLangPicker => {
                    if matches!(self.active_popover, Some(ActivePopover::CodeLangPicker(_))) {
                        window.focus(&self.code_lang_input.read(cx).focus_handle);
                    }
                }
                PendingFocusTarget::HeadingLevelPicker => {
                    if matches!(
                        self.active_popover,
                        Some(ActivePopover::HeadingLevelPicker(_))
                    ) {
                        window.focus(&self.heading_picker_focus);
                    }
                }
            }
        }
        let sb_progress = self.step_sidebar_animation(window);
        let full_sb_w = self.sidebar_width_clamped(window);
        let visible_sb_w = full_sb_w * sb_progress;

        let editor_area = if let Some(ed) = self.active_editor() {
            let conflict_banner = self.render_conflict_banner(&ed, cx);
            div()
                .flex_1()
                .h_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .when_some(conflict_banner, |d, banner| d.child(banner))
                .child(
                    // 查找栏挂载于冲突横幅之下的独立相对定位容器内，天然避让标题栏、标签栏与冲突横幅。
                    div()
                        .relative()
                        .flex_1()
                        .w_full()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .child(ed)
                        .when(self.show_find_bar, |d| {
                            d.child(self.render_find_bar(window, cx))
                        }),
                )
        } else {
            div()
                .relative()
                .flex_1()
                .h_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(self.render_empty_state(cx))
                .when(self.show_find_bar, |d| {
                    d.child(self.render_find_bar(window, cx))
                })
        };

        let splitter_el = if sb_progress > 0.01 {
            let c = &self.theme.colors;
            let resizing = self.is_resizing_sidebar;
            let start_w = full_sb_w;
            let line_bg = if resizing {
                c.accent.gpui()
            } else {
                c.border_subtle.gpui()
            };
            let hover_bg = c.accent.gpui();
            Some(
                div()
                    .id("sidebar-splitter")
                    .w(px(6.0))
                    .h_full()
                    .flex_shrink_0()
                    .opacity(sb_progress)
                    .cursor(CursorStyle::ResizeLeftRight)
                    .flex()
                    .items_center()
                    .justify_center()
                    .group("sb-split")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if ev.click_count >= 2 {
                                this.config.sidebar_width = 256.0;
                                this.is_resizing_sidebar = false;
                                this.schedule_config_save(cx);
                                cx.notify();
                            } else {
                                this.is_resizing_sidebar = true;
                                this.sidebar_resize_start_x = ev.position.x;
                                this.sidebar_resize_start_w = start_w;
                                cx.notify();
                            }
                        }),
                    )
                    .child(
                        div()
                            .w(px(if resizing { 2.0 } else { 1.0 }))
                            .h_full()
                            .bg(line_bg)
                            .group_hover("sb-split", move |s| s.w(px(2.0)).bg(hover_bg)),
                    ),
            )
        } else {
            None
        };

        let block_drag_active = self
            .active_editor()
            .is_some_and(|ed| ed.read(cx).has_active_block_drag());

        div()
            .id("zeroview-app")
            .size_full()
            .bg(self.theme.colors.window_bg.gpui())
            .text_color(self.theme.colors.text_primary.gpui())
            .flex()
            .flex_col()
            .relative()
            .when(
                self.outline_drag.as_ref().is_some_and(|d| d.activated) || block_drag_active,
                |d| d.cursor(CursorStyle::ClosedHand),
            )
            .on_mouse_move(cx.listener(Self::on_app_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_app_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_app_mouse_up))
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                if this.sidebar_inline_edit.is_some() {
                    let inside = this
                        .sidebar_inline_bounds
                        .get()
                        .is_some_and(|b| b.contains(&ev.position));
                    if !inside {
                        this.cancel_sidebar_inline_edit(None, cx);
                    }
                }
            }))
            .on_action(cx.listener(Self::on_new_tab))
            .on_action(cx.listener(Self::on_new_file))
            .on_action(cx.listener(Self::on_new_workspace_doc))
            .on_action(cx.listener(Self::on_new_workspace_folder))
            .on_action(cx.listener(Self::on_rename_active_doc))
            .on_action(cx.listener(Self::on_delete_active_doc))
            .on_action(cx.listener(Self::on_open_file))
            .on_action(cx.listener(Self::on_open_folder))
            .on_action(cx.listener(Self::on_save_file))
            .on_action(cx.listener(Self::on_save_as))
            .on_action(cx.listener(Self::on_reload_from_disk))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_select_theme))
            .on_action(cx.listener(Self::on_open_recent_file))
            .on_action(cx.listener(Self::on_clear_recent_files))
            .on_action(cx.listener(Self::on_open_readme))
            .on_action(cx.listener(Self::on_minimize_window))
            .on_action(cx.listener(Self::on_zoom_window))
            .on_action(cx.listener(Self::export_html_action))
            .on_action(cx.listener(Self::export_pdf_action))
            .on_action(cx.listener(Self::on_export_docx))
            .on_action(cx.listener(Self::on_toggle_about))
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(Self::on_find_next))
            .on_action(cx.listener(Self::on_find_prev))
            .on_action(cx.listener(Self::on_replace))
            .on_action(cx.listener(Self::on_global_search))
            .on_action(cx.listener(Self::on_quick_open))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_source_mode))
            .on_action(cx.listener(Self::toggle_focus_mode))
            .on_action(cx.listener(Self::toggle_typewriter_mode))
            .on_action(cx.listener(Self::on_toggle_prefs))
            .on_action(cx.listener(Self::on_show_files))
            .on_action(cx.listener(Self::on_show_outline))
            .on_action(cx.listener(Self::on_show_search))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_reset))
            .on_action(cx.listener(Self::on_escape))
            .on_drop::<ExternalPaths>(cx.listener(|_this, paths: &ExternalPaths, window, cx| {
                let raw_paths: Vec<PathBuf> = paths.paths().to_vec();
                let weak = cx.entity().downgrade();
                window
                    .spawn(cx, async move |cx| {
                        let classified = run_blocking_io(move || {
                            raw_paths
                                .into_iter()
                                .filter_map(|p| {
                                    if p.is_dir() {
                                        Some((true, p))
                                    } else if !is_image_path(&p) {
                                        Some((false, p))
                                    } else {
                                        None
                                    }
                                })
                                .collect::<Vec<_>>()
                        })
                        .await;
                        let _ = cx.update(|window, cx| {
                            if let Some(entity) = weak.upgrade() {
                                entity.update(cx, |this, cx| {
                                    for (is_dir, p) in classified {
                                        if is_dir {
                                            this.set_workspace_root(p, cx);
                                        } else {
                                            this.open_path(p, window, cx);
                                        }
                                    }
                                });
                            }
                        });
                    })
                    .detach();
            }))
            .child(self.render_titlebar(window, cx))
            .child(
                // Keep focus tracking below the custom titlebar so native window control buttons
                // don't get `prevent_default()` swallowed by GPUI's root focus handler on Windows.
                div()
                    .id("zeroview-body")
                    .track_focus(&self.focus_handle(cx))
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .relative()
                    // 标签行常驻显示，即使只打开一个文件也能看到路径提示与右键菜单。
                    .child(self.render_tabbar(window, cx))
                    .child(
                        div()
                            .flex_1()
                            .w_full()
                            .min_h_0()
                            .flex()
                            .flex_row()
                            .when(sb_progress > 0.001, |d| {
                                d.child(
                                    div()
                                        .w(px(visible_sb_w))
                                        .h_full()
                                        .flex_shrink_0()
                                        .overflow_hidden()
                                        .opacity(0.25 + 0.75 * sb_progress)
                                        .child(
                                            div()
                                                .w(px(full_sb_w))
                                                .h_full()
                                                .ml(px(visible_sb_w - full_sb_w))
                                                .child(self.render_sidebar(window, cx)),
                                        ),
                                )
                            })
                            .children(splitter_el)
                            .child(editor_area),
                    )
                    .child(self.render_statusbar(window, cx)),
            )
            .when(self.has_active_overlay(), |d| {
                d.child(self.render_popovers_and_modals(window, cx))
            })
            .when_some(
                self.outline_drag.as_ref().filter(|d| d.activated),
                |d, drag| d.child(self.render_outline_drag_ghost(drag, window)),
            )
            .when_some(
                self.active_editor()
                    .and_then(|ed| ed.read(cx).render_block_drag_ghost_overlay(window)),
                |d, ghost| d.child(ghost),
            )
            .when_some(self.toast.as_ref(), |d, notice| {
                d.child(self.render_toast(notice, cx))
            })
    }
}

/// 在系统文件管理器中打开目录，或在其中定位并选中文件。
fn reveal_path_in_file_manager(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("explorer.exe");
        if path.is_dir() {
            cmd.raw_arg(format!("\"{}\"", path.display()));
        } else {
            cmd.raw_arg(format!("/select,\"{}\"", path.display()));
        }
        cmd.spawn().map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
            .map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map(|_| ())
    }
}

/// 根据监听模式、是否远程挂载盘及最近一次扫描耗时，自适应计算可见目录树兜底巡检周期。
fn adaptive_tree_reconcile_interval(
    mode: WatchMode,
    is_remote: bool,
    last_scan_duration: Duration,
) -> Duration {
    if is_remote {
        let backoff = last_scan_duration.saturating_mul(12);
        return Duration::from_secs(15)
            .max(backoff)
            .min(Duration::from_secs(60));
    }
    match mode {
        WatchMode::VisibleDirsOnly => Duration::from_secs(12),
        WatchMode::PollingOnly => Duration::from_secs(3),
    }
}

/// 根据监听模式、是否远程挂载盘及最近一次探测耗时，自适应计算当前激活文档外部变更轮询周期。
fn adaptive_doc_sync_interval(
    mode: WatchMode,
    is_remote: bool,
    last_probe_duration: Duration,
) -> Duration {
    if is_remote {
        let backoff = last_probe_duration.saturating_mul(10);
        return Duration::from_secs(8)
            .max(backoff)
            .min(Duration::from_secs(30));
    }
    match mode {
        WatchMode::VisibleDirsOnly => Duration::from_secs(5),
        WatchMode::PollingOnly => Duration::from_millis(2500),
    }
}

/// 判断某文档在当前周期是否应跳过自动保存（避免覆盖外部冲突、写盘/重载竞态或打断输入法组合）。
fn should_skip_auto_save(
    doc: &Document,
    saving_doc_ids: &HashSet<u64>,
    pending_reload_doc_id: Option<u64>,
    is_reloading: bool,
) -> bool {
    !doc.dirty
        || doc.disk_missing
        || doc.external_conflict
        || doc.is_composing()
        || saving_doc_ids.contains(&doc.id)
        || pending_reload_doc_id == Some(doc.id)
        || is_reloading
}

fn this_inline_edit_affected(edit: Option<&SidebarInlineEdit>, deleted_path: &Path) -> bool {
    edit.is_some_and(|e| match e {
        SidebarInlineEdit::CreateFile { parent_dir }
        | SidebarInlineEdit::CreateFolder { parent_dir } => parent_dir.starts_with(deleted_path),
        SidebarInlineEdit::Rename { target, .. } => target.starts_with(deleted_path),
    })
}

fn delete_success_toast_for_platform(
    name: &str,
    mode: &DeleteConfirmMode,
    is_macos: bool,
) -> String {
    match mode {
        DeleteConfirmMode::Trash => {
            if is_macos {
                format!("已移至废纸篓 {name}")
            } else {
                format!("已移至回收站 {name}")
            }
        }
        DeleteConfirmMode::PermanentFallback { .. } => format!("已永久删除 {name}"),
    }
}

/// 纯内存检查行内编辑目标或其父目录是否仍存在于当前可见目录树中（零磁盘 syscall）。
fn stale_inline_edit_notice(
    edit: &SidebarInlineEdit,
    tree: &WorkspaceTree,
) -> Option<&'static str> {
    match edit {
        SidebarInlineEdit::CreateFile { parent_dir }
        | SidebarInlineEdit::CreateFolder { parent_dir }
            if !tree.is_known_dir(parent_dir) =>
        {
            Some("目标文件夹已不存在")
        }
        SidebarInlineEdit::Rename { target, .. }
            if tree.root.as_ref().is_some_and(|r| target.starts_with(r))
                && !tree.contains_visible_path(target) =>
        {
            Some("目标项目已不存在")
        }
        _ => None,
    }
}

/// 判断从编辑器选区提取的文本是否适合自动回填至查找框（非空、单行且不超过 256 字节）。
fn is_valid_find_seed(text: &str) -> bool {
    !text.is_empty() && text.len() <= 256 && !text.contains(['\n', '\r'])
}

/// 选择查找结果的下一处匹配下标：
/// - 刷新/增量输入/选区回填（`advance_past_current == false`）以 `selection.start` 为锚点，稳停当前已选匹配；
/// - 显式「查找下一个」（`advance_past_current == true`）以 `selection.end` 为锚点推进至下一处。
fn find_match_index_for_selection(
    matches: &[FindMatch],
    selection: std::ops::Range<usize>,
    advance_past_current: bool,
) -> Option<usize> {
    let anchor = if advance_past_current {
        selection.end
    } else {
        selection.start
    };
    next_match_index(matches, anchor)
}

/// 列表键盘上下循环移动辅助：返回 `Some((下一索引, 是否发生边界回绕))`。
pub(crate) fn step_cyclic_selection(
    current: usize,
    len: usize,
    forward: bool,
) -> Option<(usize, bool)> {
    if len == 0 {
        return None;
    }
    let cur = current.min(len - 1);
    if forward {
        if cur + 1 >= len {
            Some((0, true))
        } else {
            Some((cur + 1, false))
        }
    } else if cur == 0 {
        Some((len - 1, true))
    } else {
        Some((cur - 1, false))
    }
}

/// 归一化偏好设置中的图片保存目录输入：去首尾空白，空串回退 `"./assets"`。
fn normalize_image_save_folder(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "./assets".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 判断代码语言选择器的提交是否仍对应打开时的同一文档与同一编辑版本（且非只读加载态）。
fn should_apply_code_lang_picker_choice(
    req_doc_id: u64,
    req_edit_revision: u64,
    active_doc_id: u64,
    active_edit_revision: u64,
    active_is_loading_full: bool,
) -> bool {
    !active_is_loading_full
        && active_doc_id == req_doc_id
        && active_edit_revision == req_edit_revision
}

/// 标题级别选择器落盘前的一致性守卫：仅当活动文档身份、修订号匹配且非只读加载态时放行。
pub(crate) fn should_apply_heading_level_picker_choice(
    req_doc_id: u64,
    req_edit_revision: u64,
    active_doc_id: u64,
    active_edit_revision: u64,
    active_is_loading_full: bool,
) -> bool {
    !active_is_loading_full
        && req_doc_id == active_doc_id
        && req_edit_revision == active_edit_revision
}

/// 判定收到 `EditorEvent::DocumentChanged` 后是否需要触发查找栏重搜；
/// 若该变更正是由查找替换主动提交且与抑制元数据精确匹配，则一次性消费抑制标记并跳过重复刷新。
fn should_refresh_find_on_doc_change(
    show_find_bar: bool,
    suppressed: &mut Option<DocumentChangeMeta>,
    meta: DocumentChangeMeta,
) -> bool {
    let matched = suppressed.take() == Some(meta);
    show_find_bar && !matched
}

#[cfg(test)]
mod tests {
    use super::{
        DeleteConfirmMode, SidebarInlineEdit, adaptive_doc_sync_interval,
        adaptive_tree_reconcile_interval, delete_success_toast_for_platform,
        find_match_index_for_selection, is_valid_find_seed, normalize_image_save_folder,
        should_apply_code_lang_picker_choice, should_apply_heading_level_picker_choice,
        should_commit_outline_drag, should_refresh_find_on_doc_change, should_skip_auto_save,
        stale_inline_edit_notice, step_cyclic_selection,
    };
    use crate::editor_view::DocumentChangeMeta;
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::time::Duration;
    use zeroview_core::{CoalesceKind, Document, FindMatch};
    use zeroview_workspace::{WatchMode, WorkspaceTree};

    #[test]
    fn selects_adaptive_reconcile_and_doc_sync_intervals() {
        assert_eq!(
            adaptive_tree_reconcile_interval(
                WatchMode::VisibleDirsOnly,
                false,
                Duration::from_millis(5)
            ),
            Duration::from_secs(12)
        );
        assert_eq!(
            adaptive_tree_reconcile_interval(
                WatchMode::PollingOnly,
                false,
                Duration::from_millis(5)
            ),
            Duration::from_secs(3)
        );
        assert_eq!(
            adaptive_tree_reconcile_interval(WatchMode::PollingOnly, true, Duration::from_secs(2)),
            Duration::from_secs(24)
        );
        assert_eq!(
            adaptive_tree_reconcile_interval(WatchMode::PollingOnly, true, Duration::from_secs(10)),
            Duration::from_secs(60)
        );

        assert_eq!(
            adaptive_doc_sync_interval(WatchMode::VisibleDirsOnly, false, Duration::from_millis(2)),
            Duration::from_secs(5)
        );
        assert_eq!(
            adaptive_doc_sync_interval(WatchMode::PollingOnly, true, Duration::from_secs(2)),
            Duration::from_secs(20)
        );
    }

    #[test]
    fn detects_stale_sidebar_inline_edits_from_tree_memory() {
        let base = std::env::temp_dir().join(format!(
            "zeroview_app_inline_edit_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("note.md");
        std::fs::write(&file, "# hi").unwrap();

        let mut tree = WorkspaceTree::default();
        tree.set_root(base.clone());

        assert_eq!(
            stale_inline_edit_notice(
                &SidebarInlineEdit::CreateFile {
                    parent_dir: base.clone()
                },
                &tree
            ),
            None
        );
        assert_eq!(
            stale_inline_edit_notice(
                &SidebarInlineEdit::Rename {
                    target: file.clone(),
                    is_dir: false
                },
                &tree
            ),
            None
        );

        std::fs::remove_file(&file).unwrap();
        tree.refresh();
        assert_eq!(
            stale_inline_edit_notice(
                &SidebarInlineEdit::Rename {
                    target: file,
                    is_dir: false
                },
                &tree
            ),
            Some("目标项目已不存在")
        );

        let missing_sub = base.join("missing_sub");
        assert_eq!(
            stale_inline_edit_notice(
                &SidebarInlineEdit::CreateFolder {
                    parent_dir: missing_sub
                },
                &tree
            ),
            Some("目标文件夹已不存在")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn external_path_helper_smoke_check() {
        let p = PathBuf::from("/tmp/example.md");
        assert_eq!(p.file_name().and_then(|s| s.to_str()), Some("example.md"));
    }

    #[test]
    fn auto_save_skips_conflict_composing_missing_saving_and_pending_reload() {
        let mut doc = Document::new(7, "hello", Some(PathBuf::from("/tmp/doc.md")));
        let mut saving = HashSet::new();

        // 干净文档跳过。
        assert!(should_skip_auto_save(&doc, &saving, None, false));

        // 存在本地修改时允许自动保存。
        doc.replace_range(5..5, "!", CoalesceKind::None);
        assert!(!should_skip_auto_save(&doc, &saving, None, false));

        // 正在写盘中、确认重载中或重载进行中时跳过，防止并发竞态反写放弃的本地改动。
        saving.insert(doc.id);
        assert!(should_skip_auto_save(&doc, &saving, None, false));
        saving.clear();
        assert!(should_skip_auto_save(&doc, &saving, Some(doc.id), false));
        assert!(should_skip_auto_save(&doc, &saving, None, true));

        // 磁盘文件缺失或存在外部冲突时必须跳过，防止静默覆盖外部改动。
        doc.disk_missing = true;
        assert!(should_skip_auto_save(&doc, &saving, None, false));
        doc.disk_missing = false;
        doc.external_conflict = true;
        assert!(should_skip_auto_save(&doc, &saving, None, false));
        doc.external_conflict = false;

        // 输入法处于活跃预编辑组合态时必须跳过，避免写盘打断或写入半成品。
        doc.update_composition(None, "nihao");
        assert!(doc.is_composing());
        assert!(should_skip_auto_save(&doc, &saving, None, false));
        doc.commit_current_preedit();
        assert!(!doc.is_composing());
        assert!(!should_skip_auto_save(&doc, &saving, None, false));
    }

    #[test]
    fn delete_success_toast_adapts_to_platform_and_mode() {
        assert_eq!(
            delete_success_toast_for_platform("demo.md", &DeleteConfirmMode::Trash, true),
            "已移至废纸篓 demo.md"
        );
        assert_eq!(
            delete_success_toast_for_platform("demo.md", &DeleteConfirmMode::Trash, false),
            "已移至回收站 demo.md"
        );
        assert_eq!(
            delete_success_toast_for_platform(
                "demo.md",
                &DeleteConfirmMode::PermanentFallback {
                    reason: "unsupported".to_string()
                },
                true,
            ),
            "已永久删除 demo.md"
        );
    }

    #[test]
    fn find_seed_and_cyclic_selection_helpers_enforce_bounds() {
        assert!(!is_valid_find_seed(""));
        assert!(is_valid_find_seed("中文词条"));
        assert!(!is_valid_find_seed("line1\nline2"));
        assert!(!is_valid_find_seed("line1\rline2"));
        assert!(is_valid_find_seed(&"a".repeat(256)));
        assert!(!is_valid_find_seed(&"a".repeat(257)));

        assert_eq!(step_cyclic_selection(0, 0, true), None);
        assert_eq!(step_cyclic_selection(0, 3, true), Some((1, false)));
        assert_eq!(step_cyclic_selection(2, 3, true), Some((0, true)));
        assert_eq!(step_cyclic_selection(0, 3, false), Some((2, true)));
        assert_eq!(step_cyclic_selection(2, 3, false), Some((1, false)));
    }

    #[test]
    fn find_match_anchor_keeps_current_hit_on_seed_and_typing_while_find_next_advances() {
        let matches = vec![FindMatch { range: 0..3 }, FindMatch { range: 10..13 }];
        // 选中 "foo" (0..3) 按 Cmd+F 回填或增量键入 "f"->"fo"->"foo" 时，以 start=0 为锚点应稳停第 0 项
        assert_eq!(
            find_match_index_for_selection(&matches, 0..3, false),
            Some(0)
        );
        assert_eq!(
            find_match_index_for_selection(&matches, 0..2, false),
            Some(0)
        );
        // 显式「查找下一个」以 end=3 为锚点应推进到第 1 项 (10..13)
        assert_eq!(
            find_match_index_for_selection(&matches, 0..3, true),
            Some(1)
        );
        // 单次替换后选区折叠在替换末尾 (3..3)，refresh_find 仍能前进至后续匹配
        let after_replace = vec![FindMatch { range: 10..13 }];
        assert_eq!(
            find_match_index_for_selection(&after_replace, 3..3, false),
            Some(0)
        );
    }

    #[test]
    fn normalize_image_save_folder_trims_and_falls_back_to_default() {
        assert_eq!(normalize_image_save_folder(""), "./assets");
        assert_eq!(normalize_image_save_folder("   \t "), "./assets");
        assert_eq!(normalize_image_save_folder("  ./images  "), "./images");
        assert_eq!(
            normalize_image_save_folder(" ${filename}.assets "),
            "${filename}.assets"
        );
    }

    #[test]
    fn code_lang_picker_choice_guard_rejects_stale_doc_revision_or_readonly() {
        assert!(should_apply_code_lang_picker_choice(7, 42, 7, 42, false));
        // 切换文档后拒绝误写新文档
        assert!(!should_apply_code_lang_picker_choice(7, 42, 8, 42, false));
        // 文档经后台重载或编辑后 edit_revision 变化 -> 拒绝陈旧块索引写入
        assert!(!should_apply_code_lang_picker_choice(7, 42, 7, 43, false));
        // 大文件只读加载态 -> 拒绝写入
        assert!(!should_apply_code_lang_picker_choice(7, 42, 7, 42, true));
    }

    #[test]
    fn heading_level_picker_apply_guard_rejects_stale_doc_revision_or_loading() {
        assert!(should_apply_heading_level_picker_choice(
            42, 7, 42, 7, false
        ));
        // 切换标签页（doc_id 变化）必须拒绝
        assert!(!should_apply_heading_level_picker_choice(
            42, 7, 43, 7, false
        ));
        // 文档已被后台编辑或重载（edit_revision 变化）必须拒绝
        assert!(!should_apply_heading_level_picker_choice(
            42, 7, 42, 8, false
        ));
        // 大文件首屏只读加载态必须拒绝
        assert!(!should_apply_heading_level_picker_choice(
            42, 7, 42, 7, true
        ));
    }

    #[test]
    fn outline_drag_commit_guard_rejects_stale_doc_revision_loading_or_filtering() {
        assert!(should_commit_outline_drag(42, 7, 42, 7, false, false));
        // 切换文档后拒绝提交
        assert!(!should_commit_outline_drag(42, 7, 43, 7, false, false));
        // 文档修订号漂移（外部重载或编辑）后拒绝提交
        assert!(!should_commit_outline_drag(42, 7, 42, 8, false, false));
        // 大文件首屏只读加载态拒绝提交
        assert!(!should_commit_outline_drag(42, 7, 42, 7, true, false));
        // 大纲处于搜索过滤态拒绝提交
        assert!(!should_commit_outline_drag(42, 7, 42, 7, false, true));
    }

    #[test]
    fn find_refresh_suppression_skips_matching_replace_meta_once() {
        let replace_meta = DocumentChangeMeta {
            doc_id: 7,
            edit_revision: 12,
            dirty: true,
        };
        let other_meta = DocumentChangeMeta {
            doc_id: 7,
            edit_revision: 13,
            dirty: true,
        };

        // 匹配当次查找替换的元数据：跳过重复全量重搜并一次性消费抑制标记
        let mut suppressed = Some(replace_meta);
        assert!(!should_refresh_find_on_doc_change(
            true,
            &mut suppressed,
            replace_meta
        ));
        assert_eq!(suppressed, None);

        // 后续普通编辑即使同 doc_id 也不再被误抑制
        assert!(should_refresh_find_on_doc_change(
            true,
            &mut suppressed,
            other_meta
        ));

        // 修订号不一致的抑制标记会被清空且放行正常刷新
        let mut stale_suppressed = Some(replace_meta);
        assert!(should_refresh_find_on_doc_change(
            true,
            &mut stale_suppressed,
            other_meta
        ));
        assert_eq!(stale_suppressed, None);

        // 查找栏关闭时不刷新，并清理抑制标记避免残留
        let mut hidden_suppressed = Some(replace_meta);
        assert!(!should_refresh_find_on_doc_change(
            false,
            &mut hidden_suppressed,
            other_meta
        ));
        assert_eq!(hidden_suppressed, None);
    }
}
