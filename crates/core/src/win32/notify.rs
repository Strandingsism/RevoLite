//! Lightweight, non-blocking native Windows tray balloon/toast notification helper
//! using `Shell_NotifyIconW` (`NIF_INFO | NIIF_NOSOUND`) on a temporary message-only window.
//! Zero extra crates, zero subprocesses, zero focus steal.

use std::thread;
use std::time::Duration;

use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIIF_INFO, NIIF_NOSOUND, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, LoadIconW, HWND_MESSAGE, IDI_APPLICATION, WINDOW_EX_STYLE,
    WINDOW_STYLE,
};

fn copy_wide_truncated(src: &str, dst: &mut [u16]) {
    if dst.is_empty() {
        return;
    }
    let max_chars = dst.len() - 1;
    for (slot, ch) in dst.iter_mut().zip(src.encode_utf16().take(max_chars)) {
        *slot = ch;
    }
    dst[max_chars] = 0;
}

/// Posts a silent native Windows system notification without stealing focus.
/// Runs on a short detached thread so callers never block.
pub fn send_system_notification(title: String, body: String) {
    let _ = thread::Builder::new()
        .name("revolite-notify".to_string())
        .spawn(move || unsafe {
            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("RevoLiteNotify"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                None,
                None,
                None,
            ) else {
                return;
            };

            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 0x5256,
                uFlags: NIF_ICON | NIF_INFO,
                dwInfoFlags: NIIF_INFO | NIIF_NOSOUND,
                ..Default::default()
            };
            if let Ok(icon) = LoadIconW(None, IDI_APPLICATION) {
                nid.hIcon = icon;
            }
            copy_wide_truncated(&title, &mut nid.szInfoTitle);
            copy_wide_truncated(&body, &mut nid.szInfo);

            let added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            if added {
                // Keep temporary notify anchor alive briefly so Windows Action Center commits it.
                thread::sleep(Duration::from_secs(4));
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            if hwnd != HWND::default() {
                let _ = DestroyWindow(hwnd);
            }
        });
}
