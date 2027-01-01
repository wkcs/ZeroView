#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app_log;
mod app_state;
mod block_drag;
mod crash_log;
mod design_tokens;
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
mod win_ime;

use actions::{HideApp, HideOthers, NewWindow, Quit, ShowAll, bind_keymaps};
use app_state::ZeroViewApp;
use gpui::{
    App, Application, Bounds, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions,
    prelude::*, px, size,
};
use icons::ZeroViewAssets;
use std::ffi::OsString;
use std::path::PathBuf;
use text_input::bind_simple_input_keys;

/// 命令行启动意图：输出版本信息、模拟崩溃探针或打开指定文档/目录。
#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    PrintVersion,
    CrashProbe,
    OpenPaths(Vec<PathBuf>),
}

/// 解析命令行参数（不含程序自身路径）。
/// 遇到 `--` 之前的 `--version` / `-V` 时立即输出版本信息；`--crash-probe` 触发一次模拟 panic 用于校验崩溃日志链路；
/// 忽略 macOS LaunchServices 注入的 `-psn_*` 进程号参数；`--` 之后的参数全部视为文件路径。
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
            if arg == "--crash-probe" {
                return CliAction::CrashProbe;
            }
            if arg.to_str().is_some_and(|s| s.starts_with("-psn_")) {
                continue;
            }
        }
        paths.push(PathBuf::from(arg));
    }
    CliAction::OpenPaths(paths)
}

/// 忽略 ASCII 大小写剥离前缀。
fn strip_ascii_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 将 URL 路径片段中的 `%HH` 百分号编码解码为原始字节流（保持 `+` 字面不变，非法转义原样保留）。
fn percent_decode_url_bytes(raw: &str) -> Vec<u8> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn is_windows_drive_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || matches!(bytes[2], b'/' | b'\\'))
}

fn bytes_to_path_buf(bytes: Vec<u8>) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(OsString::from_vec(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// 将系统打开事件（如 macOS `application:openURLs:`）传入的 `file://` URL 解析为本地路径。
///
/// 兼容标准 Unix/macOS 路径、`localhost` 主机段、UTF-8 与特殊字符百分号编码（`%23`/`%3F`/`%25`/`%20`）、
/// Windows 盘符与 UNC 共享路径；非 `file://` URL 返回 `None`。
fn parse_open_url_to_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    let rest = strip_ascii_prefix_ignore_case(trimmed, "file://")?;
    // 在百分号解码之前剥离原始 `?query` / `#fragment`，保证文件名中编码后的 `%23`/`%3F` 完整保留。
    let before_frag = rest.split('#').next().unwrap_or(rest);
    let raw_part = before_frag.split('?').next().unwrap_or(before_frag);
    if raw_part.is_empty() {
        return None;
    }

    let mut decoded = if raw_part.starts_with('/') {
        percent_decode_url_bytes(raw_part)
    } else if let Some(after_local) = strip_ascii_prefix_ignore_case(raw_part, "localhost/") {
        let mut v = Vec::with_capacity(after_local.len() + 1);
        v.push(b'/');
        v.extend_from_slice(&percent_decode_url_bytes(after_local));
        v
    } else if raw_part.eq_ignore_ascii_case("localhost") {
        return None;
    } else {
        let d = percent_decode_url_bytes(raw_part);
        if is_windows_drive_bytes(&d) {
            d
        } else {
            let mut unc = Vec::with_capacity(d.len() + 2);
            unc.extend_from_slice(b"//");
            unc.extend_from_slice(&d);
            unc
        }
    };

    // `file:///C:/...` 或 `file:///C%3A/...` 剥离盘符前导 `/`
    if decoded.starts_with(b"/") && is_windows_drive_bytes(&decoded[1..]) {
        decoded.remove(0);
    }
    if decoded.is_empty() {
        return None;
    }
    Some(bytes_to_path_buf(decoded))
}

fn parse_open_urls_to_paths<I, S>(urls: I) -> Vec<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    urls.into_iter()
        .filter_map(|u| parse_open_url_to_path(u.as_ref()))
        .collect()
}

/// 查找优先接收外部打开文件的 `ZeroViewApp` 主窗口：当前焦点窗口 → Z 序最前窗口 → 任意主窗口（含最小化）。
fn find_target_main_window(cx: &App) -> Option<WindowHandle<ZeroViewApp>> {
    if let Some(active) = cx
        .active_window()
        .and_then(|handle| handle.downcast::<ZeroViewApp>())
    {
        return Some(active);
    }
    if let Some(stack) = cx.window_stack()
        && let Some(top) = stack
            .into_iter()
            .find_map(|handle| handle.downcast::<ZeroViewApp>())
    {
        return Some(top);
    }
    cx.windows()
        .into_iter()
        .find_map(|handle| handle.downcast::<ZeroViewApp>())
}

/// 将系统传入的外部路径路由到现有主窗口打开；若当前无主窗口则新建主窗口承载。
fn open_external_paths_in_app(paths: Vec<PathBuf>, cx: &mut App) {
    if paths.is_empty() {
        return;
    }
    if let Some(zv_win) = find_target_main_window(cx) {
        let _ = zv_win.update(cx, |app, window, cx| {
            app.open_external_paths_async(paths, window, cx);
            window.activate_window();
            cx.activate(true);
        });
    } else {
        open_main_window(paths, cx);
    }
}

/// 打开一个新的 ZeroView 主窗口（首屏启动、新建窗口、Dock 重开共用）。
pub(crate) fn open_main_window(initial_paths: Vec<PathBuf>, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);
    let window = cx.open_window(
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
    );
    let window = match window {
        Ok(window) => window,
        Err(err) => {
            // 窗口创建失败不再 panic 闪退，写入日志供定位。
            log::error!(target: "zeroview", "创建 ZeroView 主窗口失败: {err}");
            return;
        }
    };

    let _ = window.update(cx, |app, window, cx| {
        // Windows 下安装 IME 按键护盾，拦截已被输入法消费的 VK_PROCESSKEY，避免非内嵌拼音输入法退格时多删正文。
        win_ime::install_window_ime_guard(window);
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

/// 先安装崩溃钩子与日志器，再写入启动日志并触发模拟 panic，
/// 供 CI 在 release 构建上校验 `crash.log` 与 `app.log` 的端到端落盘链路。
fn run_crash_probe() -> ! {
    crash_log::install_panic_hook();
    app_log::init();
    log::info!(
        target: "zeroview",
        "ZeroView {} 启动 (crash-probe, {}/{}, pid={}, session={})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::process::id(),
        app_log::session_id(),
    );
    log::info!(target: "zeroview", "crash-probe: 即将触发模拟 panic 以校验崩溃日志链路");
    panic!("ZeroView crash probe: simulated fatal panic for smoke test");
}

fn main() {
    let mut initial_paths = match parse_cli_args(std::env::args_os().skip(1)) {
        CliAction::PrintVersion => {
            println!("ZeroView {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        CliAction::CrashProbe => run_crash_probe(),
        CliAction::OpenPaths(paths) => paths,
    };

    crash_log::install_panic_hook();
    app_log::init();
    log::info!(
        target: "zeroview",
        "ZeroView {} 启动 ({}/{}, pid={}, session={})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::process::id(),
        app_log::session_id(),
    );

    let (open_urls_tx, open_urls_rx) = smol::channel::unbounded::<Vec<String>>();

    let app = Application::new().with_assets(ZeroViewAssets);
    app.on_open_urls(move |urls| {
        if !urls.is_empty() {
            let _ = open_urls_tx.try_send(urls);
        }
    });
    app.on_reopen(|cx| {
        if find_target_main_window(cx).is_none() {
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

        // 合并冷启动阶段在 did_finish_launching 之前到达的系统打开文件事件（macOS Finder 双击 / Open With）。
        while let Ok(urls) = open_urls_rx.try_recv() {
            initial_paths.extend(parse_open_urls_to_paths(urls));
        }

        open_main_window(initial_paths, cx);

        // 持续监听应用运行期间（以及 did_finish_launching 之后到达）的系统打开文件事件。
        cx.spawn(async move |cx| {
            while let Ok(first_batch) = open_urls_rx.recv().await {
                let mut paths = parse_open_urls_to_paths(first_batch);
                while let Ok(more) = open_urls_rx.try_recv() {
                    paths.extend(parse_open_urls_to_paths(more));
                }
                if paths.is_empty() {
                    continue;
                }
                let _ = cx.update(|cx| {
                    open_external_paths_in_app(paths, cx);
                });
            }
        })
        .detach();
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
        assert_eq!(
            parse_cli_args(["--", "--crash-probe"]),
            CliAction::OpenPaths(vec![PathBuf::from("--crash-probe")])
        );
    }

    #[test]
    fn cli_parses_crash_probe_flag_before_double_dash() {
        assert_eq!(parse_cli_args(["--crash-probe"]), CliAction::CrashProbe);
        assert_eq!(
            parse_cli_args(["notes.md", "--crash-probe"]),
            CliAction::CrashProbe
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

    #[test]
    fn cli_ignores_macos_psn_flag_before_double_dash() {
        assert_eq!(
            parse_cli_args(["-psn_0_123456"]),
            CliAction::OpenPaths(Vec::new())
        );
        assert_eq!(
            parse_cli_args(["-psn_0_123456", "notes.md"]),
            CliAction::OpenPaths(vec![PathBuf::from("notes.md")])
        );
        assert_eq!(
            parse_cli_args(["--", "-psn_0_123456"]),
            CliAction::OpenPaths(vec![PathBuf::from("-psn_0_123456")])
        );
    }

    #[test]
    fn open_url_parses_macos_file_urls_with_unicode_spaces_and_special_chars() {
        assert_eq!(
            parse_open_url_to_path("file:///Users/nick/docs/README.md"),
            Some(PathBuf::from("/Users/nick/docs/README.md"))
        );
        assert_eq!(
            parse_open_url_to_path(
                "file:///Users/nick/My%20Docs/%E4%B8%AD%E6%96%87%20%E7%AC%94%E8%AE%B0.md"
            ),
            Some(PathBuf::from("/Users/nick/My Docs/中文 笔记.md"))
        );
        assert_eq!(
            parse_open_url_to_path("file:///Users/nick/C%23/100%25%3Fa+b.md"),
            Some(PathBuf::from("/Users/nick/C#/100%?a+b.md"))
        );
        assert_eq!(
            parse_open_url_to_path("file:///tmp/%20lead%20.md"),
            Some(PathBuf::from("/tmp/ lead .md"))
        );
        assert_eq!(
            parse_open_url_to_path("file:///Users/nick/docs/"),
            Some(PathBuf::from("/Users/nick/docs/"))
        );
    }

    #[test]
    fn open_url_handles_localhost_query_fragment_windows_and_unc() {
        assert_eq!(
            parse_open_url_to_path("FILE://LOCALHOST/Users/nick/doc.md?v=1#sec"),
            Some(PathBuf::from("/Users/nick/doc.md"))
        );
        assert_eq!(
            parse_open_url_to_path("file:///C:/docs/a%20b.md"),
            Some(PathBuf::from("C:/docs/a b.md"))
        );
        assert_eq!(
            parse_open_url_to_path("file:///C%3A/docs/a.md"),
            Some(PathBuf::from("C:/docs/a.md"))
        );
        assert_eq!(
            parse_open_url_to_path("file://server/share/my%20doc.md"),
            Some(PathBuf::from("//server/share/my doc.md"))
        );
        assert_eq!(
            parse_open_url_to_path("file:///tmp/100%_bad%ZZ.md"),
            Some(PathBuf::from("/tmp/100%_bad%ZZ.md"))
        );
    }

    #[test]
    fn open_url_ignores_non_file_and_empty_urls() {
        assert_eq!(parse_open_url_to_path(""), None);
        assert_eq!(parse_open_url_to_path("file://"), None);
        assert_eq!(parse_open_url_to_path("file://localhost"), None);
        assert_eq!(parse_open_url_to_path("https://example.com/a.md"), None);
        assert_eq!(parse_open_url_to_path("zeroview://open?file=a.md"), None);

        assert_eq!(
            parse_open_urls_to_paths([
                "https://example.com/a.md",
                "file:///Users/nick/first.md",
                "file://localhost",
                "file:///Users/nick/%E7%AC%AC%E4%BA%8C.md",
            ]),
            vec![
                PathBuf::from("/Users/nick/first.md"),
                PathBuf::from("/Users/nick/第二.md"),
            ]
        );
    }
}
