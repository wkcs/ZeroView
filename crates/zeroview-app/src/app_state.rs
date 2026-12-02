use crate::actions::*;
use crate::editor_view::{EditorEvent, MarkdownEditor};
use crate::text_input::{SimpleInputEvent, SimpleTextInput};
use crate::theme_ext::RgbaExt;
use gpui::{
    Action, AnyView, App, Bounds, Context, CursorStyle, Entity, ExternalPaths, FocusHandle,
    Focusable, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollHandle, SharedString, Subscription, Task, Timer, Window, div, prelude::*, px,
};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use zeroview_core::{Document, FindMatch, FindOptions, ReloadOutcome, ViewMode, format_open_error};
use zeroview_export::{
    PandocFormat, export_html_file, export_pdf_file, export_with_pandoc, is_image_path,
    pandoc_available,
};
use zeroview_theme::{Theme, find_theme};
use zeroview_workspace::{
    AppConfig, SidebarTab, WatchMode, WatchSignal, WorkspaceTree, WorkspaceWatcher, create_folder,
    create_markdown_file, delete_entry, move_entry, next_available_folder_name,
    next_available_markdown_name, rename_entry,
};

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
    Themes,
    WordCount,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarInlineEdit {
    CreateFile { parent_dir: PathBuf },
    CreateFolder { parent_dir: PathBuf },
    Rename { target: PathBuf, is_dir: bool },
}

#[derive(Debug, Clone)]
pub struct DeleteConfirm {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub has_dirty_tab: bool,
}

/// 关闭范围：单个标签页、一组标签页或整个应用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseScope {
    Tab(usize),
    Tabs(Vec<usize>),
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
    Quit,
}

#[derive(Debug, Clone)]
pub struct SidebarDragEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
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

const BUILTIN_README_MD: &str = include_str!("../../../README.md");

pub struct ZeroViewApp {
    pub tabs: Vec<Entity<MarkdownEditor>>,
    pub active_tab: usize,
    pub next_doc_id: u64,
    pub config: AppConfig,
    pub theme: Theme,
    pub workspace_tree: WorkspaceTree,
    pub watcher: Option<WorkspaceWatcher>,
    watcher_task: Option<Task<()>>,
    last_tree_reconcile_at: Instant,
    pub show_find_bar: bool,
    pub show_replace_row: bool,
    pub find_input: Entity<SimpleTextInput>,
    pub replace_input: Entity<SimpleTextInput>,
    pub find_options: FindOptions,
    pub find_matches: Vec<FindMatch>,
    pub current_match_idx: Option<usize>,
    pub show_quick_open: bool,
    pub quick_open_input: Entity<SimpleTextInput>,
    pub sidebar_inline_edit: Option<SidebarInlineEdit>,
    pub sidebar_inline_input: Entity<SimpleTextInput>,
    pub sidebar_inline_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub hovered_tree_path: Option<PathBuf>,
    pub selected_tree_dir: Option<PathBuf>,
    pub pending_delete: Option<DeleteConfirm>,
    pub pending_close: Option<CloseConfirm>,
    pub pending_focus_editor: bool,
    pub show_about: bool,
    pub show_preferences: bool,
    /// 偏好设置里展开的字体选择器；关闭偏好设置时一并收起。
    pub font_picker: Option<FontPickTarget>,
    /// 字体选择器的搜索过滤输入。
    pub font_filter_input: Entity<SimpleTextInput>,
    /// 系统已安装字族，按字典序排序去重，供字体选择器过滤。
    pub font_families: Vec<String>,
    pub active_popover: Option<ActivePopover>,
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
    _subs: Vec<Subscription>,
}

impl ZeroViewApp {
    pub fn new(initial_paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = AppConfig::load();
        let custom_dir = AppConfig::custom_themes_dir();
        let theme = find_theme(&config.theme_id, Some(&custom_dir));

        let find_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("Find in document...", cx);
            inp.apply_theme(&theme);
            inp
        });
        let replace_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("Replace with...", cx);
            inp.apply_theme(&theme);
            inp
        });
        let quick_open_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("Quick Open file...", cx);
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
        // 系统字体列表在启动时取一次：字体选择器每帧过滤都复用这份数据。
        // 以 `.` 开头的是平台内部隐藏字族（如 .SystemUIFont），不适合展示给用户。
        let mut font_families = cx.text_system().all_font_names();
        font_families.retain(|name| !name.is_empty() && !name.starts_with('.'));
        font_families.sort_by_key(|name| name.to_lowercase());
        font_families.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

        // 双击 .md 等文件关联启动（或命令行只传了文件）时，不恢复上次的目录，
        // 避免顺带展开一个与本次打开无关的目录树；此时侧栏保持空白占位。
        let restore_last_workspace = initial_paths.is_empty();
        let mut workspace_tree = WorkspaceTree::default();
        if let Some(root) = config
            .last_workspace
            .clone()
            .filter(|p| restore_last_workspace && p.is_dir())
        {
            workspace_tree.set_root(root);
        }

        let s1 = cx.subscribe(&find_input, |this, _, event, cx| match event {
            SimpleInputEvent::Changed(_) => this.refresh_find(cx),
            SimpleInputEvent::Submitted(_) => this.find_next(cx),
        });
        let s2 = cx.subscribe(&replace_input, |this, _, event, cx| {
            if let SimpleInputEvent::Submitted(_) = event {
                this.replace_one(cx);
            }
        });
        let s3 = cx.subscribe(&quick_open_input, |_, _, _, cx| {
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

        // 双击 .md 等文件关联启动时直接进入专注阅读：隐藏侧栏，
        // 但不写入配置，避免影响下次从快捷方式正常启动的偏好。
        let has_file_arg = initial_paths.iter().any(|p| p.is_file());
        let has_dir_arg = initial_paths.iter().any(|p| p.is_dir());
        let focus_reading = has_file_arg && !has_dir_arg;
        let initial_sidebar_open = config.show_sidebar && !focus_reading;
        let init_sidebar_progress = if initial_sidebar_open { 1.0 } else { 0.0 };

        let mut app = Self {
            tabs: Vec::new(),
            active_tab: 0,
            next_doc_id: 1,
            config,
            theme,
            workspace_tree,
            watcher: None,
            watcher_task: None,
            last_tree_reconcile_at: Instant::now(),
            show_find_bar: false,
            show_replace_row: false,
            find_input,
            replace_input,
            find_options: FindOptions::default(),
            find_matches: Vec::new(),
            current_match_idx: None,
            show_quick_open: false,
            quick_open_input,
            sidebar_inline_edit: None,
            sidebar_inline_input,
            sidebar_inline_bounds: Rc::new(Cell::new(None)),
            hovered_tree_path: None,
            selected_tree_dir: None,
            pending_delete: None,
            pending_close: None,
            pending_focus_editor: false,
            show_about: false,
            show_preferences: false,
            font_picker: None,
            font_filter_input,
            font_families,
            active_popover: None,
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
            _subs: vec![s1, s2, s3, s4, s5],
        };

        for path in initial_paths {
            if path.is_dir() {
                app.set_workspace_root(path, cx);
            } else if path.is_file() {
                app.open_path(path, window, cx);
            }
        }
        // 未通过命令行指定目录但恢复了上次工作区时，补充挂接监听器。
        if !has_dir_arg && let Some(root) = app.workspace_tree.root.clone() {
            app.attach_workspace_watcher(&root, cx);
        }
        // 首次启动用内置 README 做引导；之后启动不再自动创建空白文档，
        // 主区域交给空状态提示引导用户打开 Markdown。
        if app.tabs.is_empty() && !app.config.welcome_shown {
            let doc = Document::new(app.alloc_doc_id(), BUILTIN_README_MD, None)
                .with_virtual_title("README.md");
            app.push_tab(doc, cx);
            app.config.welcome_shown = true;
            let _ = app.config.save();
        }

        // Background task: auto-save, watcher refresh, and toast expiration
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

        // 窗口重新获得焦点时主动核对目录树与已打开文档的外部变更。
        let activation_sub = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh_workspace_from_fs(cx);
                this.sync_external_changes(cx);
            }
        });
        app._subs.push(activation_sub);

        app
    }

    fn alloc_doc_id(&mut self) -> u64 {
        let id = self.next_doc_id;
        self.next_doc_id += 1;
        id
    }

    /// 为指定根目录创建文件系统监听器并启动异步防抖接收任务。
    fn attach_workspace_watcher(&mut self, root: &Path, cx: &mut Context<Self>) {
        let mut watcher = WorkspaceWatcher::watch(root);
        watcher.sync_visible_dirs(&self.workspace_tree.visible_watch_dirs());
        self.last_tree_reconcile_at = Instant::now();
        if watcher.mode() == WatchMode::PollingOnly {
            self.watcher = Some(watcher);
            self.watcher_task = None;
            return;
        }
        let rx = watcher.receiver();
        self.watcher = Some(watcher);

        let task = cx.spawn(async move |this, cx| {
            const DEBOUNCE_WINDOW: Duration = Duration::from_millis(150);
            const MAX_BATCH_WAIT: Duration = Duration::from_millis(400);
            loop {
                let Ok(first) = rx.recv().await else {
                    break;
                };
                let mut need_tree_refresh = false;
                let mut need_doc_sync = false;
                accumulate_watch_signal(&first, &mut need_tree_refresh, &mut need_doc_sync);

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
                        Some(sig) => {
                            accumulate_watch_signal(
                                &sig,
                                &mut need_tree_refresh,
                                &mut need_doc_sync,
                            );
                            while let Ok(more) = rx.try_recv() {
                                accumulate_watch_signal(
                                    &more,
                                    &mut need_tree_refresh,
                                    &mut need_doc_sync,
                                );
                            }
                        }
                        None => break,
                    }
                }

                let ok = this
                    .update(cx, |this, cx| {
                        if need_tree_refresh {
                            this.refresh_workspace_from_fs(cx);
                        }
                        if need_doc_sync {
                            this.sync_external_changes(cx);
                        }
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        });
        self.watcher_task = Some(task);
    }

    pub fn sync_watcher_visible_dirs(&mut self) {
        if let Some(watcher) = self.watcher.as_mut() {
            watcher.sync_visible_dirs(&self.workspace_tree.visible_watch_dirs());
        }
    }

    pub fn toggle_workspace_dir(&mut self, dir: &Path, cx: &mut Context<Self>) {
        self.selected_tree_dir = Some(dir.to_path_buf());
        self.workspace_tree.toggle_dir(dir);
        self.sync_watcher_visible_dirs();
        cx.notify();
    }

    /// 从磁盘重新核对可见目录树：仅在列表结构变化时重绘，并清理已失效的树交互状态。
    pub fn refresh_workspace_from_fs(&mut self, cx: &mut Context<Self>) -> bool {
        self.last_tree_reconcile_at = Instant::now();
        if self.workspace_tree.root.is_none() {
            return false;
        }
        let changed = self.workspace_tree.refresh_if_changed();
        if changed {
            self.sync_watcher_visible_dirs();
            if self
                .selected_tree_dir
                .as_ref()
                .is_some_and(|dir| !dir.is_dir())
            {
                self.selected_tree_dir = self.workspace_tree.root.clone();
            }
            if self.hovered_tree_path.as_ref().is_some_and(|p| {
                !self
                    .workspace_tree
                    .visible_nodes
                    .iter()
                    .any(|n| &n.path == p)
            }) {
                self.hovered_tree_path = None;
            }
            cx.notify();
        }
        if let Some(msg) = self
            .sidebar_inline_edit
            .as_ref()
            .and_then(stale_inline_edit_notice)
        {
            self.sidebar_inline_edit = None;
            self.sidebar_inline_bounds.set(None);
            self.notify_toast(msg, cx);
        }
        changed
    }

    fn background_tick(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = &self.toast {
            if t.created_at.elapsed() >= t.duration {
                self.toast = None;
                cx.notify();
            }
        }

        // 先同步磁盘删改状态，避免 auto_save 误将外部刚删除的文件重新写回磁盘。
        self.sync_external_changes(cx);

        // 关闭确认弹窗显示期间暂停自动保存，避免弹窗内容与实际状态不一致。
        if self.config.auto_save && self.pending_close.is_none() {
            let mut saved_any = false;
            for tab in &self.tabs {
                tab.update(cx, |ed, _| {
                    if ed.doc.dirty
                        && !ed.doc.disk_missing
                        && ed.doc.path.is_some()
                        && ed.doc.save().is_ok()
                    {
                        saved_any = true;
                    }
                });
            }
            if saved_any {
                // 自动保存后需要重绘，标签页上的未保存圆点才会消失。
                cx.notify();
            }
        }

        // 轻量兜底巡检：仅核对当前展开的可见目录，覆盖网络盘、云盘与软链接等无事件场景。
        let reconcile_interval = tree_reconcile_interval(self.watcher.as_ref().map(|w| w.mode()));
        if self.workspace_tree.root.is_some()
            && self.last_tree_reconcile_at.elapsed() >= reconcile_interval
        {
            self.refresh_workspace_from_fs(cx);
        }
    }

    /// 轮询已打开文件的磁盘版本，发现外部改写、删除或恢复后同步状态。
    /// 打开与每次保存都会记下版本，因此自动保存不会被误判成外部修改。
    pub(crate) fn sync_external_changes(&mut self, cx: &mut Context<Self>) {
        if self.tabs.is_empty() || self.pending_close.is_some() {
            return;
        }
        let mut reloaded: Vec<String> = Vec::new();
        let mut conflicts: Vec<String> = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        let mut restored: Vec<String> = Vec::new();
        for tab in &self.tabs {
            tab.update(cx, |ed, cx| match ed.reload_from_disk(cx) {
                ReloadOutcome::Reloaded => reloaded.push(ed.doc.title()),
                ReloadOutcome::Conflict => conflicts.push(ed.doc.title()),
                ReloadOutcome::Missing => missing.push(ed.doc.title()),
                ReloadOutcome::Restored => restored.push(ed.doc.title()),
                ReloadOutcome::NoFile | ReloadOutcome::Unchanged => {}
            });
        }
        if !reloaded.is_empty() && self.show_find_bar {
            self.refresh_find(cx);
        }
        if !missing.is_empty() {
            self.notify_error_toast(
                format!(
                    "「{}」已在磁盘上被删除或移走，已保留当前内容并标为未保存",
                    missing.join("、")
                ),
                cx,
            );
        } else if !conflicts.is_empty() {
            self.notify_error_toast(
                format!(
                    "「{}」已被外部修改，但有未保存的编辑，已保留本地版本",
                    conflicts.join("、")
                ),
                cx,
            );
        } else if !reloaded.is_empty() {
            self.notify_toast(format!("已同步「{}」的磁盘内容", reloaded.join("、")), cx);
        } else if !restored.is_empty() {
            self.notify_toast(format!("「{}」已在磁盘恢复", restored.join("、")), cx);
        }
        if !missing.is_empty()
            || !conflicts.is_empty()
            || !reloaded.is_empty()
            || !restored.is_empty()
        {
            cx.notify();
        }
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

    pub fn focus_active_editor(&self, window: &mut Window, cx: &App) {
        match self.active_editor() {
            Some(ed) => window.focus(&ed.read(cx).focus_handle),
            // 没有文档时把焦点交还窗口主体，空状态下快捷键依然可用。
            None => window.focus(&self.focus_handle),
        }
    }

    /// 关闭最后一个文档后的收尾：回到空状态页，不再补一个空白文档。
    fn enter_empty_state(&mut self) {
        self.active_tab = 0;
        self.show_find_bar = false;
        self.show_replace_row = false;
        self.find_matches.clear();
        self.current_match_idx = None;
    }

    fn push_tab(&mut self, doc: Document, cx: &mut Context<Self>) {
        let theme = self.theme.clone();
        let config = self.config.clone();
        let editor = cx.new(|cx| MarkdownEditor::new(doc, theme, config, cx));
        let sub = cx.subscribe(&editor, |this, _, event, cx| match event {
            EditorEvent::DocumentChanged => {
                if this.show_find_bar {
                    this.refresh_find(cx);
                }
                cx.notify();
            }
            EditorEvent::OpenExternalFile(path) => {
                this.open_path_no_window(path.clone(), cx);
            }
            EditorEvent::Notify(msg) => {
                this.notify_toast(msg.clone(), cx);
            }
        });
        self._subs.push(sub);
        self.tabs.push(editor);
        self.active_tab = self.tabs.len() - 1;
        cx.notify();
    }

    pub fn new_empty_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc = Document::new(self.alloc_doc_id(), "", None);
        self.push_tab(doc, cx);
        self.focus_active_editor(window, cx);
    }

    pub fn switch_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix < self.tabs.len() {
            self.active_tab = ix;
            self.focus_active_editor(window, cx);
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
            self.active_popover = None;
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
        self.remove_tab_at(ix, cx);
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    /// 移除指定标签页并修正活动标签索引（不负责焦点与重绘）。
    fn remove_tab_at(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let closed_readme =
            self.tabs[ix].read(cx).doc.virtual_title.as_deref() == Some("README.md");
        if closed_readme && !self.config.welcome_shown {
            self.config.welcome_shown = true;
            let _ = self.config.save();
        }
        self.tabs.remove(ix);
        if self.tabs.is_empty() {
            self.enter_empty_state();
        } else if ix < self.active_tab {
            self.active_tab -= 1;
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
    }

    /// 一次性关闭多个标签页：按下标从后往前移除，避免索引错位。
    fn close_tabs_now(&mut self, indices: &[usize], window: &mut Window, cx: &mut Context<Self>) {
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
        self.active_popover = None;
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

    fn build_close_confirm(&self, scope: CloseScope, cx: &App) -> CloseConfirm {
        let titles = self
            .tabs
            .iter()
            .filter(|tab| tab.read(cx).doc.dirty)
            .map(|tab| tab.read(cx).doc.title())
            .collect();
        CloseConfirm { scope, titles }
    }

    /// 退出整个应用（菜单 / Ctrl+Q）：有未保存修改时先询问。
    pub fn request_quit(&mut self, cx: &mut Context<Self>) {
        if self.pending_close.is_some() {
            return;
        }
        if self.dirty_tab_indices(cx).is_empty() {
            cx.quit();
            return;
        }
        self.active_popover = None;
        self.pending_close = Some(self.build_close_confirm(CloseScope::Quit, cx));
        cx.notify();
    }

    /// 由 `on_window_should_close` 调用：返回 false 可阻止窗口关闭。
    pub fn should_allow_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pending_close.is_some() {
            return false;
        }
        if self.dirty_tab_indices(cx).is_empty() {
            return true;
        }
        self.active_popover = None;
        self.pending_close = Some(self.build_close_confirm(CloseScope::Quit, cx));
        cx.notify();
        false
    }

    pub fn cancel_pending_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_close = None;
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    /// “保存并关闭 / 保存并退出”。
    pub fn confirm_close_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.pending_close.clone() else {
            return;
        };
        self.pending_close = None;
        match confirm.scope {
            CloseScope::Tab(ix) if ix < self.tabs.len() => {
                let ed = self.tabs[ix].clone();
                if ed.read(cx).doc.path.is_some() {
                    match ed.update(cx, |e, _| e.doc.save()) {
                        Ok(()) => self.close_tab_now(ix, window, cx),
                        Err(err) => self.notify_error_toast(format!("保存失败：{err}"), cx),
                    }
                } else {
                    // 未命名的文档先另存为，保存成功后再关闭。
                    self.save_tab_as_then(ix, SaveAfter::CloseTab, window, cx);
                }
            }
            CloseScope::Tab(_) => {}
            CloseScope::Tabs(targets) => self.save_dirty_then_close_tabs(targets, window, cx),
            CloseScope::Quit => self.save_dirty_then_quit(window, cx),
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
            CloseScope::Quit => cx.quit(),
        }
    }

    /// 批量关闭前保存所有脏文档；未命名的文档逐个弹出另存为。
    fn save_dirty_then_close_tabs(
        &mut self,
        targets: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dirty: Vec<usize> = targets
            .iter()
            .copied()
            .filter(|&ix| ix < self.tabs.len() && self.tabs[ix].read(cx).doc.dirty)
            .collect();
        for &ix in &dirty {
            let ed = self.tabs[ix].clone();
            if ed.read(cx).doc.path.is_some() {
                if let Err(err) = ed.update(cx, |e, _| e.doc.save()) {
                    self.notify_error_toast(format!("保存失败：{err}"), cx);
                    return;
                }
            }
        }
        let unnamed = dirty
            .into_iter()
            .find(|&ix| self.tabs[ix].read(cx).doc.path.is_none());
        match unnamed {
            Some(ix) => self.save_tab_as_then(ix, SaveAfter::CloseTabs(targets), window, cx),
            None => self.close_tabs_now(&targets, window, cx),
        }
    }

    /// 退出前保存所有脏文档；未命名的文档逐个弹出另存为。
    fn save_dirty_then_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for ix in self.dirty_tab_indices(cx) {
            let ed = self.tabs[ix].clone();
            if ed.read(cx).doc.path.is_some() {
                if let Err(err) = ed.update(cx, |e, _| e.doc.save()) {
                    self.notify_error_toast(format!("保存失败：{err}"), cx);
                    return;
                }
            }
        }
        let unnamed = self
            .dirty_tab_indices(cx)
            .into_iter()
            .find(|ix| self.tabs[*ix].read(cx).doc.path.is_none());
        match unnamed {
            Some(ix) => self.save_tab_as_then(ix, SaveAfter::Quit, window, cx),
            None => cx.quit(),
        }
    }

    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_path_no_window(path, cx);
        self.focus_active_editor(window, cx);
    }

    fn open_path_no_window(&mut self, path: PathBuf, cx: &mut Context<Self>) {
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
            self.active_tab = existing;
            cx.notify();
            return;
        }
        let id = self.alloc_doc_id();
        match Document::open_file(id, &path) {
            Ok(doc) => {
                self.config.record_recent_file(&path);
                let _ = self.config.save();
                // 打开单个文件只打开文件本身，不再自动把所在文件夹作为工作区打开。
                self.push_tab(doc, cx);
            }
            Err(err) => {
                self.notify_error_toast(format_open_error(&path, &err), cx);
            }
        }
    }

    pub fn set_workspace_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.workspace_tree.set_root(root);
        let Some(norm_root) = self.workspace_tree.root.clone() else {
            return;
        };
        self.selected_tree_dir = Some(norm_root.clone());
        self.attach_workspace_watcher(&norm_root, cx);
        self.config.record_recent_folder(&norm_root);
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Files;
        let _ = self.config.save();
        cx.notify();
    }

    pub fn apply_theme_by_id(&mut self, id: &str, cx: &mut Context<Self>) {
        let custom_dir = AppConfig::custom_themes_dir();
        let theme = find_theme(id, Some(&custom_dir));
        self.theme = theme.clone();
        self.config.theme_id = theme.id.clone();
        let _ = self.config.save();
        self.sync_config_to_tabs(cx);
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
        let _ = self.config.save();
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
        cx.notify();
    }

    pub fn toggle_popover(&mut self, target: ActivePopover, cx: &mut Context<Self>) {
        if self.active_popover.as_ref() == Some(&target) {
            self.active_popover = None;
        } else {
            self.active_popover = Some(target);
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
        self.active_popover = Some(ActivePopover::TreeContext {
            target,
            is_dir,
            is_root,
            position,
        });
        cx.notify();
    }

    pub fn open_tab_context_menu(
        &mut self,
        tab_index: usize,
        path: PathBuf,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.active_popover = Some(ActivePopover::TabContext {
            tab_index,
            path,
            position,
        });
        cx.notify();
    }

    pub fn copy_path_to_clipboard(&mut self, path: &Path, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.display().to_string()));
        self.notify_toast("已复制完整路径", cx);
    }

    pub fn reveal_in_file_manager(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Err(err) = reveal_path_in_file_manager(path) {
            self.notify_error_toast(format!("打开所在文件夹失败: {err}"), cx);
        }
    }

    pub fn dispatch_editor_action<A: Action>(
        &mut self,
        action: A,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_popover = None;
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
        self.push_tab(doc, cx);
        self.focus_active_editor(window, cx);
    }

    fn ensure_files_sidebar_visible(&mut self, cx: &mut Context<Self>) {
        if !self.sidebar_open {
            self.set_sidebar_open(true);
        }
        self.config.sidebar_tab = SidebarTab::Files;
        let _ = self.config.save();
        cx.notify();
    }

    pub fn workspace_create_target_dir(&self, cx: &App) -> Option<PathBuf> {
        let root = self.workspace_tree.root.as_ref()?;
        if let Some(sel_dir) = self.selected_tree_dir.as_ref() {
            if sel_dir.starts_with(root) && sel_dir.is_dir() {
                return Some(sel_dir.clone());
            }
        }
        if let Some(parent) = self.active_editor().and_then(|e| {
            e.read(cx)
                .doc
                .path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf))
        }) {
            if parent.starts_with(root) && parent.is_dir() {
                return Some(parent);
            }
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
            || self.show_about
    }

    pub fn move_workspace_entry(
        &mut self,
        from: PathBuf,
        is_dir: bool,
        target_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.active_popover = None;
        match move_entry(&from, &target_dir) {
            Ok(dest) => {
                self.sync_paths_after_rename(&from, &dest, is_dir, cx);
                if self.selected_tree_dir.as_ref() == Some(&from) && is_dir {
                    self.selected_tree_dir = Some(dest.clone());
                }
                self.workspace_tree.expanded_dirs.insert(target_dir.clone());
                self.workspace_tree.refresh();
                self.sync_watcher_visible_dirs();
                let item_name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("文件");
                let dir_name = target_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("文件夹");
                self.notify_toast(format!("已将 {item_name} 移动至 {dir_name}"), cx);
            }
            Err(err) => {
                self.notify_error_toast(format!("移动失败: {err}"), cx);
            }
        }
        cx.notify();
    }

    pub fn start_create_doc_in_dir(
        &mut self,
        parent_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_popover = None;
        self.ensure_files_sidebar_visible(cx);
        self.workspace_tree.expanded_dirs.insert(parent_dir.clone());
        self.workspace_tree.refresh();
        self.sync_watcher_visible_dirs();

        let default_name = next_available_markdown_name(&parent_dir, "Note");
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
        self.active_popover = None;
        self.ensure_files_sidebar_visible(cx);
        self.workspace_tree.expanded_dirs.insert(parent_dir.clone());
        self.workspace_tree.refresh();
        self.sync_watcher_visible_dirs();

        let default_name = next_available_folder_name(&parent_dir, "新建文件夹");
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
        self.active_popover = None;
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
        window: Option<&mut Window>,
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

        match edit {
            SidebarInlineEdit::CreateFile { parent_dir } => {
                match create_markdown_file(&parent_dir, &raw_name) {
                    Ok(path) => {
                        self.sidebar_inline_edit = None;
                        self.sidebar_inline_bounds.set(None);
                        self.workspace_tree.expanded_dirs.insert(parent_dir);
                        self.workspace_tree.refresh();
                        self.sync_watcher_visible_dirs();
                        self.open_path_no_window(path.clone(), cx);
                        if let Some(w) = window {
                            self.focus_active_editor(w, cx);
                        } else {
                            self.pending_focus_editor = true;
                        }
                        let file_label =
                            path.file_name().and_then(|n| n.to_str()).unwrap_or("文档");
                        self.notify_toast(format!("已新建文档 {file_label}"), cx);
                    }
                    Err(err) => {
                        self.notify_error_toast(format!("新建文档失败: {err}"), cx);
                    }
                }
            }
            SidebarInlineEdit::CreateFolder { parent_dir } => {
                match create_folder(&parent_dir, &raw_name) {
                    Ok(dir_path) => {
                        self.sidebar_inline_edit = None;
                        self.sidebar_inline_bounds.set(None);
                        self.workspace_tree.expanded_dirs.insert(parent_dir);
                        self.workspace_tree.expanded_dirs.insert(dir_path.clone());
                        self.workspace_tree.refresh();
                        self.sync_watcher_visible_dirs();
                        if let Some(w) = window {
                            self.focus_active_editor(w, cx);
                        } else {
                            self.pending_focus_editor = true;
                        }
                        let dir_label = dir_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("文件夹");
                        self.notify_toast(format!("已新建文件夹 {dir_label}"), cx);
                    }
                    Err(err) => {
                        self.notify_error_toast(format!("新建文件夹失败: {err}"), cx);
                    }
                }
            }
            SidebarInlineEdit::Rename { target, is_dir } => {
                match rename_entry(&target, &raw_name) {
                    Ok(dest) => {
                        self.sidebar_inline_edit = None;
                        self.sidebar_inline_bounds.set(None);
                        self.sync_paths_after_rename(&target, &dest, is_dir, cx);
                        self.workspace_tree.refresh();
                        self.sync_watcher_visible_dirs();
                        if let Some(w) = window {
                            self.focus_active_editor(w, cx);
                        } else {
                            self.pending_focus_editor = true;
                        }
                        let new_label = dest.file_name().and_then(|n| n.to_str()).unwrap_or("文件");
                        self.notify_toast(format!("已重命名为 {new_label}"), cx);
                    }
                    Err(err) => {
                        self.notify_error_toast(format!("重命名失败: {err}"), cx);
                    }
                }
            }
        }
        cx.notify();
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
            } else if is_dir {
                if let Ok(rel) = recent.strip_prefix(from) {
                    *recent = to.join(rel);
                }
            }
        }
        let _ = self.config.save();
    }

    pub fn request_delete_entry(&mut self, target: PathBuf, is_dir: bool, cx: &mut Context<Self>) {
        self.active_popover = None;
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
        });
        cx.notify();
    }

    pub fn confirm_delete_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.pending_delete.take() else {
            return;
        };
        match delete_entry(&confirm.path) {
            Ok(()) => {
                if self.sidebar_inline_edit.as_ref().is_some_and(|e| match e {
                    SidebarInlineEdit::CreateFile { parent_dir }
                    | SidebarInlineEdit::CreateFolder { parent_dir } => {
                        parent_dir.starts_with(&confirm.path)
                    }
                    SidebarInlineEdit::Rename { target, .. } => target.starts_with(&confirm.path),
                }) {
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
                    let matches = self.tabs[ix].read(cx).doc.path.as_ref().is_some_and(|p| {
                        if confirm.is_dir {
                            p.starts_with(&confirm.path)
                        } else {
                            p == &confirm.path
                        }
                    });
                    if matches {
                        self.tabs.remove(ix);
                        if ix < self.active_tab {
                            self.active_tab = self.active_tab.saturating_sub(1);
                        }
                    }
                }
                if self.tabs.is_empty() {
                    self.enter_empty_state();
                } else if self.active_tab >= self.tabs.len() {
                    self.active_tab = self.tabs.len() - 1;
                }

                self.config.recent_files.retain(|p| {
                    if confirm.is_dir {
                        !p.starts_with(&confirm.path)
                    } else {
                        p != &confirm.path
                    }
                });
                let _ = self.config.save();
                self.workspace_tree.refresh();
                self.sync_watcher_visible_dirs();
                self.focus_active_editor(window, cx);
                self.notify_toast(format!("已删除 {}", confirm.name), cx);
            }
            Err(err) => {
                self.notify_error_toast(format!("删除失败: {err}"), cx);
            }
        }
        cx.notify();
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

    pub fn save_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        if ed.read(cx).doc.path.is_some() {
            let was_missing = ed.read(cx).doc.disk_missing;
            let res = ed.update(cx, |e, _| e.doc.save());
            match res {
                Ok(()) => {
                    if was_missing {
                        self.refresh_workspace_from_fs(cx);
                    }
                    self.notify_toast("Saved", cx);
                }
                Err(err) => self.notify_toast(format!("Save failed: {err}"), cx),
            }
            cx.notify();
        } else {
            self.prompt_save_as(window, cx);
        }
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
        let (dir, title) = {
            let r = ed.read(cx);
            let dir = r
                .doc
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
                .or_else(|| self.workspace_tree.root.clone());
            (dir, r.doc.title())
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
                    let _ = cx.update(|window, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |this, cx| {
                                let res = ed.update(cx, |e, _| e.doc.save_as(dest.clone()));
                                match res {
                                    Ok(()) => {
                                        this.config.record_recent_file(&dest);
                                        let _ = this.config.save();
                                        this.workspace_tree.refresh();
                                        this.sync_watcher_visible_dirs();
                                        this.notify_toast(format!("Saved {}", dest.display()), cx);
                                        this.run_save_after(ix, after, window, cx);
                                    }
                                    Err(err) => {
                                        this.notify_error_toast(format!("Save failed: {err}"), cx)
                                    }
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
            SaveAfter::Quit => self.save_dirty_then_quit(window, cx),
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
                    let res = export_html_file(&dest, &title, &md, &theme);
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
                    let res = export_pdf_file(&dest, &doc_clone, &theme);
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
                    let tmp_md = std::env::temp_dir()
                        .join(format!("zeroview_pandoc_{}.md", std::process::id()));
                    let res = std::fs::write(&tmp_md, md)
                        .map_err(|e| e.to_string())
                        .and_then(|_| export_with_pandoc(&tmp_md, &dest, fmt));
                    let _ = std::fs::remove_file(&tmp_md);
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
        if self.active_editor().is_none() {
            return;
        }
        self.show_find_bar = true;
        self.show_replace_row = with_replace;
        window.focus(&self.find_input.read(cx).focus_handle);
        self.refresh_find(cx);
        cx.notify();
    }

    pub fn clear_find_highlights(&mut self, cx: &mut Context<Self>) {
        self.find_matches.clear();
        self.current_match_idx = None;
        if let Some(ed) = self.active_editor() {
            ed.update(cx, |e, cx| {
                e.find_matches.clear();
                e.active_find_idx = None;
                cx.notify();
            });
        }
        cx.notify();
    }

    pub fn refresh_find(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let query = self.find_input.read(cx).text().to_string();
        self.find_options.query = query;
        let opts = self.find_options.clone();
        let matches = ed.read(cx).doc.find_all(&opts).unwrap_or_default();
        self.find_matches = matches.clone();
        let idx = ed.update(cx, |e, cx| {
            let idx = e.doc.jump_next_match(&matches);
            e.find_matches = matches;
            e.active_find_idx = idx;
            if idx.is_some() {
                e.scroll_to_cursor();
            }
            cx.notify();
            idx
        });
        self.current_match_idx = idx;
        cx.notify();
    }

    pub fn find_next(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let matches = self.find_matches.clone();
        let idx = ed.update(cx, |e, cx| {
            let idx = e.doc.jump_next_match(&matches);
            e.active_find_idx = idx;
            if idx.is_some() {
                e.scroll_to_cursor();
            }
            cx.notify();
            idx
        });
        self.current_match_idx = idx;
        cx.notify();
    }

    pub fn find_prev(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let matches = self.find_matches.clone();
        let idx = ed.update(cx, |e, cx| {
            let idx = e.doc.jump_prev_match(&matches);
            e.active_find_idx = idx;
            if idx.is_some() {
                e.scroll_to_cursor();
            }
            cx.notify();
            idx
        });
        self.current_match_idx = idx;
        cx.notify();
    }

    pub fn replace_one(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let rep = self.replace_input.read(cx).text().to_string();
        let opts = self.find_options.clone();
        ed.update(cx, |e, cx| {
            e.doc.replace_current_match(&opts, &rep);
            cx.notify();
        });
        self.refresh_find(cx);
    }

    pub fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let rep = self.replace_input.read(cx).text().to_string();
        let opts = self.find_options.clone();
        let count = ed.update(cx, |e, cx| {
            let c = e.doc.replace_all_matches(&opts, &rep);
            cx.notify();
            c
        });
        self.notify_toast(format!("Replaced {count} matches"), cx);
        self.refresh_find(cx);
    }

    // --- Top-level Action Handlers ---

    pub fn sidebar_width_clamped(&self, window: &Window) -> f32 {
        let max_w = (f32::from(window.viewport_size().width) * 0.48).clamp(320.0, 640.0);
        self.config.sidebar_width.clamp(160.0, max_w)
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
        if let Some(ed) = self.active_editor() {
            ed.update(cx, |e, cx| {
                let _ = e.handle_scrollbar_drag_move(event.position.y, cx);
            });
        }
    }

    fn on_app_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_resizing_sidebar {
            self.is_resizing_sidebar = false;
            let _ = self.config.save();
            cx.notify();
        }
        if let Some(ed) = self.active_editor() {
            ed.update(cx, |e, cx| e.end_scrollbar_drag(cx));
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
        self.set_sidebar_open(!self.sidebar_open);
        let _ = self.config.save();
        cx.notify();
    }

    pub fn toggle_source_mode(
        &mut self,
        _: &ToggleSourceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        if let Some(parent) = path.parent() {
            if self
                .workspace_tree
                .root
                .as_ref()
                .is_some_and(|r| path.starts_with(r))
            {
                self.workspace_tree
                    .expanded_dirs
                    .insert(parent.to_path_buf());
                self.workspace_tree.refresh();
                self.sync_watcher_visible_dirs();
            }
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
    fn on_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tab(self.active_tab, window, cx);
    }
    fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        self.request_quit(cx);
    }
    fn on_export_docx(&mut self, _: &ExportDocx, window: &mut Window, cx: &mut Context<Self>) {
        self.export_pandoc_format(PandocFormat::Docx, window, cx);
    }
    fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(false, window, cx);
    }
    fn on_replace(&mut self, _: &Replace, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(true, window, cx);
    }
    fn on_quick_open(&mut self, _: &QuickOpen, window: &mut Window, cx: &mut Context<Self>) {
        self.show_quick_open = !self.show_quick_open;
        if self.show_quick_open {
            window.focus(&self.quick_open_input.read(cx).focus_handle);
        } else {
            self.focus_active_editor(window, cx);
        }
        cx.notify();
    }
    fn on_toggle_prefs(&mut self, _: &TogglePreferences, _: &mut Window, cx: &mut Context<Self>) {
        self.show_preferences = !self.show_preferences;
        if !self.show_preferences {
            self.close_font_picker(cx);
        }
        cx.notify();
    }
    pub fn on_show_files(&mut self, _: &ShowFilesTab, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Files;
        let _ = self.config.save();
        cx.notify();
    }
    pub fn on_show_outline(&mut self, _: &ShowOutlineTab, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Outline;
        let _ = self.config.save();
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
        if self.pending_close.is_some() {
            self.pending_close = None;
            self.focus_active_editor(window, cx);
        } else if self.pending_delete.is_some() {
            self.pending_delete = None;
            self.focus_active_editor(window, cx);
        } else if self.sidebar_inline_edit.is_some() {
            self.cancel_sidebar_inline_edit(Some(window), cx);
        } else if self.show_quick_open {
            self.show_quick_open = false;
            self.focus_active_editor(window, cx);
        } else if self.show_preferences {
            // 字体选择器展开时，Esc 先收起选择器，再按一次才关弹窗。
            if self.font_picker.is_some() {
                self.close_font_picker(cx);
            } else {
                self.show_preferences = false;
                self.focus_active_editor(window, cx);
            }
        } else if self.show_about {
            self.show_about = false;
            self.focus_active_editor(window, cx);
        } else if self.active_popover.is_some() {
            self.active_popover = None;
        } else if self.show_find_bar {
            self.show_find_bar = false;
            self.clear_find_highlights(cx);
            self.focus_active_editor(window, cx);
        } else if let Some(ed) = self.active_editor() {
            let cleared = ed.update(cx, |e, _| {
                let had = e.active_table_cell.is_some()
                    || e.active_source_block.is_some()
                    || e.active_table_source.is_some();
                e.active_table_cell = None;
                e.active_source_block = None;
                e.active_table_source = None;
                had
            });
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
        let sb_progress = self.step_sidebar_animation(window);
        let full_sb_w = self.sidebar_width_clamped(window);
        let visible_sb_w = full_sb_w * sb_progress;

        let editor_area = if let Some(ed) = self.active_editor() {
            div()
                .flex_1()
                .h_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(ed)
        } else {
            div()
                .flex_1()
                .h_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(self.render_empty_state(cx))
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
                                let _ = this.config.save();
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

        div()
            .id("zeroview-app")
            .size_full()
            .bg(self.theme.colors.window_bg.gpui())
            .text_color(self.theme.colors.text_primary.gpui())
            .flex()
            .flex_col()
            .relative()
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
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::export_html_action))
            .on_action(cx.listener(Self::export_pdf_action))
            .on_action(cx.listener(Self::on_export_docx))
            .on_action(cx.listener(Self::on_toggle_about))
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(Self::on_replace))
            .on_action(cx.listener(Self::on_quick_open))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_source_mode))
            .on_action(cx.listener(Self::toggle_focus_mode))
            .on_action(cx.listener(Self::toggle_typewriter_mode))
            .on_action(cx.listener(Self::on_toggle_prefs))
            .on_action(cx.listener(Self::on_show_files))
            .on_action(cx.listener(Self::on_show_outline))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_reset))
            .on_action(cx.listener(Self::on_escape))
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                for p in paths.paths() {
                    if p.is_dir() {
                        this.set_workspace_root(p.clone(), cx);
                    } else if !is_image_path(p) {
                        this.open_path(p.clone(), window, cx);
                    }
                }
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
            .when(self.show_find_bar, |d| {
                d.child(self.render_find_bar(window, cx))
            })
            .when(self.has_active_overlay(), |d| {
                d.child(self.render_popovers_and_modals(window, cx))
            })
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

/// 将单个文件系统监听信号合并进批处理刷新标志：
/// 结构变化与模糊重扫同时触发目录树刷新与文档核对，纯内容修改仅同步已打开文档。
fn accumulate_watch_signal(
    signal: &WatchSignal,
    need_tree_refresh: &mut bool,
    need_doc_sync: &mut bool,
) {
    match signal {
        WatchSignal::TreeChanged | WatchSignal::Rescan => {
            *need_tree_refresh = true;
            *need_doc_sync = true;
        }
        WatchSignal::ContentChanged(_) => {
            *need_doc_sync = true;
        }
    }
}

/// 根据当前监听降级模式返回目录树兜底巡检周期。
fn tree_reconcile_interval(mode: Option<WatchMode>) -> Duration {
    match mode {
        Some(WatchMode::FullRecursive) => Duration::from_secs(4),
        _ => Duration::from_millis(1200),
    }
}

/// 当外部删除了行内编辑目标或其父目录时，返回需提示用户的失效原因。
fn stale_inline_edit_notice(edit: &SidebarInlineEdit) -> Option<&'static str> {
    match edit {
        SidebarInlineEdit::CreateFile { parent_dir }
        | SidebarInlineEdit::CreateFolder { parent_dir }
            if !parent_dir.is_dir() =>
        {
            Some("目标文件夹已不存在")
        }
        SidebarInlineEdit::Rename { target, .. } if !target.exists() => Some("目标项目已不存在"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SidebarInlineEdit, accumulate_watch_signal, stale_inline_edit_notice,
        tree_reconcile_interval,
    };
    use std::path::PathBuf;
    use std::time::Duration;
    use zeroview_workspace::{WatchMode, WatchSignal};

    #[test]
    fn accumulates_watch_signals_into_refresh_flags() {
        let mut tree = false;
        let mut doc = false;
        accumulate_watch_signal(
            &WatchSignal::ContentChanged(PathBuf::from("a.md")),
            &mut tree,
            &mut doc,
        );
        assert!(!tree);
        assert!(doc);

        accumulate_watch_signal(&WatchSignal::TreeChanged, &mut tree, &mut doc);
        assert!(tree);
        assert!(doc);

        let mut tree2 = false;
        let mut doc2 = false;
        accumulate_watch_signal(&WatchSignal::Rescan, &mut tree2, &mut doc2);
        assert!(tree2);
        assert!(doc2);
    }

    #[test]
    fn selects_reconcile_interval_by_watch_mode() {
        assert_eq!(
            tree_reconcile_interval(Some(WatchMode::FullRecursive)),
            Duration::from_secs(4)
        );
        assert_eq!(
            tree_reconcile_interval(Some(WatchMode::DegradedVisibleOnly)),
            Duration::from_millis(1200)
        );
        assert_eq!(
            tree_reconcile_interval(Some(WatchMode::PollingOnly)),
            Duration::from_millis(1200)
        );
        assert_eq!(tree_reconcile_interval(None), Duration::from_millis(1200));
    }

    #[test]
    fn detects_stale_sidebar_inline_edits() {
        let base = std::env::temp_dir().join(format!(
            "zeroview_app_inline_edit_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("note.md");
        std::fs::write(&file, "# hi").unwrap();

        assert_eq!(
            stale_inline_edit_notice(&SidebarInlineEdit::CreateFile {
                parent_dir: base.clone()
            }),
            None
        );
        assert_eq!(
            stale_inline_edit_notice(&SidebarInlineEdit::Rename {
                target: file.clone(),
                is_dir: false
            }),
            None
        );

        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            stale_inline_edit_notice(&SidebarInlineEdit::Rename {
                target: file,
                is_dir: false
            }),
            Some("目标项目已不存在")
        );

        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(
            stale_inline_edit_notice(&SidebarInlineEdit::CreateFolder { parent_dir: base }),
            Some("目标文件夹已不存在")
        );
    }
}
