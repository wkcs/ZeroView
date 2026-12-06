#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app_state;
mod block_drag;
mod editor_view;
mod fonts;
mod html_render;
mod icons;
mod image_fast;
mod io_pool;
mod math_render;
mod mermaid;
mod mermaid_window;
mod panels;
mod sidebar;
mod syntax;
mod text_input;
mod theme_ext;
mod ui_scale;

use actions::{HideApp, HideOthers, NewWindow, Quit, ShowAll, bind_keymaps};
use app_state::ZeroViewApp;
use gpui::{
    App, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use icons::ZeroViewAssets;
use std::path::PathBuf;
use text_input::bind_simple_input_keys;

/// 打开一个新的 ZeroView 主窗口（首屏启动、新建窗口、Dock 重开共用）。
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
        // 自绘 UI 的标签尺寸基于 rem，macOS 上按系统字号整体放大。
        window.set_rem_size(ui_scale::rem_size());
        app.focus_active_editor(window, cx);
        cx.activate(true);
    });
}

/// 安全路由全局退出：若存在含未保存修改的主窗口，则激活该窗口走确认弹窗；否则直接退出。
pub(crate) fn dispatch_safe_quit(cx: &mut App) {
    for handle in cx.windows() {
        if let Some(zv_win) = handle.downcast::<ZeroViewApp>() {
            let has_dirty = zv_win
                .read_with(cx, |app, cx| app.has_unsaved_tabs(cx))
                .unwrap_or(false);
            if has_dirty {
                let _ = zv_win.update(cx, |app, window, cx| {
                    window.activate_window();
                    app.request_quit(cx);
                });
                return;
            }
        }
    }
    cx.quit();
}

fn main() {
    let initial_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    let app = Application::new().with_assets(ZeroViewAssets);
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_main_window(Vec::new(), cx);
        }
    });
    app.run(move |cx: &mut App| {
        #[cfg(not(target_os = "macos"))]
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        bind_keymaps(cx);
        bind_simple_input_keys(cx);
        cx.on_action(|_: &Quit, cx| dispatch_safe_quit(cx));
        cx.on_action(|_: &NewWindow, cx| open_main_window(Vec::new(), cx));
        cx.on_action(|_: &HideApp, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());

        open_main_window(initial_paths, cx);
    });
}
