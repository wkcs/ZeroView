//! Windows 平台 IME 键盘消息护盾。
//!
//! 背景：GPUI 0.2.2 的 Windows 后端在 `WM_KEYDOWN` 中仅通过 `marked_text_range().is_some()`
//! 判断输入法是否处于组合态，并会调用 `ImmGetVirtualKey` 将 `VK_PROCESSKEY (0xE5)` 还原为原始键码
//! （如 `VK_BACK`）后派发给应用层。对于拼音由输入法自行管理、不写入编辑区的中文输入法
//! （如百度、QQ、讯飞、搜狗、微信、小狼毫非内嵌模式），`marked_text_range()` 始终为 `None`，
//! 导致按退格删拼音时同时触发编辑器 `Backspace` 多删正文。
//!
//! 通过 Win32 `SetWindowSubclass` 在消息进入 GPUI `window_procedure` 前拦截已被 IME 接管的
//! `VK_PROCESSKEY` 按键消息，仅执行 `TranslateMessage` 交由输入法完成翻译并返回 `0`，
//! 彻底隔离已由输入法消费的按键事件，且不影响常规按键、快捷键与候选窗定位。

/// Win32 `WM_NCDESTROY` 消息号。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const WIN32_WM_NCDESTROY: u32 = 0x0082;
/// Win32 `WM_KEYDOWN` 消息号。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const WIN32_WM_KEYDOWN: u32 = 0x0100;
/// Win32 `WM_KEYUP` 消息号。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const WIN32_WM_KEYUP: u32 = 0x0101;
/// Win32 `VK_PROCESSKEY` 虚拟键码（表示该按键已被 Windows TSF/IMM32 输入法接管处理）。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const WIN32_VK_PROCESSKEY: u16 = 0x00E5;

/// `SetWindowSubclass` 唯一标识，用于幂等安装与 `WM_NCDESTROY` 自动卸载。
#[cfg(target_os = "windows")]
const IME_GUARD_SUBCLASS_ID: usize = 0x5A56_494D;

/// Windows 窗口子类化钩子对单条 Win32 消息的路由决策。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Win32ImeMessageAction {
    /// 按键已被 IME 消费（`VK_PROCESSKEY`）：仅调用 `TranslateMessage` 并返回 `0`，不向 GPUI 派发按键动作。
    TranslateAndConsume,
    /// 窗口即将销毁（`WM_NCDESTROY`）：先卸载子类化钩子再链式转发给 GPUI 清理。
    RemoveSubclassAndForward,
    /// 常规消息：直接转发给 GPUI 原有 `WndProc`。
    Forward,
}

/// 根据 Win32 消息号与 `wParam` 判定子类化钩子的处理动作。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const fn classify_win32_ime_message(msg: u32, wparam: usize) -> Win32ImeMessageAction {
    if msg == WIN32_WM_NCDESTROY {
        return Win32ImeMessageAction::RemoveSubclassAndForward;
    }
    if matches!(msg, WIN32_WM_KEYDOWN | WIN32_WM_KEYUP)
        && (wparam & 0xFFFF) as u16 == WIN32_VK_PROCESSKEY
    {
        return Win32ImeMessageAction::TranslateAndConsume;
    }
    Win32ImeMessageAction::Forward
}

/// 解包 Win32 `GetMessagePos()` 返回的压缩屏幕坐标（低 16 位为有符号 X，高 16 位为有符号 Y，兼容多屏负坐标）。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const fn unpack_message_pos(packed: u32) -> (i32, i32) {
    let x = (packed & 0xFFFF) as u16 as i16 as i32;
    let y = ((packed >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

/// 为指定窗口安装 Windows IME 按键护盾（非 Windows 平台为空操作）。
pub(crate) fn install_window_ime_guard(window: &gpui::Window) {
    #[cfg(target_os = "windows")]
    platform::install(window);
    #[cfg(not(target_os = "windows"))]
    let _ = window;
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{
        IME_GUARD_SUBCLASS_ID, WIN32_VK_PROCESSKEY, WIN32_WM_KEYDOWN, WIN32_WM_KEYUP,
        WIN32_WM_NCDESTROY, Win32ImeMessageAction, classify_win32_ime_message, unpack_message_pos,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        UI::{
            Input::KeyboardAndMouse::VK_PROCESSKEY,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                GetMessagePos, GetMessageTime, MSG, TranslateMessage, WM_KEYDOWN, WM_KEYUP,
                WM_NCDESTROY,
            },
        },
    };

    // 编译期校验平台无关常量与 Windows SDK 定义完全一致。
    const _: () = {
        assert!(WIN32_WM_KEYDOWN == WM_KEYDOWN);
        assert!(WIN32_WM_KEYUP == WM_KEYUP);
        assert!(WIN32_WM_NCDESTROY == WM_NCDESTROY);
        assert!(WIN32_VK_PROCESSKEY == VK_PROCESSKEY.0);
    };

    pub(super) fn install(window: &gpui::Window) {
        // 必须通过 UFCS 调用 `HasWindowHandle::window_handle`，避免命中 `gpui::Window::window_handle()` 同名固有方法。
        let Ok(handle) = <gpui::Window as HasWindowHandle>::window_handle(window) else {
            return;
        };
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return;
        };
        let hwnd = HWND(win32.hwnd.get() as *mut core::ffi::c_void);
        if hwnd.is_invalid() {
            return;
        }
        // `SetWindowSubclass` 按 `(pfnSubclass, uIdSubclass)` 去重，重复调用幂等，不覆盖 GPUI 占用的 GWLP_USERDATA。
        let _ = unsafe {
            SetWindowSubclass(
                hwnd,
                Some(ime_guard_subclass_proc),
                IME_GUARD_SUBCLASS_ID,
                0,
            )
        };
    }

    unsafe extern "system" fn ime_guard_subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        uid_subclass: usize,
        _ref_data: usize,
    ) -> LRESULT {
        match classify_win32_ime_message(msg, wparam.0) {
            Win32ImeMessageAction::TranslateAndConsume => {
                let (x, y) = unpack_message_pos(unsafe { GetMessagePos() });
                let win_msg = MSG {
                    hwnd,
                    message: msg,
                    wParam: wparam,
                    lParam: lparam,
                    time: unsafe { GetMessageTime() } as u32,
                    pt: POINT { x, y },
                };
                let _ = unsafe { TranslateMessage(&win_msg) };
                LRESULT(0)
            }
            Win32ImeMessageAction::RemoveSubclassAndForward => {
                let _ = unsafe {
                    RemoveWindowSubclass(hwnd, Some(ime_guard_subclass_proc), uid_subclass)
                };
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            Win32ImeMessageAction::Forward => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN32_VK_BACK: usize = 0x0008;
    const WIN32_VK_RETURN: usize = 0x000D;
    const WIN32_VK_ESCAPE: usize = 0x001B;
    const WIN32_VK_PACKET: usize = 0x00E7;
    const WIN32_WM_CHAR: u32 = 0x0102;
    const WIN32_WM_SYSKEYDOWN: u32 = 0x0104;
    const WIN32_WM_IME_STARTCOMPOSITION: u32 = 0x010D;
    const WIN32_WM_IME_ENDCOMPOSITION: u32 = 0x010E;
    const WIN32_WM_IME_COMPOSITION: u32 = 0x010F;

    #[test]
    fn intercepts_vk_processkey_on_keydown_and_keyup_only() {
        let vk_proc = usize::from(WIN32_VK_PROCESSKEY);

        // 拼音由输入法自管时，退格/回车/方向键等由 IME 消费后均以 VK_PROCESSKEY 到达
        assert_eq!(
            classify_win32_ime_message(WIN32_WM_KEYDOWN, vk_proc),
            Win32ImeMessageAction::TranslateAndConsume
        );
        assert_eq!(
            classify_win32_ime_message(WIN32_WM_KEYUP, vk_proc),
            Win32ImeMessageAction::TranslateAndConsume
        );
        // 仅检查 LOWORD(wParam)，高位非零时同样识别为 VK_PROCESSKEY
        assert_eq!(
            classify_win32_ime_message(WIN32_WM_KEYDOWN, 0x0001_0000 | vk_proc),
            Win32ImeMessageAction::TranslateAndConsume
        );
    }

    #[test]
    fn forwards_regular_keys_char_and_ime_composition_messages_unchanged() {
        // 输入法无未上屏拼音时，退格/回车/Esc/快捷键均携带真实键码而非 VK_PROCESSKEY，必须正常转发
        for vk in [
            WIN32_VK_BACK,
            WIN32_VK_RETURN,
            WIN32_VK_ESCAPE,
            WIN32_VK_PACKET,
            usize::from(b'A'),
            usize::from(b'S'),
        ] {
            assert_eq!(
                classify_win32_ime_message(WIN32_WM_KEYDOWN, vk),
                Win32ImeMessageAction::Forward
            );
            assert_eq!(
                classify_win32_ime_message(WIN32_WM_KEYUP, vk),
                Win32ImeMessageAction::Forward
            );
        }

        // WM_CHAR / WM_IME_* / WM_SYSKEYDOWN 即使 wParam 数值碰巧等于 0xE5（例如字符 'å' = U+00E5）也绝不能拦截
        let vk_proc = usize::from(WIN32_VK_PROCESSKEY);
        for msg in [
            WIN32_WM_CHAR,
            WIN32_WM_SYSKEYDOWN,
            WIN32_WM_IME_STARTCOMPOSITION,
            WIN32_WM_IME_ENDCOMPOSITION,
            WIN32_WM_IME_COMPOSITION,
        ] {
            assert_eq!(
                classify_win32_ime_message(msg, vk_proc),
                Win32ImeMessageAction::Forward
            );
        }
    }

    #[test]
    fn removes_subclass_on_ncdestroy() {
        assert_eq!(
            classify_win32_ime_message(WIN32_WM_NCDESTROY, 0),
            Win32ImeMessageAction::RemoveSubclassAndForward
        );
    }

    #[test]
    fn unpack_message_pos_preserves_positive_and_negative_multimonitor_coords() {
        assert_eq!(unpack_message_pos(0x00C8_0064), (100, 200));
        // 副屏在主屏左侧/上方时的负坐标（x = -320, y = -120）
        let neg_x = (-320i16 as u16) as u32;
        let neg_y = (-120i16 as u16) as u32;
        assert_eq!(unpack_message_pos((neg_y << 16) | neg_x), (-320, -120));
    }
}
