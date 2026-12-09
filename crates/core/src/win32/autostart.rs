//! Isolated Win32 Task Scheduler 2.0 COM autostart manager for `\RevoLite`.
//!
//! Strictly operates on `\RevoLite` only; never modifies `\OpenRevo` or OEM tasks.

use std::path::Path;

use windows::core::{Interface, BSTR, HRESULT, VARIANT};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, RPC_E_CHANGED_MODE, VARIANT_BOOL,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::TaskScheduler::{
    IExecAction, ILogonTrigger, ITaskService, TaskScheduler, TASK_ACTION_EXEC,
    TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN, TASK_RUNLEVEL_HIGHEST, TASK_TRIGGER_LOGON,
};

use crate::autostart::{AutostartStatus, AUTOSTART_TASK_NAME};
use crate::error::{Result, RevoError};
use crate::traits::AutostartManager;

pub struct Win32AutostartManager;

fn with_task_service<T, F>(f: F) -> Result<T>
where
    F: FnOnce(&ITaskService) -> std::result::Result<T, windows::core::Error>,
{
    unsafe {
        let init_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = init_hr.is_ok();
        if init_hr.is_err() && init_hr != RPC_E_CHANGED_MODE {
            return Err(RevoError::HardwareIo(format!(
                "CoInitializeEx failed (0x{:08X})",
                init_hr.0 as u32
            )));
        }

        let res = (|| -> std::result::Result<T, windows::core::Error> {
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            let empty = VARIANT::default();
            service.Connect(&empty, &empty, &empty, &empty)?;
            f(&service)
        })();

        if should_uninit {
            CoUninitialize();
        }

        res.map_err(|e| RevoError::HardwareIo(format!("Task Scheduler COM error: {e}")))
    }
}

fn is_not_found(err: &windows::core::Error) -> bool {
    let code = err.code();
    code == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0)
        || code == HRESULT::from_win32(ERROR_PATH_NOT_FOUND.0)
}

impl AutostartManager for Win32AutostartManager {
    fn query_autostart(&self) -> Result<AutostartStatus> {
        let task_path = format!("\\{AUTOSTART_TASK_NAME}");
        with_task_service(|service| unsafe {
            let root = service.GetFolder(&BSTR::from("\\"))?;
            match root.GetTask(&BSTR::from(&task_path)) {
                Ok(task) => {
                    let enabled = task.Enabled().map(|b| b.as_bool()).unwrap_or(false);
                    let exe_path = (|| -> Option<String> {
                        let def = task.Definition().ok()?;
                        let actions = def.Actions().ok()?;
                        let action = actions.get_Item(1).ok()?;
                        let exec: IExecAction = action.cast().ok()?;
                        let mut path = BSTR::new();
                        exec.Path(&mut path).ok()?;
                        let s = path.to_string();
                        if s.is_empty() {
                            None
                        } else {
                            Some(s)
                        }
                    })();
                    Ok(AutostartStatus {
                        task_name: AUTOSTART_TASK_NAME.to_string(),
                        enabled,
                        executable_path: exe_path,
                    })
                }
                Err(e) if is_not_found(&e) => Ok(AutostartStatus {
                    task_name: AUTOSTART_TASK_NAME.to_string(),
                    enabled: false,
                    executable_path: None,
                }),
                Err(e) => Err(e),
            }
        })
    }

    fn enable_autostart(&self, exe_path: &Path) -> Result<()> {
        let exe_str = exe_path.to_string_lossy().to_string();
        let work_dir = exe_path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        with_task_service(|service| unsafe {
            let root = service.GetFolder(&BSTR::from("\\"))?;
            let def = service.NewTask(0)?;

            let reg_info = def.RegistrationInfo()?;
            reg_info.SetDescription(&BSTR::from(
                "RevoLite Tray Control Center (TongFang RTX 50-series)",
            ))?;

            let principal = def.Principal()?;
            principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)?;
            principal.SetRunLevel(TASK_RUNLEVEL_HIGHEST)?;

            let settings = def.Settings()?;
            settings.SetDisallowStartIfOnBatteries(VARIANT_BOOL::from(false))?;
            settings.SetStopIfGoingOnBatteries(VARIANT_BOOL::from(false))?;
            settings.SetAllowDemandStart(VARIANT_BOOL::from(true))?;
            settings.SetExecutionTimeLimit(&BSTR::from("PT0S"))?;

            let triggers = def.Triggers()?;
            let trigger = triggers.Create(TASK_TRIGGER_LOGON)?;
            let logon: ILogonTrigger = trigger.cast()?;
            logon.SetEnabled(VARIANT_BOOL::from(true))?;

            let actions = def.Actions()?;
            let action = actions.Create(TASK_ACTION_EXEC)?;
            let exec: IExecAction = action.cast()?;
            exec.SetPath(&BSTR::from(&exe_str))?;
            exec.SetArguments(&BSTR::from("--minimized"))?;
            if !work_dir.is_empty() {
                exec.SetWorkingDirectory(&BSTR::from(&work_dir))?;
            }

            let empty = VARIANT::default();
            root.RegisterTaskDefinition(
                &BSTR::from(AUTOSTART_TASK_NAME),
                &def,
                TASK_CREATE_OR_UPDATE.0,
                &empty,
                &empty,
                TASK_LOGON_INTERACTIVE_TOKEN,
                &empty,
            )?;
            Ok(())
        })
    }

    fn disable_autostart(&self) -> Result<()> {
        with_task_service(|service| unsafe {
            let root = service.GetFolder(&BSTR::from("\\"))?;
            match root.DeleteTask(&BSTR::from(AUTOSTART_TASK_NAME), 0) {
                Ok(()) => Ok(()),
                Err(e) if is_not_found(&e) => Ok(()),
                Err(e) => Err(e),
            }
        })
    }
}
