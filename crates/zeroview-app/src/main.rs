#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app_state;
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

use actions::{Quit, bind_keymaps, build_app_menus};
use app_state::ZeroViewApp;
use gpui::{
    App, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use icons::ZeroViewAssets;
use std::path::PathBuf;
use text_input::bind_simple_input_keys;

fn main() {
    let initial_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    Application::new()
        .with_assets(ZeroViewAssets)
        .run(move |cx: &mut App| {
            #[cfg(not(target_os = "macos"))]
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            bind_keymaps(cx);
            bind_simple_input_keys(cx);
            // 临时使用内置默认主题初始化原生菜单，Task 8 将接入 ZeroViewApp 动态菜单同步。
            let default_themes = zeroview_theme::builtin_themes();
            cx.set_menus(build_app_menus(&default_themes, "github", &[]));
            cx.on_action(|_: &Quit, cx| cx.quit());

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
        });
}
