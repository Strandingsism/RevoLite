//! Reusable read-only WMI `AcpiTest_EventULong` hotkey listener.
//!
//! Verified on MECHREVO YAOSHI Series-XxAF55xx:
//! - Pressing the physical performance mode button emits `ULong = 0xB0 (176)` while EC
//!   autonomously completes the mode transition ~200ms later.
//! - Subscribes with short 250ms non-blocking poll timeouts and stops cleanly on Drop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::core::{w, BSTR, VARIANT};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_PKT_PRIVACY, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemLocator, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY,
};

use crate::spec::{WMI_EVENT_FN_COMBO, WMI_EVENT_PHYSICAL_MODE_KEY};

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareHotkeyEvent {
    /// Physical mode switch button (`ULong = 0xB0 / 176`): EC already switches mode ~200ms later.
    PhysicalModeKey,
    /// Fn combination event (`ULong = 0xA8 / 168`).
    FnCombo(u32),
    /// Any other WMI event payload.
    Other(u32),
}

pub struct WmiHotkeyWatcher {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl WmiHotkeyWatcher {
    pub fn start<F>(callback: F) -> Self
    where
        F: Fn(HardwareHotkeyEvent) + Send + 'static,
    {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("revolite-wmi-hotkey".to_string())
            .spawn(move || watcher_loop(thread_stop, callback))
            .ok();
        Self { stop, handle }
    }
}

impl Drop for WmiHotkeyWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

unsafe fn connect_event_stream() -> Option<IEnumWbemClassObject> {
    let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
    let services = locator
        .ConnectServer(
            &BSTR::from(r"root\WMI"),
            &BSTR::new(),
            &BSTR::new(),
            &BSTR::new(),
            0,
            &BSTR::new(),
            None,
        )
        .ok()?;
    let _ = CoSetProxyBlanket(
        &services,
        RPC_C_AUTHN_WINNT,
        RPC_C_AUTHZ_NONE,
        None,
        RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
        RPC_C_IMP_LEVEL_IMPERSONATE,
        None,
        EOAC_NONE,
    );
    services
        .ExecNotificationQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT * FROM AcpiTest_EventULong"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
        .ok()
}

fn sleep_interruptible(stop: &AtomicBool, total: Duration) {
    let mut waited = Duration::ZERO;
    let step = Duration::from_millis(200);
    while waited < total && !stop.load(Ordering::SeqCst) {
        let nap = (total - waited).min(step);
        thread::sleep(nap);
        waited += nap;
    }
}

fn watcher_loop<F>(stop: Arc<AtomicBool>, callback: F)
where
    F: Fn(HardwareHotkeyEvent) + Send + 'static,
{
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = hr.is_ok();
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return;
        }

        // Retry connecting if Winmgmt is still warming up at Windows logon, and reconnect
        // automatically if the WMI notification stream drops across sleep/wake.
        while !stop.load(Ordering::SeqCst) {
            if let Some(stream) = connect_event_stream() {
                while !stop.load(Ordering::SeqCst) {
                    let mut objs = [None];
                    let mut returned = 0u32;
                    let next_hr = stream.Next(250, &mut objs, &mut returned);
                    if next_hr.is_err() {
                        break;
                    }
                    if returned > 0 {
                        if let Some(obj) = objs[0].take() {
                            let mut val = VARIANT::default();
                            if obj.Get(w!("ULong"), 0, &mut val, None, None).is_ok() {
                                if let Ok(code) = val.to_string().trim().parse::<u32>() {
                                    let ev = match code {
                                        WMI_EVENT_PHYSICAL_MODE_KEY => {
                                            HardwareHotkeyEvent::PhysicalModeKey
                                        }
                                        WMI_EVENT_FN_COMBO => HardwareHotkeyEvent::FnCombo(code),
                                        other => HardwareHotkeyEvent::Other(other),
                                    };
                                    callback(ev);
                                }
                            }
                        }
                    }
                }
                drop(stream);
            }
            sleep_interruptible(&stop, Duration::from_secs(1));
        }

        if should_uninit {
            CoUninitialize();
        }
    }
}
