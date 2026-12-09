//! Explicit, atomic-backup OEM controller takeover and restoration engine.
//!
//! Safety guarantees:
//! - NEVER stops, disables, or alters protected kernel drivers (`UWACPIDriver`).
//! - Saves original OEM service/task state atomically to `%LOCALAPPDATA%\revolite\oem_takeover_backup.json`
//!   BEFORE mutating anything, and never clobbers an existing backup on repeated `takeover`.
//! - Detects and records when `GCUBridge` was already stopped/manual by legacy `open-revo`.
//! - Supports `--dry-run` preview and automatic rollback if a step fails partway through takeover.
//! - Retains backup file if restore fails partway so the user can safely retry.

use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::config::{load_json_optional, save_json_atomic};
use crate::error::{Result, RevoError, SafetyViolation};
use crate::spec::{
    COMPETING_PROCESS_NAMES, COMPETING_SERVICE_NAMES, LEGACY_OPENREVO_TASK_NAME,
    PROTECTED_KERNEL_SERVICES,
};
use crate::traits::{
    OemSystemController, ProcessScanner, ServiceInspector, ServiceRunState, ServiceStartMode,
};

pub const TAKEOVER_BACKUP_FILENAME: &str = "oem_takeover_backup.json";

pub fn backup_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(TAKEOVER_BACKUP_FILENAME)
}

pub fn ensure_not_protected_driver(service_name: &str) -> Result<()> {
    if PROTECTED_KERNEL_SERVICES
        .iter()
        .any(|&p| p.eq_ignore_ascii_case(service_name))
    {
        return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: format!(
                "refused to modify protected kernel driver '{service_name}'; EC transport depends on it"
            ),
        }));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceBackupRecord {
    pub name: String,
    pub original_state: ServiceRunState,
    pub original_start_mode: ServiceStartMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OemTakeoverBackup {
    pub schema_version: u32,
    pub created_at_utc: String,
    pub services: Vec<ServiceBackupRecord>,
    #[serde(alias = "legacy_openrevo_task_disabled_by_revoctl")]
    pub legacy_openrevo_task_disabled_by_revolite: bool,
    pub preexisting_legacy_takeover_detected: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TakeoverOptions {
    pub dry_run: bool,
    /// Explicitly also terminate `open-revo.exe` and disable `\OpenRevo` scheduled task.
    pub include_legacy_openrevo: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RestoreOptions {
    pub dry_run: bool,
    /// Force OEM service (`GCUBridge`) back to `Auto` + `Running` even if backup recorded `Manual/Stopped`
    /// from an earlier legacy `open-revo` takeover.
    pub force_oem_auto: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OemActionReport {
    pub operation: String,
    pub dry_run: bool,
    pub backup_path: String,
    pub reused_existing_backup: bool,
    pub actions: Vec<String>,
    pub notes: Vec<String>,
}

pub fn execute_oem_takeover(
    data_dir: &Path,
    processes: &dyn ProcessScanner,
    inspector: &dyn ServiceInspector,
    controller: &dyn OemSystemController,
    opts: TakeoverOptions,
) -> Result<OemActionReport> {
    let backup_path = backup_file_path(data_dir);
    let existing_backup: Option<OemTakeoverBackup> = load_json_optional(&backup_path)?;
    let reused_existing_backup = existing_backup.is_some();

    let mut actions = Vec::new();
    let mut notes = Vec::new();

    // Inspect current OEM services and legacy OpenRevo state
    let mut current_services = Vec::new();
    for &svc_name in COMPETING_SERVICE_NAMES {
        ensure_not_protected_driver(svc_name)?;
        current_services.push(inspector.inspect_service(svc_name)?);
    }

    let legacy_task = inspector.inspect_scheduled_task(LEGACY_OPENREVO_TASK_NAME)?;
    let self_pid = processes.current_pid();
    let all_procs = processes.running_processes()?;

    let mut oem_procs_to_stop = Vec::new();
    let mut legacy_procs_found = Vec::new();
    for p in all_procs {
        if p.pid == self_pid {
            continue;
        }
        let lower = p.name.to_ascii_lowercase();
        if lower == "open-revo.exe" {
            legacy_procs_found.push(p);
        } else if COMPETING_PROCESS_NAMES.iter().any(|&c| c == lower) {
            oem_procs_to_stop.push(p);
        }
    }

    let preexisting_legacy = current_services.iter().any(|s| {
        s.state == ServiceRunState::Stopped
            && matches!(
                s.start_mode,
                ServiceStartMode::Manual | ServiceStartMode::Disabled
            )
    }) && (legacy_task.exists || !legacy_procs_found.is_empty());

    if preexisting_legacy {
        notes.push(
            "GCUBridge was already Stopped/Manual (likely taken over by legacy open-revo); provenance recorded in backup. Use `revolite-cli oem restore --force-oem-auto` if you later want factory Auto+Running.".to_string(),
        );
    }

    if !legacy_procs_found.is_empty() && !opts.include_legacy_openrevo {
        notes.push(format!(
            "legacy open-revo.exe is still running ({} process(es)); re-run with `--include-legacy-openrevo` or close it manually before EC writes",
            legacy_procs_found.len()
        ));
    }

    // Build backup object (preserving original backup on repeated takeover!)
    let mut backup = existing_backup.unwrap_or_else(|| OemTakeoverBackup {
        schema_version: 1,
        created_at_utc: Utc::now().to_rfc3339(),
        services: current_services
            .iter()
            .map(|s| ServiceBackupRecord {
                name: s.name.clone(),
                original_state: s.state,
                original_start_mode: s.start_mode,
            })
            .collect(),
        legacy_openrevo_task_disabled_by_revolite: false,
        preexisting_legacy_takeover_detected: preexisting_legacy,
    });

    // Plan service mutations
    let mut services_to_disable = Vec::new();
    let mut services_to_stop = Vec::new();
    for svc in &current_services {
        if svc.state == ServiceRunState::NotInstalled {
            continue;
        }
        if svc.start_mode != ServiceStartMode::Disabled {
            actions.push(format!(
                "set service '{}' start mode {:?} -> Disabled",
                svc.name, svc.start_mode
            ));
            services_to_disable.push(svc.clone());
        }
        if matches!(
            svc.state,
            ServiceRunState::Running | ServiceRunState::StartPending
        ) {
            actions.push(format!("stop service '{}'", svc.name));
            services_to_stop.push(svc.clone());
        }
    }

    // Plan process terminations
    for p in &oem_procs_to_stop {
        actions.push(format!(
            "terminate OEM process '{}' (pid={})",
            p.name, p.pid
        ));
    }
    let disable_legacy_task = opts.include_legacy_openrevo
        && legacy_task.exists
        && !legacy_task.state.eq_ignore_ascii_case("disabled");
    if disable_legacy_task {
        actions.push(format!(
            "disable legacy scheduled task '\\{}'",
            LEGACY_OPENREVO_TASK_NAME
        ));
    }
    if opts.include_legacy_openrevo {
        for p in &legacy_procs_found {
            actions.push(format!(
                "terminate legacy process '{}' (pid={})",
                p.name, p.pid
            ));
        }
    }

    if opts.dry_run {
        return Ok(OemActionReport {
            operation: "oem_takeover".to_string(),
            dry_run: true,
            backup_path: backup_path.display().to_string(),
            reused_existing_backup,
            actions,
            notes,
        });
    }

    // Persist backup atomically BEFORE mutating services/tasks!
    if disable_legacy_task {
        backup.legacy_openrevo_task_disabled_by_revolite = true;
    }
    save_json_atomic(&backup_path, &backup)?;

    // Track mutations so we can roll back on failure
    let mut changed_start_modes: Vec<(String, ServiceStartMode)> = Vec::new();
    let mut stopped_services: Vec<String> = Vec::new();
    let mut disabled_task = false;

    let exec_result: Result<()> = (|| {
        for svc in &services_to_disable {
            controller.set_service_start_mode(&svc.name, ServiceStartMode::Disabled)?;
            changed_start_modes.push((svc.name.clone(), svc.start_mode));
        }
        for svc in &services_to_stop {
            controller.stop_service(&svc.name)?;
            stopped_services.push(svc.name.clone());
        }
        // Re-scan after stopping services so processes that already exited cleanly with SCM
        // (such as GCUBridge.exe) are skipped and any surviving child processes are caught fresh.
        let live_oem_procs = if !stopped_services.is_empty() {
            processes
                .running_processes()?
                .into_iter()
                .filter(|p| {
                    if p.pid == self_pid {
                        return false;
                    }
                    let lower = p.name.to_ascii_lowercase();
                    lower != "open-revo.exe" && COMPETING_PROCESS_NAMES.iter().any(|&c| c == lower)
                })
                .collect()
        } else {
            oem_procs_to_stop.clone()
        };
        for p in &live_oem_procs {
            controller.terminate_process(p.pid, &p.name)?;
        }
        if disable_legacy_task {
            controller.set_scheduled_task_enabled(LEGACY_OPENREVO_TASK_NAME, false)?;
            disabled_task = true;
        }
        if opts.include_legacy_openrevo {
            for p in &legacy_procs_found {
                controller.terminate_process(p.pid, &p.name)?;
            }
        }
        Ok(())
    })();

    if let Err(err) = exec_result {
        // Best-effort reverse rollback of mutated services/tasks
        if disabled_task {
            let _ = controller.set_scheduled_task_enabled(LEGACY_OPENREVO_TASK_NAME, true);
        }
        for (name, orig_mode) in changed_start_modes.iter().rev() {
            let _ = controller.set_service_start_mode(name, *orig_mode);
        }
        for name in stopped_services.iter().rev() {
            let _ = controller.start_service(name);
        }
        if !reused_existing_backup {
            let _ = std::fs::remove_file(&backup_path);
        }
        return Err(err);
    }

    Ok(OemActionReport {
        operation: "oem_takeover".to_string(),
        dry_run: false,
        backup_path: backup_path.display().to_string(),
        reused_existing_backup,
        actions,
        notes,
    })
}

pub fn execute_oem_restore(
    data_dir: &Path,
    inspector: &dyn ServiceInspector,
    controller: &dyn OemSystemController,
    opts: RestoreOptions,
) -> Result<OemActionReport> {
    let backup_path = backup_file_path(data_dir);
    let backup_opt: Option<OemTakeoverBackup> = load_json_optional(&backup_path)?;

    let mut actions = Vec::new();
    let mut notes = Vec::new();

    let (records, restore_legacy_task) = match &backup_opt {
        Some(b) => {
            if b.preexisting_legacy_takeover_detected && !opts.force_oem_auto {
                notes.push(
                    "backup recorded GCUBridge as already Stopped/Manual from legacy open-revo; restoring that exact state (pass `--force-oem-auto` to set Auto+Running instead)".to_string(),
                );
            }
            (
                b.services.clone(),
                b.legacy_openrevo_task_disabled_by_revolite,
            )
        }
        None if opts.force_oem_auto => {
            notes.push(
                "no takeover backup found; `--force-oem-auto` will restore known OEM services to Auto + Running".to_string(),
            );
            let mut list = Vec::new();
            for &svc_name in COMPETING_SERVICE_NAMES {
                let info = inspector.inspect_service(svc_name)?;
                list.push(ServiceBackupRecord {
                    name: info.name,
                    original_state: info.state,
                    original_start_mode: info.start_mode,
                });
            }
            (list, false)
        }
        None => {
            return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
                detail: format!(
                    "no takeover backup found at {} (nothing to restore; pass `--force-oem-auto` to explicitly re-enable OEM services)",
                    backup_path.display()
                ),
            }));
        }
    };

    let mut svc_plan = Vec::new();
    for rec in &records {
        ensure_not_protected_driver(&rec.name)?;
        if rec.original_state == ServiceRunState::NotInstalled {
            continue;
        }
        let target_mode = if opts.force_oem_auto {
            ServiceStartMode::Auto
        } else {
            rec.original_start_mode
        };
        let should_start = opts.force_oem_auto
            || matches!(
                rec.original_state,
                ServiceRunState::Running | ServiceRunState::StartPending
            );

        if target_mode != ServiceStartMode::NotInstalled && target_mode != ServiceStartMode::Unknown
        {
            actions.push(format!(
                "restore service '{}' start mode -> {:?}",
                rec.name, target_mode
            ));
        }
        if should_start {
            actions.push(format!("start service '{}'", rec.name));
        }
        svc_plan.push((rec.name.clone(), target_mode, should_start));
    }

    if restore_legacy_task {
        actions.push(format!(
            "re-enable legacy scheduled task '\\{}'",
            LEGACY_OPENREVO_TASK_NAME
        ));
    }

    if opts.dry_run {
        return Ok(OemActionReport {
            operation: "oem_restore".to_string(),
            dry_run: true,
            backup_path: backup_path.display().to_string(),
            reused_existing_backup: backup_opt.is_some(),
            actions,
            notes,
        });
    }

    for (name, target_mode, should_start) in svc_plan {
        if target_mode != ServiceStartMode::NotInstalled && target_mode != ServiceStartMode::Unknown
        {
            controller.set_service_start_mode(&name, target_mode)?;
        }
        if should_start {
            controller.start_service(&name)?;
        }
    }

    if restore_legacy_task {
        controller.set_scheduled_task_enabled(LEGACY_OPENREVO_TASK_NAME, true)?;
    }

    // Only delete backup after every restore step succeeds!
    if backup_opt.is_some() {
        let _ = std::fs::remove_file(&backup_path);
    }

    Ok(OemActionReport {
        operation: "oem_restore".to_string(),
        dry_run: false,
        backup_path: backup_path.display().to_string(),
        reused_existing_backup: backup_opt.is_some(),
        actions,
        notes,
    })
}
