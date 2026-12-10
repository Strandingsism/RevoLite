//! Win32 non-activating overlay show/hide helpers.
//!
//! `tao`'s `Window::set_visible(true)` invokes `ShowWindow(hwnd, SW_SHOW)` on Windows
//! even when `focusable(false)` / `WS_EX_NOACTIVATE` is set, which activates the OSD
//! window and steals focus from both RevoLite's main popup and foreground apps/games.
//! Calling `SetWindowPos(..., SWP_NOACTIVATE | SWP_SHOWWINDOW)` directly shows the
//! topmost overlay with zero focus transfer.

use std::ffi::c_void;
use std::thread;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SW_HIDE,
};

/// Waits for Windows Explorer's desktop shell (`Shell_TrayWnd`) to exist before
/// initializing WebView2 and tray icons during early Task Scheduler logon autostart.
///
/// If Explorer was not yet ready on the first check, adds a brief 3-second settle
/// window so DWM, notification area, and WebView2 runtime finish initializing.
/// Returns `true` if `Shell_TrayWnd` was observed before `max_wait` elapsed.
pub fn wait_for_desktop_shell_ready(max_wait: Duration) -> bool {
    let start = Instant::now();
    let mut waited = false;
    loop {
        let hwnd = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) };
        if let Ok(h) = hwnd {
            if !h.0.is_null() {
                if waited {
                    thread::sleep(Duration::from_secs(3));
                }
                return true;
            }
        }
        if start.elapsed() >= max_wait {
            return false;
        }
        waited = true;
        thread::sleep(Duration::from_millis(500));
    }
}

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
