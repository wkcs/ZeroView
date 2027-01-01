//! `ZeroViewApp` 的 6 个域子状态、无头核心状态机、互斥模态框与纯函数 Esc 裁决机。

use crate::editor_view::{
    CodeLangPickerRequest, DocumentChangeMeta, EditorContextMenuRequest, HeadingLevelPickerRequest,
};
use crate::io_pool::{CancelToken, WatcherCmd};
use crate::text_input::SimpleTextInput;
use gpui::{Bounds, Entity, FocusHandle, Pixels, Point, UniformListScrollHandle};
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

/// 偏好设置左侧分类页签（固定弹窗尺寸内切换，避免长列表与布局跳动）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrefsTab {
    #[default]
    Typography,
    Editing,
    Media,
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
    Trash,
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

/// 当前计算出的有效大纲投放目标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutlineDropTarget {
    pub target_outline_idx: usize,
    pub gap_slot: usize,
    pub position: OutlineDropPosition,
    pub new_root_level: u8,
}

/// 正在进行中的大纲栏章节拖动会话。
#[derive(Clone, Debug)]
pub(crate) struct OutlineDrag {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub src_outline_idx: usize,
    pub src_subtree_end_idx: usize,
    pub src_level: u8,
    pub title: String,
    pub child_count: usize,
    pub press: Point<Pixels>,
    /// 指针相对被抓行顶沿的纵向偏移，保证悬浮条紧贴抓点不跳动。
    pub grab_offset_y: f32,
    pub pointer: Point<Pixels>,
    pub activated: bool,
    /// 起拖激活时冻结的折叠后拖动行快照（已将源子树自身可见子项收拢进悬浮条）。
    pub drag_rows: Vec<crate::sidebar::VisibleOutlineRow>,
    pub src_drag_row: usize,
    pub gap_slot: usize,
    pub target: Option<OutlineDropTarget>,
    /// 其余让位行的实时垂直缓动位移（按 `outline_index` 索引）。
    pub row_shifts: HashMap<usize, f32>,
}

/// 松手后的大纲行平滑落位过渡。
#[derive(Clone, Copy, Debug)]
pub(crate) struct OutlineSettle {
    pub doc_id: u64,
    pub outline_idx: usize,
    pub offset: f32,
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
    Shortcuts,
    Preferences {
        /// 偏好设置内展开的字体选择器；随偏好设置关闭自动销毁，杜绝残留。
        font_picker: Option<FontPickTarget>,
    },
    QuickOpen,
}

impl ActiveModal {
    /// 是否为需显式确认的破坏性/丢弃确认类模态（不可被查找快捷键绕过）。
    pub(crate) fn is_confirm(&self) -> bool {
        matches!(
            self,
            Self::ReloadConfirm(_) | Self::CloseConfirm(_) | Self::DeleteConfirm(_)
        )
    }
}

/// 全局动作面对当前模态框时的准入裁决结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModalActionGuard {
    /// 当前无激活模态，直接放行。
    Proceed,
    /// 当前为非确认类模态（About / Preferences / QuickOpen），需先关闭后再放行。
    CloseNonConfirmAndProceed,
    /// 当前为确认类模态（ReloadConfirm / CloseConfirm / DeleteConfirm），必须拦截。
    BlockConfirmModal,
}

/// 渲染帧首统一下发的单一焦点目标（合并原 `pending_focus_editor` 与 `pending_focus_input`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingFocusTarget {
    WindowBody,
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

/// 域子状态 1：工作区目录树、文件系统监听、外部同步与文档 I/O 在飞追踪状态。
pub(crate) struct WorkspaceSyncState {
    pub(crate) tree: WorkspaceTree,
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
    pub(crate) saving_doc_ids: HashSet<u64>,
    pub(crate) reloading_doc_ids: HashSet<u64>,
    pub(crate) opening_paths: HashSet<PathBuf>,
    /// 大文件两阶段加载的在飞取消令牌（按 `doc.id` 索引）。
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

    pub(crate) fn cancel_staged_load(&mut self, doc_id: u64) {
        if let Some(cancel) = self.staged_load_cancels.remove(&doc_id) {
            cancel.cancel();
        }
    }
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
    pub(crate) generation: u64,
    /// 查找替换主动改写文档后记录本次变更元数据，避免 `DocumentChanged` 重复全量重搜。
    pub(crate) suppress_refresh_change: Option<DocumentChangeMeta>,
}

impl FindBarCore {
    pub(crate) fn close(&mut self) {
        self.visible = false;
        self.error = None;
        self.matches.clear();
        self.current_idx = None;
        self.suppress_refresh_change = None;
    }
    pub(crate) fn bump_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }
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

/// Quick Open 快速打开弹窗的无头索引与筛选核心状态机。
#[derive(Debug, Default)]
pub(crate) struct QuickOpenCore {
    pub(crate) root: Option<PathBuf>,
    pub(crate) files: Vec<PathBuf>,
    pub(crate) indexing: bool,
    pub(crate) generation: u64,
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

/// 打开/切换文档后需要执行的待定跳转目标（全文搜索精确字节区间或跨文件 `#heading` 标题锚点）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PendingJumpTarget {
    ByteRange(Range<usize>),
    HeadingAnchor(String),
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
    pub(crate) pending_jump_by_path: HashMap<PathBuf, PendingJumpTarget>,
    pub(crate) pending_jump_by_doc_id: HashMap<u64, PendingJumpTarget>,
}

impl GlobalSearchCore {
    pub(crate) fn cancel_search(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = false;
    }
    pub(crate) fn begin_search(&mut self) -> (u64, CancelToken) {
        self.cancel_search();
        self.error = None;
        self.in_flight = true;
        let cancel = CancelToken::new();
        self.cancel = Some(cancel.clone());
        (self.generation, cancel)
    }
    pub(crate) fn reset_results(&mut self) {
        self.cancel_search();
        self.error = None;
        self.outcome = None;
        self.collapsed_files.clear();
    }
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

/// 侧边栏「大纲」章节拖拽的无头状态机。
#[derive(Debug, Default)]
pub(crate) struct OutlineDragState {
    pub(crate) drag: Option<OutlineDrag>,
    pub(crate) settle: Option<OutlineSettle>,
    pub(crate) frame_pending: bool,
    pub(crate) suppress_click: bool,
}

impl OutlineDragState {
    /// 清理活跃拖动与落位状态；故意保留在途 `frame_pending`，防止已排期的 `on_next_frame` 重入排帧。
    pub(crate) fn clear_active(&mut self) {
        self.drag = None;
        self.settle = None;
        self.suppress_click = false;
    }
}

/// 域子状态 5：侧边栏开关动画、宽度拖拽、文件树行内编辑与大纲拖拽状态。
pub(crate) struct SidebarUiState {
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
    pub(crate) outline_filter_input: Entity<SimpleTextInput>,
    pub(crate) outline_drag: OutlineDragState,
}

macro_rules! impl_modal_helpers {
    (flag: $($fn_name:ident => $pat:pat),* $(,)?) => {
        $(pub(crate) fn $fn_name(&self) -> bool { matches!(self.modal, Some($pat)) })*
    };
    (get: $($fn_name:ident, $variant:ident -> $ret:ty),* $(,)?) => {
        $(pub(crate) fn $fn_name(&self) -> Option<&$ret> {
            match &self.modal { Some(ActiveModal::$variant(c)) => Some(c), _ => None }
        })*
    };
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
    pub(crate) fn has_active(&self) -> bool {
        self.modal.is_some() || self.popover.is_some()
    }
    /// 互斥打开模态弹窗：清空顶层 popover、清理陈旧挂起焦点（无独立输入框的模态则请求主窗口焦点），并返回旧模态。
    pub(crate) fn open_modal(&mut self, modal: ActiveModal) -> Option<ActiveModal> {
        self.popover = None;
        let keeps_focus = matches!(
            modal,
            ActiveModal::QuickOpen
                | ActiveModal::Preferences {
                    font_picker: Some(_)
                }
        );
        self.pending_focus = (!keeps_focus).then_some(PendingFocusTarget::WindowBody);
        self.modal.replace(modal)
    }
    /// 关闭当前激活模态弹窗，并顺带清理未消费的 `WindowBody` 挂起焦点。
    pub(crate) fn close_modal(&mut self) -> Option<ActiveModal> {
        self.clear_focus_if(PendingFocusTarget::WindowBody);
        self.modal.take()
    }
    pub(crate) fn font_picker(&self) -> Option<FontPickTarget> {
        match &self.modal {
            Some(ActiveModal::Preferences { font_picker }) => *font_picker,
            _ => None,
        }
    }
    pub(crate) fn set_font_picker(&mut self, target: Option<FontPickTarget>) {
        if let Some(ActiveModal::Preferences { font_picker }) = &mut self.modal {
            *font_picker = target;
        }
    }
    pub(crate) fn request_focus(&mut self, target: PendingFocusTarget) {
        self.pending_focus = Some(target);
    }
    pub(crate) fn take_pending_focus(&mut self) -> Option<PendingFocusTarget> {
        self.pending_focus.take()
    }
    pub(crate) fn clear_focus_if(&mut self, target: PendingFocusTarget) {
        if self.pending_focus == Some(target) {
            self.pending_focus = None;
        }
    }
    pub(crate) fn modal_escape_kind(&self) -> Option<ModalEscapeKind> {
        match self.modal.as_ref()? {
            ActiveModal::Preferences {
                font_picker: Some(_),
            } => Some(ModalEscapeKind::PreferencesWithFontPicker),
            ActiveModal::QuickOpen => Some(ModalEscapeKind::QuickOpen),
            _ => Some(ModalEscapeKind::OtherModal),
        }
    }
    pub(crate) fn is_confirm_modal(&self) -> bool {
        self.modal.as_ref().is_some_and(ActiveModal::is_confirm)
    }
    pub(crate) fn modal_action_guard(&self) -> ModalActionGuard {
        match &self.modal {
            None => ModalActionGuard::Proceed,
            Some(modal) if modal.is_confirm() => ModalActionGuard::BlockConfirmModal,
            Some(_) => ModalActionGuard::CloseNonConfirmAndProceed,
        }
    }
    /// 仅当无激活模态/浮层且查找栏未打开时请求焦点归还编辑器，避免异步完成覆盖 `WindowBody` 或抢夺查找框焦点。
    pub(crate) fn request_editor_focus_if_idle(&mut self, find_visible: bool) -> bool {
        if !self.has_active() && !find_visible {
            self.request_focus(PendingFocusTarget::Editor);
            true
        } else {
            false
        }
    }
    impl_modal_helpers!(
        flag:
        is_preferences_open => ActiveModal::Preferences { .. },
        is_quick_open => ActiveModal::QuickOpen,
        is_about_open => ActiveModal::About,
        is_shortcuts_open => ActiveModal::Shortcuts,
        is_close_confirm_open => ActiveModal::CloseConfirm(_),
    );
    impl_modal_helpers!(
        get:
        reload_confirm, ReloadConfirm -> ReloadConfirm,
        delete_confirm, DeleteConfirm -> DeleteConfirm,
        close_confirm, CloseConfirm -> CloseConfirm,
    );
}

/// 域子状态 6：顶层浮层、互斥模态弹窗、焦点挂起与选择器输入控件状态。
pub(crate) struct OverlayState {
    pub(crate) core: OverlayCore,
    pub(crate) prefs_tab: PrefsTab,
    pub(crate) about_tab: usize,
    pub(crate) font_filter_input: Entity<SimpleTextInput>,
    pub(crate) image_folder_input: Entity<SimpleTextInput>,
    pub(crate) image_upload_endpoint_input: Entity<SimpleTextInput>,
    pub(crate) image_upload_command_input: Entity<SimpleTextInput>,
    pub(crate) code_lang_input: Entity<SimpleTextInput>,
    pub(crate) code_lang_selected: usize,
    pub(crate) code_lang_scroll: UniformListScrollHandle,
    pub(crate) heading_picker_focus: FocusHandle,
    pub(crate) heading_picker_selected: usize,
    #[cfg(not(target_os = "macos"))]
    pub(crate) top_menu_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
}

impl OverlayState {
    pub(crate) fn new(
        font_filter_input: Entity<SimpleTextInput>,
        image_folder_input: Entity<SimpleTextInput>,
        image_upload_endpoint_input: Entity<SimpleTextInput>,
        image_upload_command_input: Entity<SimpleTextInput>,
        code_lang_input: Entity<SimpleTextInput>,
        heading_picker_focus: FocusHandle,
    ) -> Self {
        Self {
            core: OverlayCore::default(),
            prefs_tab: PrefsTab::Typography,
            about_tab: 0,
            font_filter_input,
            image_folder_input,
            image_upload_endpoint_input,
            image_upload_command_input,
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

macro_rules! impl_core_deref {
    ($($state:ty => $core:ty),* $(,)?) => {
        $(
            impl Deref for $state {
                type Target = $core;
                fn deref(&self) -> &Self::Target { &self.core }
            }
            impl DerefMut for $state {
                fn deref_mut(&mut self) -> &mut Self::Target { &mut self.core }
            }
        )*
    };
}

impl_core_deref!(
    FindBarState => FindBarCore,
    QuickOpenState => QuickOpenCore,
    GlobalSearchState => GlobalSearchCore,
    OverlayState => OverlayCore,
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_view::DocumentChangeMeta;
    use crate::io_pool::CancelToken;

    #[test]
    fn overlay_core_enforces_modal_mutual_exclusion_and_clears_popover_and_font_picker() {
        let mut c = OverlayCore::default();
        assert!(!c.has_active() && !c.is_confirm_modal());
        c.popover = Some(ActivePopover::WordCount);
        c.request_focus(PendingFocusTarget::Editor);
        assert!(c.has_active());

        let prefs = ActiveModal::Preferences {
            font_picker: Some(FontPickTarget::Body),
        };
        assert!(c.open_modal(prefs).is_none());
        assert!(c.popover.is_none() && c.pending_focus.is_none() && !c.is_confirm_modal());
        assert_eq!(c.font_picker(), Some(FontPickTarget::Body));
        let esc = c.modal_escape_kind();
        assert_eq!(esc, Some(ModalEscapeKind::PreferencesWithFontPicker));

        // 无独立输入框的模态框打开时清理旧挂起焦点并请求 WindowBody，同时互斥替换旧模态。
        c.request_focus(PendingFocusTarget::Find);
        let prev = c.open_modal(ActiveModal::About);
        assert!(matches!(prev, Some(ActiveModal::Preferences { .. })));
        assert!(c.is_about_open() && !c.is_preferences_open() && !c.is_confirm_modal());
        assert_eq!(c.font_picker(), None);
        assert_eq!(c.pending_focus, Some(PendingFocusTarget::WindowBody));
        assert_eq!(c.modal_escape_kind(), Some(ModalEscapeKind::OtherModal));

        let _ = c.open_modal(ActiveModal::QuickOpen);
        assert_eq!(c.pending_focus, None);
        let r = ReloadConfirm {
            doc_id: 1,
            title: "a".into(),
            path: "a.md".into(),
        };
        let confirm = ActiveModal::ReloadConfirm(r);
        assert!(confirm.is_confirm() && c.open_modal(confirm).is_some() && c.is_confirm_modal());
        assert_eq!(c.pending_focus, Some(PendingFocusTarget::WindowBody));

        let closed = c.close_modal();
        assert!(matches!(closed, Some(ActiveModal::ReloadConfirm(_))));
        assert!(!c.has_active() && c.pending_focus.is_none());
    }

    #[test]
    fn overlay_core_is_confirm_modal_and_action_guard_cover_all_six_variants() {
        let mut c = OverlayCore::default();
        assert!(!c.is_confirm_modal());
        assert_eq!(c.modal_action_guard(), ModalActionGuard::Proceed);

        let confirm_variants = [
            ActiveModal::ReloadConfirm(ReloadConfirm {
                doc_id: 1,
                title: "a.md".into(),
                path: "a.md".into(),
            }),
            ActiveModal::CloseConfirm(CloseConfirm {
                scope: CloseScope::Tab(0),
                titles: vec!["a.md".into()],
            }),
            ActiveModal::DeleteConfirm(DeleteConfirm {
                path: "a.md".into(),
                name: "a.md".into(),
                is_dir: false,
                has_dirty_tab: false,
                mode: DeleteConfirmMode::Trash,
            }),
        ];
        for modal in confirm_variants {
            let _ = c.open_modal(modal);
            assert!(c.is_confirm_modal());
            assert_eq!(c.modal_action_guard(), ModalActionGuard::BlockConfirmModal);
        }

        let non_confirm_variants = [
            ActiveModal::About,
            ActiveModal::Shortcuts,
            ActiveModal::Preferences { font_picker: None },
            ActiveModal::Preferences {
                font_picker: Some(FontPickTarget::Body),
            },
            ActiveModal::QuickOpen,
        ];
        for modal in non_confirm_variants {
            let _ = c.open_modal(modal);
            assert!(!c.is_confirm_modal());
            assert_eq!(
                c.modal_action_guard(),
                ModalActionGuard::CloseNonConfirmAndProceed
            );
        }
    }

    #[test]
    fn overlay_core_request_editor_focus_if_idle_guards_modal_popover_and_find_bar() {
        let mut c = OverlayCore::default();

        // 确认弹窗开启时会挂起 WindowBody 焦点，异步收尾不可覆盖它。
        let _ = c.open_modal(ActiveModal::DeleteConfirm(DeleteConfirm {
            path: "a.md".into(),
            name: "a.md".into(),
            is_dir: false,
            has_dirty_tab: true,
            mode: DeleteConfirmMode::Trash,
        }));
        assert!(!c.request_editor_focus_if_idle(false));
        assert_eq!(c.pending_focus, Some(PendingFocusTarget::WindowBody));

        // 切换到 QuickOpen（keeps_focus = true，pending_focus = None）也不应抢回编辑器焦点。
        let _ = c.open_modal(ActiveModal::QuickOpen);
        assert!(!c.request_editor_focus_if_idle(false));
        assert_eq!(c.pending_focus, None);
        let _ = c.close_modal();
        let _ = c.take_pending_focus();

        // 存在弹出浮层或查找栏可见时，不可抢夺查找框或浮层焦点。
        c.popover = Some(ActivePopover::WordCount);
        assert!(!c.request_editor_focus_if_idle(false));
        assert_eq!(c.pending_focus, None);
        c.popover = None;

        c.request_focus(PendingFocusTarget::Find);
        assert!(!c.request_editor_focus_if_idle(true));
        assert_eq!(c.pending_focus, Some(PendingFocusTarget::Find));
        let _ = c.take_pending_focus();

        // 仅当无任何浮层/模态且查找栏关闭时，才请求归还编辑器焦点。
        assert!(c.request_editor_focus_if_idle(false));
        assert_eq!(c.pending_focus, Some(PendingFocusTarget::Editor));
    }

    #[test]
    fn overlay_core_pending_focus_is_single_target_and_clears_selectively() {
        let mut c = OverlayCore::default();
        c.request_focus(PendingFocusTarget::Editor);
        c.request_focus(PendingFocusTarget::Find);
        assert_eq!(c.pending_focus, Some(PendingFocusTarget::Find));
        c.clear_focus_if(PendingFocusTarget::Replace);
        assert_eq!(c.pending_focus, Some(PendingFocusTarget::Find));
        c.clear_focus_if(PendingFocusTarget::Find);
        assert_eq!(c.pending_focus, None);
        c.request_focus(PendingFocusTarget::CodeLangPicker);
        let taken = c.take_pending_focus();
        assert_eq!(taken, Some(PendingFocusTarget::CodeLangPicker));
        assert_eq!(c.take_pending_focus(), None);
    }

    #[test]
    fn decide_escape_action_follows_strict_ten_level_priority() {
        let d = decide_escape_action;
        let mut ctx = EscapeContext {
            has_outline_drag: true,
            has_editor_block_drag: true,
            modal_kind: Some(ModalEscapeKind::PreferencesWithFontPicker),
            has_popover: true,
            has_sidebar_inline_edit: true,
            find_bar_visible: true,
            sidebar_input_focused: true,
        };
        assert_eq!(d(ctx), EscapeAction::CancelOutlineDrag);
        ctx.has_outline_drag = false;
        assert_eq!(d(ctx), EscapeAction::CancelEditorBlockDrag);
        ctx.has_editor_block_drag = false;
        assert_eq!(d(ctx), EscapeAction::CloseFontPicker);
        ctx.modal_kind = Some(ModalEscapeKind::QuickOpen);
        assert_eq!(d(ctx), EscapeAction::CloseQuickOpen);
        ctx.modal_kind = Some(ModalEscapeKind::OtherModal);
        assert_eq!(d(ctx), EscapeAction::CloseModal);
        ctx.modal_kind = None;
        assert_eq!(d(ctx), EscapeAction::DismissPopover);
        ctx.has_popover = false;
        assert_eq!(d(ctx), EscapeAction::CancelSidebarInlineEdit);
        ctx.has_sidebar_inline_edit = false;
        assert_eq!(d(ctx), EscapeAction::CloseFindBar);
        ctx.find_bar_visible = false;
        assert_eq!(d(ctx), EscapeAction::FocusEditorFromSidebarInput);
        ctx.sidebar_input_focused = false;
        assert_eq!(d(ctx), EscapeAction::ClearEditorActiveModes);
    }

    #[test]
    fn search_and_quick_open_cores_cancel_tokens_and_reset_cleanly() {
        let (root, files) = (PathBuf::from("/ws"), vec![PathBuf::from("/ws/a.md")]);
        let tok = CancelToken::new();
        let mut qo = QuickOpenCore {
            root: Some(root.clone()),
            files: files.clone(),
            indexing: true,
            cancel: Some(tok.clone()),
            ..Default::default()
        };
        let prev_gen = qo.generation;
        qo.cancel_scan();
        assert!(tok.is_cancelled() && !qo.indexing && qo.cancel.is_none());
        assert!(qo.root.is_none() && qo.generation > prev_gen);

        // 扫描完成后再关闭（indexing == false && cancel.is_none()）应保留已缓存的 root 与 files。
        qo.root = Some(root.clone());
        qo.files = files.clone();
        let gen_after = qo.generation;
        qo.cancel_scan();
        assert!(qo.generation > gen_after && qo.root.as_ref() == Some(&root) && qo.files == files);

        let mut gs = GlobalSearchCore::default();
        let (gen1, tok1) = gs.begin_search();
        assert!(gs.in_flight);
        let (gen2, tok2) = gs.begin_search();
        assert!(tok1.is_cancelled() && !tok2.is_cancelled() && gen2 > gen1);
        gs.cancel_search();
        assert!(tok2.is_cancelled() && !gs.in_flight);

        let meta = DocumentChangeMeta {
            doc_id: 1,
            edit_revision: 2,
            dirty: true,
        };
        let mut fb = FindBarCore {
            visible: true,
            error: Some("bad regex".into()),
            suppress_refresh_change: Some(meta),
            ..Default::default()
        };
        fb.close();
        assert!(!fb.visible && fb.error.is_none() && fb.suppress_refresh_change.is_none());
    }

    #[test]
    fn outline_drag_state_clear_active_preserves_in_flight_frame_pending() {
        let mut od = OutlineDragState {
            frame_pending: true,
            suppress_click: true,
            ..Default::default()
        };
        od.clear_active();
        // frame_pending 必须由 schedule_outline_drag_frames 独占管理，防止并发帧重入
        assert!(od.frame_pending && !od.suppress_click && od.drag.is_none() && od.settle.is_none());
    }

    use proptest::prelude::*;

    fn sample_modal(ix: usize) -> ActiveModal {
        match ix % 8 {
            0 => ActiveModal::ReloadConfirm(ReloadConfirm {
                doc_id: 7,
                title: "doc.md".into(),
                path: PathBuf::from("doc.md"),
            }),
            1 => ActiveModal::CloseConfirm(CloseConfirm {
                scope: CloseScope::Tab(0),
                titles: vec!["doc.md".into()],
            }),
            2 => ActiveModal::DeleteConfirm(DeleteConfirm {
                path: PathBuf::from("doc.md"),
                name: "doc.md".into(),
                is_dir: false,
                has_dirty_tab: true,
                mode: DeleteConfirmMode::Trash,
            }),
            3 => ActiveModal::About,
            4 => ActiveModal::Preferences { font_picker: None },
            5 => ActiveModal::Preferences {
                font_picker: Some(FontPickTarget::Body),
            },
            6 => ActiveModal::QuickOpen,
            _ => ActiveModal::Shortcuts,
        }
    }

    fn modal_tag(modal: Option<&ActiveModal>) -> Option<u8> {
        match modal? {
            ActiveModal::ReloadConfirm(_) => Some(0),
            ActiveModal::CloseConfirm(_) => Some(1),
            ActiveModal::DeleteConfirm(_) => Some(2),
            ActiveModal::About => Some(3),
            ActiveModal::Preferences { font_picker: None } => Some(4),
            ActiveModal::Preferences {
                font_picker: Some(_),
            } => Some(5),
            ActiveModal::QuickOpen => Some(6),
            ActiveModal::Shortcuts => Some(7),
        }
    }

    fn sample_focus_target(ix: usize) -> PendingFocusTarget {
        match ix % 6 {
            0 => PendingFocusTarget::WindowBody,
            1 => PendingFocusTarget::Editor,
            2 => PendingFocusTarget::Find,
            3 => PendingFocusTarget::Replace,
            4 => PendingFocusTarget::CodeLangPicker,
            _ => PendingFocusTarget::HeadingLevelPicker,
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn escape_action_matches_priority_model(
            has_outline_drag: bool,
            has_editor_block_drag: bool,
            modal_kind in prop::option::of(prop_oneof![
                Just(ModalEscapeKind::PreferencesWithFontPicker),
                Just(ModalEscapeKind::QuickOpen),
                Just(ModalEscapeKind::OtherModal),
            ]),
            has_popover: bool,
            has_sidebar_inline_edit: bool,
            find_bar_visible: bool,
            sidebar_input_focused: bool,
        ) {
            let ctx = EscapeContext {
                has_outline_drag,
                has_editor_block_drag,
                modal_kind,
                has_popover,
                has_sidebar_inline_edit,
                find_bar_visible,
                sidebar_input_focused,
            };
            let expected = if has_outline_drag {
                EscapeAction::CancelOutlineDrag
            } else if has_editor_block_drag {
                EscapeAction::CancelEditorBlockDrag
            } else {
                match modal_kind {
                    Some(ModalEscapeKind::PreferencesWithFontPicker) => {
                        EscapeAction::CloseFontPicker
                    }
                    Some(ModalEscapeKind::QuickOpen) => EscapeAction::CloseQuickOpen,
                    Some(ModalEscapeKind::OtherModal) => EscapeAction::CloseModal,
                    None if has_popover => EscapeAction::DismissPopover,
                    None if has_sidebar_inline_edit => EscapeAction::CancelSidebarInlineEdit,
                    None if find_bar_visible => EscapeAction::CloseFindBar,
                    None if sidebar_input_focused => {
                        EscapeAction::FocusEditorFromSidebarInput
                    }
                    None => EscapeAction::ClearEditorActiveModes,
                }
            };
            prop_assert_eq!(decide_escape_action(ctx), expected);
        }

        #[test]
        fn cyclic_selection_model_matches_and_roundtrips(
            len in 0usize..48,
            current in 0usize..64,
            forward in any::<bool>(),
        ) {
            let got = step_cyclic_selection(current, len, forward);
            if len == 0 {
                prop_assert_eq!(got, None);
            } else {
                let cur = current.min(len - 1);
                let (expected_idx, expected_wrap) = if forward {
                    if cur + 1 >= len {
                        (0, true)
                    } else {
                        (cur + 1, false)
                    }
                } else if cur == 0 {
                    (len - 1, true)
                } else {
                    (cur - 1, false)
                };
                prop_assert_eq!(got, Some((expected_idx, expected_wrap)));

                let forward_step = step_cyclic_selection(cur, len, true).unwrap();
                prop_assert_eq!(forward_step.1, cur + 1 >= len);
                let backward_step = step_cyclic_selection(forward_step.0, len, false).unwrap();
                prop_assert_eq!(backward_step.0, cur);

                // 连续前进 len 次恰好回绕一次并回到起点
                let mut idx = cur;
                let mut wraps = 0usize;
                for _ in 0..len {
                    let (next, wrapped) = step_cyclic_selection(idx, len, true).unwrap();
                    idx = next;
                    if wrapped {
                        wraps += 1;
                    }
                }
                prop_assert_eq!(idx, cur);
                prop_assert_eq!(wraps, 1);
            }
        }

        #[test]
        fn overlay_core_model_invariants_hold_under_command_sequences(
            ops in prop::collection::vec(any::<u8>(), 0..80),
        ) {
            let mut core = OverlayCore::default();
            for &op in &ops {
                match op % 14 {
                    0..=6 => {
                        let new_modal = sample_modal(op as usize % 7);
                        let prev = core.modal.clone();
                        let returned = core.open_modal(new_modal.clone());
                        prop_assert_eq!(modal_tag(returned.as_ref()), modal_tag(prev.as_ref()));
                        prop_assert_eq!(
                            modal_tag(core.modal.as_ref()),
                            modal_tag(Some(&new_modal))
                        );
                        prop_assert!(core.popover.is_none());
                        let keeps_focus = matches!(
                            new_modal,
                            ActiveModal::QuickOpen
                                | ActiveModal::Preferences {
                                    font_picker: Some(_)
                                }
                        );
                        prop_assert_eq!(
                            core.pending_focus,
                            (!keeps_focus).then_some(PendingFocusTarget::WindowBody)
                        );
                    }
                    7 => {
                        let prev = core.modal.clone();
                        let closed = core.close_modal();
                        prop_assert_eq!(modal_tag(closed.as_ref()), modal_tag(prev.as_ref()));
                        prop_assert!(core.modal.is_none());
                        prop_assert_ne!(core.pending_focus, Some(PendingFocusTarget::WindowBody));
                    }
                    8 => {
                        let target = sample_focus_target(op as usize);
                        core.request_focus(target);
                        prop_assert_eq!(core.pending_focus, Some(target));
                    }
                    9 => {
                        let before = core.pending_focus;
                        let taken = core.take_pending_focus();
                        prop_assert_eq!(taken, before);
                        prop_assert!(core.pending_focus.is_none());
                    }
                    10 => {
                        let target = sample_focus_target((op as usize) >> 1);
                        let before = core.pending_focus;
                        core.clear_focus_if(target);
                        prop_assert_eq!(
                            core.pending_focus,
                            if before == Some(target) { None } else { before }
                        );
                    }
                    11 => {
                        let find_visible = op & 1 == 0;
                        let before = core.pending_focus;
                        let expected = !core.has_active() && !find_visible;
                        let got = core.request_editor_focus_if_idle(find_visible);
                        prop_assert_eq!(got, expected);
                        if expected {
                            prop_assert_eq!(core.pending_focus, Some(PendingFocusTarget::Editor));
                        } else {
                            prop_assert_eq!(core.pending_focus, before);
                        }
                    }
                    12 => {
                        core.popover = if op & 1 == 0 {
                            Some(ActivePopover::WordCount)
                        } else {
                            None
                        };
                    }
                    _ => {
                        let target = if op & 1 == 0 {
                            None
                        } else {
                            Some(FontPickTarget::Code)
                        };
                        let was_prefs = matches!(core.modal, Some(ActiveModal::Preferences { .. }));
                        core.set_font_picker(target);
                        if was_prefs {
                            prop_assert_eq!(core.font_picker(), target);
                        } else {
                            prop_assert_eq!(core.font_picker(), None);
                        }
                    }
                }

                prop_assert_eq!(
                    core.has_active(),
                    core.modal.is_some() || core.popover.is_some()
                );
                let is_confirm_model = matches!(
                    core.modal,
                    Some(
                        ActiveModal::ReloadConfirm(_)
                            | ActiveModal::CloseConfirm(_)
                            | ActiveModal::DeleteConfirm(_)
                    )
                );
                prop_assert_eq!(core.is_confirm_modal(), is_confirm_model);
                let guard_model = match &core.modal {
                    None => ModalActionGuard::Proceed,
                    Some(m) if m.is_confirm() => ModalActionGuard::BlockConfirmModal,
                    Some(_) => ModalActionGuard::CloseNonConfirmAndProceed,
                };
                prop_assert_eq!(core.modal_action_guard(), guard_model);
                let escape_model = match &core.modal {
                    None => None,
                    Some(ActiveModal::Preferences {
                        font_picker: Some(_),
                    }) => Some(ModalEscapeKind::PreferencesWithFontPicker),
                    Some(ActiveModal::QuickOpen) => Some(ModalEscapeKind::QuickOpen),
                    Some(_) => Some(ModalEscapeKind::OtherModal),
                };
                prop_assert_eq!(core.modal_escape_kind(), escape_model);
                let font_model = match &core.modal {
                    Some(ActiveModal::Preferences { font_picker }) => *font_picker,
                    _ => None,
                };
                prop_assert_eq!(core.font_picker(), font_model);
            }
        }

        #[test]
        fn find_bar_core_close_clears_transient_state_and_preserves_layout(
            visible: bool,
            show_replace_row: bool,
            generation in any::<u64>(),
            with_error in any::<bool>(),
            with_meta in any::<bool>(),
        ) {
            let mut fb = FindBarCore {
                visible,
                show_replace_row,
                options: FindOptions {
                    query: "q".into(),
                    ..Default::default()
                },
                matches: vec![FindMatch { range: 0..1 }, FindMatch { range: 2..3 }],
                current_idx: Some(1),
                error: with_error.then(|| "bad".to_string()),
                generation,
                suppress_refresh_change: with_meta.then_some(DocumentChangeMeta {
                    doc_id: 3,
                    edit_revision: 9,
                    dirty: true,
                }),
            };
            fb.close();
            prop_assert!(!fb.visible);
            prop_assert!(fb.matches.is_empty());
            prop_assert_eq!(fb.current_idx, None);
            prop_assert!(fb.error.is_none());
            prop_assert!(fb.suppress_refresh_change.is_none());
            prop_assert_eq!(fb.show_replace_row, show_replace_row);
            prop_assert_eq!(fb.options.query.as_str(), "q");
            prop_assert_eq!(fb.generation, generation);
            prop_assert_eq!(fb.bump_generation(), generation.wrapping_add(1));
        }

        #[test]
        fn quick_open_cancel_scan_resets_root_only_when_scan_in_flight(
            indexing: bool,
            has_cancel: bool,
            generation in any::<u64>(),
        ) {
            let tok = CancelToken::new();
            let mut qo = QuickOpenCore {
                root: Some(PathBuf::from("/ws")),
                files: vec![PathBuf::from("/ws/a.md")],
                indexing,
                generation,
                cancel: has_cancel.then(|| tok.clone()),
                ..Default::default()
            };
            let should_reset_root = indexing || has_cancel;
            qo.cancel_scan();
            prop_assert_eq!(qo.root.is_none(), should_reset_root);
            prop_assert!(!qo.indexing);
            prop_assert!(qo.cancel.is_none());
            prop_assert_eq!(qo.generation, generation.wrapping_add(1));
            prop_assert_eq!(tok.is_cancelled(), has_cancel);

            let gen_after = qo.generation;
            let root_after = qo.root.clone();
            qo.cancel_scan();
            prop_assert_eq!(qo.generation, gen_after.wrapping_add(1));
            prop_assert_eq!(qo.root, root_after);
            prop_assert!(!qo.indexing && qo.cancel.is_none());
        }

        #[test]
        fn global_search_core_begin_and_cancel_keep_token_model(
            ops in prop::collection::vec(any::<u8>(), 0..64),
        ) {
            let mut gs = GlobalSearchCore::default();
            let mut model_gen = 0u64;
            let mut model_cancel: Option<CancelToken> = None;
            for &op in &ops {
                match op % 3 {
                    0 => {
                        let (generation_now, tok) = gs.begin_search();
                        if let Some(prev) = model_cancel.replace(tok) {
                            prop_assert!(prev.is_cancelled());
                        }
                        model_gen = model_gen.wrapping_add(1);
                        prop_assert_eq!(generation_now, model_gen);
                        prop_assert!(gs.in_flight);
                        prop_assert!(gs.cancel.is_some());
                        prop_assert!(!gs.cancel.as_ref().unwrap().is_cancelled());
                    }
                    1 => {
                        gs.cancel_search();
                        if let Some(prev) = model_cancel.take() {
                            prop_assert!(prev.is_cancelled());
                        }
                        model_gen = model_gen.wrapping_add(1);
                        prop_assert!(!gs.in_flight);
                        prop_assert!(gs.cancel.is_none());
                    }
                    _ => {
                        gs.reset_results();
                        if let Some(prev) = model_cancel.take() {
                            prop_assert!(prev.is_cancelled());
                        }
                        model_gen = model_gen.wrapping_add(1);
                        prop_assert!(!gs.in_flight);
                        prop_assert!(gs.cancel.is_none());
                        prop_assert!(gs.outcome.is_none());
                        prop_assert!(gs.error.is_none());
                        prop_assert!(gs.collapsed_files.is_empty());
                    }
                }
                prop_assert_eq!(gs.generation, model_gen);
            }
        }

        #[test]
        fn outline_drag_clear_active_preserves_frame_pending_model(
            frame_pending: bool,
            suppress_click: bool,
            has_settle in any::<bool>(),
        ) {
            let mut od = OutlineDragState {
                frame_pending,
                suppress_click,
                drag: None,
                settle: has_settle.then_some(OutlineSettle {
                    doc_id: 1,
                    outline_idx: 2,
                    offset: 3.0,
                }),
            };
            od.clear_active();
            prop_assert_eq!(od.frame_pending, frame_pending);
            prop_assert!(!od.suppress_click);
            prop_assert!(od.drag.is_none());
            prop_assert!(od.settle.is_none());
        }
    }
}
