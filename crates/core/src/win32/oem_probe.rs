//! Strictly READ-ONLY Windows process, SCM service, and Task Scheduler COM inspectors.

use windows::core::{BSTR, HRESULT, PCWSTR, VARIANT};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND,
    ERROR_SERVICE_DOES_NOT_EXIST, RPC_E_CHANGED_MODE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceConfigW, QueryServiceStatusEx,
    QUERY_SERVICE_CONFIGW, SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_AUTO_START,
    SERVICE_BOOT_START, SERVICE_DEMAND_START, SERVICE_DISABLED, SERVICE_QUERY_CONFIG,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS_PROCESS,
    SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_SYSTEM_START,
};
use windows::Win32::System::TaskScheduler::{
    ITaskService, TaskScheduler, TASK_STATE_DISABLED, TASK_STATE_QUEUED, TASK_STATE_READY,
    TASK_STATE_RUNNING, TASK_STATE_UNKNOWN,
};

use crate::error::{Result, RevoError};
use crate::traits::{
    ProcessInfo, ProcessScanner, ScheduledTaskInfo, ServiceInspector, ServiceRunState,
    ServiceStartMode, ServiceStatusInfo,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub struct Win32ProcessScanner;

impl ProcessScanner for Win32ProcessScanner {
    fn running_processes(&self) -> Result<Vec<ProcessInfo>> {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map_err(|e| {
                RevoError::HardwareIo(format!("CreateToolhelp32Snapshot failed: {e}"))
            })?;

            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };

            let mut out = Vec::new();
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                    out.push(ProcessInfo {
                        pid: entry.th32ProcessID,
                        name,
                    });
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }

            let _ = CloseHandle(snap);
            Ok(out)
        }
    }
}

pub struct Win32ServiceInspector;

impl ServiceInspector for Win32ServiceInspector {
    fn inspect_service(&self, name: &str) -> Result<ServiceStatusInfo> {
        unsafe {
            let scm = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)
                .map_err(|e| RevoError::HardwareIo(format!("OpenSCManagerW failed: {e}")))?;

            let wname = wide(name);
            let svc_res = OpenServiceW(
                scm,
                PCWSTR(wname.as_ptr()),
                SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG,
            );

            let svc = match svc_res {
                Ok(h) => h,
                Err(_) => {
                    let code = GetLastError();
                    let _ = CloseServiceHandle(scm);
                    if code == ERROR_SERVICE_DOES_NOT_EXIST {
                        return Ok(ServiceStatusInfo {
                            name: name.to_string(),
                            state: ServiceRunState::NotInstalled,
                            start_mode: ServiceStartMode::NotInstalled,
                            binary_path: None,
                        });
                    }
                    return Ok(ServiceStatusInfo {
                        name: name.to_string(),
                        state: ServiceRunState::Unknown,
                        start_mode: ServiceStartMode::Unknown,
                        binary_path: None,
                    });
                }
            };

            // 1. Query running state
            let mut status_buf = [0u8; std::mem::size_of::<SERVICE_STATUS_PROCESS>()];
            let mut needed: u32 = 0;
            let state = if QueryServiceStatusEx(
                svc,
                SC_STATUS_PROCESS_INFO,
                Some(&mut status_buf),
                &mut needed,
            )
            .is_ok()
            {
                let ssp =
                    std::ptr::read_unaligned(status_buf.as_ptr() as *const SERVICE_STATUS_PROCESS);
                match ssp.dwCurrentState {
                    SERVICE_RUNNING => ServiceRunState::Running,
                    SERVICE_STOPPED => ServiceRunState::Stopped,
                    SERVICE_START_PENDING => ServiceRunState::StartPending,
                    SERVICE_STOP_PENDING => ServiceRunState::StopPending,
                    _ => ServiceRunState::Unknown,
                }
            } else {
                ServiceRunState::Unknown
            };

            // 2. Query start mode and binary path
            let mut cfg_needed: u32 = 0;
            let _ = QueryServiceConfigW(svc, None, 0, &mut cfg_needed);
            let (start_mode, binary_path) = if cfg_needed > 0 {
                let mut cfg_buf = vec![0u8; cfg_needed as usize];
                if QueryServiceConfigW(
                    svc,
                    Some(cfg_buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW),
                    cfg_needed,
                    &mut cfg_needed,
                )
                .is_ok()
                {
                    let cfg = &*(cfg_buf.as_ptr() as *const QUERY_SERVICE_CONFIGW);
                    let sm = match cfg.dwStartType {
                        SERVICE_AUTO_START => ServiceStartMode::Auto,
                        SERVICE_DEMAND_START => ServiceStartMode::Manual,
                        SERVICE_DISABLED => ServiceStartMode::Disabled,
                        SERVICE_BOOT_START | SERVICE_SYSTEM_START => ServiceStartMode::BootOrSystem,
                        _ => ServiceStartMode::Unknown,
                    };
                    let path = if !cfg.lpBinaryPathName.is_null() {
                        cfg.lpBinaryPathName.to_string().ok()
                    } else {
                        None
                    };
                    (sm, path)
                } else {
                    (ServiceStartMode::Unknown, None)
                }
            } else {
                (ServiceStartMode::Unknown, None)
            };

            let _ = CloseServiceHandle(svc);
            let _ = CloseServiceHandle(scm);

            Ok(ServiceStatusInfo {
                name: name.to_string(),
                state,
                start_mode,
                binary_path,
            })
        }
    }

    fn inspect_scheduled_task(&self, name: &str) -> Result<ScheduledTaskInfo> {
        Ok(query_scheduled_task_com(name))
    }
}

fn query_scheduled_task_com(name: &str) -> ScheduledTaskInfo {
    let task_path = if name.starts_with('\\') {
        name.to_string()
    } else {
        format!("\\{name}")
    };

    unsafe {
        let init_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = init_hr.is_ok();
        if init_hr.is_err() && init_hr != RPC_E_CHANGED_MODE {
            return ScheduledTaskInfo {
                name: name.to_string(),
                exists: false,
                state: format!("com_init_error(0x{:08X})", init_hr.0 as u32),
            };
        }

        let result = (|| -> std::result::Result<ScheduledTaskInfo, windows::core::Error> {
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            let empty = VARIANT::default();
            service.Connect(&empty, &empty, &empty, &empty)?;
            let root = service.GetFolder(&BSTR::from("\\"))?;
            let task = root.GetTask(&BSTR::from(&task_path))?;
            let state_enum = task.State()?;
            let state = match state_enum {
                TASK_STATE_DISABLED => "disabled",
                TASK_STATE_QUEUED => "queued",
                TASK_STATE_READY => "ready",
                TASK_STATE_RUNNING => "running",
                TASK_STATE_UNKNOWN => "unknown",
                _ => "unknown",
            };
            Ok(ScheduledTaskInfo {
                name: name.to_string(),
                exists: true,
                state: state.to_string(),
            })
        })();

        if should_uninit {
            CoUninitialize();
        }

        match result {
            Ok(info) => info,
            Err(err) => {
                let code = err.code();
                if code == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0)
                    || code == HRESULT::from_win32(ERROR_PATH_NOT_FOUND.0)
                {
                    ScheduledTaskInfo {
                        name: name.to_string(),
                        exists: false,
                        state: "not_found".to_string(),
                    }
                } else {
                    ScheduledTaskInfo {
                        name: name.to_string(),
                        exists: false,
                        state: format!("query_error(0x{:08X})", code.0 as u32),
                    }
                }
            }
        }
    }
}
