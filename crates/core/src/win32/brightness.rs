//! Persistent COM MTA worker for Windows internal panel brightness (`root\WMI`).
//!
//! Uses `WmiMonitorBrightness` (read) and `WmiMonitorBrightnessMethods::WmiSetBrightness` (write),
//! which continue working in both Hybrid and dGPU Direct MUX modes and stay synchronized with
//! Windows 11 Quick Settings and physical Fn brightness keys.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::core::{w, BSTR, VARIANT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_PKT_PRIVACY, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE,
};

use crate::display::DisplayBrightness;
use crate::error::{Result, RevoError};
use crate::traits::BrightnessManager;

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;
const RPC_TIMEOUT: Duration = Duration::from_millis(2000);

enum BrightnessCmd {
    Query(Sender<Result<DisplayBrightness>>),
    Set(u8, Sender<Result<()>>),
}

pub struct Win32BrightnessManager {
    tx: Option<Sender<BrightnessCmd>>,
    handle: Option<JoinHandle<()>>,
}

impl Default for Win32BrightnessManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Win32BrightnessManager {
    pub fn new() -> Self {
        let (tx, rx) = channel::<BrightnessCmd>();
        let handle = thread::Builder::new()
            .name("revolite-wmi-brightness".to_string())
            .spawn(move || worker_loop(rx))
            .ok();
        Self {
            tx: handle.as_ref().map(|_| tx),
            handle,
        }
    }
}

impl Drop for Win32BrightnessManager {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl BrightnessManager for Win32BrightnessManager {
    fn query_brightness(&self) -> Result<DisplayBrightness> {
        let tx = self.tx.as_ref().ok_or_else(|| {
            RevoError::ChannelUnavailable("brightness WMI worker not started".into())
        })?;
        let (resp_tx, resp_rx) = channel();
        tx.send(BrightnessCmd::Query(resp_tx))
            .map_err(|_| RevoError::ChannelUnavailable("brightness WMI worker stopped".into()))?;
        resp_rx
            .recv_timeout(RPC_TIMEOUT)
            .map_err(|_| RevoError::HardwareIo("brightness WMI query timed out".into()))?
    }

    fn set_brightness(&self, level: u8) -> Result<()> {
        let tx = self.tx.as_ref().ok_or_else(|| {
            RevoError::ChannelUnavailable("brightness WMI worker not started".into())
        })?;
        let (resp_tx, resp_rx) = channel();
        tx.send(BrightnessCmd::Set(level.min(100), resp_tx))
            .map_err(|_| RevoError::ChannelUnavailable("brightness WMI worker stopped".into()))?;
        resp_rx
            .recv_timeout(RPC_TIMEOUT)
            .map_err(|_| RevoError::HardwareIo("brightness WMI set timed out".into()))?
    }
}

struct WmiBrightnessSession {
    services: IWbemServices,
    set_in_sig: IWbemClassObject,
    method_instance_path: BSTR,
}

fn worker_loop(rx: Receiver<BrightnessCmd>) {
    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let mut session: Option<WmiBrightnessSession> = None;

        while let Ok(cmd) = rx.recv() {
            match cmd {
                BrightnessCmd::Query(resp) => {
                    if session.is_none() {
                        session = connect_brightness_wmi();
                    }
                    let out = match session.as_ref() {
                        Some(s) => match query_current_brightness(&s.services) {
                            Ok(val) => Ok(val),
                            Err(_) => {
                                // Reconnect once in case display topology or WMI reset across wake.
                                session = connect_brightness_wmi();
                                match session.as_ref() {
                                    Some(s2) => query_current_brightness(&s2.services),
                                    None => Ok(DisplayBrightness {
                                        supported: false,
                                        level: 0,
                                    }),
                                }
                            }
                        },
                        None => Ok(DisplayBrightness {
                            supported: false,
                            level: 0,
                        }),
                    };
                    let _ = resp.send(out);
                }
                BrightnessCmd::Set(level, resp) => {
                    if session.is_none() {
                        session = connect_brightness_wmi();
                    }
                    let out = match session.as_ref() {
                        Some(s) => match invoke_set_brightness(s, level) {
                            Ok(()) => Ok(()),
                            Err(_) => {
                                session = connect_brightness_wmi();
                                match session.as_ref() {
                                    Some(s2) => invoke_set_brightness(s2, level),
                                    None => Err(RevoError::ChannelUnavailable(
                                        "WmiMonitorBrightnessMethods unavailable".into(),
                                    )),
                                }
                            }
                        },
                        None => Err(RevoError::ChannelUnavailable(
                            "WmiMonitorBrightnessMethods unavailable".into(),
                        )),
                    };
                    let _ = resp.send(out);
                }
            }
        }

        drop(session);
        if com_ok {
            CoUninitialize();
        }
    }
}

unsafe fn connect_brightness_wmi() -> Option<WmiBrightnessSession> {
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

    let instance_path = find_brightness_method_instance(&services)?;

    let mut class_obj = None;
    services
        .GetObject(
            &BSTR::from("WmiMonitorBrightnessMethods"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            Some(&mut class_obj),
            None,
        )
        .ok()?;
    let class_obj = class_obj?;

    let mut in_sig = None;
    class_obj
        .GetMethod(w!("WmiSetBrightness"), 0, &mut in_sig, std::ptr::null_mut())
        .ok()?;
    let set_in_sig = in_sig?;

    Some(WmiBrightnessSession {
        services,
        set_in_sig,
        method_instance_path: BSTR::from(&instance_path),
    })
}

unsafe fn find_brightness_method_instance(services: &IWbemServices) -> Option<String> {
    for query in [
        "SELECT __RELPATH, InstanceName FROM WmiMonitorBrightnessMethods WHERE Active = TRUE",
        "SELECT __RELPATH, InstanceName FROM WmiMonitorBrightnessMethods",
    ] {
        let Ok(enumerator) = services.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(query),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        ) else {
            continue;
        };

        let mut objs = [None];
        let mut returned = 0;
        if enumerator.Next(1000, &mut objs, &mut returned).is_ok() && returned > 0 {
            if let Some(obj) = objs[0].take() {
                let mut rel_var = VARIANT::default();
                let _ = obj.Get(w!("__RELPATH"), 0, &mut rel_var, None, None);
                let rel_str = rel_var.to_string();
                if !rel_str.is_empty() {
                    return Some(rel_str);
                }
                let mut inst_var = VARIANT::default();
                let _ = obj.Get(w!("InstanceName"), 0, &mut inst_var, None, None);
                let inst_str = inst_var.to_string();
                if !inst_str.is_empty() {
                    return Some(format!(
                        "WmiMonitorBrightnessMethods.InstanceName=\"{}\"",
                        inst_str.replace('\\', "\\\\")
                    ));
                }
            }
        }
    }
    None
}

unsafe fn query_current_brightness(services: &IWbemServices) -> Result<DisplayBrightness> {
    for query in [
        "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active = TRUE",
        "SELECT CurrentBrightness FROM WmiMonitorBrightness",
    ] {
        let Ok(enumerator) = services.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(query),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        ) else {
            continue;
        };

        let mut objs = [None];
        let mut returned = 0;
        if enumerator.Next(1000, &mut objs, &mut returned).is_ok() && returned > 0 {
            if let Some(obj) = objs[0].take() {
                let mut val = VARIANT::default();
                if obj
                    .Get(w!("CurrentBrightness"), 0, &mut val, None, None)
                    .is_ok()
                {
                    if let Ok(pct) = val.to_string().trim().parse::<u8>() {
                        return Ok(DisplayBrightness {
                            supported: true,
                            level: pct.min(100),
                        });
                    }
                }
            }
        }
    }

    Ok(DisplayBrightness {
        supported: false,
        level: 0,
    })
}

unsafe fn invoke_set_brightness(session: &WmiBrightnessSession, level: u8) -> Result<()> {
    let in_params = session
        .set_in_sig
        .SpawnInstance(0)
        .map_err(|e| RevoError::HardwareIo(format!("SpawnInstance failed: {e}")))?;

    // WMI COM Automation expects VT_I4 for uint32 Timeout and VT_UI1/VT_I4 for uint8 Brightness.
    let timeout_i32 = VARIANT::from(0i32);
    if in_params.Put(w!("Timeout"), 0, &timeout_i32, 0).is_err() {
        let timeout_u32 = VARIANT::from(0u32);
        in_params
            .Put(w!("Timeout"), 0, &timeout_u32, 0)
            .map_err(|e| RevoError::HardwareIo(format!("Put(Timeout) failed: {e}")))?;
    }

    let bright_u8 = VARIANT::from(level);
    if in_params.Put(w!("Brightness"), 0, &bright_u8, 0).is_err() {
        let bright_i32 = VARIANT::from(i32::from(level));
        if in_params.Put(w!("Brightness"), 0, &bright_i32, 0).is_err() {
            let bright_bstr = VARIANT::from(BSTR::from(level.to_string()));
            in_params
                .Put(w!("Brightness"), 0, &bright_bstr, 0)
                .map_err(|e| RevoError::HardwareIo(format!("Put(Brightness) failed: {e}")))?;
        }
    }

    session
        .services
        .ExecMethod(
            &session.method_instance_path,
            &BSTR::from("WmiSetBrightness"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            &in_params,
            None,
            None,
        )
        .map_err(|e| RevoError::HardwareIo(format!("WmiSetBrightness({level}) failed: {e}")))?;

    Ok(())
}
