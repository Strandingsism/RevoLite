//! Read-only OEM service/process inspection and isolated app-data directory helpers.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::spec::{
    APP_DATA_DIR_NAME, COMPETING_PROCESS_NAMES, COMPETING_SERVICE_NAMES, LEGACY_OPENREVO_TASK_NAME,
    PROTECTED_KERNEL_SERVICES,
};
use crate::traits::{
    ProcessInfo, ProcessScanner, ScheduledTaskInfo, ServiceInspector, ServiceRunState,
    ServiceStartMode, ServiceStatusInfo,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OemStateAssessment {
    /// OEM ControlCenter/GCUBridge is active.
    OemActive,
    /// Legacy OpenRevo is running (and/or its scheduled task is active) while OEM service is stopped.
    TakenOverByLegacyOpenRevo,
    /// Explicitly taken over by `revolite` (backup file present, no competing controllers running).
    TakenOverByRevolite,
    /// Both OEM controller and legacy OpenRevo appear active simultaneously.
    MixedConflict,
    /// Neither OEM user-mode controller nor legacy OpenRevo is running (safe for EC writes).
    CleanIdle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OemStatusReport {
    pub data_dir: String,
    pub protected_kernel_drivers: Vec<ServiceStatusInfo>,
    pub oem_services: Vec<ServiceStatusInfo>,
    pub competing_processes: Vec<ProcessInfo>,
    pub legacy_openrevo_task: ScheduledTaskInfo,
    pub assessment: OemStateAssessment,
    pub write_blocked_by_conflict: bool,
    pub notes: Vec<String>,
}

/// Resolves isolated `%LOCALAPPDATA%\revolite` (Windows) or `~/.local/share/revolite` (Unix).
pub fn resolve_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local).join(APP_DATA_DIR_NAME);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join(APP_DATA_DIR_NAME);
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join(APP_DATA_DIR_NAME);
    }
    PathBuf::from(".").join(APP_DATA_DIR_NAME)
}

pub fn inspect_oem_status(
    processes: &dyn ProcessScanner,
    services: &dyn ServiceInspector,
) -> Result<OemStatusReport> {
    let data_dir = resolve_data_dir();
    inspect_oem_status_with_data_dir(&data_dir, processes, services)
}

pub fn inspect_oem_status_with_data_dir(
    data_dir: &std::path::Path,
    processes: &dyn ProcessScanner,
    services: &dyn ServiceInspector,
) -> Result<OemStatusReport> {
    let self_pid = processes.current_pid();
    let mut competing_processes: Vec<ProcessInfo> = processes
        .running_processes()?
        .into_iter()
        .filter(|p| {
            p.pid != self_pid
                && COMPETING_PROCESS_NAMES
                    .iter()
                    .any(|&name| name == p.name.to_ascii_lowercase())
        })
        .collect();
    competing_processes.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.pid.cmp(&b.pid)));

    let mut protected_kernel_drivers = Vec::new();
    for &drv in PROTECTED_KERNEL_SERVICES {
        protected_kernel_drivers.push(services.inspect_service(drv)?);
    }

    let mut oem_services = Vec::new();
    for &svc in COMPETING_SERVICE_NAMES {
        oem_services.push(services.inspect_service(svc)?);
    }

    let legacy_openrevo_task = services.inspect_scheduled_task(LEGACY_OPENREVO_TASK_NAME)?;

    let has_legacy_openrevo_proc = competing_processes
        .iter()
        .any(|p| p.name.eq_ignore_ascii_case("open-revo.exe"));
    let has_oem_proc = competing_processes
        .iter()
        .any(|p| !p.name.eq_ignore_ascii_case("open-revo.exe"));
    let has_oem_svc_running = oem_services.iter().any(|s| {
        matches!(
            s.state,
            ServiceRunState::Running | ServiceRunState::StartPending
        )
    });
    let oem_active = has_oem_proc || has_oem_svc_running;
    let legacy_active = has_legacy_openrevo_proc;

    let revolite_takeover_active = crate::oem_takeover::backup_file_path(data_dir).exists();

    let assessment = match (oem_active, legacy_active, revolite_takeover_active) {
        (true, true, _) => OemStateAssessment::MixedConflict,
        (true, false, _) => OemStateAssessment::OemActive,
        (false, true, _) => OemStateAssessment::TakenOverByLegacyOpenRevo,
        (false, false, true) => OemStateAssessment::TakenOverByRevolite,
        (false, false, false) => OemStateAssessment::CleanIdle,
    };

    let write_blocked_by_conflict = !competing_processes.is_empty() || has_oem_svc_running;

    let mut notes = Vec::new();
    if let Some(uw) = protected_kernel_drivers.first() {
        if uw.state != ServiceRunState::Running {
            notes.push(format!(
                "protected kernel driver {} is not Running (state={:?}); EC IOCTL may be unavailable",
                uw.name, uw.state
            ));
        }
    }
    if assessment == OemStateAssessment::TakenOverByLegacyOpenRevo {
        notes.push(
            "legacy open-revo.exe is running; stop it before EC writes or OEM takeover".to_string(),
        );
    }
    if assessment == OemStateAssessment::TakenOverByRevolite {
        notes.push(
            "OEM services are currently managed under RevoLite takeover backup (run `revolite-cli oem restore` to revert)".to_string(),
        );
    } else {
        for svc in &oem_services {
            if svc.state == ServiceRunState::Stopped
                && matches!(
                    svc.start_mode,
                    ServiceStartMode::Manual | ServiceStartMode::Disabled
                )
                && (legacy_active || legacy_openrevo_task.exists)
            {
                notes.push(format!(
                    "OEM service {} is already Stopped ({:?}), likely taken over by legacy OpenRevo; takeover preserves this provenance",
                    svc.name, svc.start_mode
                ));
            }
        }
    }

    Ok(OemStatusReport {
        data_dir: data_dir.display().to_string(),
        protected_kernel_drivers,
        oem_services,
        competing_processes,
        legacy_openrevo_task,
        assessment,
        write_blocked_by_conflict,
        notes,
    })
}
