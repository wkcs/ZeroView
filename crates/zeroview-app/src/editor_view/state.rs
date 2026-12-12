//! 编辑器视图内部域子状态、`RenderPendingJobs`、`DocumentChangeMeta` 与浮层事件协议。

use super::live_line::{CachedShapedLine, FifoMap, LiveShapeKey};
use super::viewport::{
    LineLayoutRecord, ModeSwitchAnchor, PendingScroll, ScrollbarDrag, VirtualScrollModel,
    WindowBlockMap,
};
use super::{
    ActiveTableCell, ActiveTableSource, HtmlAstCache, MermaidPan, MermaidView, TableDrag,
    TableLayoutInfo, TableSettle,
};
use crate::block_drag::{BlockDrag, BlockGapAnim, BlockSettle};
use crate::image_fast::{ImageProbeKey, RemoteImageRequest};
use crate::mermaid::MermaidRenderJob;
use crate::syntax::HighlightJob;
use crate::table_scroll::{TableHScrollDrag, TableHScrollStore};
use crate::text_input::SimpleTextInput;
use gpui::{Entity, Font, Pixels, Point, ScrollHandle, TextSystem};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use zeroview_core::{Document, FindMatch};
use zeroview_theme::Theme;
use zeroview_workspace::AppConfig;

/// 文档内容或脏状态变更时随 `EditorEvent::DocumentChanged` 携带的轻量元数据，
/// 便于外层宿主无需反向读锁 `MarkdownEditor` 即可按 `(doc_id, edit_revision)` 做防抖与匹配判断。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentChangeMeta {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub dirty: bool,
}

impl DocumentChangeMeta {
    /// 从当前文档实例采集变更元数据快照。
    pub fn from_document(doc: &Document) -> Self {
        Self {
            doc_id: doc.id,
            edit_revision: doc.edit_revision,
            dirty: doc.dirty,
        }
    }
}

/// 编辑器画布右键上下文菜单请求快照。
#[derive(Clone, Debug, PartialEq)]
pub struct EditorContextMenuRequest {
    pub position: Point<Pixels>,
    pub has_selection: bool,
    pub in_code_block: bool,
    pub is_read_only: bool,
    pub is_paragraph: bool,
    pub link_url: Option<String>,
    pub table_cell: Option<ActiveTableCell>,
    pub table_col_count: usize,
    pub heading_level: Option<u8>,
    pub in_blockquote: bool,
    pub in_list: bool,
}

/// 请求在代码块卡片头语言按钮位置弹出顶层可搜索语言选择器。
#[derive(Clone, Debug, PartialEq)]
pub struct CodeLangPickerRequest {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub block_index: usize,
    pub current_lang: String,
    pub position: Point<Pixels>,
}

/// 请求在标题左侧 `Hx` 徽标处弹出顶层标题级别选择器。
#[derive(Clone, Debug, PartialEq)]
pub struct HeadingLevelPickerRequest {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub line_idx: usize,
    pub current_level: u8,
    pub position: Point<Pixels>,
}

#[derive(Clone, Debug)]
pub enum EditorEvent {
    DocumentChanged(DocumentChangeMeta),
    OpenExternalFile {
        path: PathBuf,
        anchor: Option<String>,
    },
    /// 点击相对路径或工作区根相对路径链接（支持可选 `#heading` 跨文件锚点跳转）。
    OpenRelativeLink {
        target_path: String,
        doc_path: Option<PathBuf>,
        anchor: Option<String>,
    },
    Notify(String),
    /// 编辑器视口或光标对应的大纲标题索引变更（`None` 表示位于首个标题之前或文档无大纲）。
    OutlineFocusChanged(Option<usize>),
    /// 请求在编辑器画布指定窗口坐标弹出动态右键上下文菜单。
    OpenContextMenu(EditorContextMenuRequest),
    /// 请求在代码块卡片头语言按钮处弹出顶层语言下拉选择器。
    OpenCodeLangPicker(CodeLangPickerRequest),
    /// 请求在标题左侧 `Hx` 徽标处弹出顶层标题级别选择器。
    OpenHeadingLevelPicker(HeadingLevelPickerRequest),
}

/// 渲染一帧期间收集到的后台异步任务，在帧尾统一去重派发。
#[derive(Default)]
pub(in crate::editor_view) struct RenderPendingJobs {
    pub(in crate::editor_view) probes: Vec<ImageProbeKey>,
    pub(in crate::editor_view) remote_images: Vec<RemoteImageRequest>,
    pub(in crate::editor_view) highlights: Vec<HighlightJob>,
    pub(in crate::editor_view) mermaid: Vec<MermaidRenderJob>,
}

/// 鼠标拖选粒度（单击按字符、双击按词、三击按行/段）。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(in crate::editor_view) enum SelectionDragGranularity {
    #[default]
    Char,
    Word {
        anchor_range: Range<usize>,
    },
    Line {
        anchor_range: Range<usize>,
    },
}

/// 文本鼠标拖选会话状态：统一管理多击拖选粒度、窗口外指针追踪、边缘自动滚动单飞锁、
/// 滚轮联动标记以及拖动期间的块级激活态冻结。
#[derive(Default)]
pub(in crate::editor_view) struct SelectionDragState {
    pub(in crate::editor_view) active: bool,
    pub(in crate::editor_view) granularity: SelectionDragGranularity,
    /// 最近一次鼠标指针窗口坐标（供自动滚动与滚轮跟手重算选区终点）。
    pub(in crate::editor_view) pointer: Option<Point<Pixels>>,
    /// 按下左键时的原始窗口坐标，用于区分极短点击与有效拖选。
    pub(in crate::editor_view) press_origin: Option<Point<Pixels>>,
    /// 本次左键拖动位移是否已超过点击阈值（供块/单元格 `on_click` 避让）。
    pub(in crate::editor_view) moved_past_threshold: bool,
    /// 拖选开始时冻结的激活块下标，防止拖动路过表格/图片/数学块时原地变形跳动。
    pub(in crate::editor_view) frozen_active_block: Option<usize>,
    /// 拖选结束后若选区仍局限在原已展开块内部，允许继续保持该块编辑态。
    pub(in crate::editor_view) retained_active_block: Option<usize>,
    /// 已排期边缘自动滚动/滚轮同步的下一帧回调，避免重复排帧。
    pub(in crate::editor_view) frame_pending: bool,
    /// 拖选期间触发了滚轮滚动，需在下一帧布局完成后刷新选区终点。
    pub(in crate::editor_view) wheel_sync_pending: bool,
    /// 上一帧自动滚动移动了滚动偏移，需在下一帧新行记录就绪后补算一次终点。
    pub(in crate::editor_view) did_autoscroll: bool,
}

impl SelectionDragState {
    /// 开始一次新的文本拖选会话，保留本帧冻结的块激活态与按下起点。
    pub(in crate::editor_view) fn begin(
        &mut self,
        granularity: SelectionDragGranularity,
        press_origin: Point<Pixels>,
        frozen_active_block: Option<usize>,
    ) {
        self.active = true;
        self.granularity = granularity;
        self.pointer = Some(press_origin);
        self.press_origin = Some(press_origin);
        self.moved_past_threshold = false;
        self.frozen_active_block = frozen_active_block;
        self.retained_active_block = frozen_active_block;
        self.wheel_sync_pending = false;
        self.did_autoscroll = false;
    }

    /// 结束当前拖选会话，保留 `frame_pending` 单飞锁由已排队帧自然收口。
    pub(in crate::editor_view) fn finish(&mut self) {
        self.active = false;
        self.granularity = SelectionDragGranularity::Char;
        self.pointer = None;
        self.press_origin = None;
        self.moved_past_threshold = false;
        self.frozen_active_block = None;
        self.wheel_sync_pending = false;
        self.did_autoscroll = false;
    }
}

/// 链接悬停、修饰键状态与点击消费跟踪状态。
#[derive(Default)]
pub(in crate::editor_view) struct LinkState {
    /// 最近一次鼠标位置，修饰键变化时用它重新判定链接悬停。
    pub(in crate::editor_view) last_mouse_pos: Option<Point<Pixels>>,
    /// 是否悬停在可跳转链接上（决定手型光标；不再要求按住修饰键）。
    pub(in crate::editor_view) cursor_active: bool,
    /// 编辑修饰键（macOS Cmd / 其他平台 Ctrl）是否按住：按住时链接改为编辑内容。
    pub(in crate::editor_view) modifier_down: bool,
    /// 普通点击落在链接上时先挂起，松开且未拖选才跳转。
    pub(in crate::editor_view) pending_click: Option<String>,
    /// 按下链接时的指针位置与命中偏移，用于区分“点一下”和“拖动拉选”。
    pub(in crate::editor_view) press: Option<(Point<Pixels>, usize)>,
    /// 本次点击已被链接消费，单元格不再进入编辑。
    pub(in crate::editor_view) click_consumed: bool,
    /// 点击行内脚注引用跳往文末定义时记录 `(归一化标签, 来源字节偏移)`，供脚注 `↩` 一键返回原文。
    pub(in crate::editor_view) footnote_return: Option<(String, usize)>,
}

impl LinkState {
    /// 重载文档后清理临时点击与悬停状态，保留实时键盘修饰键与鼠标坐标。
    pub(in crate::editor_view) fn reset(&mut self) {
        self.cursor_active = false;
        self.pending_click = None;
        self.press = None;
        self.click_consumed = false;
        self.footnote_return = None;
    }

    /// 清理尚未释放的链接按下挂起态。
    pub(in crate::editor_view) fn clear_press(&mut self) {
        self.press = None;
        self.pending_click = None;
    }
}

/// 表格单元格编辑、表格源码卡片与行列拖拽排序状态。
pub(in crate::editor_view) struct TableState {
    pub(in crate::editor_view) active_cell: Option<ActiveTableCell>,
    pub(in crate::editor_view) active_source: Option<ActiveTableSource>,
    pub(in crate::editor_view) cell_input: Entity<SimpleTextInput>,
    /// 表格行/列的拖动排序状态。
    pub(in crate::editor_view) drag: Option<TableDrag>,
    /// 表格行/列的实测布局（探针写入，供拖动计算行高、列宽与落点）。
    pub(in crate::editor_view) layout: Rc<RefCell<HashMap<usize, TableLayoutInfo>>>,
    /// 松手后被拖行/列滑回槽位的过渡。
    pub(in crate::editor_view) settle: Option<TableSettle>,
    /// 已登记下一帧动画回调，避免重复排队。
    pub(in crate::editor_view) frame_pending: bool,
    /// 拖动刚结束，抑制随后的单元格点击进入编辑。
    pub(in crate::editor_view) suppress_cell_click: bool,
    /// 宽表横向滚动句柄注册表与帧末 prepaint 同步状态（GFM / HTML 宽表共享）。
    pub(in crate::editor_view) hscroll: Rc<RefCell<TableHScrollStore>>,
    /// 正在拖拽的宽表横向滚动条滑块会话。
    pub(in crate::editor_view) hscroll_drag: Option<TableHScrollDrag>,
}

impl TableState {
    pub(in crate::editor_view) fn new(cell_input: Entity<SimpleTextInput>) -> Self {
        Self {
            active_cell: None,
            active_source: None,
            cell_input,
            drag: None,
            layout: Rc::new(RefCell::new(HashMap::new())),
            settle: None,
            frame_pending: false,
            suppress_cell_click: false,
            hscroll: Rc::new(RefCell::new(TableHScrollStore::default())),
            hscroll_drag: None,
        }
    }

    /// 重载文档后清理临时表格编辑态、拖拽会话与实测探针缓存。
    pub(in crate::editor_view) fn reset_on_reload(&mut self) {
        self.clear_editing();
        self.clear_drag();
        self.layout.borrow_mut().clear();
        self.hscroll.borrow_mut().clear();
        self.hscroll_drag = None;
    }

    /// 仅清理行/列拖拽与松手滑回动画态。
    pub(in crate::editor_view) fn clear_drag(&mut self) {
        self.drag = None;
        self.settle = None;
    }

    /// 退出可视化单元格与表格源码卡片编辑态。
    pub(in crate::editor_view) fn clear_editing(&mut self) {
        self.active_cell = None;
        self.active_source = None;
    }

    /// 当前是否处于表格可视化单元格编辑或表格源码卡片编辑态。
    pub(in crate::editor_view) fn is_editing(&self) -> bool {
        self.active_cell.is_some() || self.active_source.is_some()
    }
}

/// Mermaid 卡片按块保存的缩放、滚轮接管与拖拽平移状态。
#[derive(Default)]
pub(in crate::editor_view) struct MermaidState {
    /// Mermaid 图表按块保存的缩放/平移状态。
    pub(in crate::editor_view) views: HashMap<usize, MermaidView>,
    /// 当前接管滚轮的图表：点中图表后滚轮缩放它，点击其他区域后交还页面。
    pub(in crate::editor_view) active: Option<usize>,
    pub(in crate::editor_view) pan: Option<MermaidPan>,
}

impl MermaidState {
    /// 重载文档后清空全部图表视图状态与当前交互会话。
    pub(in crate::editor_view) fn reset_on_reload(&mut self) {
        self.views.clear();
        self.clear_interaction();
    }

    /// 清除指定块的 Mermaid 视图与交互状态（用于切入源码编辑等场景）。
    pub(in crate::editor_view) fn clear_block(&mut self, block_ix: usize) {
        self.views.remove(&block_ix);
        if self.active == Some(block_ix) {
            self.active = None;
        }
        if self.pan.is_some_and(|p| p.block_ix == block_ix) {
            self.pan = None;
        }
    }

    /// 结束当前滚轮接管与平移拖拽会话，保留各块已保存的缩放倍数。
    pub(in crate::editor_view) fn clear_interaction(&mut self) {
        self.active = None;
        self.pan = None;
    }
}

/// 正文内容块左槽拖拽排序、落位高亮及左槽手柄悬停预览状态。
#[derive(Default)]
pub(in crate::editor_view) struct BlockDragState {
    /// 正在进行中的正文块拖动会话（按下即创建，移动 >= 4px 后激活）。
    pub(in crate::editor_view) drag: Option<BlockDrag>,
    /// 松手提交后新落位块区间的缓出高亮。
    pub(in crate::editor_view) settle: Option<BlockSettle>,
    /// 已排期正文块拖动/自动滚动/落位缓出动画的下一帧回调，避免重复排帧。
    pub(in crate::editor_view) frame_pending: bool,
    /// 上一帧自动滚动是否移动了滚动偏移，用于在触底/触顶后补测一次可视块落点。
    pub(in crate::editor_view) did_autoscroll: bool,
    /// 当前活跃拖动指针是否处于编辑区外取消容差区（驱动悬浮条「松手取消」徽标）。
    pub(in crate::editor_view) in_cancel_zone: bool,
    /// 按下手柄时的原始块下标（用于 `< 4px` 轻点时精准选中该语义单元）。
    pub(in crate::editor_view) grabbed_ix: Option<usize>,
    /// 当前指针所在的多行语义单元首块下标（用于多行段落/引用悬停保活不闪烁）。
    pub(in crate::editor_view) hovered_unit_head: Option<usize>,
    /// 当前正悬停的左槽 `⋮⋮` 手柄所属块下标。
    pub(in crate::editor_view) hovered_grip_head: Option<usize>,
    /// 悬停左槽 `⋮⋮` 手柄时展示的预期搬移范围提示（整块或跨块选区）。
    pub(in crate::editor_view) hovered_grip_range: Option<Range<usize>>,
    /// 上一帧实际渲染并完成 prepaint 的双空槽高度快照，供命中计算扣除偏移防抖。
    pub(in crate::editor_view) rendered_gap_anim: Rc<RefCell<BlockGapAnim>>,
}

impl BlockDragState {
    /// 清理左槽手柄悬停与预期搬移范围提示。
    pub(in crate::editor_view) fn clear_hover(&mut self) {
        self.hovered_unit_head = None;
        self.hovered_grip_head = None;
        self.hovered_grip_range = None;
    }

    /// 清理活跃拖动会话与悬停态，保留已提交后的 `settle` 缓出高亮及帧调度标识。
    pub(in crate::editor_view) fn clear_active(&mut self) {
        self.drag = None;
        self.did_autoscroll = false;
        self.in_cancel_zone = false;
        self.grabbed_ix = None;
        self.clear_hover();
        *self.rendered_gap_anim.borrow_mut() = BlockGapAnim::default();
    }

    /// 彻底清零全部正文块拖动、落位缓出高亮与悬停状态；保留 `frame_pending` 在途帧守卫。
    pub(in crate::editor_view) fn clear_all(&mut self) {
        self.clear_active();
        self.settle = None;
        // `frame_pending` 由 `schedule_block_drag_frames` 独占管理（与 `TableState::reset_on_reload` 保持一致）：
        // 已在 `on_next_frame` 排队的旧回调无法取消，清零会导致同帧重开拖拽时并发启动第二个帧循环。
    }

    /// 是否有任何正文块拖动、落位高亮或悬停状态处于非空态。
    pub(in crate::editor_view) fn has_any_state(&self) -> bool {
        self.drag.is_some()
            || self.settle.is_some()
            || self.hovered_unit_head.is_some()
            || self.hovered_grip_head.is_some()
            || self.hovered_grip_range.is_some()
    }

    /// 是否存在已越过激活阈值、正在拖动中的会话（尚未校验文档版本是否过期）。
    pub(in crate::editor_view) fn is_dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.activated)
    }
}

/// 编辑器虚拟滚动视口、Scroll Spy 大纲同步、模式切换锚点与打字机居中状态。
pub(in crate::editor_view) struct ViewportState {
    pub(in crate::editor_view) scroll_handle: ScrollHandle,
    pub(in crate::editor_view) pending_scroll: Option<PendingScroll>,
    pub(in crate::editor_view) pending_mode_anchor: Rc<Cell<Option<ModeSwitchAnchor>>>,
    pub(in crate::editor_view) last_block_to_child: Rc<RefCell<WindowBlockMap>>,
    pub(in crate::editor_view) scrollbar_drag: Option<ScrollbarDrag>,
    pub(in crate::editor_view) rendered_scroll_metrics: Rc<Cell<(f32, f32, f32)>>,
    pub(in crate::editor_view) vlayout: Rc<RefCell<VirtualScrollModel>>,
    /// 窗口覆盖不足时追加到预取区的补偿高度（顶, 底），实测后会回落。
    pub(in crate::editor_view) vscroll_cover: Rc<Cell<(f32, f32)>>,
    /// 当前视口（含文档末尾光标修正）对应的大纲标题索引。
    pub(in crate::editor_view) active_outline_idx: Option<usize>,
    /// 上次执行 Scroll Spy 判定时的垂直滚动偏移，用于防抖跳过静止帧（共享给帧末布局回调）。
    pub(in crate::editor_view) last_scroll_spy_y: Rc<Cell<f32>>,
    /// 打字机模式待在帧末布局就绪后居中当前光标视觉行的标记。
    pub(in crate::editor_view) pending_typewriter_center: Rc<Cell<bool>>,
    /// 超大文档等待目标块挂载的重试计数上限守卫，防止极端情况下持续空转。
    pub(in crate::editor_view) typewriter_mount_retries: Rc<Cell<u8>>,
    /// 是否已登记下一帧的滚动偏移检查，防止滚轮惯性事件堆积调度。
    pub(in crate::editor_view) scroll_spy_frame_pending: Cell<bool>,
}

impl ViewportState {
    pub(in crate::editor_view) fn new(initial_outline: Option<usize>) -> Self {
        Self {
            scroll_handle: ScrollHandle::new(),
            pending_scroll: None,
            pending_mode_anchor: Rc::new(Cell::new(None)),
            last_block_to_child: Rc::new(RefCell::new(WindowBlockMap::default())),
            scrollbar_drag: None,
            rendered_scroll_metrics: Rc::new(Cell::new((0.0, 0.0, 0.0))),
            vlayout: Rc::new(RefCell::new(VirtualScrollModel::default())),
            vscroll_cover: Rc::new(Cell::new((0.0, 0.0))),
            active_outline_idx: initial_outline,
            last_scroll_spy_y: Rc::new(Cell::new(0.0)),
            pending_typewriter_center: Rc::new(Cell::new(false)),
            typewriter_mount_retries: Rc::new(Cell::new(0)),
            scroll_spy_frame_pending: Cell::new(false),
        }
    }

    /// 统一设置或清空打字机居中待执行标记，并同步重置跨帧挂载重试计数。
    pub(in crate::editor_view) fn set_pending_typewriter_center(&self, pending: bool) {
        self.pending_typewriter_center.set(pending);
        self.typewriter_mount_retries.set(0);
    }

    /// 重载文档后清理视口临时滚动意图、滚动条拖拽状态、虚拟高度索引与 Scroll Spy 防抖标记。
    pub(in crate::editor_view) fn reset_on_reload(&mut self) {
        self.pending_scroll = None;
        self.pending_mode_anchor.set(None);
        self.scrollbar_drag = None;
        self.set_pending_typewriter_center(false);
        self.vscroll_cover.set((0.0, 0.0));
        self.last_block_to_child.borrow_mut().reset(0, 0);
        *self.vlayout.borrow_mut() = VirtualScrollModel::default();
        self.scroll_spy_frame_pending.set(false);
    }
}

/// 行布局记录、HTML AST/行排版 FIFO 缓存与已解析主题/配置字体缓存。
pub(in crate::editor_view) struct RenderCacheState {
    pub(in crate::editor_view) line_records: Rc<RefCell<Vec<LineLayoutRecord>>>,
    pub(in crate::editor_view) html_ast_cache: HtmlAstCache,
    pub(in crate::editor_view) live_shape_cache:
        Rc<RefCell<FifoMap<LiveShapeKey, CachedShapedLine>>>,
    pub(in crate::editor_view) body_font: Font,
    pub(in crate::editor_view) italic_body_font: Font,
    pub(in crate::editor_view) mono_font: Font,
}

impl RenderCacheState {
    pub(in crate::editor_view) fn new(
        theme: &Theme,
        config: &AppConfig,
        text_system: &TextSystem,
    ) -> Self {
        let body_font = crate::fonts::resolve_body_font(theme, config);
        let italic_body_font = crate::fonts::italic_font(text_system, &body_font);
        let mono_font = crate::fonts::resolve_mono_font(theme, config);
        Self {
            line_records: Rc::new(RefCell::new(Vec::new())),
            html_ast_cache: RefCell::new(FifoMap::new(1024)),
            live_shape_cache: Rc::new(RefCell::new(FifoMap::new(16384))),
            body_font,
            italic_body_font,
            mono_font,
        }
    }

    /// 主题或字体配置变更时刷新正文字体、斜体字体与代码等宽字体缓存。
    pub(in crate::editor_view) fn refresh_fonts(
        &mut self,
        theme: &Theme,
        config: &AppConfig,
        text_system: &TextSystem,
    ) {
        self.body_font = crate::fonts::resolve_body_font(theme, config);
        self.italic_body_font = crate::fonts::italic_font(text_system, &self.body_font);
        self.mono_font = crate::fonts::resolve_mono_font(theme, config);
    }

    /// 清空当前帧行布局命中表（保留内容哈希的 HTML AST 与行排版 FIFO 缓存）。
    pub(in crate::editor_view) fn clear_line_records(&self) {
        self.line_records.borrow_mut().clear();
    }
}

/// 编辑器内当前查找匹配高亮状态。
#[derive(Default)]
pub(in crate::editor_view) struct FindHighlightState {
    matches: Vec<FindMatch>,
    active_idx: Option<usize>,
}

impl FindHighlightState {
    pub(in crate::editor_view) fn matches(&self) -> &[FindMatch] {
        &self.matches
    }

    pub(in crate::editor_view) fn active_idx(&self) -> Option<usize> {
        self.active_idx
    }

    pub(in crate::editor_view) fn set_matches(
        &mut self,
        matches: Vec<FindMatch>,
        active_idx: Option<usize>,
    ) {
        self.matches = matches;
        self.active_idx = active_idx.filter(|&i| i < self.matches.len());
    }

    pub(in crate::editor_view) fn set_active(&mut self, active_idx: Option<usize>) {
        self.active_idx = active_idx.filter(|&i| i < self.matches.len());
    }

    pub(in crate::editor_view) fn clear(&mut self) {
        self.matches.clear();
        self.active_idx = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroview_core::{Document, FindMatch};

    #[test]
    fn link_and_find_and_mermaid_substates_clear_transient_state_on_reset() {
        let mut links = LinkState {
            cursor_active: true,
            modifier_down: true,
            pending_click: Some("https://example.com".to_string()),
            press: Some((gpui::point(gpui::px(8.0), gpui::px(16.0)), 4)),
            click_consumed: true,
            ..Default::default()
        };
        links.reset();
        assert!(!links.cursor_active);
        assert!(links.modifier_down);
        assert!(links.pending_click.is_none());
        assert!(links.press.is_none());
        assert!(!links.click_consumed);

        links.cursor_active = true;
        links.pending_click = Some("https://example.com".to_string());
        links.press = Some((gpui::point(gpui::px(12.0), gpui::px(24.0)), 6));
        links.clear_press();
        assert!(links.press.is_none());
        assert!(links.pending_click.is_none());
        assert!(links.cursor_active);
        assert!(links.modifier_down);

        let mut mermaid = MermaidState::default();
        mermaid.views.insert(2, MermaidView::default());
        mermaid.active = Some(2);
        mermaid.reset_on_reload();
        assert!(mermaid.views.is_empty());
        assert!(mermaid.active.is_none());
        assert!(mermaid.pan.is_none());

        let mut find = FindHighlightState::default();
        find.set_matches(vec![FindMatch { range: 0..4 }], Some(0));
        assert_eq!(find.matches().len(), 1);
        assert_eq!(find.active_idx(), Some(0));
        find.clear();
        assert!(find.matches().is_empty());
        assert_eq!(find.active_idx(), None);
    }

    #[test]
    fn block_drag_state_clear_all_resets_every_transient_slot() {
        use zeroview_core::{EditorDragKind, EditorDragSource};

        let mut state = BlockDragState {
            drag: Some(BlockDrag {
                doc_id: 1,
                edit_revision: 2,
                source: EditorDragSource {
                    block_range: 0..1,
                    line_range: 0..1,
                    unit_count: 1,
                    from_selection: false,
                    lead_kind: EditorDragKind::Paragraph,
                    single_list_indent: None,
                },
                drop_items: Vec::new(),
                summary: "demo".to_string(),
                press: gpui::point(gpui::px(10.0), gpui::px(20.0)),
                pointer: gpui::point(gpui::px(10.0), gpui::px(30.0)),
                activated: true,
                target: None,
                gap_anim: BlockGapAnim {
                    opening: Some((1, 20.0)),
                    closing: Some((2, 14.0)),
                },
            }),
            settle: Some(BlockSettle {
                doc_id: 1,
                block_start: 0,
                block_end: 1,
                glow: 0.9,
            }),
            frame_pending: true,
            did_autoscroll: true,
            in_cancel_zone: true,
            grabbed_ix: Some(3),
            hovered_unit_head: Some(3),
            hovered_grip_head: Some(3),
            hovered_grip_range: Some(3..5),
            rendered_gap_anim: Rc::new(RefCell::new(BlockGapAnim {
                opening: Some((1, 18.0)),
                closing: Some((2, 16.0)),
            })),
        };
        state.clear_all();
        // `frame_pending` 由在途 `on_next_frame` 回调独占清理，不可被 `clear_all` 提前清零。
        assert!(state.frame_pending);
        assert!(state.drag.is_none());
        assert!(state.settle.is_none());
        assert!(!state.did_autoscroll);
        assert!(!state.in_cancel_zone);
        assert_eq!(state.grabbed_ix, None);
        assert_eq!(state.hovered_unit_head, None);
        assert_eq!(state.hovered_grip_head, None);
        assert_eq!(state.hovered_grip_range, None);
        assert_eq!(*state.rendered_gap_anim.borrow(), BlockGapAnim::default());
        assert!(!state.has_any_state());
    }

    #[test]
    fn viewport_state_reset_on_reload_clears_transient_fields() {
        use super::super::viewport::{
            HeightEstimateCtx, ModeSwitchAnchor, PendingScroll, ScrollbarDrag, VirtualKey,
        };

        let mut vp = ViewportState::new(Some(2));
        let doc = Document::new(1, "# Title\n\nBody\n", None);
        let est_ctx = HeightEstimateCtx {
            content_w: 640.0,
            base_sz: 16.0,
            line_height_mult: 1.6,
            line_h: 25.6,
            source_mode: false,
            show_line_numbers_in_code: false,
        };
        vp.vlayout.borrow_mut().ensure(
            VirtualKey {
                font_bits: 16.0_f32.to_bits(),
                line_h_bits: 25.6_f32.to_bits(),
                width_q: 2560,
                source_mode: false,
                show_line_numbers_in_code: false,
            },
            doc.edit_revision,
            doc.last_block_edit,
            &doc.blocks,
            &doc.buffer,
            est_ctx,
            32.0,
        );
        assert!(vp.vlayout.borrow().len() > 0);

        vp.pending_scroll = Some(PendingScroll::TopOfBlock(1));
        vp.pending_mode_anchor.set(Some(ModeSwitchAnchor::Top));
        vp.scrollbar_drag = Some(ScrollbarDrag {
            grab_offset_in_thumb: 14.0,
        });
        vp.vscroll_cover.set((48.0, 64.0));
        {
            let mut btc = vp.last_block_to_child.borrow_mut();
            btc.reset(2, 3);
            btc.set(2, 0);
        }
        vp.pending_typewriter_center.set(true);
        vp.typewriter_mount_retries.set(3);
        vp.scroll_spy_frame_pending.set(true);

        vp.reset_on_reload();

        assert!(vp.pending_scroll.is_none());
        assert!(vp.pending_mode_anchor.get().is_none());
        assert!(vp.scrollbar_drag.is_none());
        assert_eq!(vp.vscroll_cover.get(), (0.0, 0.0));
        assert_eq!(vp.last_block_to_child.borrow().block_range(), 0..0);
        assert_eq!(vp.last_block_to_child.borrow().get(2), None);
        assert!(!vp.pending_typewriter_center.get());
        assert_eq!(vp.typewriter_mount_retries.get(), 0);
        assert!(!vp.scroll_spy_frame_pending.get());
        assert_eq!(vp.vlayout.borrow().len(), 0);
    }

    #[test]
    fn document_change_meta_captures_doc_revision_and_dirty_flag() {
        let mut doc = Document::new(42, "hello", None);
        let rev0 = doc.edit_revision;
        let meta0 = DocumentChangeMeta::from_document(&doc);
        assert_eq!(
            meta0,
            DocumentChangeMeta {
                doc_id: 42,
                edit_revision: rev0,
                dirty: false,
            }
        );
        doc.insert_text(" world");
        let meta1 = DocumentChangeMeta::from_document(&doc);
        assert_eq!(meta1.doc_id, 42);
        assert!(meta1.edit_revision > rev0);
        assert!(meta1.dirty);
    }
}
