//! Minimal Win32 FFI bindings and safe wrappers for the ZeroView Modern UI native installer.
//! Links only standard Windows system DLLs (zero external crates).

#![allow(non_snake_case, non_camel_case_types, dead_code)]

use std::ffi::c_void;
use std::path::Path;
use std::ptr::{null, null_mut};

pub type HWND = *mut c_void;
pub type HINSTANCE = *mut c_void;
pub type HICON = *mut c_void;
pub type HCURSOR = *mut c_void;
pub type HBRUSH = *mut c_void;
pub type HPEN = *mut c_void;
pub type HBITMAP = *mut c_void;
pub type HMENU = *mut c_void;
pub type HFONT = *mut c_void;
pub type HDC = *mut c_void;
pub type HKEY = *mut c_void;
pub type LRESULT = isize;
pub type WPARAM = usize;
pub type LPARAM = isize;
pub type HRESULT = i32;
pub type COLORREF = u32;

pub const CW_USEDEFAULT: i32 = 0x8000_0000u32 as i32;
pub const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
pub const WS_OVERLAPPED: u32 = 0x0000_0000;
pub const WS_CAPTION: u32 = 0x00C0_0000;
pub const WS_SYSMENU: u32 = 0x0008_0000;
pub const WS_MINIMIZEBOX: u32 = 0x0002_0000;
pub const WS_VISIBLE: u32 = 0x1000_0000;
pub const WS_CHILD: u32 = 0x4000_0000;
pub const WS_TABSTOP: u32 = 0x0001_0000;
pub const WS_DISABLED: u32 = 0x0800_0000;
pub const WS_BORDER: u32 = 0x0080_0000;
pub const WS_CLIPCHILDREN: u32 = 0x0200_0000;
pub const WS_EX_CLIENTEDGE: u32 = 0x0000_0200;

pub const ES_AUTOHSCROLL: u32 = 0x0080;

pub const WM_CREATE: u32 = 0x0001;
pub const WM_DESTROY: u32 = 0x0002;
pub const WM_PAINT: u32 = 0x000F;
pub const WM_CLOSE: u32 = 0x0010;
pub const WM_ERASEBKGND: u32 = 0x0014;
pub const WM_SETTINGCHANGE: u32 = 0x001A;
pub const WM_SETCURSOR: u32 = 0x0020;
pub const WM_SETFONT: u32 = 0x0030;
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_COMMAND: u32 = 0x0111;
pub const WM_CTLCOLOREDIT: u32 = 0x0133;
pub const WM_CTLCOLORSTATIC: u32 = 0x0138;
pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_MOUSELEAVE: u32 = 0x02A3;
pub const WM_APP: u32 = 0x8000;

pub const VK_RETURN: usize = 0x0D;
pub const VK_ESCAPE: usize = 0x1B;

pub const SW_SHOW: i32 = 5;
pub const SW_HIDE: i32 = 0;

pub const MB_OK: u32 = 0x0000_0000;
pub const MB_ICONERROR: u32 = 0x0000_0010;

pub const TRANSPARENT: i32 = 1;
pub const PS_SOLID: i32 = 0;
pub const PS_NULL: i32 = 5;
pub const NULL_BRUSH: i32 = 5;
pub const NULL_PEN: i32 = 8;
pub const SRCCOPY: u32 = 0x00CC_0020;
pub const DI_NORMAL: u32 = 0x0003;

pub const DT_LEFT: u32 = 0x0000_0000;
pub const DT_CENTER: u32 = 0x0000_0001;
pub const DT_RIGHT: u32 = 0x0000_0002;
pub const DT_VCENTER: u32 = 0x0000_0004;
pub const DT_WORDBREAK: u32 = 0x0000_0010;
pub const DT_SINGLELINE: u32 = 0x0000_0020;
pub const DT_NOPREFIX: u32 = 0x0000_0800;
pub const DT_END_ELLIPSIS: u32 = 0x0000_8000;
pub const DT_PATH_ELLIPSIS: u32 = 0x0000_4000;

pub const TME_LEAVE: u32 = 0x0000_0002;
pub const IMAGE_ICON: u32 = 1;
pub const LR_DEFAULTCOLOR: u32 = 0x0000_0000;
pub const IDC_ARROW: usize = 32512;
pub const IDC_HAND: usize = 32649;

pub const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
pub const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
pub const DWMWA_BORDER_COLOR: u32 = 34;
pub const DWMWA_CAPTION_COLOR: u32 = 35;
pub const DWMWA_TEXT_COLOR: u32 = 36;
pub const DWMWCP_ROUND: u32 = 2;

pub const HKEY_CURRENT_USER: HKEY = 0x8000_0001u32 as usize as HKEY;
pub const KEY_READ: u32 = 0x20019;
pub const KEY_WRITE: u32 = 0x20006;
pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
pub const REG_DWORD: u32 = 4;

pub const HWND_BROADCAST: HWND = 0xFFFFusize as HWND;

#[inline]
pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

#[repr(C)]
pub struct WNDCLASSEXW {
    pub cbSize: u32,
    pub style: u32,
    pub lpfnWndProc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
    pub cbClsExtra: i32,
    pub cbWndExtra: i32,
    pub hInstance: HINSTANCE,
    pub hIcon: HICON,
    pub hCursor: HCURSOR,
    pub hbrBackground: HBRUSH,
    pub lpszMenuName: *const u16,
    pub lpszClassName: *const u16,
    pub hIconSm: HICON,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
pub struct MSG {
    pub hwnd: HWND,
    pub message: u32,
    pub wParam: WPARAM,
    pub lParam: LPARAM,
    pub time: u32,
    pub pt: POINT,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RECT {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }

    pub const fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.left && px < self.right && py >= self.top && py < self.bottom
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

#[repr(C)]
pub struct PAINTSTRUCT {
    pub hdc: HDC,
    pub fErase: i32,
    pub rcPaint: RECT,
    pub fRestore: i32,
    pub fIncUpdate: i32,
    pub rgbReserved: [u8; 32],
}

#[repr(C)]
pub struct TRACKMOUSEEVENT {
    pub cbSize: u32,
    pub dwFlags: u32,
    pub hwndTrack: HWND,
    pub dwHoverTime: u32,
}

#[repr(C)]
pub struct BROWSEINFOW {
    pub hwndOwner: HWND,
    pub pidlRoot: *mut c_void,
    pub pszDisplayName: *mut u16,
    pub lpszTitle: *const u16,
    pub ulFlags: u32,
    pub lpfn: Option<unsafe extern "system" fn(HWND, u32, LPARAM, LPARAM) -> i32>,
    pub lParam: LPARAM,
    pub iImage: i32,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct GUID {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn GetModuleHandleW(lpModuleName: *const u16) -> HINSTANCE;
    pub fn GetUserDefaultUILanguage() -> u16;
}

#[link(name = "user32")]
unsafe extern "system" {
    pub fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> u16;
    pub fn UnregisterClassW(lpClassName: *const u16, hInstance: HINSTANCE) -> i32;
    pub fn CreateWindowExW(
        dwExStyle: u32,
        lpClassName: *const u16,
        lpWindowName: *const u16,
        dwStyle: u32,
        X: i32,
        Y: i32,
        nWidth: i32,
        nHeight: i32,
        hWndParent: HWND,
        hMenu: HMENU,
        hInstance: HINSTANCE,
        lpParam: *mut c_void,
    ) -> HWND;
    pub fn AdjustWindowRectEx(lpRect: *mut RECT, dwStyle: u32, bMenu: i32, dwExStyle: u32) -> i32;
    pub fn DefWindowProcW(hWnd: HWND, Msg: u32, wParam: WPARAM, lParam: LPARAM) -> LRESULT;
    pub fn DestroyWindow(hWnd: HWND) -> i32;
    pub fn ShowWindow(hWnd: HWND, nCmdShow: i32) -> i32;
    pub fn UpdateWindow(hWnd: HWND) -> i32;
    pub fn InvalidateRect(hWnd: HWND, lpRect: *const RECT, bErase: i32) -> i32;
    pub fn GetClientRect(hWnd: HWND, lpRect: *mut RECT) -> i32;
    pub fn BeginPaint(hWnd: HWND, lpPaint: *mut PAINTSTRUCT) -> HDC;
    pub fn EndPaint(hWnd: HWND, lpPaint: *const PAINTSTRUCT) -> i32;
    pub fn FillRect(hDC: HDC, lprc: *const RECT, hbr: HBRUSH) -> i32;
    pub fn DrawTextW(hdc: HDC, lpchText: *const u16, cchText: i32, lprc: *mut RECT, format: u32) -> i32;
    pub fn DrawIconEx(
        hdc: HDC,
        xLeft: i32,
        yTop: i32,
        hIcon: HICON,
        cxWidth: i32,
        cyWidth: i32,
        istepIfAniCur: u32,
        hbrFlickerFreeDraw: HBRUSH,
        diFlags: u32,
    ) -> i32;
    pub fn LoadImageW(
        hInst: HINSTANCE,
        name: *const u16,
        uType: u32,
        cx: i32,
        cy: i32,
        fuLoad: u32,
    ) -> *mut c_void;
    pub fn DestroyIcon(hIcon: HICON) -> i32;
    pub fn TrackMouseEvent(lpEventTrack: *mut TRACKMOUSEEVENT) -> i32;
    pub fn SetCapture(hWnd: HWND) -> HWND;
    pub fn ReleaseCapture() -> i32;
    pub fn SetCursor(hCursor: HCURSOR) -> HCURSOR;
    pub fn GetMessageW(lpMsg: *mut MSG, hWnd: HWND, wMsgFilterMin: u32, wMsgFilterMax: u32) -> i32;
    pub fn TranslateMessage(lpMsg: *const MSG) -> i32;
    pub fn DispatchMessageW(lpMsg: *const MSG) -> LRESULT;
    pub fn PostQuitMessage(nExitCode: i32);
    pub fn PostMessageW(hWnd: HWND, Msg: u32, wParam: WPARAM, lParam: LPARAM) -> i32;
    pub fn SendMessageW(hWnd: HWND, Msg: u32, wParam: WPARAM, lParam: LPARAM) -> LRESULT;
    pub fn SendMessageTimeoutW(
        hWnd: HWND,
        Msg: u32,
        wParam: WPARAM,
        lParam: LPARAM,
        fuFlags: u32,
        uTimeout: u32,
        lpdwResult: *mut usize,
    ) -> LRESULT;
    pub fn SetWindowTextW(hWnd: HWND, lpString: *const u16) -> i32;
    pub fn GetWindowTextLengthW(hWnd: HWND) -> i32;
    pub fn GetWindowTextW(hWnd: HWND, lpString: *mut u16, nMaxCount: i32) -> i32;
    pub fn EnableWindow(hWnd: HWND, bEnable: i32) -> i32;
    pub fn LoadCursorW(hInstance: HINSTANCE, lpCursorName: *const u16) -> HCURSOR;
    pub fn LoadIconW(hInstance: HINSTANCE, lpIconName: *const u16) -> HICON;
    pub fn MessageBoxW(hWnd: HWND, lpText: *const u16, lpCaption: *const u16, uType: u32) -> i32;
    pub fn GetSystemMetrics(nIndex: i32) -> i32;
    pub fn SetProcessDPIAware() -> i32;
    pub fn GetDC(hWnd: HWND) -> HDC;
    pub fn ReleaseDC(hWnd: HWND, hDC: HDC) -> i32;
    pub fn SetBkMode(hdc: HDC, mode: i32) -> i32;
    pub fn SetBkColor(hdc: HDC, color: COLORREF) -> COLORREF;
    pub fn SetTextColor(hdc: HDC, color: COLORREF) -> COLORREF;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    pub fn CreateFontW(
        cHeight: i32,
        cWidth: i32,
        cEscapement: i32,
        cOrientation: i32,
        cWeight: i32,
        bItalic: u32,
        bUnderline: u32,
        bStrikeOut: u32,
        iCharSet: u32,
        iOutPrecision: u32,
        iClipPrecision: u32,
        iQuality: u32,
        iPitchAndFamily: u32,
        pszFaceName: *const u16,
    ) -> HFONT;
    pub fn CreateSolidBrush(color: COLORREF) -> HBRUSH;
    pub fn CreatePen(iStyle: i32, cWidth: i32, color: COLORREF) -> HPEN;
    pub fn GetStockObject(i: i32) -> *mut c_void;
    pub fn SelectObject(hdc: HDC, h: *mut c_void) -> *mut c_void;
    pub fn DeleteObject(ho: *mut c_void) -> i32;
    pub fn CreateCompatibleDC(hdc: HDC) -> HDC;
    pub fn DeleteDC(hdc: HDC) -> i32;
    pub fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
    pub fn BitBlt(
        hdc: HDC,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        hdcSrc: HDC,
        x1: i32,
        y1: i32,
        rop: u32,
    ) -> i32;
    pub fn RoundRect(
        hdc: HDC,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        width: i32,
        height: i32,
    ) -> i32;
    pub fn MoveToEx(hdc: HDC, x: i32, y: i32, lppt: *mut POINT) -> i32;
    pub fn LineTo(hdc: HDC, x: i32, y: i32) -> i32;
    pub fn GetDeviceCaps(hdc: HDC, index: i32) -> i32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    pub fn DwmSetWindowAttribute(
        hwnd: HWND,
        dwAttribute: u32,
        pvAttribute: *const c_void,
        cbAttribute: u32,
    ) -> HRESULT;
}

#[link(name = "shell32")]
unsafe extern "system" {
    pub fn SHBrowseForFolderW(lpbi: *mut BROWSEINFOW) -> *mut c_void;
    pub fn SHGetPathFromIDListW(pidl: *const c_void, pszPath: *mut u16) -> i32;
    pub fn SHChangeNotify(wEventId: i32, uFlags: u32, dwItem1: *const c_void, dwItem2: *const c_void);
    pub fn ShellExecuteW(
        hwnd: HWND,
        lpOperation: *const u16,
        lpFile: *const u16,
        lpParameters: *const u16,
        lpDirectory: *const u16,
        nShowCmd: i32,
    ) -> isize;
}

#[link(name = "ole32")]
unsafe extern "system" {
    pub fn CoInitializeEx(pvReserved: *mut c_void, dwCoInit: u32) -> HRESULT;
    pub fn CoUninitialize();
    pub fn CoTaskMemFree(pv: *mut c_void);
    pub fn CoCreateInstance(
        rclsid: *const GUID,
        pUnkOuter: *mut c_void,
        dwClsContext: u32,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    pub fn RegCreateKeyExW(
        hKey: HKEY,
        lpSubKey: *const u16,
        Reserved: u32,
        lpClass: *mut u16,
        dwOptions: u32,
        samDesired: u32,
        lpSecurityAttributes: *const c_void,
        phkResult: *mut HKEY,
        lpdwDisposition: *mut u32,
    ) -> i32;
    pub fn RegOpenKeyExW(
        hKey: HKEY,
        lpSubKey: *const u16,
        ulOptions: u32,
        samDesired: u32,
        phkResult: *mut HKEY,
    ) -> i32;
    pub fn RegSetValueExW(
        hKey: HKEY,
        lpValueName: *const u16,
        Reserved: u32,
        dwType: u32,
        lpData: *const u8,
        cbData: u32,
    ) -> i32;
    pub fn RegQueryValueExW(
        hKey: HKEY,
        lpValueName: *const u16,
        lpReserved: *mut u32,
        lpType: *mut u32,
        lpData: *mut u8,
        lpcbData: *mut u32,
    ) -> i32;
    pub fn RegDeleteValueW(hKey: HKEY, lpValueName: *const u16) -> i32;
    pub fn RegDeleteTreeW(hKey: HKEY, lpSubKey: *const u16) -> i32;
    pub fn RegCloseKey(hKey: HKEY) -> i32;
}

pub fn to_wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

pub fn from_wide_nul(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn is_chinese_ui() -> bool {
    let lang = unsafe { GetUserDefaultUILanguage() };
    (lang & 0x3FF) == 0x04
}

/// 读取 Windows 系统深浅色设置：`AppsUseLightTheme == 0` 时返回 `true`（暗色模式）。
pub fn is_system_dark_mode() -> bool {
    reg_query_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
    )
    .map(|v| v == 0)
    .unwrap_or(false)
}

/// 应用 Windows 11 现代窗口外观属性：暗色标题栏模式、圆角窗口与统一标题栏色值。
pub fn apply_modern_window_chrome(
    hwnd: HWND,
    is_dark: bool,
    caption_bg: COLORREF,
    caption_fg: COLORREF,
    border_col: COLORREF,
) {
    unsafe {
        let dark_val: u32 = if is_dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let corner: u32 = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption_bg as *const COLORREF as *const c_void,
            std::mem::size_of::<COLORREF>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            &caption_fg as *const COLORREF as *const c_void,
            std::mem::size_of::<COLORREF>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border_col as *const COLORREF as *const c_void,
            std::mem::size_of::<COLORREF>() as u32,
        );
    }
}

pub fn get_dpi() -> i32 {
    unsafe {
        SetProcessDPIAware();
        let hdc = GetDC(null_mut());
        let dpi = if !hdc.is_null() {
            let x = GetDeviceCaps(hdc, 88); // LOGPIXELSX
            ReleaseDC(null_mut(), hdc);
            if x > 0 { x } else { 96 }
        } else {
            96
        };
        dpi
    }
}

pub fn draw_round_rect(
    hdc: HDC,
    rc: RECT,
    radius_px: i32,
    fill: Option<COLORREF>,
    stroke: Option<COLORREF>,
    stroke_w: i32,
) {
    unsafe {
        let brush = match fill {
            Some(c) => CreateSolidBrush(c),
            None => GetStockObject(NULL_BRUSH),
        };
        let pen = match stroke {
            Some(c) => CreatePen(PS_SOLID, stroke_w.max(1), c),
            None => GetStockObject(NULL_PEN),
        };
        let old_b = SelectObject(hdc, brush);
        let old_p = SelectObject(hdc, pen);
        let d = (radius_px * 2).max(0);
        RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, d, d);
        SelectObject(hdc, old_b);
        SelectObject(hdc, old_p);
        if fill.is_some() {
            DeleteObject(brush);
        }
        if stroke.is_some() {
            DeleteObject(pen);
        }
    }
}

pub fn draw_text_line(
    hdc: HDC,
    text: &str,
    mut rc: RECT,
    font: HFONT,
    color: COLORREF,
    flags: u32,
) {
    let w = to_wide(text);
    unsafe {
        let old_f = SelectObject(hdc, font);
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, color);
        DrawTextW(hdc, w.as_ptr(), -1, &mut rc, flags | DT_NOPREFIX);
        SelectObject(hdc, old_f);
    }
}

pub fn draw_checkmark(hdc: HDC, rc: RECT, color: COLORREF, stroke_w: i32) {
    let w = rc.width();
    let h = rc.height();
    let x1 = rc.left + (w * 24) / 100;
    let y1 = rc.top + (h * 52) / 100;
    let x2 = rc.left + (w * 43) / 100;
    let y2 = rc.top + (h * 71) / 100;
    let x3 = rc.left + (w * 77) / 100;
    let y3 = rc.top + (h * 31) / 100;
    unsafe {
        let pen = CreatePen(PS_SOLID, stroke_w.max(2), color);
        let old_p = SelectObject(hdc, pen);
        MoveToEx(hdc, x1, y1, null_mut());
        LineTo(hdc, x2, y2);
        LineTo(hdc, x3, y3);
        SelectObject(hdc, old_p);
        DeleteObject(pen);
    }
}

pub fn draw_hline(hdc: HDC, x1: i32, x2: i32, y: i32, color: COLORREF) {
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, color);
        let old_p = SelectObject(hdc, pen);
        MoveToEx(hdc, x1, y, null_mut());
        LineTo(hdc, x2, y);
        SelectObject(hdc, old_p);
        DeleteObject(pen);
    }
}

pub fn get_window_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1);
        from_wide_nul(&buf)
    }
}

pub fn set_window_text(hwnd: HWND, text: &str) {
    let w = to_wide(text);
    unsafe {
        SetWindowTextW(hwnd, w.as_ptr());
    }
}

pub fn msg_box(hwnd: HWND, title: &str, text: &str, flags: u32) -> i32 {
    let wt = to_wide(title);
    let wb = to_wide(text);
    unsafe { MessageBoxW(hwnd, wb.as_ptr(), wt.as_ptr(), flags) }
}

pub fn browse_folder(owner: HWND, title: &str) -> Option<String> {
    let wtitle = to_wide(title);
    let mut display = vec![0u16; 260];
    let mut path_buf = vec![0u16; 1024];
    let mut bi = BROWSEINFOW {
        hwndOwner: owner,
        pidlRoot: null_mut(),
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: wtitle.as_ptr(),
        ulFlags: 0x0001 | 0x0040, // BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE
        lpfn: None,
        lParam: 0,
        iImage: 0,
    };
    unsafe {
        let pidl = SHBrowseForFolderW(&mut bi);
        if pidl.is_null() {
            return None;
        }
        let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
        CoTaskMemFree(pidl);
        if ok != 0 {
            Some(from_wide_nul(&path_buf))
        } else {
            None
        }
    }
}

pub fn reg_set_sz(subkey: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    reg_set_string_impl(subkey, name, value, REG_SZ)
}

pub fn reg_set_expand_sz(subkey: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    reg_set_string_impl(subkey, name, value, REG_EXPAND_SZ)
}

fn reg_set_string_impl(
    subkey: &str,
    name: Option<&str>,
    value: &str,
    reg_type: u32,
) -> Result<(), String> {
    let wsk = to_wide(subkey);
    let wname = name.map(to_wide);
    let wval = to_wide(value);
    let bytes =
        unsafe { std::slice::from_raw_parts(wval.as_ptr() as *const u8, wval.len() * 2) };
    let mut hkey: HKEY = null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wsk.as_ptr(),
            0,
            null_mut(),
            0,
            KEY_WRITE,
            null(),
            &mut hkey,
            null_mut(),
        )
    };
    if rc != 0 {
        return Err(format!("RegCreateKeyExW({subkey}) failed with {rc}"));
    }
    let set_rc = unsafe {
        RegSetValueExW(
            hkey,
            wname.as_ref().map_or(null(), |v| v.as_ptr()),
            0,
            reg_type,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if set_rc != 0 {
        return Err(format!("RegSetValueExW({subkey}) failed with {set_rc}"));
    }
    Ok(())
}

pub fn reg_set_dword(subkey: &str, name: &str, value: u32) -> Result<(), String> {
    let wsk = to_wide(subkey);
    let wname = to_wide(name);
    let bytes = value.to_le_bytes();
    let mut hkey: HKEY = null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wsk.as_ptr(),
            0,
            null_mut(),
            0,
            KEY_WRITE,
            null(),
            &mut hkey,
            null_mut(),
        )
    };
    if rc != 0 {
        return Err(format!("RegCreateKeyExW({subkey}) failed with {rc}"));
    }
    let set_rc = unsafe {
        RegSetValueExW(
            hkey,
            wname.as_ptr(),
            0,
            REG_DWORD,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if set_rc != 0 {
        return Err(format!("RegSetValueExW({subkey}\\{name}) failed with {set_rc}"));
    }
    Ok(())
}

pub fn reg_query_dword(subkey: &str, name: &str) -> Option<u32> {
    let wsk = to_wide(subkey);
    let wname = to_wide(name);
    let mut hkey: HKEY = null_mut();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wsk.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
        return None;
    }
    let mut data: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let mut reg_type: u32 = 0;
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            wname.as_ptr(),
            null_mut(),
            &mut reg_type,
            &mut data as *mut u32 as *mut u8,
            &mut size,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if rc == 0 && reg_type == REG_DWORD {
        Some(data)
    } else {
        None
    }
}

pub fn reg_query_sz(subkey: &str, name: Option<&str>) -> Option<String> {
    let wsk = to_wide(subkey);
    let wname = name.map(to_wide);
    let mut hkey: HKEY = null_mut();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wsk.as_ptr(), 0, KEY_READ, &mut hkey) };
    if rc != 0 {
        return None;
    }
    let mut size: u32 = 0;
    let q1 = unsafe {
        RegQueryValueExW(
            hkey,
            wname.as_ref().map_or(null(), |v| v.as_ptr()),
            null_mut(),
            null_mut(),
            null_mut(),
            &mut size,
        )
    };
    if q1 != 0 || size == 0 {
        unsafe { RegCloseKey(hkey) };
        return None;
    }
    let mut buf = vec![0u16; (size as usize + 1) / 2 + 1];
    let q2 = unsafe {
        RegQueryValueExW(
            hkey,
            wname.as_ref().map_or(null(), |v| v.as_ptr()),
            null_mut(),
            null_mut(),
            buf.as_mut_ptr() as *mut u8,
            &mut size,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if q2 != 0 {
        return None;
    }
    Some(from_wide_nul(&buf))
}

pub fn reg_delete_value(subkey: &str, name: &str) {
    let wsk = to_wide(subkey);
    let wname = to_wide(name);
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, wsk.as_ptr(), 0, KEY_WRITE, &mut hkey) == 0 {
            RegDeleteValueW(hkey, wname.as_ptr());
            RegCloseKey(hkey);
        }
    }
}

pub fn reg_delete_tree(subkey: &str) {
    let wsk = to_wide(subkey);
    unsafe {
        RegDeleteTreeW(HKEY_CURRENT_USER, wsk.as_ptr());
    }
}

pub fn notify_shell_assoc_changed() {
    unsafe {
        SHChangeNotify(0x0800_0000, 0x0000, null(), null());
    }
}

pub fn broadcast_env_changed() {
    let env = to_wide("Environment");
    let mut res = 0usize;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            env.as_ptr() as LPARAM,
            0x0002, // SMTO_ABORTIFHUNG
            2000,
            &mut res,
        );
    }
}

pub fn launch_exe(exe_path: &Path) {
    let op = to_wide("open");
    let file = to_wide(&exe_path.to_string_lossy());
    let dir = exe_path.parent().map(|p| to_wide(&p.to_string_lossy()));
    unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            null(),
            dir.as_ref().map_or(null(), |d| d.as_ptr()),
            SW_SHOW,
        );
    }
}

/// Creates a Windows `.lnk` shortcut via COM IShellLinkW + IPersistFile.
pub fn create_shortcut(
    lnk_path: &Path,
    target_path: &Path,
    arguments: Option<&str>,
    working_dir: Option<&Path>,
    description: &str,
    icon_path: Option<&Path>,
) -> Result<(), String> {
    const CLSID_SHELL_LINK: GUID = GUID {
        data1: 0x0002_1401,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_ISHELL_LINK_W: GUID = GUID {
        data1: 0x0002_14F9,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_IPERSIST_FILE: GUID = GUID {
        data1: 0x0000_010B,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    type FnQueryInterface =
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
    type FnRelease = unsafe extern "system" fn(*mut c_void) -> u32;
    type FnSetStr = unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT;
    type FnSetIcon = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HRESULT;
    type FnSave = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HRESULT;

    unsafe fn vtable_fn(obj: *mut c_void, index: usize) -> *const c_void {
        let vt = *(obj as *const *const *const c_void);
        *vt.add(index)
    }

    unsafe {
        let mut psl: *mut c_void = null_mut();
        let hr = CoCreateInstance(
            &CLSID_SHELL_LINK,
            null_mut(),
            1, // CLSCTX_INPROC_SERVER
            &IID_ISHELL_LINK_W,
            &mut psl,
        );
        if hr < 0 || psl.is_null() {
            return Err(format!("CoCreateInstance(ShellLink) failed: 0x{hr:08x}"));
        }

        let set_path: FnSetStr = std::mem::transmute(vtable_fn(psl, 20));
        let set_desc: FnSetStr = std::mem::transmute(vtable_fn(psl, 7));
        let set_wdir: FnSetStr = std::mem::transmute(vtable_fn(psl, 9));
        let set_args: FnSetStr = std::mem::transmute(vtable_fn(psl, 11));
        let set_icon: FnSetIcon = std::mem::transmute(vtable_fn(psl, 17));
        let qi: FnQueryInterface = std::mem::transmute(vtable_fn(psl, 0));
        let release_sl: FnRelease = std::mem::transmute(vtable_fn(psl, 2));

        let wt = to_wide(&target_path.to_string_lossy());
        let _ = set_path(psl, wt.as_ptr());

        let wd = to_wide(description);
        let _ = set_desc(psl, wd.as_ptr());

        if let Some(dir) = working_dir {
            let wdir = to_wide(&dir.to_string_lossy());
            let _ = set_wdir(psl, wdir.as_ptr());
        }
        if let Some(args) = arguments {
            let wa = to_wide(args);
            let _ = set_args(psl, wa.as_ptr());
        }
        if let Some(ico) = icon_path {
            let wi = to_wide(&ico.to_string_lossy());
            let _ = set_icon(psl, wi.as_ptr(), 0);
        }

        let mut ppf: *mut c_void = null_mut();
        let hr_pf = qi(psl, &IID_IPERSIST_FILE, &mut ppf);
        if hr_pf < 0 || ppf.is_null() {
            release_sl(psl);
            return Err(format!("QueryInterface(IPersistFile) failed: 0x{hr_pf:08x}"));
        }

        let save: FnSave = std::mem::transmute(vtable_fn(ppf, 6));
        let release_pf: FnRelease = std::mem::transmute(vtable_fn(ppf, 2));

        if let Some(parent) = lnk_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let wlnk = to_wide(&lnk_path.to_string_lossy());
        let hr_save = save(ppf, wlnk.as_ptr(), 1);

        release_pf(ppf);
        release_sl(psl);

        if hr_save < 0 {
            return Err(format!("IPersistFile::Save failed: 0x{hr_save:08x}"));
        }
        Ok(())
    }
}
