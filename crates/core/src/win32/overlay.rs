//! Win32 non-activating overlay show/hide helpers.
//!
//! `tao`'s `Window::set_visible(true)` invokes `ShowWindow(hwnd, SW_SHOW)` on Windows
//! even when `focusable(false)` / `WS_EX_NOACTIVATE` is set, which activates the OSD
//! window and steals focus from both RevoLite's main popup and foreground apps/games.
//! Calling `SetWindowPos(..., SWP_NOACTIVATE | SWP_SHOWWINDOW)` directly shows the
//! topmost overlay with zero focus transfer.

use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE,
};

/// Positions and shows a topmost overlay window without activating it or stealing focus.
pub fn show_overlay_no_activate(hwnd_raw: isize, x: i32, y: i32) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// Hides an overlay window without changing foreground focus.
pub fn hide_overlay_window(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}
