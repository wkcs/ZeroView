mod outline_drag;
mod search;
pub(crate) mod state;
mod tabs;
mod workspace_sync;

#[cfg(not(target_os = "macos"))]
pub use state::TopMenuKind;
pub use state::{
    ActiveModal, ActivePopover, CloseConfirm, CloseScope, DeleteConfirm, DeleteConfirmMode,
    FontPickTarget, ReloadConfirm, SidebarInlineEdit, ToastNotice,
};
pub(crate) use state::{
    EscapeAction, EscapeContext, FindBarState, GlobalSearchState, OutlineDragState,
    OutlineDropTarget, OverlayState, PendingFocusTarget, QuickOpenState, SidebarUiState,
    WorkspaceSyncState, decide_escape_action,
};
use tabs::BUILTIN_README_MD;

use crate::actions::*;
use crate::editor_view::{CodeLangPickerRequest, HeadingLevelPickerRequest, MarkdownEditor};
use crate::io_pool::{run_background_io, run_blocking_io, run_compute, spawn_watcher_service};
use crate::text_input::{SimpleInputEvent, SimpleTextInput};
use crate::theme_ext::RgbaExt;
use gpui::{
    Action, AnyView, App, Context, CursorStyle, Entity, ExternalPaths, FocusHandle, Focusable,
    Hsla, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, ScrollStrategy, SharedString,
    Subscription, Timer, UniformListScrollHandle, Window, div, prelude::*, px,
};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use zeroview_core::{Document, ViewMode};
use zeroview_export::{PandocFormat, is_image_path};
use zeroview_theme::{Theme, all_themes, builtin_themes};
use zeroview_workspace::{AppConfig, SidebarTab, is_markdown_file};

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

/// 文件树拖拽条目载荷。
#[derive(Debug, Clone)]
pub struct SidebarDragEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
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

pub struct ZeroViewApp {
    pub tabs: Vec<Entity<MarkdownEditor>>,
    /// 与 `tabs` 一一对应的事件订阅，关闭标签页时同步清理避免长期会话累积。
    tab_subs: Vec<Subscription>,
    pub active_tab: usize,
    pub next_doc_id: u64,
    pub config: AppConfig,
    /// 防抖异步配置落盘代际号，合并连续配置变更并在专用 I/O 池写盘。
    config_save_generation: u64,
    pub theme: Theme,
    /// 已缓存的内置+自定义主题列表（启动先用内置主题零 I/O 渲染，后台异步加载自定义主题目录）。
    pub available_themes: Vec<Theme>,
    /// 系统已安装字族，按字典序排序去重，供字体选择器过滤（启动后后台异步填充，零首帧阻塞）。
    pub font_families: Vec<String>,
    pub focus_handle: FocusHandle,
    /// 标签栏的横向滚动状态：标签页过多时用来保证当前标签始终可见。
    pub tab_scroll: ScrollHandle,
    /// 上一次已滚动到可视区域的标签索引，避免滚动抢夺用户的手动滚动。
    pub tab_scroll_revealed: Cell<Option<usize>>,
    pub(crate) workspace: WorkspaceSyncState,
    pub(crate) find: FindBarState,
    pub(crate) quick_open: QuickOpenState,
    pub(crate) global_search: GlobalSearchState,
    pub(crate) sidebar: SidebarUiState,
    pub(crate) overlays: OverlayState,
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
                if this.overlays.is_preferences_open() {
                    cx.notify();
                }
            });
        })
        .detach();
        let font_families = Vec::new();

        let s1 = cx.subscribe(&find_input, |this, _, event, cx| match event {
            SimpleInputEvent::Changed(_) => this.refresh_find(cx),
            SimpleInputEvent::Submitted(text) => {
                if *text != this.find.options.query {
                    this.refresh_find(cx);
                }
                this.find_next(cx);
            }
            SimpleInputEvent::ShiftSubmitted(text) => {
                if *text != this.find.options.query {
                    this.refresh_find(cx);
                }
                this.find_prev(cx);
            }
            SimpleInputEvent::Tab if this.find.show_replace_row => {
                this.request_focus(PendingFocusTarget::Replace);
                cx.notify();
            }
            _ => {}
        });
        let s2 = cx.subscribe(&replace_input, |this, _, event, cx| match event {
            SimpleInputEvent::Submitted(_) => this.replace_one(cx),
            SimpleInputEvent::ShiftTab => {
                this.request_focus(PendingFocusTarget::Find);
                cx.notify();
            }
            _ => {}
        });
        let s3 = cx.subscribe(&quick_open_input, |this, _, event, cx| {
            if !this.overlays.is_quick_open() {
                return;
            }
            match event {
                SimpleInputEvent::Changed(_) => {
                    this.quick_open.selected = 0;
                    this.refresh_quick_open_candidates(cx);
                    this.quick_open
                        .scroll
                        .scroll_to_item(0, ScrollStrategy::Top);
                }
                SimpleInputEvent::MoveUp => {
                    if let Some((next, wrapped)) = step_cyclic_selection(
                        this.quick_open.selected,
                        this.quick_open.candidates.len(),
                        false,
                    ) {
                        this.quick_open.selected = next;
                        let strategy = if wrapped {
                            ScrollStrategy::Bottom
                        } else {
                            ScrollStrategy::Top
                        };
                        this.quick_open.scroll.scroll_to_item(next, strategy);
                    }
                }
                SimpleInputEvent::MoveDown => {
                    if let Some((next, wrapped)) = step_cyclic_selection(
                        this.quick_open.selected,
                        this.quick_open.candidates.len(),
                        true,
                    ) {
                        this.quick_open.selected = next;
                        let strategy = if wrapped {
                            ScrollStrategy::Top
                        } else {
                            ScrollStrategy::Bottom
                        };
                        this.quick_open.scroll.scroll_to_item(next, strategy);
                    }
                }
                SimpleInputEvent::Submitted(_) => {
                    if let Some(cand) = this
                        .quick_open
                        .candidates
                        .get(this.quick_open.selected)
                        .cloned()
                    {
                        this.close_modal(None, cx);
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
                this.sidebar.outline_drag.clear_active();
                this.sidebar
                    .outline_scroll
                    .scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
        });
        let s8 = cx.subscribe(&code_lang_input, |this, _, event, cx| {
            let Some(ActivePopover::CodeLangPicker(req)) = this.overlays.popover.clone() else {
                return;
            };
            match event {
                SimpleInputEvent::Changed(_) => {
                    this.overlays.code_lang_selected = 0;
                    this.overlays
                        .code_lang_scroll
                        .scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
                SimpleInputEvent::MoveUp => {
                    let query = this.overlays.code_lang_input.read(cx).text().to_string();
                    let items =
                        crate::panels::build_code_lang_picker_items(&query, &req.current_lang);
                    if let Some((next, wrapped)) =
                        step_cyclic_selection(this.overlays.code_lang_selected, items.len(), false)
                    {
                        this.overlays.code_lang_selected = next;
                        let strategy = if wrapped {
                            ScrollStrategy::Bottom
                        } else {
                            ScrollStrategy::Top
                        };
                        this.overlays
                            .code_lang_scroll
                            .scroll_to_item(next, strategy);
                        cx.notify();
                    }
                }
                SimpleInputEvent::MoveDown => {
                    let query = this.overlays.code_lang_input.read(cx).text().to_string();
                    let items =
                        crate::panels::build_code_lang_picker_items(&query, &req.current_lang);
                    if let Some((next, wrapped)) =
                        step_cyclic_selection(this.overlays.code_lang_selected, items.len(), true)
                    {
                        this.overlays.code_lang_selected = next;
                        let strategy = if wrapped {
                            ScrollStrategy::Top
                        } else {
                            ScrollStrategy::Bottom
                        };
                        this.overlays
                            .code_lang_scroll
                            .scroll_to_item(next, strategy);
                        cx.notify();
                    }
                }
                SimpleInputEvent::Submitted(_) => {
                    let query = this.overlays.code_lang_input.read(cx).text().to_string();
                    let items =
                        crate::panels::build_code_lang_picker_items(&query, &req.current_lang);
                    let chosen_ix = this
                        .overlays
                        .code_lang_selected
                        .min(items.len().saturating_sub(1));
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
            config_save_generation: 0,
            theme,
            available_themes,
            font_families,
            focus_handle: cx.focus_handle(),
            tab_scroll: ScrollHandle::new(),
            tab_scroll_revealed: Cell::new(None),
            workspace: WorkspaceSyncState::new(watcher_tx),
            find: FindBarState {
                core: Default::default(),
                find_input,
                replace_input,
            },
            quick_open: QuickOpenState {
                core: Default::default(),
                input: quick_open_input,
                scroll: UniformListScrollHandle::new(),
            },
            global_search: GlobalSearchState {
                core: Default::default(),
                input: global_search_input,
                scroll: UniformListScrollHandle::new(),
            },
            sidebar: SidebarUiState {
                open: initial_sidebar_open,
                is_resizing: false,
                resize_start_x: px(0.0),
                resize_start_w: 256.0,
                anim_progress: init_sidebar_progress,
                anim_start: init_sidebar_progress,
                anim_target: init_sidebar_progress,
                anim_started_at: None,
                inline_edit: None,
                inline_input: sidebar_inline_input,
                inline_bounds: Rc::new(Cell::new(None)),
                hovered_tree_path: None,
                selected_tree_dir: None,
                files_scroll: UniformListScrollHandle::new(),
                outline_scroll: UniformListScrollHandle::new(),
                outline_filter_input,
                outline_drag: OutlineDragState::default(),
            },
            overlays: OverlayState::new(
                font_filter_input,
                image_folder_input,
                code_lang_input,
                cx.focus_handle(),
            ),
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
                if this.sidebar.open
                    && this.config.sidebar_tab == SidebarTab::Files
                    && this.workspace.tree.root.is_some()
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

    pub fn notify_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.overlays.toast = Some(ToastNotice {
            text: msg.into(),
            is_error: false,
            created_at: Instant::now(),
            duration: Duration::from_secs(3),
        });
        cx.notify();
    }

    pub fn notify_error_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.overlays.toast = Some(ToastNotice {
            text: msg.into(),
            is_error: true,
            created_at: Instant::now(),
            duration: Duration::from_secs(10),
        });
        cx.notify();
    }

    /// 统一取消大纲拖动与当前活动编辑器的正文块拖动状态（供切/关标签页、弹窗及退出清理）。
    pub(super) fn clear_all_drag_sessions(&mut self, cx: &mut Context<Self>) {
        if self.sidebar.outline_drag.drag.is_some()
            || self.sidebar.outline_drag.settle.is_some()
            || self.sidebar.outline_drag.suppress_click
        {
            self.sidebar.outline_drag.clear_active();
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
        self.sidebar.outline_drag.clear_active();
        self.dismiss_active_popover(cx);
        self.active_tab = 0;
        self.find.core.close();
        self.find.core.show_replace_row = false;
        self.overlays.core.clear_focus_if(PendingFocusTarget::Find);
        self.overlays
            .core
            .clear_focus_if(PendingFocusTarget::Replace);
        self.global_search.pending_jump_by_doc_id.clear();
    }

    /// 当大纲处于未过滤状态时，将指定标题索引滚动到侧边栏视口中心。
    pub(super) fn scroll_outline_to_index(&self, doc: &Document, target_idx: usize, cx: &App) {
        if !self
            .sidebar
            .outline_filter_input
            .read(cx)
            .text()
            .trim()
            .is_empty()
        {
            return;
        }
        let rows = crate::sidebar::build_visible_outline_rows(&doc.outline, &doc.outline_collapsed);
        if let Some(row_ix) = crate::sidebar::visible_outline_row_for_index(&rows, target_idx) {
            self.sidebar
                .outline_scroll
                .scroll_to_item(row_ix, ScrollStrategy::Center);
        }
    }

    /// 当大纲处于未过滤状态且当前文档存在活跃标题时，将其滚动到侧边栏视口中心。
    pub(crate) fn scroll_outline_to_active(&self, cx: &App) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let ed_ref = ed.read(cx);
        if let Some(target_idx) = ed_ref
            .viewport_active_outline_idx()
            .or_else(|| ed_ref.doc.active_outline())
        {
            self.scroll_outline_to_index(&ed_ref.doc, target_idx, cx);
        }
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
                    this.overlays.popover,
                    Some(ActivePopover::Themes | ActivePopover::TopMenu(TopMenuKind::Theme))
                );
                #[cfg(target_os = "macos")]
                let is_theme_popover = matches!(this.overlays.popover, Some(ActivePopover::Themes));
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
        self.overlays.core.set_font_picker(None);
        self.overlays
            .font_filter_input
            .update(cx, |inp, cx| inp.set_text("", cx));
        if self.overlays.is_preferences_open() {
            self.request_focus(PendingFocusTarget::WindowBody);
        }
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
        self.find
            .find_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.find
            .replace_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.quick_open
            .input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.sidebar
            .inline_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.overlays
            .font_filter_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.global_search
            .input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.sidebar
            .outline_filter_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.overlays.code_lang_input.update(cx, |i, cx| {
            i.apply_theme(&theme);
            cx.notify();
        });
        self.overlays.image_folder_input.update(cx, |i, cx| {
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
        if next.is_some() && self.overlays.core.modal.is_some() {
            return;
        }
        if next.is_some() {
            self.clear_all_drag_sessions(cx);
        }
        let prev_heading = match &self.overlays.core.popover {
            Some(ActivePopover::HeadingLevelPicker(req)) => Some((req.doc_id, req.line_idx)),
            _ => None,
        };
        let next_heading = match &next {
            Some(ActivePopover::HeadingLevelPicker(req)) => Some((req.doc_id, req.line_idx)),
            _ => None,
        };

        self.overlays.core.popover = next;

        if !matches!(
            self.overlays.core.popover,
            Some(ActivePopover::CodeLangPicker(_))
        ) {
            self.overlays
                .core
                .clear_focus_if(PendingFocusTarget::CodeLangPicker);
        }
        if !matches!(
            self.overlays.core.popover,
            Some(ActivePopover::HeadingLevelPicker(_))
        ) {
            self.overlays
                .core
                .clear_focus_if(PendingFocusTarget::HeadingLevelPicker);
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

    /// 窗口级统一模态网关：互斥替换活动模态、取消 Quick Open 后台扫描、清理 popover 并回填偏好设置输入框。
    pub(crate) fn open_modal(&mut self, modal: ActiveModal, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        let is_prefs = matches!(modal, ActiveModal::Preferences { .. });
        let is_quick_open = matches!(modal, ActiveModal::QuickOpen);
        let prev = self.overlays.core.open_modal(modal);
        if matches!(prev, Some(ActiveModal::QuickOpen)) && !is_quick_open {
            self.quick_open.core.cancel_scan();
        }
        if matches!(prev, Some(ActiveModal::Preferences { .. }))
            && self.overlays.core.font_picker().is_none()
        {
            self.overlays
                .font_filter_input
                .update(cx, |inp, cx| inp.set_text("", cx));
        }
        if is_prefs {
            let folder = self.config.image_save_folder.clone();
            self.overlays
                .image_folder_input
                .update(cx, |inp, cx| inp.set_text(folder, cx));
        }
        cx.notify();
    }

    /// 窗口级统一模态关闭网关：关闭当前模态、中止 Quick Open 后台扫描并将焦点归还活动编辑器。
    pub(crate) fn close_modal(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let prev = self.overlays.core.close_modal();
        if matches!(prev, Some(ActiveModal::QuickOpen)) {
            self.quick_open.core.cancel_scan();
        }
        if matches!(prev, Some(ActiveModal::Preferences { .. })) {
            self.overlays
                .font_filter_input
                .update(cx, |inp, cx| inp.set_text("", cx));
        }
        if let Some(w) = window {
            let _ = self.overlays.core.take_pending_focus();
            self.focus_active_editor(w, cx);
        } else {
            self.overlays.core.request_focus(PendingFocusTarget::Editor);
        }
        cx.notify();
    }

    /// 统一请求下一渲染帧首聚焦目标（单一焦点槽位，后写自动覆盖旧目标）。
    pub(crate) fn request_focus(&mut self, target: PendingFocusTarget) {
        self.overlays.core.request_focus(target);
    }

    /// 仅当当前活动浮层为文档绑定型选择器（代码语言 / 标题级别）且匹配可选 `doc_id` 时关闭之，
    /// 并同步清理关联文档已失效的拖动会话状态。
    fn dismiss_doc_bound_picker_if_matches(&mut self, doc_id: Option<u64>, cx: &mut Context<Self>) {
        if self
            .sidebar
            .outline_drag
            .drag
            .as_ref()
            .is_some_and(|d| doc_id.is_none_or(|id| d.doc_id == id))
        {
            self.sidebar.outline_drag.clear_active();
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
        let should_dismiss = match &self.overlays.core.popover {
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
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        self.open_modal(ActiveModal::Preferences { font_picker: None }, cx);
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
            let _ = self.overlays.core.take_pending_focus();
            self.focus_active_editor(w, cx);
        } else {
            self.request_focus(PendingFocusTarget::Editor);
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
            let _ = self.overlays.core.take_pending_focus();
            self.focus_active_editor(w, cx);
        } else {
            self.request_focus(PendingFocusTarget::Editor);
        }
        cx.notify();
    }

    pub fn toggle_popover(&mut self, target: ActivePopover, cx: &mut Context<Self>) {
        if self.overlays.core.popover.as_ref() == Some(&target) {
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
        self.overlays.has_active()
    }

    // --- Top-level Action Handlers ---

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
        if self.sidebar.inline_edit.is_some() {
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
                .workspace
                .tree
                .root
                .as_ref()
                .is_some_and(|r| path.starts_with(r))
        {
            self.workspace
                .tree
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
    fn on_toggle_about(&mut self, _: &ToggleAbout, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        if self.overlays.is_about_open() {
            self.close_modal(Some(window), cx);
        } else {
            self.open_modal(ActiveModal::About, cx);
        }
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
    fn on_toggle_prefs(
        &mut self,
        _: &TogglePreferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        if self.overlays.is_preferences_open() {
            self.close_modal(Some(window), cx);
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
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        if self.overlays.core.modal.is_some() {
            self.close_modal(None, cx);
        }
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Search;
        self.schedule_config_save(cx);
        self.sync_watcher_targets(cx);
        let _ = self.overlays.core.take_pending_focus();
        self.global_search
            .input
            .update(cx, |inp, cx| inp.select_all_text(cx));
        window.focus(&self.global_search.input.read(cx).focus_handle);
        if !self.global_search.input.read(cx).text().is_empty() {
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
        let ctx = EscapeContext {
            has_outline_drag: self.sidebar.outline_drag.drag.is_some(),
            has_editor_block_drag: self
                .active_editor()
                .is_some_and(|ed| ed.read(cx).has_active_block_drag()),
            modal_kind: self.overlays.modal_escape_kind(),
            has_popover: self.overlays.popover.is_some(),
            has_sidebar_inline_edit: self.sidebar.inline_edit.is_some(),
            find_bar_visible: self.find.visible,
            sidebar_input_focused: self
                .global_search
                .input
                .read(cx)
                .focus_handle
                .is_focused(window)
                || self
                    .sidebar
                    .outline_filter_input
                    .read(cx)
                    .focus_handle
                    .is_focused(window),
        };
        match decide_escape_action(ctx) {
            EscapeAction::CancelOutlineDrag => {
                self.sidebar.outline_drag.clear_active();
            }
            EscapeAction::CancelEditorBlockDrag => {
                if let Some(ed) = self.active_editor() {
                    ed.update(cx, |e, cx| {
                        e.cancel_block_drag(cx);
                    });
                }
            }
            EscapeAction::CloseFontPicker => {
                self.close_font_picker(cx);
                let _ = self.overlays.core.take_pending_focus();
                window.focus(&self.focus_handle);
            }
            EscapeAction::CloseQuickOpen | EscapeAction::CloseModal => {
                self.close_modal(Some(window), cx);
                return;
            }
            EscapeAction::DismissPopover => {
                self.dismiss_active_popover(cx);
                self.focus_active_editor(window, cx);
            }
            EscapeAction::CancelSidebarInlineEdit => {
                self.cancel_sidebar_inline_edit(Some(window), cx);
            }
            EscapeAction::CloseFindBar => {
                self.find.core.close();
                self.overlays.core.clear_focus_if(PendingFocusTarget::Find);
                self.overlays
                    .core
                    .clear_focus_if(PendingFocusTarget::Replace);
                self.clear_find_highlights(cx);
                self.focus_active_editor(window, cx);
            }
            EscapeAction::FocusEditorFromSidebarInput => {
                self.focus_active_editor(window, cx);
            }
            EscapeAction::ClearEditorActiveModes => {
                if let Some(ed) = self.active_editor() {
                    let cleared = ed.update(cx, |e, _| e.clear_active_edit_modes());
                    if cleared {
                        self.focus_active_editor(window, cx);
                    }
                }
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
        if let Some(target) = self.overlays.core.take_pending_focus() {
            match target {
                PendingFocusTarget::WindowBody => {
                    window.focus(&self.focus_handle);
                }
                PendingFocusTarget::Editor => {
                    if !self.overlays.has_active() {
                        self.focus_active_editor(window, cx);
                    }
                }
                PendingFocusTarget::Find => {
                    if self.find.visible && self.overlays.core.modal.is_none() {
                        self.find
                            .find_input
                            .update(cx, |inp, cx| inp.select_all_text(cx));
                        window.focus(&self.find.find_input.read(cx).focus_handle);
                    }
                }
                PendingFocusTarget::Replace => {
                    if self.find.visible && self.overlays.core.modal.is_none() {
                        self.find
                            .replace_input
                            .update(cx, |inp, cx| inp.select_all_text(cx));
                        window.focus(&self.find.replace_input.read(cx).focus_handle);
                    }
                }
                PendingFocusTarget::CodeLangPicker => {
                    if matches!(
                        self.overlays.core.popover,
                        Some(ActivePopover::CodeLangPicker(_))
                    ) {
                        window.focus(&self.overlays.code_lang_input.read(cx).focus_handle);
                    }
                }
                PendingFocusTarget::HeadingLevelPicker => {
                    if matches!(
                        self.overlays.core.popover,
                        Some(ActivePopover::HeadingLevelPicker(_))
                    ) {
                        window.focus(&self.overlays.heading_picker_focus);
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
                        .when(self.find.visible, |d| {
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
                .when(self.find.visible, |d| {
                    d.child(self.render_find_bar(window, cx))
                })
        };

        let splitter_el = if sb_progress > 0.01 {
            let c = &self.theme.colors;
            let resizing = self.sidebar.is_resizing;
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
                                this.sidebar.is_resizing = false;
                                this.schedule_config_save(cx);
                                cx.notify();
                            } else {
                                this.sidebar.is_resizing = true;
                                this.sidebar.resize_start_x = ev.position.x;
                                this.sidebar.resize_start_w = start_w;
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
                self.sidebar
                    .outline_drag
                    .drag
                    .as_ref()
                    .is_some_and(|d| d.activated)
                    || block_drag_active,
                |d| d.cursor(CursorStyle::ClosedHand),
            )
            .on_mouse_move(cx.listener(Self::on_app_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_app_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_app_mouse_up))
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                if this.sidebar.inline_edit.is_some() {
                    let inside = this
                        .sidebar
                        .inline_bounds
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
                self.sidebar
                    .outline_drag
                    .drag
                    .as_ref()
                    .filter(|d| d.activated),
                |d, drag| d.child(self.render_outline_drag_ghost(drag, window)),
            )
            .when_some(
                self.active_editor()
                    .and_then(|ed| ed.read(cx).render_block_drag_ghost_overlay(window)),
                |d, ghost| d.child(ghost),
            )
            .when_some(self.overlays.toast.as_ref(), |d, notice| {
                d.child(self.render_toast(notice, cx))
            })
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

#[cfg(test)]
mod tests {
    use super::outline_drag::should_commit_outline_drag;
    use super::search::{
        find_match_index_for_selection, is_valid_find_seed, should_refresh_find_on_doc_change,
    };
    use super::workspace_sync::{
        adaptive_doc_sync_interval, adaptive_tree_reconcile_interval,
        delete_success_toast_for_platform, should_skip_auto_save, stale_inline_edit_notice,
    };
    use super::{
        DeleteConfirmMode, SidebarInlineEdit, normalize_image_save_folder,
        should_apply_code_lang_picker_choice, should_apply_heading_level_picker_choice,
        step_cyclic_selection,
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
