//! `ZeroViewApp` 的 6 个域子状态、无头核心状态机、互斥模态框与纯函数 Esc 裁决机。

use crate::editor_view::{
    CodeLangPickerRequest, DocumentChangeMeta, EditorContextMenuRequest, HeadingLevelPickerRequest,
};
use crate::io_pool::{CancelToken, WatcherCmd};
use crate::text_input::SimpleTextInput;
use gpui::{
    Bounds, Context, Entity, FocusHandle, Hsla, Pixels, Point, SharedString,
    UniformListScrollHandle, Window, div, prelude::*, px,
};
use std::cell::Cell;
#[cfg(not(target_os = "macos"))]
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut, Range};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
pub use zeroview_core::QuickOpenCandidate;
use zeroview_core::{FindMatch, FindOptions, OutlineDropPosition};
use zeroview_workspace::{WatchMode, WorkspaceSearchOutcome, WorkspaceTree};

/// 非 macOS 平台自绘顶栏菜单分类。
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

/// 窗口级顶层弹出浮层（右键菜单、选择器、主题/字数气泡与非 macOS 顶栏菜单）。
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

/// 侧边栏文件树行内新建或重命名会话。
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

/// 删除文件或目录前的确认弹窗上下文。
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
pub(crate) enum SaveAfter {
    Nothing,
    CloseTab,
    CloseTabs(Vec<usize>),
    CloseWindow,
    Quit,
}

/// 文件树拖拽条目载荷。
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

/// 窗口级 Tooltip 视图。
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

/// 底部 Toast 通知载荷。
#[derive(Debug, Clone)]
pub struct ToastNotice {
    pub text: String,
    pub is_error: bool,
    pub created_at: Instant,
    pub duration: Duration,
}

/// 窗口级互斥模态弹窗：任意时刻至多存在一个激活模态，编译期杜绝多弹窗叠压。
#[derive(Clone, Debug)]
pub enum ActiveModal {
    ReloadConfirm(ReloadConfirm),
    CloseConfirm(CloseConfirm),
    DeleteConfirm(DeleteConfirm),
    About,
    Preferences {
        /// 偏好设置内展开的字体选择器；随偏好设置关闭自动销毁，杜绝残留。
        font_picker: Option<FontPickTarget>,
    },
    QuickOpen,
}

/// 渲染帧首统一下发的单一焦点目标（合并原 `pending_focus_editor` 与 `pending_focus_input`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingFocusTarget {
    Editor,
    Find,
    Replace,
    CodeLangPicker,
    HeadingLevelPicker,
}

/// Esc 按键触发时的窗口态只读快照。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct EscapeContext {
    pub has_outline_drag: bool,
    pub has_editor_block_drag: bool,
    pub modal_kind: Option<ModalEscapeKind>,
    pub has_popover: bool,
    pub has_sidebar_inline_edit: bool,
    pub find_bar_visible: bool,
    pub sidebar_input_focused: bool,
}

/// 模态框在 Esc 裁决中的分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModalEscapeKind {
    PreferencesWithFontPicker,
    QuickOpen,
    OtherModal,
}

/// Esc 裁决输出动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EscapeAction {
    CancelOutlineDrag,
    CancelEditorBlockDrag,
    CloseFontPicker,
    CloseQuickOpen,
    CloseModal,
    DismissPopover,
    CancelSidebarInlineEdit,
    CloseFindBar,
    FocusEditorFromSidebarInput,
    ClearEditorActiveModes,
}

/// 纯函数 Esc 层叠关闭裁决机：严格按 10 级优先级返回当前应执行的唯一收口动作。
pub(crate) fn decide_escape_action(ctx: EscapeContext) -> EscapeAction {
    if ctx.has_outline_drag {
        EscapeAction::CancelOutlineDrag
    } else if ctx.has_editor_block_drag {
        EscapeAction::CancelEditorBlockDrag
    } else if let Some(kind) = ctx.modal_kind {
        match kind {
            ModalEscapeKind::PreferencesWithFontPicker => EscapeAction::CloseFontPicker,
            ModalEscapeKind::QuickOpen => EscapeAction::CloseQuickOpen,
            ModalEscapeKind::OtherModal => EscapeAction::CloseModal,
        }
    } else if ctx.has_popover {
        EscapeAction::DismissPopover
    } else if ctx.has_sidebar_inline_edit {
        EscapeAction::CancelSidebarInlineEdit
    } else if ctx.find_bar_visible {
        EscapeAction::CloseFindBar
    } else if ctx.sidebar_input_focused {
        EscapeAction::FocusEditorFromSidebarInput
    } else {
        EscapeAction::ClearEditorActiveModes
    }
}

/// 域子状态 1：工作区目录树、文件系统监听、外部同步与文档 I/O 在飞追踪状态。
pub(crate) struct WorkspaceSyncState {
    pub(crate) tree: WorkspaceTree,
    /// 发往后台文件系统监听服务线程的指令通道。
    pub(crate) watcher_tx: smol::channel::Sender<WatcherCmd>,
    pub(crate) watcher_mode: WatchMode,
    pub(crate) watcher_generation: u64,
    pub(crate) is_remote: bool,
    pub(crate) tree_scan_in_flight: bool,
    pub(crate) tree_scan_pending: bool,
    pub(crate) tree_scan_generation: u64,
    pub(crate) last_tree_reconcile_at: Instant,
    pub(crate) last_tree_scan_duration: Duration,
    pub(crate) doc_sync_in_flight: bool,
    pub(crate) last_doc_sync_at: Instant,
    pub(crate) last_doc_sync_duration: Duration,
    /// 按 `doc.id` 缓存其所在文件系统是否为远程挂载盘，避免主线程查询。
    pub(crate) doc_remote_flags: HashMap<u64, bool>,
    /// 正在异步写盘中的文档 id，防止并发重复保存及外部变更误报。
    pub(crate) saving_doc_ids: HashSet<u64>,
    /// 正在异步从磁盘强制重载中的文档 id，防止重入及写盘竞态。
    pub(crate) reloading_doc_ids: HashSet<u64>,
    /// 正在异步打开中的文件路径，防止双击/连点重复打开。
    pub(crate) opening_paths: HashSet<PathBuf>,
    /// 大文件两阶段加载的在飞取消令牌（按 `doc.id` 索引），关闭标签页或强制重载时立即中止后台读盘/解析。
    pub(crate) staged_load_cancels: HashMap<u64, CancelToken>,
}

impl WorkspaceSyncState {
    pub(crate) fn new(watcher_tx: smol::channel::Sender<WatcherCmd>) -> Self {
        let now = Instant::now();
        Self {
            tree: WorkspaceTree::default(),
            watcher_tx,
            watcher_mode: WatchMode::PollingOnly,
            watcher_generation: 0,
            is_remote: false,
            tree_scan_in_flight: false,
            tree_scan_pending: false,
            tree_scan_generation: 0,
            last_tree_reconcile_at: now,
            last_tree_scan_duration: Duration::ZERO,
            doc_sync_in_flight: false,
            last_doc_sync_at: now,
            last_doc_sync_duration: Duration::ZERO,
            doc_remote_flags: HashMap::new(),
            saving_doc_ids: HashSet::new(),
            reloading_doc_ids: HashSet::new(),
            opening_paths: HashSet::new(),
            staged_load_cancels: HashMap::new(),
        }
    }

    /// 中止并移除指定文档在飞的两阶段大文件加载令牌。
    pub(crate) fn cancel_staged_load(&mut self, doc_id: u64) {
        if let Some(cancel) = self.staged_load_cancels.remove(&doc_id) {
            cancel.cancel();
        }
    }

    /// 关闭标签页或删除文件后统一清理该文档的所有工作区追踪集合与在飞加载令牌。
    pub(crate) fn clear_doc_tracking(&mut self, doc_id: u64) {
        self.doc_remote_flags.remove(&doc_id);
        self.saving_doc_ids.remove(&doc_id);
        self.reloading_doc_ids.remove(&doc_id);
        self.cancel_staged_load(doc_id);
    }
}

/// 查找/替换条的无头核心状态机。
#[derive(Debug, Default)]
pub(crate) struct FindBarCore {
    pub(crate) visible: bool,
    pub(crate) show_replace_row: bool,
    pub(crate) options: FindOptions,
    pub(crate) matches: Vec<FindMatch>,
    pub(crate) current_idx: Option<usize>,
    pub(crate) error: Option<String>,
    /// 异步全文搜索代际号，每次输入变更或清空时递增以丢弃过期后台结果。
    pub(crate) generation: u64,
    /// 查找替换主动改写文档后记录本次变更元数据，避免 `DocumentChanged` 订阅重复全量重搜或冲掉原地偏移更新。
    pub(crate) suppress_refresh_change: Option<DocumentChangeMeta>,
}

impl FindBarCore {
    /// 关闭查找条，并同步清空错误提示、匹配结果与替换刷新抑制标记。
    pub(crate) fn close(&mut self) {
        self.visible = false;
        self.error = None;
        self.matches.clear();
        self.current_idx = None;
        self.suppress_refresh_change = None;
    }

    /// 递增异步搜索代际号并返回最新代际值。
    pub(crate) fn bump_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// 清空当前高亮匹配集与选中索引。
    pub(crate) fn clear_matches(&mut self) {
        self.matches.clear();
        self.current_idx = None;
    }
}

/// 域子状态 2：当前文档内查找与替换浮条状态。
pub(crate) struct FindBarState {
    pub(crate) core: FindBarCore,
    pub(crate) find_input: Entity<SimpleTextInput>,
    pub(crate) replace_input: Entity<SimpleTextInput>,
}

impl FindBarState {
    pub(crate) fn new(
        find_input: Entity<SimpleTextInput>,
        replace_input: Entity<SimpleTextInput>,
    ) -> Self {
        Self {
            core: FindBarCore::default(),
            find_input,
            replace_input,
        }
    }
}

impl Deref for FindBarState {
    type Target = FindBarCore;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl DerefMut for FindBarState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

/// Quick Open 快速打开弹窗的无头索引与筛选核心状态机。
#[derive(Debug, Default)]
pub(crate) struct QuickOpenCore {
    pub(crate) root: Option<PathBuf>,
    pub(crate) files: Vec<PathBuf>,
    pub(crate) indexing: bool,
    pub(crate) generation: u64,
    /// Quick Open 在飞后台扫描取消令牌（关闭弹窗或切换工作区时协作中止遍历）。
    pub(crate) cancel: Option<CancelToken>,
    pub(crate) selected: usize,
    pub(crate) candidates: Vec<QuickOpenCandidate>,
}

impl QuickOpenCore {
    /// 中止在飞的后台文件扫描并递增代际号；若未完成扫描则重置 `root` 以便下次重扫。
    pub(crate) fn cancel_scan(&mut self) {
        if self.indexing || self.cancel.is_some() {
            self.root = None;
        }
        self.indexing = false;
        self.generation = self.generation.wrapping_add(1);
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
    }

    /// 切换工作区时完全重置索引缓存与选中状态，并中止旧扫描。
    pub(crate) fn reset_index(&mut self) {
        self.root = None;
        self.files.clear();
        self.candidates.clear();
        self.selected = 0;
        self.cancel_scan();
    }
}

/// 域子状态 3：Quick Open 弹窗状态。
pub(crate) struct QuickOpenState {
    pub(crate) core: QuickOpenCore,
    pub(crate) input: Entity<SimpleTextInput>,
    pub(crate) scroll: UniformListScrollHandle,
}

impl QuickOpenState {
    pub(crate) fn new(input: Entity<SimpleTextInput>) -> Self {
        Self {
            core: QuickOpenCore::default(),
            input,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

impl Deref for QuickOpenState {
    type Target = QuickOpenCore;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl DerefMut for QuickOpenState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

/// 工作区全局搜索的无头核心状态机（同时为未来跨文件批量替换预留状态域边界）。
#[derive(Debug, Default)]
pub(crate) struct GlobalSearchCore {
    pub(crate) options: FindOptions,
    pub(crate) error: Option<String>,
    pub(crate) outcome: Option<WorkspaceSearchOutcome>,
    pub(crate) in_flight: bool,
    pub(crate) generation: u64,
    pub(crate) cancel: Option<CancelToken>,
    pub(crate) collapsed_files: HashSet<PathBuf>,
    /// 跨文件跳转尚未完成打开/二阶段加载时的待跳字节区间。
    pub(crate) pending_jump_by_path: HashMap<PathBuf, Range<usize>>,
    pub(crate) pending_jump_by_doc_id: HashMap<u64, Range<usize>>,
}

impl GlobalSearchCore {
    /// 中止当前在飞的后台全文搜索，递增代际号并复位 `in_flight`。
    pub(crate) fn cancel_search(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = false;
    }

    /// 发起新一轮搜索：先取消旧令牌，再生成新代际号与新取消令牌。
    pub(crate) fn begin_search(&mut self) -> (u64, CancelToken) {
        self.cancel_search();
        self.error = None;
        self.in_flight = true;
        let cancel = CancelToken::new();
        self.cancel = Some(cancel.clone());
        (self.generation, cancel)
    }

    /// 切换工作区时中止在飞搜索并清空历史结果与折叠记录。
    pub(crate) fn reset_results(&mut self) {
        self.cancel_search();
        self.error = None;
        self.outcome = None;
        self.collapsed_files.clear();
    }

    /// 清理指定文档挂起的跨文件延迟跳转区间。
    pub(crate) fn clear_pending_jump_for_doc(&mut self, doc_id: u64) {
        self.pending_jump_by_doc_id.remove(&doc_id);
    }
}

/// 域子状态 4：侧边栏「搜索」页签全量状态。
pub(crate) struct GlobalSearchState {
    pub(crate) core: GlobalSearchCore,
    pub(crate) input: Entity<SimpleTextInput>,
    pub(crate) scroll: UniformListScrollHandle,
}

impl GlobalSearchState {
    pub(crate) fn new(input: Entity<SimpleTextInput>) -> Self {
        Self {
            core: GlobalSearchCore::default(),
            input,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

impl Deref for GlobalSearchState {
    type Target = GlobalSearchCore;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl DerefMut for GlobalSearchState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

/// 侧边栏「大纲」章节拖拽的无头状态机。
#[derive(Debug, Default)]
pub(crate) struct OutlineDragState {
    /// 正在进行中的大纲栏章节拖动会话。
    pub(crate) drag: Option<OutlineDrag>,
    /// 松手后的大纲行平滑落位过渡。
    pub(crate) settle: Option<OutlineSettle>,
    /// 大纲拖动挤压缓动、松手滑入与边缘自动滚动的下一帧回调是否已排期。
    pub(crate) frame_pending: bool,
    /// 激活拖动刚结束时抑制紧随其后的行点击跳转。
    pub(crate) suppress_click: bool,
}

impl OutlineDragState {
    /// 清理活跃的大纲拖动、松手落位过渡与点击抑制标记；
    /// 故意保留在途 `frame_pending`，防止已排期的 `on_next_frame` 回调尚未兑现时重入并发排帧。
    pub(crate) fn clear_active(&mut self) {
        self.drag = None;
        self.settle = None;
        self.suppress_click = false;
    }
}

/// 域子状态 5：侧边栏开关动画、宽度拖拽、文件树行内编辑与大纲拖拽状态。
pub(crate) struct SidebarUiState {
    /// 当前会话的侧栏开关状态。双击文件启动时为专注阅读而隐藏，
    /// 但不会覆盖配置里保存的侧栏偏好。
    pub(crate) open: bool,
    pub(crate) is_resizing: bool,
    pub(crate) resize_start_x: Pixels,
    pub(crate) resize_start_w: f32,
    pub(crate) anim_progress: f32,
    pub(crate) anim_start: f32,
    pub(crate) anim_target: f32,
    pub(crate) anim_started_at: Option<Instant>,
    pub(crate) inline_edit: Option<SidebarInlineEdit>,
    pub(crate) inline_input: Entity<SimpleTextInput>,
    pub(crate) inline_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(crate) hovered_tree_path: Option<PathBuf>,
    pub(crate) selected_tree_dir: Option<PathBuf>,
    pub(crate) files_scroll: UniformListScrollHandle,
    pub(crate) outline_scroll: UniformListScrollHandle,
    /// 侧边栏「大纲」标题筛选输入框。
    pub(crate) outline_filter_input: Entity<SimpleTextInput>,
    pub(crate) outline_drag: OutlineDragState,
}

impl SidebarUiState {
    pub(crate) fn new(
        open: bool,
        init_progress: f32,
        inline_input: Entity<SimpleTextInput>,
        outline_filter_input: Entity<SimpleTextInput>,
    ) -> Self {
        Self {
            open,
            is_resizing: false,
            resize_start_x: px(0.0),
            resize_start_w: 256.0,
            anim_progress: init_progress,
            anim_start: init_progress,
            anim_target: init_progress,
            anim_started_at: None,
            inline_edit: None,
            inline_input,
            inline_bounds: Rc::new(Cell::new(None)),
            hovered_tree_path: None,
            selected_tree_dir: None,
            files_scroll: UniformListScrollHandle::new(),
            outline_scroll: UniformListScrollHandle::new(),
            outline_filter_input,
            outline_drag: OutlineDragState::default(),
        }
    }
}

/// 窗口级浮层、互斥模态弹窗与单一焦点仲裁的无头核心状态机。
#[derive(Debug, Default)]
pub(crate) struct OverlayCore {
    pub(crate) modal: Option<ActiveModal>,
    pub(crate) popover: Option<ActivePopover>,
    pub(crate) pending_focus: Option<PendingFocusTarget>,
    pub(crate) toast: Option<ToastNotice>,
}

impl OverlayCore {
    /// 是否存在任一需要渲染遮罩层的激活模态弹窗或顶层气泡。
    pub(crate) fn has_active(&self) -> bool {
        self.modal.is_some() || self.popover.is_some()
    }

    /// 互斥打开新模态弹窗：先清空顶层 popover，再替换前一个模态并返回被替换的旧模态。
    pub(crate) fn open_modal(&mut self, modal: ActiveModal) -> Option<ActiveModal> {
        self.popover = None;
        self.modal.replace(modal)
    }

    /// 关闭当前激活模态弹窗并返回被关闭的模态。
    pub(crate) fn close_modal(&mut self) -> Option<ActiveModal> {
        self.modal.take()
    }

    /// 返回当前偏好设置内展开的字体选择器目标；若当前模态不是偏好设置则返回 `None`。
    pub(crate) fn font_picker(&self) -> Option<FontPickTarget> {
        match &self.modal {
            Some(ActiveModal::Preferences { font_picker }) => *font_picker,
            _ => None,
        }
    }

    /// 更新当前偏好设置内的字体选择器目标（仅当激活模态为 `Preferences` 时生效）。
    pub(crate) fn set_font_picker(&mut self, target: Option<FontPickTarget>) {
        if let Some(ActiveModal::Preferences { font_picker }) = &mut self.modal {
            *font_picker = target;
        }
    }

    /// 请求下一帧渲染首部聚焦目标（单一槽位，自动覆盖旧目标）。
    pub(crate) fn request_focus(&mut self, target: PendingFocusTarget) {
        self.pending_focus = Some(target);
    }

    /// 取出并消费待聚焦目标。
    pub(crate) fn take_pending_focus(&mut self) -> Option<PendingFocusTarget> {
        self.pending_focus.take()
    }

    /// 仅当当前挂起焦点与指定目标一致时才清除，避免误伤其他挂起目标。
    pub(crate) fn clear_focus_if(&mut self, target: PendingFocusTarget) {
        if self.pending_focus == Some(target) {
            self.pending_focus = None;
        }
    }

    /// 返回当前激活模态在 Esc 裁决机中的分类。
    pub(crate) fn modal_escape_kind(&self) -> Option<ModalEscapeKind> {
        match self.modal.as_ref()? {
            ActiveModal::Preferences {
                font_picker: Some(_),
            } => Some(ModalEscapeKind::PreferencesWithFontPicker),
            ActiveModal::QuickOpen => Some(ModalEscapeKind::QuickOpen),
            ActiveModal::ReloadConfirm(_)
            | ActiveModal::CloseConfirm(_)
            | ActiveModal::DeleteConfirm(_)
            | ActiveModal::About
            | ActiveModal::Preferences { font_picker: None } => Some(ModalEscapeKind::OtherModal),
        }
    }

    pub(crate) fn is_preferences_open(&self) -> bool {
        matches!(self.modal, Some(ActiveModal::Preferences { .. }))
    }

    pub(crate) fn is_quick_open(&self) -> bool {
        matches!(self.modal, Some(ActiveModal::QuickOpen))
    }

    pub(crate) fn is_about_open(&self) -> bool {
        matches!(self.modal, Some(ActiveModal::About))
    }

    pub(crate) fn is_close_confirm_open(&self) -> bool {
        matches!(self.modal, Some(ActiveModal::CloseConfirm(_)))
    }

    pub(crate) fn reload_confirm(&self) -> Option<&ReloadConfirm> {
        match &self.modal {
            Some(ActiveModal::ReloadConfirm(c)) => Some(c),
            _ => None,
        }
    }

    pub(crate) fn delete_confirm(&self) -> Option<&DeleteConfirm> {
        match &self.modal {
            Some(ActiveModal::DeleteConfirm(c)) => Some(c),
            _ => None,
        }
    }

    pub(crate) fn close_confirm(&self) -> Option<&CloseConfirm> {
        match &self.modal {
            Some(ActiveModal::CloseConfirm(c)) => Some(c),
            _ => None,
        }
    }
}

/// 域子状态 6：顶层浮层、互斥模态弹窗、焦点挂起与选择器输入控件状态。
pub(crate) struct OverlayState {
    pub(crate) core: OverlayCore,
    /// 字体选择器的搜索过滤输入。
    pub(crate) font_filter_input: Entity<SimpleTextInput>,
    /// 偏好设置中的图片保存目录输入框。
    pub(crate) image_folder_input: Entity<SimpleTextInput>,
    /// 代码块语言下拉选择器的搜索输入框（启用上下键导航）。
    pub(crate) code_lang_input: Entity<SimpleTextInput>,
    /// 代码块语言下拉选择器当前键盘高亮项索引。
    pub(crate) code_lang_selected: usize,
    /// 代码块语言下拉选择器虚拟列表滚动句柄。
    pub(crate) code_lang_scroll: UniformListScrollHandle,
    /// 标题级别选择器的焦点句柄，用于承接 `1–6`/`0`/`↑`/`↓`/`Enter`/`Space` 键盘快选。
    pub(crate) heading_picker_focus: FocusHandle,
    /// 标题级别选择器当前键盘高亮项索引。
    pub(crate) heading_picker_selected: usize,
    #[cfg(not(target_os = "macos"))]
    pub(crate) top_menu_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
}

impl OverlayState {
    pub(crate) fn new(
        font_filter_input: Entity<SimpleTextInput>,
        image_folder_input: Entity<SimpleTextInput>,
        code_lang_input: Entity<SimpleTextInput>,
        heading_picker_focus: FocusHandle,
    ) -> Self {
        Self {
            core: OverlayCore::default(),
            font_filter_input,
            image_folder_input,
            code_lang_input,
            code_lang_selected: 0,
            code_lang_scroll: UniformListScrollHandle::new(),
            heading_picker_focus,
            heading_picker_selected: 0,
            #[cfg(not(target_os = "macos"))]
            top_menu_bounds: Rc::new(RefCell::new(Vec::new())),
        }
    }
}

impl Deref for OverlayState {
    type Target = OverlayCore;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl DerefMut for OverlayState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_view::DocumentChangeMeta;
    use crate::io_pool::CancelToken;

    #[test]
    fn overlay_core_enforces_modal_mutual_exclusion_and_clears_popover_and_font_picker() {
        let mut core = OverlayCore::default();
        assert!(!core.has_active());

        core.popover = Some(ActivePopover::WordCount);
        assert!(core.has_active());

        let prev = core.open_modal(ActiveModal::Preferences {
            font_picker: Some(FontPickTarget::Body),
        });
        assert!(prev.is_none());
        assert!(core.popover.is_none(), "打开模态框时必须清空顶层 popover");
        assert_eq!(core.font_picker(), Some(FontPickTarget::Body));
        assert_eq!(
            core.modal_escape_kind(),
            Some(ModalEscapeKind::PreferencesWithFontPicker)
        );

        // 打开另一个模态框时必须互斥替换前一个模态，并自动销毁旧偏好设置中的 font_picker。
        let prev2 = core.open_modal(ActiveModal::About);
        assert!(matches!(prev2, Some(ActiveModal::Preferences { .. })));
        assert!(core.is_about_open());
        assert!(!core.is_preferences_open());
        assert_eq!(core.font_picker(), None);
        assert_eq!(core.modal_escape_kind(), Some(ModalEscapeKind::OtherModal));

        let closed = core.close_modal();
        assert!(matches!(closed, Some(ActiveModal::About)));
        assert!(!core.has_active());
    }

    #[test]
    fn overlay_core_pending_focus_is_single_target_and_clears_selectively() {
        let mut core = OverlayCore::default();
        core.request_focus(PendingFocusTarget::Editor);
        core.request_focus(PendingFocusTarget::Find);
        assert_eq!(core.pending_focus, Some(PendingFocusTarget::Find));

        core.clear_focus_if(PendingFocusTarget::Replace);
        assert_eq!(core.pending_focus, Some(PendingFocusTarget::Find));

        core.clear_focus_if(PendingFocusTarget::Find);
        assert_eq!(core.pending_focus, None);

        core.request_focus(PendingFocusTarget::CodeLangPicker);
        assert_eq!(
            core.take_pending_focus(),
            Some(PendingFocusTarget::CodeLangPicker)
        );
        assert_eq!(core.take_pending_focus(), None);
    }

    #[test]
    fn decide_escape_action_follows_strict_ten_level_priority() {
        let all = EscapeContext {
            has_outline_drag: true,
            has_editor_block_drag: true,
            modal_kind: Some(ModalEscapeKind::PreferencesWithFontPicker),
            has_popover: true,
            has_sidebar_inline_edit: true,
            find_bar_visible: true,
            sidebar_input_focused: true,
        };
        assert_eq!(decide_escape_action(all), EscapeAction::CancelOutlineDrag);
        assert_eq!(
            decide_escape_action(EscapeContext {
                has_outline_drag: false,
                ..all
            }),
            EscapeAction::CancelEditorBlockDrag
        );
        assert_eq!(
            decide_escape_action(EscapeContext {
                has_outline_drag: false,
                has_editor_block_drag: false,
                ..all
            }),
            EscapeAction::CloseFontPicker
        );
        assert_eq!(
            decide_escape_action(EscapeContext {
                has_outline_drag: false,
                has_editor_block_drag: false,
                modal_kind: Some(ModalEscapeKind::QuickOpen),
                ..all
            }),
            EscapeAction::CloseQuickOpen
        );
        assert_eq!(
            decide_escape_action(EscapeContext {
                has_outline_drag: false,
                has_editor_block_drag: false,
                modal_kind: Some(ModalEscapeKind::OtherModal),
                ..all
            }),
            EscapeAction::CloseModal
        );
        assert_eq!(
            decide_escape_action(EscapeContext {
                has_outline_drag: false,
                has_editor_block_drag: false,
                modal_kind: None,
                ..all
            }),
            EscapeAction::DismissPopover
        );
        assert_eq!(
            decide_escape_action(EscapeContext {
                has_outline_drag: false,
                has_editor_block_drag: false,
                modal_kind: None,
                has_popover: false,
                ..all
            }),
            EscapeAction::CancelSidebarInlineEdit
        );
        assert_eq!(
            decide_escape_action(EscapeContext {
                has_outline_drag: false,
                has_editor_block_drag: false,
                modal_kind: None,
                has_popover: false,
                has_sidebar_inline_edit: false,
                ..all
            }),
            EscapeAction::CloseFindBar
        );
        assert_eq!(
            decide_escape_action(EscapeContext {
                has_outline_drag: false,
                has_editor_block_drag: false,
                modal_kind: None,
                has_popover: false,
                has_sidebar_inline_edit: false,
                find_bar_visible: false,
                ..all
            }),
            EscapeAction::FocusEditorFromSidebarInput
        );
        assert_eq!(
            decide_escape_action(EscapeContext::default()),
            EscapeAction::ClearEditorActiveModes
        );
    }

    #[test]
    fn search_and_quick_open_cores_cancel_tokens_and_reset_cleanly() {
        let mut qo = QuickOpenCore::default();
        let tok = CancelToken::new();
        qo.indexing = true;
        qo.cancel = Some(tok.clone());
        let prev_gen = qo.generation;
        qo.cancel_scan();
        assert!(tok.is_cancelled());
        assert!(!qo.indexing);
        assert!(qo.cancel.is_none());
        assert!(qo.generation > prev_gen);

        let mut gs = GlobalSearchCore::default();
        let (gen1, tok1) = gs.begin_search();
        assert!(gs.in_flight);
        let (gen2, tok2) = gs.begin_search();
        assert!(tok1.is_cancelled(), "发起新一轮搜索必须中止旧令牌");
        assert!(!tok2.is_cancelled());
        assert!(gen2 > gen1);
        gs.cancel_search();
        assert!(tok2.is_cancelled());
        assert!(!gs.in_flight);

        let mut fb = FindBarCore {
            visible: true,
            error: Some("bad regex".to_string()),
            suppress_refresh_change: Some(DocumentChangeMeta {
                doc_id: 1,
                edit_revision: 2,
                dirty: true,
            }),
            ..Default::default()
        };
        fb.close();
        assert!(!fb.visible);
        assert!(fb.error.is_none());
        assert!(fb.suppress_refresh_change.is_none());
    }

    #[test]
    fn outline_drag_state_clear_active_preserves_in_flight_frame_pending() {
        let mut od = OutlineDragState {
            frame_pending: true,
            suppress_click: true,
            ..Default::default()
        };
        od.clear_active();
        assert!(
            od.frame_pending,
            "frame_pending 必须由 schedule_outline_drag_frames 独占管理，防止并发帧重入"
        );
        assert!(!od.suppress_click);
        assert!(od.drag.is_none());
        assert!(od.settle.is_none());
    }
}
