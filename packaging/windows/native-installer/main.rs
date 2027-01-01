#![cfg_attr(not(test), windows_subsystem = "windows")]

//! ZeroView Windows 原生安装与卸载程序（Modern Win11 定制自绘界面，零外部 Crate 依赖）。
//!
//! 视觉完全遵循 `docs/DESIGN_SYSTEM.md`：
//! - 自动同步 Windows 深浅色模式，应用 ZeroView 素笺（Light）或 ZeroView 墨夜（Dark）色板；
//! - DWM 原生圆角与标题栏配色融合；
//! - 严格 4px 基准网格与 4 / 6 / 8 / 12px 嵌套圆角；
//! - 双缓冲 GDI 定制绘制品牌头、卡片化路径/集成选项区、扁平圆角进度条及同源卸载确认窗口。

mod win32_ffi;
mod zip_inflate;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::thread;
use win32_ffi::*;
use zip_inflate::{extract_entry, parse_zip};

const MAGIC_FOOTER: &[u8; 8] = b"ZVINST01";
/// 当安装包内置 `install-meta.txt` 缺失时使用的兜底版本号，由版本管理脚本同步维护。
const DEFAULT_VERSION: &str = "0.5.5";

const IDC_PATH_EDIT: usize = 101;

const WM_APP_PROGRESS: u32 = WM_APP + 1;
const WM_APP_DONE: u32 = WM_APP + 2;
const WM_APP_ERROR: u32 = WM_APP + 3;

/// ZeroView 素笺 / 墨夜安装器色板（与 `assets/themes/zeroview-*.toml` 单一真源严格一致）。
#[derive(Copy, Clone)]
struct SetupPalette {
    is_dark: bool,
    window_bg: COLORREF,
    card_bg: COLORREF,
    input_bg: COLORREF,
    hover_bg: COLORREF,
    badge_bg: COLORREF,
    border: COLORREF,
    border_subtle: COLORREF,
    text_primary: COLORREF,
    text_secondary: COLORREF,
    text_muted: COLORREF,
    accent: COLORREF,
    accent_hover: COLORREF,
    accent_pressed: COLORREF,
    on_accent: COLORREF,
    danger: COLORREF,
    danger_hover: COLORREF,
    success: COLORREF,
}

impl SetupPalette {
    fn from_system() -> Self {
        if is_system_dark_mode() {
            // ZeroView 墨夜 (Dark)
            Self {
                is_dark: true,
                window_bg: rgb(0x11, 0x11, 0x13),
                card_bg: rgb(0x18, 0x18, 0x1B),
                input_bg: rgb(0x1E, 0x1E, 0x22),
                hover_bg: rgb(0x24, 0x24, 0x29),
                badge_bg: rgb(0x24, 0x24, 0x28),
                border: rgb(0x2D, 0x2D, 0x32),
                border_subtle: rgb(0x22, 0x22, 0x26),
                text_primary: rgb(0xEC, 0xEB, 0xE8),
                text_secondary: rgb(0xA1, 0xA0, 0x9C),
                text_muted: rgb(0x78, 0x77, 0x73),
                accent: rgb(0x6B, 0xA4, 0xD9),
                accent_hover: rgb(0x7E, 0xB2, 0xE1),
                accent_pressed: rgb(0x5A, 0x93, 0xC8),
                on_accent: rgb(0x11, 0x11, 0x13),
                danger: rgb(0xE0, 0x62, 0x62),
                danger_hover: rgb(0xEA, 0x74, 0x74),
                success: rgb(0x4C, 0xC3, 0x8A),
            }
        } else {
            // ZeroView 素笺 (Light)
            Self {
                is_dark: false,
                window_bg: rgb(0xF3, 0xF2, 0xEE),
                card_bg: rgb(0xFC, 0xFB, 0xF9),
                input_bg: rgb(0xFF, 0xFF, 0xFF),
                hover_bg: rgb(0xEE, 0xEC, 0xE6),
                badge_bg: rgb(0xEC, 0xEA, 0xE4),
                border: rgb(0xDD, 0xDA, 0xD3),
                border_subtle: rgb(0xE9, 0xE7, 0xE1),
                text_primary: rgb(0x1C, 0x1B, 0x19),
                text_secondary: rgb(0x57, 0x53, 0x4E),
                text_muted: rgb(0x78, 0x71, 0x6C),
                accent: rgb(0x2B, 0x5B, 0x84),
                accent_hover: rgb(0x23, 0x4B, 0x6D),
                accent_pressed: rgb(0x1B, 0x3C, 0x58),
                on_accent: rgb(0xFF, 0xFF, 0xFF),
                danger: rgb(0xC8, 0x3E, 0x3B),
                danger_hover: rgb(0xB3, 0x33, 0x30),
                success: rgb(0x23, 0x7A, 0x57),
            }
        }
    }
}

struct Strings {
    zh: bool,
}

impl Strings {
    fn detect() -> Self {
        Self {
            zh: is_chinese_ui(),
        }
    }

    fn title(&self, version: &str) -> String {
        if self.zh {
            format!("安装 ZeroView {version}")
        } else {
            format!("Install ZeroView {version}")
        }
    }

    fn subtitle(&self) -> &'static str {
        if self.zh {
            "Markdown 阅读与编辑"
        } else {
            "Markdown reader and editor"
        }
    }

    fn section_location(&self) -> &'static str {
        if self.zh { "安装位置" } else { "Install location" }
    }

    fn section_options(&self) -> &'static str {
        if self.zh { "系统集成" } else { "System integration" }
    }

    fn browse(&self) -> &'static str {
        if self.zh { "浏览…" } else { "Browse…" }
    }

    fn browse_title(&self) -> &'static str {
        if self.zh {
            "选择 ZeroView 安装目录"
        } else {
            "Select ZeroView install folder"
        }
    }

    fn opt_desktop(&self) -> &'static str {
        if self.zh {
            "创建桌面快捷方式"
        } else {
            "Create Desktop shortcut"
        }
    }

    fn opt_startmenu(&self) -> &'static str {
        if self.zh {
            "创建开始菜单快捷方式与卸载入口"
        } else {
            "Create Start Menu shortcuts and uninstaller"
        }
    }

    fn opt_assoc(&self) -> &'static str {
        if self.zh {
            "关联 Markdown 文件（.md / .markdown / .mkd）"
        } else {
            "Associate Markdown files (.md / .markdown / .mkd)"
        }
    }

    fn opt_context(&self) -> &'static str {
        if self.zh {
            "添加资源管理器右键菜单（通过 ZeroView 打开）"
        } else {
            "Add “Open with ZeroView” to Explorer context menu"
        }
    }

    fn context_menu_label(&self) -> &'static str {
        if self.zh {
            "通过 ZeroView 打开"
        } else {
            "Open with ZeroView"
        }
    }

    fn opt_path(&self) -> &'static str {
        if self.zh {
            "将安装目录添加到当前用户 PATH 环境变量"
        } else {
            "Add install folder to user PATH"
        }
    }

    fn ready(&self) -> &'static str {
        if self.zh {
            "准备就绪"
        } else {
            "Ready to install"
        }
    }

    fn installing(&self) -> &'static str {
        if self.zh {
            "正在安装文件并配置系统集成…"
        } else {
            "Installing files and system integration…"
        }
    }

    fn done_status(&self) -> &'static str {
        if self.zh {
            "安装已完成"
        } else {
            "Installation complete"
        }
    }

    fn install_btn(&self) -> &'static str {
        if self.zh { "立即安装" } else { "Install" }
    }

    fn cancel_btn(&self) -> &'static str {
        if self.zh { "取消" } else { "Cancel" }
    }

    fn finish_btn(&self) -> &'static str {
        if self.zh { "完成" } else { "Finish" }
    }

    fn launch_chk(&self) -> &'static str {
        if self.zh {
            "立即启动 ZeroView"
        } else {
            "Launch ZeroView now"
        }
    }

    fn err_title(&self) -> &'static str {
        if self.zh {
            "ZeroView 安装失败"
        } else {
            "ZeroView Setup Error"
        }
    }

    fn uninstall_title(&self) -> &'static str {
        if self.zh {
            "卸载 ZeroView"
        } else {
            "Uninstall ZeroView"
        }
    }

    fn uninstall_desc(&self) -> &'static str {
        if self.zh {
            "将移除以下目录中的程序文件、快捷方式及系统文件关联"
        } else {
            "Application files, shortcuts, and file associations will be removed"
        }
    }

    fn uninstall_btn(&self) -> &'static str {
        if self.zh { "确认卸载" } else { "Uninstall" }
    }

    fn uninstall_done(&self) -> &'static str {
        if self.zh {
            "ZeroView 已卸载完成"
        } else {
            "ZeroView has been uninstalled"
        }
    }

    fn close_btn(&self) -> &'static str {
        if self.zh { "关闭" } else { "Close" }
    }
}

#[derive(Clone)]
struct InstallOptions {
    install_dir: PathBuf,
    desktop_shortcut: bool,
    start_menu: bool,
    associate_md: bool,
    add_to_path: bool,
    context_menu: bool,
}

struct PayloadInfo {
    stub_bytes: Vec<u8>,
    zip_bytes: Vec<u8>,
    version: String,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum HitZone {
    None,
    Browse,
    Opt(usize),
    LaunchChk,
    PrimaryBtn,
    CancelBtn,
}

struct SetupLayout {
    client_w: i32,
    client_h: i32,
    icon_rc: RECT,
    title_rc: RECT,
    badge_rc: RECT,
    subtitle_rc: RECT,
    loc_card: RECT,
    loc_label: RECT,
    input_box: RECT,
    edit_rc: RECT,
    browse_btn: RECT,
    opt_card: RECT,
    opt_label: RECT,
    opt_rows: [RECT; 5],
    status_rc: RECT,
    pct_rc: RECT,
    progress_rc: RECT,
    footer_y: i32,
    launch_rc: RECT,
    cancel_btn: RECT,
    primary_btn: RECT,
}

impl SetupLayout {
    fn compute(dpi: i32) -> Self {
        let s = |v: i32| -> i32 { (v * dpi + 48) / 96 };
        let opt_rows = [
            RECT::new(s(36), s(232), s(488), s(30)),
            RECT::new(s(36), s(264), s(488), s(30)),
            RECT::new(s(36), s(296), s(488), s(30)),
            RECT::new(s(36), s(328), s(488), s(30)),
            RECT::new(s(36), s(360), s(488), s(30)),
        ];
        Self {
            client_w: s(560),
            client_h: s(532),
            icon_rc: RECT::new(s(24), s(20), s(44), s(44)),
            title_rc: RECT::new(s(80), s(20), s(108), s(26)),
            badge_rc: RECT::new(s(192), s(23), s(64), s(20)),
            subtitle_rc: RECT::new(s(80), s(48), s(456), s(20)),
            loc_card: RECT::new(s(24), s(84), s(512), s(96)),
            loc_label: RECT::new(s(40), s(96), s(480), s(20)),
            input_box: RECT::new(s(40), s(124), s(392), s(36)),
            edit_rc: RECT::new(s(50), s(133), s(372), s(20)),
            browse_btn: RECT::new(s(440), s(124), s(80), s(36)),
            opt_card: RECT::new(s(24), s(192), s(512), s(208)),
            opt_label: RECT::new(s(40), s(204), s(480), s(20)),
            opt_rows,
            status_rc: RECT::new(s(24), s(416), s(440), s(20)),
            pct_rc: RECT::new(s(472), s(416), s(64), s(20)),
            progress_rc: RECT::new(s(24), s(442), s(512), s(8)),
            footer_y: s(468),
            launch_rc: RECT::new(s(24), s(484), s(240), s(32)),
            cancel_btn: RECT::new(s(328), s(482), s(88), s(36)),
            primary_btn: RECT::new(s(424), s(482), s(112), s(36)),
        }
    }
}

struct UiState {
    dpi: i32,
    palette: SetupPalette,
    layout: SetupLayout,
    strings: Strings,
    payload: Arc<PayloadInfo>,
    app_icon: HICON,
    font_title: HFONT,
    font_body: HFONT,
    font_label: HFONT,
    font_mono: HFONT,
    input_brush: HBRUSH,
    edit_path: HWND,
    checks: [bool; 5],
    launch_after: bool,
    progress_pct: u32,
    status_text: String,
    is_error_status: bool,
    installed_exe: Option<PathBuf>,
    finished: bool,
    installing: bool,
    hover: HitZone,
    pressed: HitZone,
    tracking_mouse: bool,
    last_error: Arc<Mutex<Option<String>>>,
}

impl UiState {
    fn s(&self, v: i32) -> i32 {
        (v * self.dpi + 48) / 96
    }

    fn hit_test(&self, x: i32, y: i32) -> HitZone {
        if self.layout.primary_btn.contains(x, y) {
            return HitZone::PrimaryBtn;
        }
        if !self.finished && self.layout.cancel_btn.contains(x, y) {
            return HitZone::CancelBtn;
        }
        if self.finished && self.layout.launch_rc.contains(x, y) {
            return HitZone::LaunchChk;
        }
        if !self.installing && !self.finished {
            if self.layout.browse_btn.contains(x, y) {
                return HitZone::Browse;
            }
            for (ix, rc) in self.layout.opt_rows.iter().enumerate() {
                if rc.contains(x, y) {
                    return HitZone::Opt(ix);
                }
            }
        }
        HitZone::None
    }

    fn option_label(&self, idx: usize) -> &'static str {
        match idx {
            0 => self.strings.opt_desktop(),
            1 => self.strings.opt_startmenu(),
            2 => self.strings.opt_assoc(),
            3 => self.strings.opt_context(),
            _ => self.strings.opt_path(),
        }
    }

    fn paint(&self, hwnd: HWND) {
        let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
        let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
        let mut rc_client = RECT::default();
        unsafe { GetClientRect(hwnd, &mut rc_client) };
        let cw = rc_client.width().max(1);
        let ch = rc_client.height().max(1);

        // 双缓冲绘制，零闪烁。
        let mem_dc = unsafe { CreateCompatibleDC(hdc) };
        let mem_bmp = unsafe { CreateCompatibleBitmap(hdc, cw, ch) };
        let old_bmp = unsafe { SelectObject(mem_dc, mem_bmp) };

        let p = self.palette;
        let l = &self.layout;

        // 1. 窗口背景
        unsafe {
            let bg_br = CreateSolidBrush(p.window_bg);
            FillRect(mem_dc, &rc_client, bg_br);
            DeleteObject(bg_br);
        }

        // 2. 品牌头部（扁平图标 + 标题 + 版本徽标 + 副标）
        if !self.app_icon.is_null() {
            unsafe {
                DrawIconEx(
                    mem_dc,
                    l.icon_rc.left,
                    l.icon_rc.top,
                    self.app_icon,
                    l.icon_rc.width(),
                    l.icon_rc.height(),
                    0,
                    null_mut(),
                    DI_NORMAL,
                );
            }
        }
        draw_text_line(
            mem_dc,
            "ZeroView",
            l.title_rc,
            self.font_title,
            p.text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let ver_badge = format!("v{}", self.payload.version);
        draw_round_rect(
            mem_dc,
            l.badge_rc,
            self.s(4),
            Some(p.badge_bg),
            Some(p.border_subtle),
            1,
        );
        draw_text_line(
            mem_dc,
            &ver_badge,
            l.badge_rc,
            self.font_mono,
            p.text_muted,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        draw_text_line(
            mem_dc,
            self.strings.subtitle(),
            l.subtitle_rc,
            self.font_body,
            p.text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );

        // 3. 卡片一：安装位置
        draw_round_rect(
            mem_dc,
            l.loc_card,
            self.s(12),
            Some(p.card_bg),
            Some(p.border_subtle),
            1,
        );
        draw_text_line(
            mem_dc,
            self.strings.section_location(),
            l.loc_label,
            self.font_label,
            p.text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        draw_round_rect(
            mem_dc,
            l.input_box,
            self.s(8),
            Some(p.input_bg),
            Some(p.border),
            1,
        );
        self.paint_secondary_button(
            mem_dc,
            l.browse_btn,
            self.strings.browse(),
            self.hover == HitZone::Browse,
            self.pressed == HitZone::Browse,
            !self.installing && !self.finished,
        );

        // 4. 卡片二：系统集成选项
        draw_round_rect(
            mem_dc,
            l.opt_card,
            self.s(12),
            Some(p.card_bg),
            Some(p.border_subtle),
            1,
        );
        draw_text_line(
            mem_dc,
            self.strings.section_options(),
            l.opt_label,
            self.font_label,
            p.text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let opts_enabled = !self.installing && !self.finished;
        for (ix, &row_rc) in l.opt_rows.iter().enumerate() {
            let hovered = opts_enabled && self.hover == HitZone::Opt(ix);
            self.paint_checkbox_row(
                mem_dc,
                row_rc,
                self.checks[ix],
                self.option_label(ix),
                hovered,
                opts_enabled,
            );
        }

        // 5. 状态行 + 定制扁平圆角进度条
        let status_col = if self.is_error_status {
            p.danger
        } else if self.finished {
            p.success
        } else {
            p.text_secondary
        };
        draw_text_line(
            mem_dc,
            &self.status_text,
            l.status_rc,
            self.font_body,
            status_col,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        if self.installing || self.finished {
            let pct_str = format!("{}%", self.progress_pct.min(100));
            draw_text_line(
                mem_dc,
                &pct_str,
                l.pct_rc,
                self.font_mono,
                p.text_muted,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
            );
        }
        draw_round_rect(
            mem_dc,
            l.progress_rc,
            self.s(4),
            Some(p.border_subtle),
            None,
            0,
        );
        if self.progress_pct > 0 {
            let fill_w = ((l.progress_rc.width() as u32 * self.progress_pct.min(100)) / 100) as i32;
            if fill_w > self.s(4) {
                let fill_rc = RECT::new(
                    l.progress_rc.left,
                    l.progress_rc.top,
                    fill_w,
                    l.progress_rc.height(),
                );
                let fill_col = if self.finished { p.success } else { p.accent };
                draw_round_rect(mem_dc, fill_rc, self.s(4), Some(fill_col), None, 0);
            }
        }

        // 6. 底部操作栏
        draw_hline(mem_dc, 0, cw, l.footer_y, p.border_subtle);
        if self.finished {
            self.paint_checkbox_row(
                mem_dc,
                l.launch_rc,
                self.launch_after,
                self.strings.launch_chk(),
                self.hover == HitZone::LaunchChk,
                true,
            );
        } else {
            self.paint_secondary_button(
                mem_dc,
                l.cancel_btn,
                self.strings.cancel_btn(),
                self.hover == HitZone::CancelBtn,
                self.pressed == HitZone::CancelBtn,
                !self.installing,
            );
        }
        let primary_label = if self.finished {
            self.strings.finish_btn()
        } else {
            self.strings.install_btn()
        };
        self.paint_primary_button(
            mem_dc,
            l.primary_btn,
            primary_label,
            self.hover == HitZone::PrimaryBtn,
            self.pressed == HitZone::PrimaryBtn,
            !self.installing,
        );

        unsafe {
            BitBlt(hdc, 0, 0, cw, ch, mem_dc, 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            DeleteObject(mem_bmp);
            DeleteDC(mem_dc);
            EndPaint(hwnd, &ps);
        }
    }

    fn paint_checkbox_row(
        &self,
        hdc: HDC,
        rc: RECT,
        checked: bool,
        label: &str,
        hovered: bool,
        enabled: bool,
    ) {
        let p = self.palette;
        if hovered {
            draw_round_rect(hdc, rc, self.s(6), Some(p.hover_bg), None, 0);
        }
        let box_sz = self.s(16);
        let box_x = rc.left + self.s(6);
        let box_y = rc.top + (rc.height() - box_sz) / 2;
        let box_rc = RECT::new(box_x, box_y, box_sz, box_sz);

        if checked {
            let fill = if enabled { p.accent } else { p.border };
            draw_round_rect(hdc, box_rc, self.s(4), Some(fill), Some(fill), 1);
            let fg = if enabled { p.on_accent } else { p.text_muted };
            draw_checkmark(hdc, box_rc, fg, self.s(2).max(2));
        } else {
            draw_round_rect(hdc, box_rc, self.s(4), Some(p.input_bg), Some(p.border), 1);
        }

        let text_rc = RECT {
            left: box_rc.right + self.s(10),
            top: rc.top,
            right: rc.right - self.s(8),
            bottom: rc.bottom,
        };
        let text_col = if enabled {
            p.text_primary
        } else {
            p.text_muted
        };
        draw_text_line(
            hdc,
            label,
            text_rc,
            self.font_body,
            text_col,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
    }

    fn paint_primary_button(
        &self,
        hdc: HDC,
        rc: RECT,
        label: &str,
        hovered: bool,
        pressed: bool,
        enabled: bool,
    ) {
        let p = self.palette;
        let bg = if !enabled {
            p.border
        } else if pressed {
            p.accent_pressed
        } else if hovered {
            p.accent_hover
        } else {
            p.accent
        };
        let fg = if enabled { p.on_accent } else { p.text_muted };
        draw_round_rect(hdc, rc, self.s(8), Some(bg), Some(bg), 1);
        draw_text_line(
            hdc,
            label,
            rc,
            self.font_label,
            fg,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }

    fn paint_secondary_button(
        &self,
        hdc: HDC,
        rc: RECT,
        label: &str,
        hovered: bool,
        pressed: bool,
        enabled: bool,
    ) {
        let p = self.palette;
        let bg = if !enabled {
            p.window_bg
        } else if pressed || hovered {
            p.hover_bg
        } else {
            p.input_bg
        };
        let fg = if enabled {
            p.text_primary
        } else {
            p.text_muted
        };
        draw_round_rect(hdc, rc, self.s(8), Some(bg), Some(p.border), 1);
        draw_text_line(
            hdc,
            label,
            rc,
            self.font_body,
            fg,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }

    fn start_install(&mut self, hwnd: HWND) {
        if self.installing {
            return;
        }
        let raw_dir = get_window_text(self.edit_path);
        let install_dir = if raw_dir.trim().is_empty() {
            default_install_dir()
        } else {
            PathBuf::from(raw_dir.trim())
        };
        let opts = InstallOptions {
            install_dir,
            desktop_shortcut: self.checks[0],
            start_menu: self.checks[1],
            associate_md: self.checks[2],
            context_menu: self.checks[3],
            add_to_path: self.checks[4],
        };
        self.installing = true;
        self.is_error_status = false;
        self.progress_pct = 5;
        self.status_text = self.strings.installing().to_string();
        unsafe {
            EnableWindow(self.edit_path, 0);
            InvalidateRect(hwnd, null(), 0);
        }

        let payload = Arc::clone(&self.payload);
        let last_err = Arc::clone(&self.last_error);
        let hwnd_val = hwnd as usize;
        thread::spawn(move || {
            let target_hwnd = hwnd_val as HWND;
            let res = perform_install(&payload, &opts, |pct| unsafe {
                PostMessageW(target_hwnd, WM_APP_PROGRESS, pct as usize, 0);
            });
            match res {
                Ok(exe) => {
                    let boxed = Box::into_raw(Box::new(exe)) as LPARAM;
                    unsafe { PostMessageW(target_hwnd, WM_APP_DONE, 0, boxed) };
                }
                Err(err) => {
                    if let Ok(mut guard) = last_err.lock() {
                        *guard = Some(err);
                    }
                    unsafe { PostMessageW(target_hwnd, WM_APP_ERROR, 0, 0) };
                }
            }
        });
    }

    fn handle_click(&mut self, hwnd: HWND, zone: HitZone) {
        match zone {
            HitZone::Browse if !self.installing && !self.finished => {
                if let Some(chosen) = browse_folder(hwnd, self.strings.browse_title()) {
                    let mut p = PathBuf::from(chosen);
                    if p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|s| s.eq_ignore_ascii_case("ZeroView"))
                        != Some(true)
                    {
                        p = p.join("ZeroView");
                    }
                    set_window_text(self.edit_path, &p.display().to_string());
                }
            }
            HitZone::Opt(ix) if !self.installing && !self.finished && ix < 5 => {
                self.checks[ix] = !self.checks[ix];
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            HitZone::LaunchChk if self.finished => {
                self.launch_after = !self.launch_after;
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            HitZone::CancelBtn if !self.installing && !self.finished => {
                unsafe { DestroyWindow(hwnd) };
            }
            HitZone::PrimaryBtn => {
                if self.finished {
                    if self.launch_after {
                        if let Some(exe) = &self.installed_exe {
                            launch_exe(exe);
                        }
                    }
                    unsafe { DestroyWindow(hwnd) };
                } else {
                    self.start_install(hwnd);
                }
            }
            _ => {}
        }
    }
}

static mut G_UI: *mut UiState = null_mut();

fn default_install_dir() -> PathBuf {
    if let Ok(local) = env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Programs").join("ZeroView")
    } else if let Ok(profile) = env::var("USERPROFILE") {
        PathBuf::from(profile).join("ZeroView")
    } else {
        PathBuf::from(r"C:\ZeroView")
    }
}

fn desktop_dir() -> Option<PathBuf> {
    env::var("USERPROFILE")
        .ok()
        .map(|p| PathBuf::from(p).join("Desktop"))
}

fn start_menu_dir() -> Option<PathBuf> {
    env::var("APPDATA").ok().map(|p| {
        PathBuf::from(p)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("ZeroView")
    })
}

fn load_embedded_payload() -> Result<Option<PayloadInfo>, String> {
    let exe_path = env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let bytes = fs::read(&exe_path).map_err(|e| format!("Failed to read installer binary: {e}"))?;
    if bytes.len() < 16 {
        return Ok(None);
    }
    let tail_magic = &bytes[bytes.len() - 8..];
    if tail_magic != MAGIC_FOOTER {
        return Ok(None);
    }
    let off_bytes: [u8; 8] = bytes[bytes.len() - 16..bytes.len() - 8]
        .try_into()
        .map_err(|_| "Invalid payload offset".to_string())?;
    let zip_offset = u64::from_le_bytes(off_bytes) as usize;
    let zip_end = bytes.len() - 16;
    if zip_offset >= zip_end {
        return Err("Corrupt installer payload offset".into());
    }
    let stub_bytes = bytes[..zip_offset].to_vec();
    let zip_bytes = bytes[zip_offset..zip_end].to_vec();

    let entries = parse_zip(&zip_bytes)?;
    let mut version = DEFAULT_VERSION.to_string();
    if let Some(meta) = entries.iter().find(|e| e.name == "install-meta.txt") {
        if let Ok(raw) = extract_entry(meta) {
            let text = String::from_utf8_lossy(&raw);
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("version=") {
                    version = v.trim().to_string();
                }
            }
        }
    }

    Ok(Some(PayloadInfo {
        stub_bytes,
        zip_bytes,
        version,
    }))
}

fn perform_install<F: Fn(u32)>(
    payload: &PayloadInfo,
    opts: &InstallOptions,
    on_progress: F,
) -> Result<PathBuf, String> {
    on_progress(5);
    let entries = parse_zip(&payload.zip_bytes)?;
    fs::create_dir_all(&opts.install_dir).map_err(|e| {
        format!(
            "Failed to create install directory '{}': {e}",
            opts.install_dir.display()
        )
    })?;

    let total = entries.len().max(1);
    for (idx, entry) in entries.iter().enumerate() {
        if entry.name.ends_with('/') {
            continue;
        }
        let rel = entry.name.trim_start_matches('/');
        if rel.contains("..") {
            return Err(format!("Unsafe archive path: {}", entry.name));
        }
        let dest = opts.install_dir.join(rel.replace('/', "\\"));
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
        }
        let data = extract_entry(entry)?;
        fs::write(&dest, &data).map_err(|e| {
            format!(
                "Failed to write '{}' (close ZeroView if it is currently running): {e}",
                dest.display()
            )
        })?;
        let pct = 10 + (((idx + 1) * 65) / total) as u32;
        on_progress(pct);
    }

    let exe_path = opts.install_dir.join("zeroview.exe");
    if !exe_path.is_file() {
        return Err("Archive did not contain zeroview.exe".into());
    }

    let uninstaller_path = opts.install_dir.join("uninstall.exe");
    fs::write(&uninstaller_path, &payload.stub_bytes).map_err(|e| {
        format!(
            "Failed to write uninstaller '{}': {e}",
            uninstaller_path.display()
        )
    })?;

    let mut manifest = format!(
        "install_dir={}\nversion={}\n",
        opts.install_dir.display(),
        payload.version
    );

    on_progress(80);

    let uninstall_key = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ZeroView";
    reg_set_sz(uninstall_key, Some("DisplayName"), "ZeroView")?;
    reg_set_sz(uninstall_key, Some("DisplayVersion"), &payload.version)?;
    reg_set_sz(uninstall_key, Some("Publisher"), "ZeroView Contributors")?;
    reg_set_sz(
        uninstall_key,
        Some("DisplayIcon"),
        &format!("{},0", exe_path.display()),
    )?;
    reg_set_sz(
        uninstall_key,
        Some("InstallLocation"),
        &opts.install_dir.display().to_string(),
    )?;
    reg_set_sz(
        uninstall_key,
        Some("UninstallString"),
        &format!("\"{}\" --uninstall", uninstaller_path.display()),
    )?;
    reg_set_sz(
        uninstall_key,
        Some("QuietUninstallString"),
        &format!("\"{}\" --uninstall --silent", uninstaller_path.display()),
    )?;
    reg_set_dword(uninstall_key, "NoModify", 1)?;
    reg_set_dword(uninstall_key, "NoRepair", 1)?;

    if opts.start_menu {
        if let Some(sm_dir) = start_menu_dir() {
            let _ = create_shortcut(
                &sm_dir.join("ZeroView.lnk"),
                &exe_path,
                None,
                Some(&opts.install_dir),
                "ZeroView",
                Some(&exe_path),
            );
            let _ = create_shortcut(
                &sm_dir.join("Uninstall ZeroView.lnk"),
                &uninstaller_path,
                Some("--uninstall"),
                Some(&opts.install_dir),
                "Uninstall ZeroView",
                Some(&uninstaller_path),
            );
            manifest.push_str(&format!("start_menu={}\n", sm_dir.display()));
        }
    }

    if opts.desktop_shortcut {
        if let Some(desk) = desktop_dir() {
            let lnk = desk.join("ZeroView.lnk");
            let _ = create_shortcut(
                &lnk,
                &exe_path,
                None,
                Some(&opts.install_dir),
                "ZeroView",
                Some(&exe_path),
            );
            manifest.push_str(&format!("desktop_lnk={}\n", lnk.display()));
        }
    }

    on_progress(90);

    if opts.associate_md {
        let prog_id = "ZeroView.MarkdownFile";
        let cls_root = format!(r"Software\Classes\{prog_id}");
        reg_set_sz(&cls_root, None, "Markdown Document")?;
        reg_set_sz(
            &format!(r"{cls_root}\DefaultIcon"),
            None,
            &format!("\"{}\",0", exe_path.display()),
        )?;
        reg_set_sz(
            &format!(r"{cls_root}\shell\open\command"),
            None,
            &format!("\"{}\" \"%1\"", exe_path.display()),
        )?;

        for ext in [".md", ".markdown", ".mkd", ".mdown"] {
            reg_set_sz(
                &format!(r"Software\Classes\{ext}\OpenWithProgids"),
                Some(prog_id),
                "",
            )?;
        }

        reg_set_sz(
            r"Software\ZeroView\Capabilities",
            Some("ApplicationName"),
            "ZeroView",
        )?;
        reg_set_sz(
            r"Software\ZeroView\Capabilities",
            Some("ApplicationDescription"),
            "ZeroView",
        )?;
        for ext in [".md", ".markdown", ".mkd", ".mdown"] {
            reg_set_sz(
                r"Software\ZeroView\Capabilities\FileAssociations",
                Some(ext),
                prog_id,
            )?;
        }
        reg_set_sz(
            r"Software\RegisteredApplications",
            Some("ZeroView"),
            r"Software\ZeroView\Capabilities",
        )?;

        manifest.push_str("associate_md=1\n");
        notify_shell_assoc_changed();
    }

    if opts.context_menu {
        let label = Strings::detect().context_menu_label();
        let icon = format!("\"{}\",0", exe_path.display());
        let exe = exe_path.display();

        for (key, arg) in [
            (r"Software\Classes\Directory\shell\ZeroView", "%1"),
            (r"Software\Classes\Directory\Background\shell\ZeroView", "%V"),
            (r"Software\Classes\Drive\shell\ZeroView", "%1"),
        ] {
            reg_set_sz(key, None, label)?;
            reg_set_sz(key, Some("Icon"), &icon)?;
            reg_set_sz(
                &format!(r"{key}\command"),
                None,
                &format!("\"{exe}\" \"{arg}\""),
            )?;
        }

        manifest.push_str("context_menu=1\n");
        notify_shell_assoc_changed();
    }

    if opts.add_to_path {
        let dir_str = opts.install_dir.display().to_string();
        let current = reg_query_sz("Environment", Some("Path")).unwrap_or_default();
        let already = current
            .split(';')
            .any(|p| p.trim().eq_ignore_ascii_case(&dir_str));
        if !already {
            let updated = if current.trim().is_empty() {
                dir_str.clone()
            } else {
                format!("{};{}", current.trim_end_matches(';'), dir_str)
            };
            reg_set_expand_sz("Environment", Some("Path"), &updated)?;
            broadcast_env_changed();
        }
        manifest.push_str("added_to_path=1\n");
    }

    let _ = fs::write(opts.install_dir.join("install-manifest.txt"), manifest);
    on_progress(100);
    Ok(exe_path)
}

fn execute_uninstall_files(exe_path: &Path, install_dir: &Path) {
    let manifest_path = install_dir.join("install-manifest.txt");
    let manifest_raw = fs::read_to_string(&manifest_path).unwrap_or_default();
    for line in manifest_raw.lines() {
        if let Some(lnk) = line.strip_prefix("desktop_lnk=") {
            let _ = fs::remove_file(lnk.trim());
        } else if let Some(sm) = line.strip_prefix("start_menu=") {
            let _ = fs::remove_dir_all(sm.trim());
        }
    }
    if let Some(desk) = desktop_dir() {
        let _ = fs::remove_file(desk.join("ZeroView.lnk"));
    }
    if let Some(sm) = start_menu_dir() {
        let _ = fs::remove_dir_all(sm);
    }

    reg_delete_tree(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ZeroView");
    reg_delete_tree(r"Software\Classes\ZeroView.MarkdownFile");
    reg_delete_tree(r"Software\ZeroView");
    reg_delete_value(r"Software\RegisteredApplications", "ZeroView");
    for ext in [".md", ".markdown", ".mkd", ".mdown"] {
        reg_delete_value(
            &format!(r"Software\Classes\{ext}\OpenWithProgids"),
            "ZeroView.MarkdownFile",
        );
    }
    for key in [
        r"Software\Classes\Directory\shell\ZeroView",
        r"Software\Classes\Directory\Background\shell\ZeroView",
        r"Software\Classes\Drive\shell\ZeroView",
    ] {
        reg_delete_tree(key);
    }
    notify_shell_assoc_changed();

    let dir_str = install_dir.display().to_string();
    if let Some(current) = reg_query_sz("Environment", Some("Path")) {
        let filtered: Vec<&str> = current
            .split(';')
            .map(str::trim)
            .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case(&dir_str))
            .collect();
        let updated = filtered.join(";");
        if updated != current {
            let _ = reg_set_expand_sz("Environment", Some("Path"), &updated);
            broadcast_env_changed();
        }
    }

    let _ = fs::remove_file(install_dir.join("zeroview.exe"));
    let _ = fs::remove_file(install_dir.join("README.md"));
    let _ = fs::remove_file(install_dir.join("ARCHITECTURE.md"));
    let _ = fs::remove_file(install_dir.join("install-meta.txt"));
    let _ = fs::remove_file(&manifest_path);
    let _ = fs::remove_dir_all(install_dir.join("assets"));

    let cmd_line = format!(
        "ping 127.0.0.1 -n 2 >nul & del /f /q \"{}\" & rmdir \"{}\"",
        exe_path.display(),
        install_dir.display()
    );
    let _ = std::process::Command::new("cmd.exe")
        .args(["/C", &cmd_line])
        .spawn();
}

// =============================================================================
// 同源 Modern Win11 卸载确认窗口（替代原始 Win98 MessageBoxW）
// =============================================================================

#[derive(Copy, Clone, PartialEq, Eq)]
enum UninstHit {
    None,
    Cancel,
    Confirm,
}

struct UninstState {
    dpi: i32,
    palette: SetupPalette,
    strings: Strings,
    exe_path: PathBuf,
    install_dir: PathBuf,
    app_icon: HICON,
    font_title: HFONT,
    font_body: HFONT,
    font_label: HFONT,
    font_mono: HFONT,
    done: bool,
    hover: UninstHit,
    pressed: UninstHit,
    tracking: bool,
    cancel_rc: RECT,
    confirm_rc: RECT,
}

static mut G_UNINST: *mut UninstState = null_mut();

impl UninstState {
    fn s(&self, v: i32) -> i32 {
        (v * self.dpi + 48) / 96
    }

    fn hit_test(&self, x: i32, y: i32) -> UninstHit {
        if self.confirm_rc.contains(x, y) {
            return UninstHit::Confirm;
        }
        if !self.done && self.cancel_rc.contains(x, y) {
            return UninstHit::Cancel;
        }
        UninstHit::None
    }

    fn paint(&self, hwnd: HWND) {
        let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
        let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
        let mut rc = RECT::default();
        unsafe { GetClientRect(hwnd, &mut rc) };
        let cw = rc.width().max(1);
        let ch = rc.height().max(1);

        let mem_dc = unsafe { CreateCompatibleDC(hdc) };
        let mem_bmp = unsafe { CreateCompatibleBitmap(hdc, cw, ch) };
        let old_bmp = unsafe { SelectObject(mem_dc, mem_bmp) };
        let p = self.palette;

        unsafe {
            let bg_br = CreateSolidBrush(p.window_bg);
            FillRect(mem_dc, &rc, bg_br);
            DeleteObject(bg_br);
        }

        // 头部图标与说明
        let icon_rc = RECT::new(self.s(24), self.s(24), self.s(40), self.s(40));
        if !self.app_icon.is_null() {
            unsafe {
                DrawIconEx(
                    mem_dc,
                    icon_rc.left,
                    icon_rc.top,
                    self.app_icon,
                    icon_rc.width(),
                    icon_rc.height(),
                    0,
                    null_mut(),
                    DI_NORMAL,
                );
            }
        }
        draw_text_line(
            mem_dc,
            if self.done {
                self.strings.uninstall_done()
            } else {
                self.strings.uninstall_title()
            },
            RECT::new(self.s(76), self.s(24), self.s(360), self.s(24)),
            self.font_title,
            p.text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        draw_text_line(
            mem_dc,
            if self.done {
                if self.strings.zh {
                    "程序文件、快捷方式及系统文件关联均已移除"
                } else {
                    "Files, shortcuts, and associations have been removed"
                }
            } else {
                self.strings.uninstall_desc()
            },
            RECT::new(self.s(76), self.s(50), self.s(360), self.s(32)),
            self.font_body,
            p.text_secondary,
            DT_LEFT | DT_WORDBREAK,
        );

        // 路径卡片
        let path_card = RECT::new(self.s(24), self.s(96), self.s(412), self.s(44));
        draw_round_rect(
            mem_dc,
            path_card,
            self.s(8),
            Some(p.card_bg),
            Some(p.border_subtle),
            1,
        );
        let dir_display = self.install_dir.display().to_string();
        draw_text_line(
            mem_dc,
            &dir_display,
            RECT::new(self.s(36), self.s(96), self.s(388), self.s(44)),
            self.font_mono,
            p.text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS,
        );

        // 底栏
        draw_hline(mem_dc, 0, cw, self.s(164), p.border_subtle);
        if !self.done {
            let cancel_bg = if self.hover == UninstHit::Cancel || self.pressed == UninstHit::Cancel
            {
                p.hover_bg
            } else {
                p.input_bg
            };
            draw_round_rect(
                mem_dc,
                self.cancel_rc,
                self.s(8),
                Some(cancel_bg),
                Some(p.border),
                1,
            );
            draw_text_line(
                mem_dc,
                self.strings.cancel_btn(),
                self.cancel_rc,
                self.font_body,
                p.text_primary,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        let primary_bg = if self.done {
            if self.hover == UninstHit::Confirm {
                p.accent_hover
            } else {
                p.accent
            }
        } else if self.hover == UninstHit::Confirm {
            p.danger_hover
        } else {
            p.danger
        };
        let primary_fg = if self.done {
            p.on_accent
        } else {
            rgb(0xFF, 0xFF, 0xFF)
        };
        draw_round_rect(
            mem_dc,
            self.confirm_rc,
            self.s(8),
            Some(primary_bg),
            Some(primary_bg),
            1,
        );
        draw_text_line(
            mem_dc,
            if self.done {
                self.strings.close_btn()
            } else {
                self.strings.uninstall_btn()
            },
            self.confirm_rc,
            self.font_label,
            primary_fg,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        unsafe {
            BitBlt(hdc, 0, 0, cw, ch, mem_dc, 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            DeleteObject(mem_bmp);
            DeleteDC(mem_dc);
            EndPaint(hwnd, &ps);
        }
    }
}

unsafe extern "system" fn uninst_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let st = unsafe { G_UNINST.as_mut() };
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            if let Some(st) = st {
                st.paint(hwnd);
            }
            return 0;
        }
        WM_SETCURSOR => {
            if let Some(st) = st {
                let id = if st.hover != UninstHit::None {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                unsafe { SetCursor(LoadCursorW(null_mut(), id as *const u16)) };
                return 1;
            }
        }
        WM_MOUSEMOVE => {
            if let Some(st) = st {
                if !st.tracking {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe { TrackMouseEvent(&mut tme) };
                    st.tracking = true;
                }
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let next = st.hit_test(x, y);
                if next != st.hover {
                    st.hover = next;
                    unsafe { InvalidateRect(hwnd, null(), 0) };
                }
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            if let Some(st) = st {
                st.tracking = false;
                if st.hover != UninstHit::None {
                    st.hover = UninstHit::None;
                    unsafe { InvalidateRect(hwnd, null(), 0) };
                }
            }
            return 0;
        }
        WM_LBUTTONDOWN => {
            if let Some(st) = st {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                st.pressed = st.hit_test(x, y);
                if st.pressed != UninstHit::None {
                    unsafe {
                        SetCapture(hwnd);
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
            return 0;
        }
        WM_LBUTTONUP => {
            if let Some(st) = st {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let released = st.hit_test(x, y);
                let prev = st.pressed;
                st.pressed = UninstHit::None;
                unsafe { ReleaseCapture() };
                if prev != UninstHit::None && prev == released {
                    match released {
                        UninstHit::Cancel if !st.done => unsafe {
                            DestroyWindow(hwnd);
                        },
                        UninstHit::Confirm => {
                            if st.done {
                                unsafe { DestroyWindow(hwnd) };
                            } else {
                                execute_uninstall_files(&st.exe_path, &st.install_dir);
                                st.done = true;
                                unsafe { InvalidateRect(hwnd, null(), 0) };
                            }
                        }
                        _ => {}
                    }
                } else {
                    unsafe { InvalidateRect(hwnd, null(), 0) };
                }
            }
            return 0;
        }
        WM_KEYDOWN => {
            if wparam == VK_ESCAPE {
                unsafe { DestroyWindow(hwnd) };
                return 0;
            }
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            return 0;
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn perform_uninstall(silent: bool) -> Result<(), String> {
    let exe_path = env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let install_dir = exe_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(default_install_dir);

    if silent {
        execute_uninstall_files(&exe_path, &install_dir);
        return Ok(());
    }

    let strings = Strings::detect();
    let palette = SetupPalette::from_system();
    let dpi = get_dpi();
    let s = |v: i32| -> i32 { (v * dpi + 48) / 96 };

    let hinstance = unsafe { GetModuleHandleW(null()) };
    let class_name = to_wide("ZeroViewUninstallWindow");
    let app_icon = unsafe {
        let img = LoadImageW(
            hinstance,
            1usize as *const u16,
            IMAGE_ICON,
            s(40),
            s(40),
            LR_DEFAULTCOLOR,
        );
        if img.is_null() {
            LoadIconW(hinstance, 1usize as *const u16)
        } else {
            img
        }
    };
    let cursor = unsafe { LoadCursorW(null_mut(), IDC_ARROW as *const u16) };

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(uninst_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: app_icon,
        hCursor: cursor,
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: app_icon,
    };
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err("RegisterClassExW(uninstall) failed".into());
    }

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_VISIBLE;
    let mut wr = RECT::new(0, 0, s(460), s(228));
    unsafe { AdjustWindowRectEx(&mut wr, style, 0, 0) };
    let win_w = wr.width();
    let win_h = wr.height();
    let pos_x = (unsafe { GetSystemMetrics(0) } - win_w) / 2;
    let pos_y = (unsafe { GetSystemMetrics(1) } - win_h) / 2;

    let title_w = to_wide(strings.uninstall_title());
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title_w.as_ptr(),
            style,
            pos_x,
            pos_y,
            win_w,
            win_h,
            null_mut(),
            null_mut(),
            hinstance,
            null_mut(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW(uninstall) failed".into());
    }
    apply_modern_window_chrome(
        hwnd,
        palette.is_dark,
        palette.window_bg,
        palette.text_primary,
        palette.border,
    );

    let (font_title, font_body, font_label, font_mono) = create_ui_fonts(dpi, strings.zh);
    let mut state = Box::new(UninstState {
        dpi,
        palette,
        strings,
        exe_path,
        install_dir,
        app_icon,
        font_title,
        font_body,
        font_label,
        font_mono,
        done: false,
        hover: UninstHit::None,
        pressed: UninstHit::None,
        tracking: false,
        cancel_rc: RECT::new(s(240), s(178), s(88), s(36)),
        confirm_rc: RECT::new(s(336), s(178), s(100), s(36)),
    });
    unsafe {
        G_UNINST = &mut *state;
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        G_UNINST = null_mut();
        destroy_ui_fonts(font_title, font_body, font_label, font_mono);
    }
    Ok(())
}

// =============================================================================
// 安装向导主窗口过程与字体创建
// =============================================================================

fn create_ui_fonts(dpi: i32, zh: bool) -> (HFONT, HFONT, HFONT, HFONT) {
    let s = |v: i32| -> i32 { (v * dpi + 48) / 96 };
    let sans = to_wide(if zh { "Microsoft YaHei UI" } else { "Segoe UI" });
    let mono = to_wide("Consolas");
    unsafe {
        let title = CreateFontW(-s(20), 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, sans.as_ptr());
        let body = CreateFontW(-s(13), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, sans.as_ptr());
        let label = CreateFontW(-s(13), 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, sans.as_ptr());
        let mono_f = CreateFontW(-s(12), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, mono.as_ptr());
        (title, body, label, mono_f)
    }
}

unsafe fn destroy_ui_fonts(a: HFONT, b: HFONT, c: HFONT, d: HFONT) {
    for f in [a, b, c, d] {
        if !f.is_null() {
            DeleteObject(f);
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ui = unsafe { G_UI.as_mut() };
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            if let Some(ui) = ui {
                ui.paint(hwnd);
            }
            return 0;
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            if let Some(ui) = ui {
                let hdc = wparam as HDC;
                unsafe {
                    SetTextColor(hdc, ui.palette.text_primary);
                    SetBkColor(hdc, ui.palette.input_bg);
                }
                return ui.input_brush as LRESULT;
            }
        }
        WM_SETCURSOR => {
            if let Some(ui) = ui {
                if (lparam & 0xFFFF) == 1 {
                    let id = if ui.hover != HitZone::None {
                        IDC_HAND
                    } else {
                        IDC_ARROW
                    };
                    unsafe { SetCursor(LoadCursorW(null_mut(), id as *const u16)) };
                    return 1;
                }
            }
        }
        WM_MOUSEMOVE => {
            if let Some(ui) = ui {
                if !ui.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe { TrackMouseEvent(&mut tme) };
                    ui.tracking_mouse = true;
                }
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let next = ui.hit_test(x, y);
                if next != ui.hover {
                    ui.hover = next;
                    unsafe { InvalidateRect(hwnd, null(), 0) };
                }
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            if let Some(ui) = ui {
                ui.tracking_mouse = false;
                if ui.hover != HitZone::None {
                    ui.hover = HitZone::None;
                    unsafe { InvalidateRect(hwnd, null(), 0) };
                }
            }
            return 0;
        }
        WM_LBUTTONDOWN => {
            if let Some(ui) = ui {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                ui.pressed = ui.hit_test(x, y);
                if ui.pressed != HitZone::None {
                    unsafe {
                        SetCapture(hwnd);
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
            return 0;
        }
        WM_LBUTTONUP => {
            if let Some(ui) = ui {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let released = ui.hit_test(x, y);
                let prev = ui.pressed;
                ui.pressed = HitZone::None;
                unsafe { ReleaseCapture() };
                if prev != HitZone::None && prev == released {
                    ui.handle_click(hwnd, released);
                } else {
                    unsafe { InvalidateRect(hwnd, null(), 0) };
                }
            }
            return 0;
        }
        WM_KEYDOWN => {
            if let Some(ui) = ui {
                if wparam == VK_RETURN && !ui.installing {
                    ui.handle_click(hwnd, HitZone::PrimaryBtn);
                    return 0;
                } else if wparam == VK_ESCAPE && !ui.installing {
                    unsafe { DestroyWindow(hwnd) };
                    return 0;
                }
            }
        }
        WM_APP_PROGRESS => {
            if let Some(ui) = ui {
                ui.progress_pct = (wparam as u32).min(100);
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            return 0;
        }
        WM_APP_DONE => {
            if let Some(ui) = ui {
                ui.installing = false;
                ui.finished = true;
                ui.progress_pct = 100;
                ui.is_error_status = false;
                let exe = unsafe { *Box::from_raw(lparam as *mut PathBuf) };
                ui.installed_exe = Some(exe);
                ui.status_text = ui.strings.done_status().to_string();
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            return 0;
        }
        WM_APP_ERROR => {
            if let Some(ui) = ui {
                ui.installing = false;
                ui.progress_pct = 0;
                ui.is_error_status = true;
                let err_msg = ui
                    .last_error
                    .lock()
                    .ok()
                    .and_then(|mut g| g.take())
                    .unwrap_or_else(|| "Unknown installation error".to_string());
                ui.status_text = err_msg.clone();
                unsafe {
                    EnableWindow(ui.edit_path, 1);
                    InvalidateRect(hwnd, null(), 0);
                }
                msg_box(hwnd, ui.strings.err_title(), &err_msg, MB_OK | MB_ICONERROR);
            }
            return 0;
        }
        WM_CLOSE => {
            if let Some(ui) = ui {
                if ui.installing {
                    return 0;
                }
            }
            unsafe { DestroyWindow(hwnd) };
            return 0;
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn run_gui_installer(payload: PayloadInfo) -> Result<(), String> {
    let strings = Strings::detect();
    let palette = SetupPalette::from_system();
    let dpi = get_dpi();
    let layout = SetupLayout::compute(dpi);

    let hinstance = unsafe { GetModuleHandleW(null()) };
    let class_name = to_wide("ZeroViewSetupWindow");
    let app_icon = unsafe {
        let img = LoadImageW(
            hinstance,
            1usize as *const u16,
            IMAGE_ICON,
            layout.icon_rc.width(),
            layout.icon_rc.height(),
            LR_DEFAULTCOLOR,
        );
        if img.is_null() {
            LoadIconW(hinstance, 1usize as *const u16)
        } else {
            img
        }
    };
    let small_icon = unsafe { LoadIconW(hinstance, 1usize as *const u16) };
    let cursor = unsafe { LoadCursorW(null_mut(), IDC_ARROW as *const u16) };

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: small_icon,
        hCursor: cursor,
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: small_icon,
    };
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err("RegisterClassExW failed".into());
    }

    let style =
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN | WS_VISIBLE;
    let mut wr = RECT::new(0, 0, layout.client_w, layout.client_h);
    unsafe { AdjustWindowRectEx(&mut wr, style, 0, 0) };
    let win_w = wr.width();
    let win_h = wr.height();
    let pos_x = (unsafe { GetSystemMetrics(0) } - win_w) / 2;
    let pos_y = (unsafe { GetSystemMetrics(1) } - win_h) / 2;

    let title_w = to_wide(&strings.title(&payload.version));
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title_w.as_ptr(),
            style,
            pos_x,
            pos_y,
            win_w,
            win_h,
            null_mut(),
            null_mut(),
            hinstance,
            null_mut(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW failed".into());
    }

    apply_modern_window_chrome(
        hwnd,
        palette.is_dark,
        palette.window_bg,
        palette.text_primary,
        palette.border,
    );

    let (font_title, font_body, font_label, font_mono) = create_ui_fonts(dpi, strings.zh);
    let input_brush = unsafe { CreateSolidBrush(palette.input_bg) };

    // 无边框原生 EDIT 嵌入圆角自绘输入框内，兼顾 Modern 外观与完整系统输入法/剪贴板能力。
    let edit_cls = to_wide("EDIT");
    let default_dir = to_wide(&default_install_dir().display().to_string());
    let edit_path = unsafe {
        let e = CreateWindowExW(
            0,
            edit_cls.as_ptr(),
            default_dir.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL,
            layout.edit_rc.left,
            layout.edit_rc.top,
            layout.edit_rc.width(),
            layout.edit_rc.height(),
            hwnd,
            IDC_PATH_EDIT as HMENU,
            hinstance,
            null_mut(),
        );
        SendMessageW(e, WM_SETFONT, font_body as WPARAM, 1);
        e
    };

    let init_status = strings.ready().to_string();
    let mut state = Box::new(UiState {
        dpi,
        palette,
        layout,
        strings,
        payload: Arc::new(payload),
        app_icon,
        font_title,
        font_body,
        font_label,
        font_mono,
        input_brush,
        edit_path,
        checks: [true, true, true, true, false],
        launch_after: true,
        progress_pct: 0,
        status_text: init_status,
        is_error_status: false,
        installed_exe: None,
        finished: false,
        installing: false,
        hover: HitZone::None,
        pressed: HitZone::None,
        tracking_mouse: false,
        last_error: Arc::new(Mutex::new(None)),
    });

    unsafe {
        G_UI = &mut *state;
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        G_UI = null_mut();
        destroy_ui_fonts(font_title, font_body, font_label, font_mono);
        if !input_brush.is_null() {
            DeleteObject(input_brush);
        }
    }
    Ok(())
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(null_mut(), 2); // COINIT_APARTMENTTHREADED
    }

    let args: Vec<String> = env::args().skip(1).collect();
    let silent = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("/S") || a.eq_ignore_ascii_case("--silent"));
    let uninstall_flag = args.iter().any(|a| a.eq_ignore_ascii_case("--uninstall"));

    let mut custom_dir: Option<PathBuf> = None;
    let mut desktop = true;
    let mut start_menu = true;
    let mut assoc = true;
    let mut add_path = false;
    let mut context_menu = true;
    for a in &args {
        if let Some(d) = a.strip_prefix("/D=").or_else(|| a.strip_prefix("--dir=")) {
            custom_dir = Some(PathBuf::from(d));
        } else if a.eq_ignore_ascii_case("--no-desktop") {
            desktop = false;
        } else if a.eq_ignore_ascii_case("--no-startmenu") {
            start_menu = false;
        } else if a.eq_ignore_ascii_case("--no-assoc") {
            assoc = false;
        } else if a.eq_ignore_ascii_case("--add-path") {
            add_path = true;
        } else if a.eq_ignore_ascii_case("--no-context-menu") {
            context_menu = false;
        } else if a.eq_ignore_ascii_case("--context-menu") {
            context_menu = true;
        }
    }

    let result = match load_embedded_payload() {
        Ok(Some(payload)) if !uninstall_flag => {
            if silent {
                let opts = InstallOptions {
                    install_dir: custom_dir.unwrap_or_else(default_install_dir),
                    desktop_shortcut: desktop,
                    start_menu,
                    associate_md: assoc,
                    add_to_path: add_path,
                    context_menu,
                };
                perform_install(&payload, &opts, |_| {}).map(|_| ())
            } else {
                run_gui_installer(payload)
            }
        }
        Ok(_) => perform_uninstall(silent),
        Err(e) => Err(e),
    };

    unsafe { CoUninitialize() };

    if let Err(err) = result {
        if !silent {
            let strings = Strings::detect();
            msg_box(null_mut(), strings.err_title(), &err, MB_OK | MB_ICONERROR);
        }
        std::process::exit(1);
    }
}
