//! Native Win32 SCM, PID-verified process termination, and Task Scheduler COM control
//! for explicit `revolite oem takeover` / `restore`.
//!
//! Hard safety guard: unconditionally refuses to stop or alter `UWACPIDriver`.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{BSTR, PCWSTR, PWSTR, VARIANT};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER,
    ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_NOT_ACTIVE, RPC_E_CHANGED_MODE, VARIANT_BOOL,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW,
    QueryServiceStatusEx, StartServiceW, ENUM_SERVICE_TYPE, SC_MANAGER_CONNECT,
    SC_STATUS_PROCESS_INFO, SERVICE_AUTO_START, SERVICE_CHANGE_CONFIG, SERVICE_CONTROL_STOP,
    SERVICE_DEMAND_START, SERVICE_DISABLED, SERVICE_ERROR, SERVICE_NO_CHANGE, SERVICE_QUERY_STATUS,
    SERVICE_START, SERVICE_STATUS, SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOPPED,
};
use windows::Win32::System::TaskScheduler::{ITaskService, TaskScheduler};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};

use crate::error::{Result, RevoError, SafetyViolation};
use crate::oem_takeover::ensure_not_protected_driver;
use crate::spec::COMPETING_PROCESS_NAMES;
use crate::traits::{OemSystemController, ServiceStartMode};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub struct Win32OemController;

impl OemSystemController for Win32OemController {
    fn stop_service(&self, name: &str) -> Result<()> {
        ensure_not_protected_driver(name)?;
        unsafe {
            let scm = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)
                .map_err(|e| RevoError::HardwareIo(format!("OpenSCManagerW failed: {e}")))?;
            let wname = wide(name);
            let svc_res = OpenServiceW(
                scm,
                PCWSTR(wname.as_ptr()),
                SERVICE_STOP | SERVICE_QUERY_STATUS,
            );
            let svc = match svc_res {
                Ok(h) => h,
                Err(e) => {
                    let code = GetLastError();
                    let _ = CloseServiceHandle(scm);
                    if code == ERROR_ACCESS_DENIED {
                        return Err(RevoError::PrivilegeRequired(format!(
                            "access denied opening service '{name}' to stop ({e})"
                        )));
                    }
                    return Err(RevoError::HardwareIo(format!(
                        "OpenServiceW('{name}') failed: {e}"
                    )));
                }
            };

            let mut status = SERVICE_STATUS::default();
            let ctrl_res = ControlService(svc, SERVICE_CONTROL_STOP, &mut status);
            if let Err(e) = ctrl_res {
                let code = GetLastError();
                if code == ERROR_SERVICE_NOT_ACTIVE {
                    let _ = CloseServiceHandle(svc);
                    let _ = CloseServiceHandle(scm);
                    return Ok(());
                }
                let _ = CloseServiceHandle(svc);
                let _ = CloseServiceHandle(scm);
                return Err(RevoError::HardwareIo(format!(
                    "ControlService(STOP) on '{name}' failed: {e}"
                )));
            }

            // Wait up to 5s for clean stop
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stopped = status.dwCurrentState == SERVICE_STOPPED;
            while !stopped && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(100));
                let mut buf = [0u8; std::mem::size_of::<SERVICE_STATUS_PROCESS>()];
                let mut needed = 0u32;
                if QueryServiceStatusEx(svc, SC_STATUS_PROCESS_INFO, Some(&mut buf), &mut needed)
                    .is_ok()
                {
                    let ssp =
                        std::ptr::read_unaligned(buf.as_ptr() as *const SERVICE_STATUS_PROCESS);
                    if ssp.dwCurrentState == SERVICE_STOPPED {
                        stopped = true;
                        break;
                    }
                }
            }

            let _ = CloseServiceHandle(svc);
            let _ = CloseServiceHandle(scm);
            if stopped {
                Ok(())
            } else {
                Err(RevoError::HardwareIo(format!(
                    "timed out waiting for service '{name}' to stop"
                )))
            }
        }
    }

    fn start_service(&self, name: &str) -> Result<()> {
        unsafe {
            let scm = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)
                .map_err(|e| RevoError::HardwareIo(format!("OpenSCManagerW failed: {e}")))?;
            let wname = wide(name);
            let svc_res = OpenServiceW(scm, PCWSTR(wname.as_ptr()), SERVICE_START);
            let svc = match svc_res {
                Ok(h) => h,
                Err(e) => {
                    let code = GetLastError();
                    let _ = CloseServiceHandle(scm);
                    if code == ERROR_ACCESS_DENIED {
                        return Err(RevoError::PrivilegeRequired(format!(
                            "access denied opening service '{name}' to start ({e})"
                        )));
                    }
                    return Err(RevoError::HardwareIo(format!(
                        "OpenServiceW('{name}') failed: {e}"
                    )));
                }
            };

            let start_res = StartServiceW(svc, None);
            let _ = CloseServiceHandle(svc);
            let _ = CloseServiceHandle(scm);
            if let Err(e) = start_res {
                let code = GetLastError();
                if code == ERROR_SERVICE_ALREADY_RUNNING {
                    return Ok(());
                }
                return Err(RevoError::HardwareIo(format!(
                    "StartServiceW('{name}') failed: {e}"
                )));
            }
            Ok(())
        }
    }

    fn set_service_start_mode(&self, name: &str, mode: ServiceStartMode) -> Result<()> {
        ensure_not_protected_driver(name)?;
        let start_type = match mode {
            ServiceStartMode::Auto => SERVICE_AUTO_START,
            ServiceStartMode::Manual => SERVICE_DEMAND_START,
            ServiceStartMode::Disabled => SERVICE_DISABLED,
            other => {
                return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
                    detail: format!("cannot set service '{name}' start mode to {other:?}"),
                }));
            }
        };

        unsafe {
            let scm = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)
                .map_err(|e| RevoError::HardwareIo(format!("OpenSCManagerW failed: {e}")))?;
            let wname = wide(name);
            let svc_res = OpenServiceW(scm, PCWSTR(wname.as_ptr()), SERVICE_CHANGE_CONFIG);
            let svc = match svc_res {
                Ok(h) => h,
                Err(e) => {
                    let code = GetLastError();
                    let _ = CloseServiceHandle(scm);
                    if code == ERROR_ACCESS_DENIED {
                        return Err(RevoError::PrivilegeRequired(format!(
                            "access denied changing start mode of '{name}' ({e})"
                        )));
                    }
                    return Err(RevoError::HardwareIo(format!(
                        "OpenServiceW('{name}') failed: {e}"
                    )));
                }
            };

            let res = ChangeServiceConfigW(
                svc,
                ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
                start_type,
                SERVICE_ERROR(SERVICE_NO_CHANGE),
                PCWSTR::null(),
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
            );
            let _ = CloseServiceHandle(svc);
            let _ = CloseServiceHandle(scm);
            res.map_err(|e| {
                RevoError::HardwareIo(format!(
                    "ChangeServiceConfigW('{name}', {mode:?}) failed: {e}"
                ))
            })?;
            Ok(())
        }
    }

    fn terminate_process(&self, pid: u32, expected_name: &str) -> Result<()> {
        if pid == std::process::id() {
            return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
                detail: "refused to terminate self".to_string(),
            }));
        }
        let lower_expected = expected_name.to_ascii_lowercase();
        if !COMPETING_PROCESS_NAMES.iter().any(|&p| p == lower_expected) {
            return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
                detail: format!(
                    "refused to terminate non-allowlisted process '{expected_name}' (pid={pid})"
                ),
            }));
        }

        unsafe {
            let handle = match OpenProcess(
                PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            ) {
                Ok(h) => h,
                Err(e) => {
                    let code = GetLastError();
                    if code == ERROR_INVALID_PARAMETER {
                        // Process already exited.
                        return Ok(());
                    }
                    if code == ERROR_ACCESS_DENIED {
                        return Err(RevoError::PrivilegeRequired(format!(
                            "access denied opening process '{expected_name}' (pid={pid}): {e}"
                        )));
                    }
                    return Err(RevoError::HardwareIo(format!(
                        "OpenProcess('{expected_name}', pid={pid}) failed: {e}"
                    )));
                }
            };

            // If the process already exited (e.g. stopped cleanly via SCM right before terminate),
            // OpenProcess can still succeed on a zombie handle whose image path is no longer queryable.
            const STILL_ACTIVE_CODE: u32 = 259;
            let mut exit_code: u32 = 0;
            if GetExitCodeProcess(handle, &mut exit_code).is_ok() && exit_code != STILL_ACTIVE_CODE
            {
                let _ = CloseHandle(handle);
                return Ok(());
            }

            // Re-verify process image basename to prevent PID-reuse race.
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let query_res = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            );
            let name_matches = match query_res {
                Ok(()) => {
                    let full = String::from_utf16_lossy(&buf[..len as usize]);
                    Path::new(&full)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.eq_ignore_ascii_case(expected_name))
                        .unwrap_or(false)
                }
                Err(_) => {
                    // Teardown race: re-check exit status; if already exited, treat as done.
                    if GetExitCodeProcess(handle, &mut exit_code).is_ok()
                        && exit_code != STILL_ACTIVE_CODE
                    {
                        let _ = CloseHandle(handle);
                        return Ok(());
                    }
                    false
                }
            };

            if !name_matches {
                // Original target process already exited (and PID was recycled or torn down).
                // Never kill a mismatched process, and do not fail/rollback service takeover.
                let _ = CloseHandle(handle);
                return Ok(());
            }

            let res = TerminateProcess(handle, 0);
            if let Err(e) = res {
                let already_exited = GetExitCodeProcess(handle, &mut exit_code).is_ok()
                    && exit_code != STILL_ACTIVE_CODE;
                let _ = CloseHandle(handle);
                if already_exited {
                    return Ok(());
                }
                return Err(RevoError::HardwareIo(format!(
                    "TerminateProcess('{expected_name}', pid={pid}) failed: {e}"
                )));
            }
            let _ = CloseHandle(handle);
            Ok(())
        }
    }

    fn set_scheduled_task_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        let task_path = if name.starts_with('\\') {
            name.to_string()
        } else {
            format!("\\{name}")
        };

        unsafe {
            let init_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let should_uninit = init_hr.is_ok();
            if init_hr.is_err() && init_hr != RPC_E_CHANGED_MODE {
                return Err(RevoError::HardwareIo(format!(
                    "CoInitializeEx failed (0x{:08X})",
                    init_hr.0 as u32
                )));
            }

            let res = (|| -> std::result::Result<(), windows::core::Error> {
                let service: ITaskService =
                    CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
                let empty = VARIANT::default();
                service.Connect(&empty, &empty, &empty, &empty)?;
                let root = service.GetFolder(&BSTR::from("\\"))?;
                let task = root.GetTask(&BSTR::from(&task_path))?;
                task.SetEnabled(VARIANT_BOOL::from(enabled))?;
                Ok(())
            })();

            if should_uninit {
                CoUninitialize();
            }

            res.map_err(|e| {
                RevoError::HardwareIo(format!(
                    "failed setting scheduled task '{task_path}' enabled={enabled}: {e}"
                ))
            })
        }
    }
}
