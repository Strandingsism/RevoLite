//! Isolated COM MTA worker actor for `root\WMI:AcpiTest_MULong`.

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

use crate::error::{Result, RevoError};
use crate::traits::WmiTransport;

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;
const RPC_TIMEOUT: Duration = Duration::from_millis(2500);

enum WorkerCmd {
    Probe(Sender<bool>),
    QueryRaw(u64, Sender<Result<u64>>),
    ExecRaw(u64, Sender<Result<()>>),
}

pub struct WmiMulongTransport {
    read_only: bool,
    tx: Option<Sender<WorkerCmd>>,
    handle: Option<JoinHandle<()>>,
}

impl WmiMulongTransport {
    pub fn new_read_only() -> Self {
        Self::spawn(true)
    }

    pub fn new_read_write() -> Self {
        Self::spawn(false)
    }

    fn spawn(read_only: bool) -> Self {
        let (tx, rx) = channel::<WorkerCmd>();
        let handle = thread::Builder::new()
            .name("revolite-wmi-mulong".to_string())
            .spawn(move || worker_loop(rx))
            .ok();
        Self {
            read_only,
            tx: handle.as_ref().map(|_| tx),
            handle,
        }
    }
}

impl Drop for WmiMulongTransport {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl WmiTransport for WmiMulongTransport {
    fn is_available(&self) -> bool {
        let Some(tx) = self.tx.as_ref() else {
            return false;
        };
        let (resp_tx, resp_rx) = channel();
        if tx.send(WorkerCmd::Probe(resp_tx)).is_err() {
            return false;
        }
        resp_rx.recv_timeout(RPC_TIMEOUT).unwrap_or(false)
    }

    fn query_raw(&self, cmd: u64) -> Result<u64> {
        let tx = self
            .tx
            .as_ref()
            .ok_or_else(|| RevoError::ChannelUnavailable("WMI worker not started".into()))?;
        let (resp_tx, resp_rx) = channel();
        tx.send(WorkerCmd::QueryRaw(cmd, resp_tx))
            .map_err(|_| RevoError::ChannelUnavailable("WMI worker stopped".into()))?;
        resp_rx
            .recv_timeout(RPC_TIMEOUT)
            .map_err(|_| RevoError::HardwareIo("WMI query timed out".into()))?
    }

    fn exec_raw(&self, cmd: u64) -> Result<()> {
        if self.read_only {
            return Err(RevoError::PrivilegeRequired(format!(
                "WmiMulongTransport opened read-only; refused exec 0x{cmd:016X}"
            )));
        }
        let tx = self
            .tx
            .as_ref()
            .ok_or_else(|| RevoError::ChannelUnavailable("WMI worker not started".into()))?;
        let (resp_tx, resp_rx) = channel();
        tx.send(WorkerCmd::ExecRaw(cmd, resp_tx))
            .map_err(|_| RevoError::ChannelUnavailable("WMI worker stopped".into()))?;
        resp_rx
            .recv_timeout(RPC_TIMEOUT)
            .map_err(|_| RevoError::HardwareIo("WMI exec timed out".into()))?
    }
}

fn worker_loop(rx: Receiver<WorkerCmd>) {
    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let conn = connect_mulong();

        while let Ok(cmd) = rx.recv() {
            match cmd {
                WorkerCmd::Probe(resp) => {
                    let _ = resp.send(conn.is_some());
                }
                WorkerCmd::QueryRaw(raw_cmd, resp) => {
                    let out = match conn.as_ref() {
                        Some(c) => invoke_get_set_ulong(c, raw_cmd, true),
                        None => Err(RevoError::ChannelUnavailable(
                            "AcpiTest_MULong unavailable".into(),
                        )),
                    };
                    let _ = resp.send(out);
                }
                WorkerCmd::ExecRaw(raw_cmd, resp) => {
                    let out = match conn.as_ref() {
                        Some(c) => invoke_get_set_ulong(c, raw_cmd, false).map(|_| ()),
                        None => Err(RevoError::ChannelUnavailable(
                            "AcpiTest_MULong unavailable".into(),
                        )),
                    };
                    let _ = resp.send(out);
                }
            }
        }

        drop(conn);
        if com_ok {
            CoUninitialize();
        }
    }
}

struct MulongConn {
    services: IWbemServices,
    in_sig: IWbemClassObject,
    instance_path: BSTR,
}

unsafe fn connect_mulong() -> Option<MulongConn> {
    let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
    let ns = BSTR::from(r"root\WMI");
    let services = locator
        .ConnectServer(
            &ns,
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

    let enumerator = services
        .ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT __RELPATH, InstanceName FROM AcpiTest_MULong"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
        .ok()?;

    let mut chosen: Option<String> = None;
    let mut fallback: Option<String> = None;
    let mut objs = [None];
    let mut returned = 0;

    while enumerator.Next(1000, &mut objs, &mut returned).is_ok() && returned > 0 {
        if let Some(obj) = objs[0].take() {
            let mut inst_var = VARIANT::default();
            let _ = obj.Get(w!("InstanceName"), 0, &mut inst_var, None, None);
            let inst_str = inst_var.to_string();

            let mut rel_var = VARIANT::default();
            let _ = obj.Get(w!("__RELPATH"), 0, &mut rel_var, None, None);
            let rel_str = rel_var.to_string();

            let candidate = if !rel_str.is_empty() {
                rel_str
            } else if !inst_str.is_empty() {
                format!(
                    "AcpiTest_MULong.InstanceName=\"{}\"",
                    inst_str.replace('\\', "\\\\")
                )
            } else {
                continue;
            };

            if inst_str.contains("1_1") {
                chosen = Some(candidate);
                break;
            } else if fallback.is_none() {
                fallback = Some(candidate);
            }
        }
    }

    let path = chosen.or(fallback)?;
    let mut class_obj = None;
    services
        .GetObject(
            &BSTR::from("AcpiTest_MULong"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            Some(&mut class_obj),
            None,
        )
        .ok()?;
    let class_obj = class_obj?;
    let mut in_sig = None;
    class_obj
        .GetMethod(w!("GetSetULong"), 0, &mut in_sig, std::ptr::null_mut())
        .ok()?;
    let in_sig = in_sig?;

    Some(MulongConn {
        services,
        in_sig,
        instance_path: BSTR::from(&path),
    })
}

unsafe fn invoke_get_set_ulong(conn: &MulongConn, raw_val: u64, read_return: bool) -> Result<u64> {
    let in_params = conn
        .in_sig
        .SpawnInstance(0)
        .map_err(|e| RevoError::HardwareIo(format!("SpawnInstance failed: {e}")))?;

    let var_str = VARIANT::from(BSTR::from(format!("{raw_val}")));
    if in_params.Put(w!("Data"), 0, &var_str, 0).is_err() {
        let var_i64 = VARIANT::from(raw_val as i64);
        in_params
            .Put(w!("Data"), 0, &var_i64, 0)
            .map_err(|e| RevoError::HardwareIo(format!("Put(Data) failed: {e}")))?;
    }

    let mut out_params: Option<IWbemClassObject> = None;
    conn.services
        .ExecMethod(
            &conn.instance_path,
            &BSTR::from("GetSetULong"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            &in_params,
            if read_return {
                Some(&mut out_params)
            } else {
                None
            },
            None,
        )
        .map_err(|e| {
            RevoError::HardwareIo(format!(
                "ExecMethod GetSetULong(0x{raw_val:016X}) failed: {e}"
            ))
        })?;

    if !read_return {
        return Ok(0);
    }

    let out = out_params
        .ok_or_else(|| RevoError::HardwareIo("GetSetULong returned no out_params".into()))?;
    let mut ret_val = VARIANT::default();
    out.Get(w!("Return"), 0, &mut ret_val, None, None)
        .map_err(|e| RevoError::HardwareIo(format!("Get(Return) failed: {e}")))?;

    let s = ret_val.to_string();
    let trimmed = s.trim();
    if let Ok(v) = trimmed.parse::<u64>() {
        return Ok(v);
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if let Ok(v) = u64::from_str_radix(hex, 16) {
            return Ok(v);
        }
    }
    Err(RevoError::HardwareIo(format!(
        "unparseable GetSetULong Return value: '{trimmed}'"
    )))
}
