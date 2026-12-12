#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app_state;
mod block_drag;
mod editor_view;
mod fonts;
mod html_render;
mod icons;
mod image_fast;
mod image_upload;
mod image_window;
mod io_pool;
mod math_render;
mod mermaid;
mod mermaid_window;
mod panels;
mod sidebar;
mod syntax;
mod table_scroll;
mod text_input;
mod theme_ext;
mod ui_scale;

use actions::{HideApp, HideOthers, NewWindow, Quit, ShowAll, bind_keymaps};
use app_state::ZeroViewApp;
use gpui::{
    App, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use icons::ZeroViewAssets;
use std::ffi::OsString;
use std::path::PathBuf;
use text_input::bind_simple_input_keys;

/// 命令行启动意图：输出版本信息或打开指定文档/目录。
#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    PrintVersion,
    OpenPaths(Vec<PathBuf>),
}

/// 解析命令行参数（不含程序自身路径）。
/// 遇到 `--` 之前的 `--version` / `-V` 时立即输出版本信息；`--` 之后的参数全部视为文件路径。
fn parse_cli_args<I, S>(args: I) -> CliAction
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut paths = Vec::new();
    let mut after_double_dash = false;
    for raw in args {
        let arg = raw.into();
        if !after_double_dash {
            if arg == "--" {
                after_double_dash = true;
                continue;
            }
            if arg == "--version" || arg == "-V" {
                return CliAction::PrintVersion;
            }
        }
        paths.push(PathBuf::from(arg));
    }
    CliAction::OpenPaths(paths)
}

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
    let initial_paths = match parse_cli_args(std::env::args_os().skip(1)) {
        CliAction::PrintVersion => {
            println!("ZeroView {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        CliAction::OpenPaths(paths) => paths,
    };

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_long_and_short_version_flags() {
        assert_eq!(parse_cli_args(["--version"]), CliAction::PrintVersion);
        assert_eq!(parse_cli_args(["-V"]), CliAction::PrintVersion);
        assert_eq!(
            parse_cli_args(["notes.md", "--version"]),
            CliAction::PrintVersion
        );
    }

    #[test]
    fn cli_treats_args_after_double_dash_as_paths() {
        assert_eq!(
            parse_cli_args(["--", "--version", "-V"]),
            CliAction::OpenPaths(vec![PathBuf::from("--version"), PathBuf::from("-V")])
        );
    }

    #[test]
    fn cli_collects_regular_paths() {
        assert_eq!(
            parse_cli_args(["README.md", "docs/guide.md"]),
            CliAction::OpenPaths(vec![
                PathBuf::from("README.md"),
                PathBuf::from("docs/guide.md"),
            ])
        );
    }
}
