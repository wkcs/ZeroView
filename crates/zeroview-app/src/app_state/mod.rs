mod export;
mod hot_exit;
mod outline_drag;
mod overlays;
mod search;
pub(crate) mod state;
mod tabs;
mod workspace_sync;

#[cfg(not(target_os = "macos"))]
pub use state::TopMenuKind;
pub use state::{
    ActiveModal, ActivePopover, CloseConfirm, CloseScope, DeleteConfirm, DeleteConfirmMode,
    FontPickTarget, PrefsTab, ReloadConfirm, SidebarInlineEdit, ToastNotice,
};
use state::{
    FindBarState, GlobalSearchState, ModalActionGuard, OutlineDragState, OverlayState,
    QuickOpenState, SidebarUiState, WorkspaceSyncState,
};
pub(crate) use state::{OutlineDropTarget, PendingFocusTarget, step_cyclic_selection};
use tabs::BUILTIN_README_MD;

use crate::editor_view::MarkdownEditor;
use crate::io_pool::{run_background_io, run_blocking_io, run_compute, spawn_watcher_service};
use crate::text_input::{SimpleInputEvent, SimpleTextInput};
use crate::theme_ext::RgbaExt;
use gpui::{
    AnyView, App, Context, CursorStyle, Entity, ExternalPaths, FocusHandle, Focusable, Hsla,
    MouseButton, MouseDownEvent, ScrollHandle, ScrollStrategy, SharedString, Subscription, Timer,
    UniformListScrollHandle, Window, div, prelude::*, px,
};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use zeroview_core::Document;
use zeroview_export::is_image_path;
use zeroview_theme::{Theme, builtin_themes};
use zeroview_workspace::{AppConfig, SidebarTab, is_markdown_file};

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
            .py(px(4.0))
            .rounded(px(crate::design_tokens::radius::CONTROL))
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
    /// Hot Exit 草稿快照运行期状态（防抖代际与草稿键）。
    pub(crate) hot_exit: hot_exit::HotExitState,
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
        log::info!(
            target: "config",
            "加载配置: theme={}, auto_save={}, recent_files={}, last_workspace={:?}",
            config.theme_id,
            config.auto_save,
            config.recent_files.len(),
            config.last_workspace
        );
        // 启动首帧先零磁盘 I/O 使用内置主题，避免自定义主题目录扫描阻塞首屏；随后后台异步合并自定义主题。
        let available_themes = builtin_themes();
        let theme = available_themes
            .iter()
            .find(|t| t.id.eq_ignore_ascii_case(&config.theme_id))
            .cloned()
            .unwrap_or_else(|| available_themes[0].clone());

        let find_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("查找", cx).with_nav_keys(true);
            inp.apply_theme(&theme);
            inp
        });
        let replace_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("替换为", cx).with_nav_keys(true);
            inp.apply_theme(&theme);
            inp
        });
        let quick_open_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("搜索文件名", cx).with_nav_keys(true);
            inp.apply_theme(&theme);
            inp
        });
        let sidebar_inline_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("输入名称", cx);
            inp.apply_theme(&theme);
            inp
        });
        let font_filter_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("搜索字体", cx);
            inp.apply_theme(&theme);
            inp
        });
        let global_search_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("搜索工作区文档", cx).with_nav_keys(true);
            inp.apply_theme(&theme);
            inp
        });
        let outline_filter_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("筛选标题", cx);
            inp.apply_theme(&theme);
            inp
        });
        let code_lang_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("搜索或输入语言", cx).with_nav_keys(true);
            inp.apply_theme(&theme);
            inp
        });
        let image_folder_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("./assets 或 ${filename}.assets", cx);
            inp.apply_theme(&theme);
            inp.set_text(config.image_save_folder.clone(), cx);
            inp
        });
        let image_upload_endpoint_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("http://127.0.0.1:36677/upload", cx);
            inp.apply_theme(&theme);
            inp.set_text(config.image_upload_endpoint.clone(), cx);
            inp
        });
        let image_upload_command_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("picgo upload {path}", cx);
            inp.apply_theme(&theme);
            inp.set_text(config.image_upload_command.clone(), cx);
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
            this.handle_quick_open_input_event(event, cx);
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
            this.handle_code_lang_input_event(event, cx);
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
        let s10 = cx.subscribe(&image_upload_endpoint_input, |this, _, event, cx| {
            if let SimpleInputEvent::Changed(text) = event {
                let trimmed = text.trim().to_string();
                if trimmed != this.config.image_upload_endpoint {
                    this.config.image_upload_endpoint = trimmed;
                    this.sync_config_to_tabs(cx);
                }
            }
        });
        let s11 = cx.subscribe(&image_upload_command_input, |this, _, event, cx| {
            if let SimpleInputEvent::Changed(text) = event {
                let trimmed = text.trim().to_string();
                if trimmed != this.config.image_upload_command {
                    this.config.image_upload_command = trimmed;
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
                image_upload_endpoint_input,
                image_upload_command_input,
                code_lang_input,
                cx.focus_handle(),
            ),
            hot_exit: Default::default(),
            _subs: vec![s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11],
        };

        app.start_watcher_event_loop(watcher_ev_rx, cx);
        app.refresh_themes_async(cx);
        app.restore_drafts_async(cx);

        if has_initial_args {
            app.open_external_paths_async(initial_paths, window, cx);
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

    /// 异步处理外部传入的文件/目录路径（命令行启动、macOS Finder 双击 / Open With 共用），
    /// 不在主线程执行 `is_dir`/`is_file` syscall。
    pub(crate) fn open_external_paths_async(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        // 非确认类弹窗（偏好设置/关于/快速打开）在响应系统打开文件时自动收起；确认弹窗保持拦截以免误丢未保存内容。
        if self.overlays.core.modal_action_guard() == ModalActionGuard::CloseNonConfirmAndProceed {
            self.close_modal(Some(window), cx);
        }
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let classified = run_blocking_io(move || {
                    paths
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
                            let has_confirm_modal = this.overlays.core.is_confirm_modal();
                            for (is_dir, p) in classified {
                                if is_dir {
                                    this.set_workspace_root(p, cx);
                                } else if has_confirm_modal {
                                    this.open_path_impl(p, false, cx);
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
                if let Err(err) = cfg.save() {
                    log::warn!(target: "config", "配置保存失败: {err}");
                }
            })
            .await;
        })
        .detach();
    }

    /// 同步 macOS 原生顶栏菜单（主题选中状态与最近打开文件列表）。
    pub fn sync_native_menus(&self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        cx.set_menus(crate::actions::build_app_menus(
            &self.available_themes,
            &self.theme.id,
            &self.config.recent_files,
        ));
        #[cfg(not(target_os = "macos"))]
        let _ = cx;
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
}

impl Focusable for ZeroViewApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ZeroViewApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.apply_pending_focus(window, cx);
        let sb_progress = self.step_sidebar_animation(window);
        let full_sb_w = self.sidebar_width_clamped(window);
        let visible_sb_w = full_sb_w * sb_progress;

        let tabbar = self.render_tabbar(window, cx).into_any_element();
        let c = &self.theme.colors;
        let editor_area = if let Some(ed) = self.active_editor() {
            let conflict_banner = self.render_conflict_banner(&ed, cx);
            div()
                .flex_1()
                .h_full()
                .min_w_0()
                .min_h_0()
                .rounded(px(10.0))
                .bg(c.editor_bg.gpui())
                .border_1()
                .border_color(c.border_subtle.gpui())
                .overflow_hidden()
                .flex()
                .flex_col()
                // 标签栏内嵌在圆角工作区卡片顶部，与侧边栏解耦，消除满宽十字分割线。
                .child(tabbar)
                .when_some(conflict_banner, |d, banner| d.child(banner))
                .child(
                    // 查找栏挂载于冲突横幅之下的独立相对定位容器内，天然避让标题栏、标签栏与冲突横幅。
                    div()
                        .relative()
                        .flex_1()
                        .w_full()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(ed)
                        .when(self.find.visible, |d| {
                            d.child(self.render_find_bar(window, cx))
                        }),
                )
        } else {
            div()
                .flex_1()
                .h_full()
                .min_w_0()
                .min_h_0()
                .rounded(px(10.0))
                .bg(c.editor_bg.gpui())
                .border_1()
                .border_color(c.border_subtle.gpui())
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(tabbar)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .w_full()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(self.render_empty_state(cx))
                        .when(self.find.visible, |d| {
                            d.child(self.render_find_bar(window, cx))
                        }),
                )
        };

        let splitter_el = if sb_progress > 0.01 {
            let c = &self.theme.colors;
            let resizing = self.sidebar.is_resizing;
            let start_w = full_sb_w;
            let pill_bg = if resizing {
                c.accent.gpui()
            } else {
                gpui::transparent_black()
            };
            let hover_bg = c.accent.gpui();
            Some(
                div()
                    .id("sidebar-splitter")
                    .w(px(8.0))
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
                    // 静息态无硬竖线，悬停或拖拽时以圆角细胶囊提示可调宽。
                    .child(
                        div()
                            .w(px(3.0))
                            .h(px(if resizing { 72.0 } else { 44.0 }))
                            .rounded_full()
                            .bg(pill_bg)
                            .group_hover("sb-split", move |s| s.h(px(64.0)).bg(hover_bg)),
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
            .bg(self.theme.colors.sidebar_bg.gpui())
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
            .on_action(cx.listener(Self::on_open_logs_directory))
            .on_action(cx.listener(Self::on_minimize_window))
            .on_action(cx.listener(Self::on_zoom_window))
            .on_action(cx.listener(Self::export_html_action))
            .on_action(cx.listener(Self::export_pdf_action))
            .on_action(cx.listener(Self::on_export_docx))
            .on_action(cx.listener(Self::on_upload_local_images))
            .on_action(cx.listener(Self::on_toggle_shortcuts))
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
                // 将焦点跟踪挂在自绘标题栏下方，避免 Windows 上原生窗口控制按钮被 GPUI 根焦点处理器 `prevent_default()` 吞掉。
                div()
                    .id("zeroview-body")
                    .track_focus(&self.focus_handle(cx))
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .relative()
                    .child(
                        div()
                            .flex_1()
                            .w_full()
                            .min_h_0()
                            .px(px(6.0))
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

/// 归一化偏好设置中的图片保存目录输入：去首尾空白，空串回退 `"./assets"`。
pub(super) fn normalize_image_save_folder(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "./assets".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests;
