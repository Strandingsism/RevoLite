//! Comprehensive Phase B L1 & L2 test suite covering:
//! - Standard mode switching (Office / Balance / Turbo + Silent/Extreme submode)
//! - Hardware Fan Boost bit-6 toggle & bit preservation
//! - Safe one-command `reset` from real captured Custom baseline fixture
//! - Pulse auto-clear tolerance + stateful rollback on WMI/EC failure
//! - Explicit `oem takeover` / `oem restore` idempotency, provenance, rollback, and UWACPIDriver guard

use std::path::PathBuf;

use revolite_core::config::load_json_optional;
use revolite_core::control::{
    apply_ap_exist, apply_fan_boost, apply_performance_mode, apply_reset, PerformanceMode,
    TurboSubmode,
};
use revolite_core::error::{RevoError, SafetyViolation};
use revolite_core::fakes::{
    FakeEcBus, FakeNvramReader, FakeOemController, FakeProcessScanner, FakeServiceInspector,
    FakeSystemIdentityReader, FakeWmiTransport,
};
use revolite_core::oem_takeover::{
    backup_file_path, ensure_not_protected_driver, execute_oem_restore, execute_oem_takeover,
    OemTakeoverBackup, RestoreOptions, TakeoverOptions,
};
use revolite_core::platform::{probe_platform, PlatformProbeReport};
use revolite_core::safety::{SafeEcController, WriteGuardPolicy};
use revolite_core::snapshot::EcSnapshot;
use revolite_core::spec::{ec, mask, CMD_SUBMODE_EXTREME, CMD_SUBMODE_SILENT};
use revolite_core::traits::{
    OemSystemController, ProcessInfo, ScheduledTaskInfo, ServiceRunState, ServiceStartMode,
    ServiceStatusInfo,
};

fn real_baseline_ec_bus() -> FakeEcBus {
    let raw = include_str!("fixtures/mechrevo_yaoshi_xxaf55_baseline.json");
    let snap: EcSnapshot = serde_json::from_str(raw).expect("valid real baseline fixture");
    let bus = FakeEcBus::new(true);
    for (addr, val) in snap.registers {
        bus.set_reg(addr, val);
    }
    // Simulate real EC auto-clearing pulse registers immediately after write.
    bus.set_readback_override(ec::ADDR_TRIGGER_BYTE, 0x00);
    bus.set_readback_override(ec::ADDR_TURBO_TRIGGER, 0x00);
    bus
}

fn admitted_probe_from(ec: &FakeEcBus, wmi: &FakeWmiTransport) -> PlatformProbeReport {
    let nvram = FakeNvramReader::with_ap_version(25);
    let id = FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55();
    let report = probe_platform(ec, wmi, &nvram, &id);
    assert!(
        report.write_admitted,
        "reasons: {:?}",
        report.admission_reasons
    );
    report
}

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("revolite_phase_b_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

// =========================================================================
// 1. Real-Baseline L2 Mode Switching & Zero RamFan/PL Footprint
// =========================================================================

#[test]
fn l2_real_baseline_custom_to_office_balance_turbo_and_submodes() {
    let ec_bus = real_baseline_ec_bus();
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let probe = admitted_probe_from(&ec_bus, &wmi);
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);

    // 1. Custom -> Office (matches real watch.txt +2081ms)
    let r_off = apply_performance_mode(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        PerformanceMode::Office,
        None,
    )
    .expect("Custom -> Office must succeed");
    assert!(!r_off.dry_run);
    assert_eq!(ec_bus.get_reg(ec::ADDR_CUSTOM_MODE), 0x40); // 0x41 -> 0x40 (bit 6 preserved)
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_ISOLATED), 0x00); // 0x80 -> 0x00
    assert_eq!(ec_bus.get_reg(ec::ADDR_AC_RECOVERY), 0x00); // 0x80 -> 0x00
    assert_eq!(ec_bus.get_reg(ec::ADDR_CAMERA_CUTOFF), 0x88); // 0xC8 -> 0x88 (bits 7 & 3 preserved!)
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP), 0xA0); // 0xB0 -> 0xA0
    assert_eq!(ec_bus.get_reg(ec::ADDR_MODE_INDEX), 0x61); // 0x71 -> 0x61 (Logo 0x60 + bit 0 preserved!)

    // 2. Office -> Balance (matches real watch.txt +5760ms)
    apply_performance_mode(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        PerformanceMode::Balance,
        None,
    )
    .expect("Office -> Balance must succeed");
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP), 0x00);
    assert_eq!(ec_bus.get_reg(ec::ADDR_MODE_INDEX), 0x61);

    // 3. Balance -> Turbo Extreme (matches real watch.txt +11543ms)
    apply_performance_mode(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        PerformanceMode::Turbo,
        Some(TurboSubmode::Extreme),
    )
    .expect("Balance -> Turbo Extreme must succeed");
    assert_eq!(ec_bus.get_reg(ec::ADDR_MODE_INDEX), 0x71); // bit 4 = 0x10 set!
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP), 0x10);
    assert_eq!(ec_bus.get_reg(ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE), 0x2C); // 0x2D -> 0x2C (high 7 bits preserved!)
    assert_eq!(wmi.exec_log(), vec![CMD_SUBMODE_EXTREME]);

    // 4. Turbo Extreme -> Turbo Silent (matches real watch.txt +16804ms)
    apply_performance_mode(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        PerformanceMode::Turbo,
        Some(TurboSubmode::Silent),
    )
    .expect("Turbo Extreme -> Silent must succeed");
    assert_eq!(ec_bus.get_reg(ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE), 0x2D); // 0x2C -> 0x2D (only bit 0!)
    assert_eq!(
        wmi.exec_log(),
        vec![CMD_SUBMODE_EXTREME, CMD_SUBMODE_SILENT]
    );

    // Verify ZERO writes touched RamFan1p5 (0x0F00..=0x0F5F) or CPU PL registers!
    for (addr, _) in ec_bus.write_log() {
        assert!(
            !(ec::RAMFAN_START..=ec::RAMFAN_END).contains(&addr),
            "standard mode must not write RamFan1p5 (0x{addr:04X})"
        );
        assert!(
            !matches!(
                addr,
                ec::ADDR_CUSTOM_PL1
                    | ec::ADDR_CUSTOM_PL2
                    | ec::ADDR_CUSTOM_PL4
                    | ec::ADDR_CUSTOM_TCC
                    | ec::ADDR_OFFICE_PL1
                    | ec::ADDR_BALANCE_PL1
                    | ec::ADDR_TURBO_PL1
            ),
            "standard mode must not override CPU PL registers (0x{addr:04X})"
        );
    }
}

#[test]
fn submode_rejects_non_turbo_and_unsupported_platforms_and_rolls_back_on_wmi_failure() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    ec_bus.set_readback_override(ec::ADDR_TRIGGER_BYTE, 0x00);
    ec_bus.set_readback_override(ec::ADDR_TURBO_TRIGGER, 0x00);
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let mut probe = admitted_probe_from(&ec_bus, &wmi);
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);

    // Reject --submode on Balance
    let err = apply_performance_mode(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        PerformanceMode::Balance,
        Some(TurboSubmode::Silent),
    )
    .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::InvalidParameter { .. })
    ));
    assert!(ec_bus.write_log().is_empty());

    // Reject --submode when platform reports unsupported
    probe.wmi.turbo_submode_supported = false;
    let err2 = apply_performance_mode(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        PerformanceMode::Turbo,
        Some(TurboSubmode::Silent),
    )
    .unwrap_err();
    assert!(matches!(
        err2,
        RevoError::Safety(SafetyViolation::InvalidParameter { .. })
    ));
    assert!(ec_bus.write_log().is_empty());

    // Re-enable support, inject WMI exec failure -> must roll back MODE_INDEX, CLAMP, and 0x0735!
    probe.wmi.turbo_submode_supported = true;
    wmi.set_fail_exec(true);
    let orig_mode = ec_bus.get_reg(ec::ADDR_MODE_INDEX);
    let orig_clamp = ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP);
    let orig_sub = ec_bus.get_reg(ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE);

    let err3 = apply_performance_mode(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        PerformanceMode::Turbo,
        Some(TurboSubmode::Silent),
    )
    .unwrap_err();
    assert!(matches!(
        err3,
        RevoError::Safety(SafetyViolation::WriteFailedRolledBack { .. })
    ));
    assert_eq!(ec_bus.get_reg(ec::ADDR_MODE_INDEX), orig_mode);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP), orig_clamp);
    assert_eq!(
        ec_bus.get_reg(ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE),
        orig_sub
    );
}

// =========================================================================
// 2. Fan Boost Toggle & Reset Recovery
// =========================================================================

#[test]
fn fan_boost_toggles_only_bit6_and_preserves_mode_nibble() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    ec_bus.set_reg(ec::ADDR_FAN_BOOST_CLAMP, 0x10); // Turbo indicator
    ec_bus.set_readback_override(ec::ADDR_TRIGGER_BYTE, 0x00);
    ec_bus.set_readback_override(ec::ADDR_TURBO_TRIGGER, 0x00);
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let probe = admitted_probe_from(&ec_bus, &wmi);
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);

    // Dry-run plans 0x10 -> 0x50 with zero writes
    let dry = apply_fan_boost(&ctrl, &probe, WriteGuardPolicy::default(), true, true).unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.applied_writes, 0);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP), 0x10);

    // Enable Fan Boost: 0x10 -> 0x50
    apply_fan_boost(&ctrl, &probe, WriteGuardPolicy::default(), false, true).unwrap();
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP), 0x50);

    // Switch mode Turbo -> Balance while Fan Boost is ON: must preserve bit 6 (0x50 -> 0x40)!
    apply_performance_mode(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        PerformanceMode::Balance,
        None,
    )
    .unwrap();
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP), 0x40);

    // Disable Fan Boost: 0x40 -> 0x00
    apply_fan_boost(&ctrl, &probe, WriteGuardPolicy::default(), false, false).unwrap();
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP), 0x00);
}

#[test]
fn reset_recovers_custom_and_fan_boost_back_to_clean_balance() {
    let ec_bus = real_baseline_ec_bus();
    ec_bus.set_reg(ec::ADDR_FAN_BOOST_CLAMP, 0xF0); // Custom + FanBoost ON
    ec_bus.set_reg(ec::ADDR_TRIGGER_BYTE, mask::TRIGGER_USB_CHARGE_BIT); // USB charge bit 4 ON
    ec_bus.set_readback_override(ec::ADDR_TRIGGER_BYTE, mask::TRIGGER_USB_CHARGE_BIT);

    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let probe = admitted_probe_from(&ec_bus, &wmi);
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);

    let rep =
        apply_reset(&ctrl, &probe, WriteGuardPolicy::default(), false).expect("reset must succeed");
    assert!(!rep.dry_run);
    assert_eq!(ec_bus.get_reg(ec::ADDR_CUSTOM_MODE), 0x40);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_ISOLATED), 0x00);
    assert_eq!(ec_bus.get_reg(ec::ADDR_AC_RECOVERY), 0x00);
    assert_eq!(ec_bus.get_reg(ec::ADDR_CAMERA_CUTOFF), 0x88);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP), 0x00); // Balance + FanBoost OFF!
    assert_eq!(ec_bus.get_reg(ec::ADDR_MODE_INDEX), 0x61); // Balance + Logo 0x60 + bit 0 preserved!
}

#[test]
fn apply_ap_exist_toggles_only_bit0_and_respects_competing_controller() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    ec_bus.set_reg(ec::ADDR_AP_OEM_BYTE, 0x80); // Cold boot: APExist=0, bit 7 preserved
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let probe = admitted_probe_from(&ec_bus, &wmi);
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);

    apply_ap_exist(&ctrl, &probe, WriteGuardPolicy::default(), false, true).unwrap();
    assert_eq!(ec_bus.get_reg(ec::ADDR_AP_OEM_BYTE), 0x81);

    apply_ap_exist(&ctrl, &probe, WriteGuardPolicy::default(), false, false).unwrap();
    assert_eq!(ec_bus.get_reg(ec::ADDR_AP_OEM_BYTE), 0x80);

    // Must refuse to touch APExist when OEM controller is active.
    let mut busy_svcs = FakeServiceInspector::clean_mechrevo();
    busy_svcs.services.get_mut("GCUBridge").unwrap().state = ServiceRunState::Running;
    let blocked_ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &busy_svcs);
    assert!(apply_ap_exist(
        &blocked_ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        true
    )
    .is_err());
    assert_eq!(ec_bus.get_reg(ec::ADDR_AP_OEM_BYTE), 0x80);
}

// =========================================================================
// 3. Explicit OEM Takeover & Restore (Atomic Backup, Provenance, Rollback)
// =========================================================================

#[test]
fn protected_kernel_driver_uwacpidriver_can_never_be_stopped_or_disabled() {
    assert!(matches!(
        ensure_not_protected_driver("UWACPIDriver"),
        Err(RevoError::Safety(SafetyViolation::InvalidParameter { .. }))
    ));
    assert!(matches!(
        ensure_not_protected_driver("uwacpidriver"),
        Err(RevoError::Safety(SafetyViolation::InvalidParameter { .. }))
    ));

    let ctrl = FakeOemController::new();
    assert!(ctrl.stop_service("UWACPIDriver").is_err());
    assert!(ctrl
        .set_service_start_mode("UWACPIDriver", ServiceStartMode::Disabled)
        .is_err());
    assert!(ctrl.actions().is_empty());
}

#[test]
fn oem_takeover_and_restore_cycle_is_atomic_idempotent_and_reversible() {
    let dir = temp_data_dir("normal_cycle");
    let procs = FakeProcessScanner {
        self_pid: 9999,
        procs: vec![
            ProcessInfo {
                pid: 9999,
                name: "revolite.exe".into(),
            },
            ProcessInfo {
                pid: 4001,
                name: "ControlCenterU.exe".into(),
            },
        ],
    };
    let mut svcs = FakeServiceInspector::clean_mechrevo();
    svcs.services.insert(
        "GCUBridge".into(),
        ServiceStatusInfo {
            name: "GCUBridge".into(),
            state: ServiceRunState::Running,
            start_mode: ServiceStartMode::Auto,
            binary_path: Some(r"C:\Program Files\OEM\GCUBridge.exe".into()),
        },
    );
    let ctrl = FakeOemController::new();

    // 1. Dry-run creates no backup and executes no actions
    let dry = execute_oem_takeover(
        &dir,
        &procs,
        &svcs,
        &ctrl,
        TakeoverOptions {
            dry_run: true,
            include_legacy_openrevo: false,
        },
    )
    .unwrap();
    assert!(dry.dry_run);
    assert!(!backup_file_path(&dir).exists());
    assert!(ctrl.actions().is_empty());

    // 2. Real takeover saves Auto/Running backup, disables & stops GCUBridge, kills ControlCenterU
    let rep = execute_oem_takeover(
        &dir,
        &procs,
        &svcs,
        &ctrl,
        TakeoverOptions {
            dry_run: false,
            include_legacy_openrevo: false,
        },
    )
    .unwrap();
    assert!(!rep.reused_existing_backup);
    assert!(backup_file_path(&dir).exists());
    assert_eq!(
        ctrl.actions(),
        vec![
            "set_start_mode:GCUBridge:Disabled",
            "stop_service:GCUBridge",
            "terminate_process:ControlCenterU.exe:4001",
        ]
    );

    // 3. Repeated takeover after GCUBridge is already Disabled/Stopped must NOT clobber original Auto backup!
    svcs.services.get_mut("GCUBridge").unwrap().state = ServiceRunState::Stopped;
    svcs.services.get_mut("GCUBridge").unwrap().start_mode = ServiceStartMode::Disabled;
    let status_under_takeover = revolite_core::oem::inspect_oem_status_with_data_dir(
        &dir,
        &FakeProcessScanner::clean(),
        &svcs,
    )
    .unwrap();
    assert_eq!(
        status_under_takeover.assessment,
        revolite_core::oem::OemStateAssessment::TakenOverByRevolite
    );
    let rep2 = execute_oem_takeover(
        &dir,
        &FakeProcessScanner::clean(),
        &svcs,
        &ctrl,
        TakeoverOptions::default(),
    )
    .unwrap();
    assert!(rep2.reused_existing_backup);
    let saved: OemTakeoverBackup = load_json_optional(&backup_file_path(&dir))
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.services[0].original_start_mode,
        ServiceStartMode::Auto
    );
    assert_eq!(saved.services[0].original_state, ServiceRunState::Running);

    // 4. Restore puts GCUBridge back to Auto + Running and deletes backup
    let restore_ctrl = FakeOemController::new();
    let res = execute_oem_restore(&dir, &svcs, &restore_ctrl, RestoreOptions::default()).unwrap();
    assert!(!res.dry_run);
    assert_eq!(
        restore_ctrl.actions(),
        vec!["set_start_mode:GCUBridge:Auto", "start_service:GCUBridge"]
    );
    assert!(!backup_file_path(&dir).exists());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oem_takeover_handles_legacy_openrevo_provenance_and_opt_in_stop_and_force_auto() {
    let dir = temp_data_dir("legacy_provenance");
    let procs = FakeProcessScanner {
        self_pid: 9999,
        procs: vec![
            ProcessInfo {
                pid: 14200,
                name: "open-revo.exe".into(),
            },
            ProcessInfo {
                pid: 16736,
                name: "open-revo.exe".into(),
            },
        ],
    };
    let mut svcs = FakeServiceInspector::clean_mechrevo(); // GCUBridge is already Stopped/Manual!
    svcs.tasks.insert(
        "OpenRevo".into(),
        ScheduledTaskInfo {
            name: "OpenRevo".into(),
            exists: true,
            state: "running".into(),
        },
    );

    // Default takeover without --include-legacy-openrevo does NOT kill open-revo.exe
    let ctrl1 = FakeOemController::new();
    let r1 = execute_oem_takeover(&dir, &procs, &svcs, &ctrl1, TakeoverOptions::default()).unwrap();
    assert!(r1.notes.iter().any(|n| n.contains("GCUBridge")));
    assert!(r1
        .notes
        .iter()
        .any(|n| n.contains("--include-legacy-openrevo")));
    assert_eq!(ctrl1.actions(), vec!["set_start_mode:GCUBridge:Disabled"]);

    // Now re-run with --include-legacy-openrevo: reuses backup, disables \OpenRevo task, stops open-revo.exe
    let ctrl2 = FakeOemController::new();
    let r2 = execute_oem_takeover(
        &dir,
        &procs,
        &svcs,
        &ctrl2,
        TakeoverOptions {
            dry_run: false,
            include_legacy_openrevo: true,
        },
    )
    .unwrap();
    assert!(r2.reused_existing_backup);
    assert!(ctrl2
        .actions()
        .contains(&"set_task:OpenRevo:false".to_string()));
    assert!(ctrl2
        .actions()
        .contains(&"terminate_process:open-revo.exe:14200".to_string()));
    assert!(ctrl2
        .actions()
        .contains(&"terminate_process:open-revo.exe:16736".to_string()));

    // Default restore restores GCUBridge to Manual (not Started) + re-enables \OpenRevo task
    let restore_ctrl = FakeOemController::new();
    execute_oem_restore(&dir, &svcs, &restore_ctrl, RestoreOptions::default()).unwrap();
    assert_eq!(
        restore_ctrl.actions(),
        vec!["set_start_mode:GCUBridge:Manual", "set_task:OpenRevo:true"]
    );

    // Explicit --force-oem-auto without backup restores GCUBridge to Auto + Running
    let force_ctrl = FakeOemController::new();
    execute_oem_restore(
        &dir,
        &svcs,
        &force_ctrl,
        RestoreOptions {
            dry_run: false,
            force_oem_auto: true,
        },
    )
    .unwrap();
    assert_eq!(
        force_ctrl.actions(),
        vec!["set_start_mode:GCUBridge:Auto", "start_service:GCUBridge"]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oem_takeover_rolls_back_on_partial_failure_and_restore_retains_backup_on_error() {
    let dir = temp_data_dir("rollback_safety");
    let procs = FakeProcessScanner::clean();
    let mut svcs = FakeServiceInspector::clean_mechrevo();
    svcs.services.insert(
        "GCUBridge".into(),
        ServiceStatusInfo {
            name: "GCUBridge".into(),
            state: ServiceRunState::Running,
            start_mode: ServiceStartMode::Auto,
            binary_path: None,
        },
    );

    // Inject stop_service failure after set_start_mode succeeds -> must roll back start mode & remove fresh backup!
    let ctrl_fail = FakeOemController::new();
    ctrl_fail.set_fail_stop_service(Some("GCUBridge"));
    assert!(
        execute_oem_takeover(&dir, &procs, &svcs, &ctrl_fail, TakeoverOptions::default()).is_err()
    );
    assert_eq!(
        ctrl_fail.actions(),
        vec![
            "set_start_mode:GCUBridge:Disabled",
            "set_start_mode:GCUBridge:Auto", // rolled back!
        ]
    );
    assert!(!backup_file_path(&dir).exists());

    // Now succeed takeover, then fail start_service during restore -> backup MUST remain on disk for retry!
    let ctrl_ok = FakeOemController::new();
    execute_oem_takeover(&dir, &procs, &svcs, &ctrl_ok, TakeoverOptions::default()).unwrap();
    assert!(backup_file_path(&dir).exists());

    let restore_fail = FakeOemController::new();
    restore_fail.set_fail_start_service(Some("GCUBridge"));
    assert!(execute_oem_restore(&dir, &svcs, &restore_fail, RestoreOptions::default()).is_err());
    assert!(
        backup_file_path(&dir).exists(),
        "backup must be preserved when restore fails partway"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oem_takeover_rescans_processes_after_stop_service_to_skip_already_exited_service_exe() {
    use revolite_core::traits::ProcessScanner;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    struct DisappearingBridgeScanner {
        stopped: Arc<AtomicBool>,
    }

    impl ProcessScanner for DisappearingBridgeScanner {
        fn current_pid(&self) -> u32 {
            9999
        }
        fn running_processes(&self) -> revolite_core::error::Result<Vec<ProcessInfo>> {
            if self.stopped.load(Ordering::SeqCst) {
                Ok(vec![ProcessInfo {
                    pid: 4002,
                    name: "ControlCenterU.exe".into(),
                }])
            } else {
                Ok(vec![
                    ProcessInfo {
                        pid: 20404,
                        name: "GCUBridge.exe".into(),
                    },
                    ProcessInfo {
                        pid: 4002,
                        name: "ControlCenterU.exe".into(),
                    },
                ])
            }
        }
    }

    struct StopAwareCtrl {
        inner: FakeOemController,
        stopped: Arc<AtomicBool>,
    }

    impl OemSystemController for StopAwareCtrl {
        fn stop_service(&self, name: &str) -> revolite_core::error::Result<()> {
            self.inner.stop_service(name)?;
            self.stopped.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn start_service(&self, name: &str) -> revolite_core::error::Result<()> {
            self.inner.start_service(name)
        }
        fn set_service_start_mode(
            &self,
            name: &str,
            mode: ServiceStartMode,
        ) -> revolite_core::error::Result<()> {
            self.inner.set_service_start_mode(name, mode)
        }
        fn terminate_process(
            &self,
            pid: u32,
            expected_name: &str,
        ) -> revolite_core::error::Result<()> {
            self.inner.terminate_process(pid, expected_name)
        }
        fn set_scheduled_task_enabled(
            &self,
            name: &str,
            enabled: bool,
        ) -> revolite_core::error::Result<()> {
            self.inner.set_scheduled_task_enabled(name, enabled)
        }
    }

    let dir = temp_data_dir("rescan_after_stop");
    let stopped = Arc::new(AtomicBool::new(false));
    let procs = DisappearingBridgeScanner {
        stopped: Arc::clone(&stopped),
    };
    let mut svcs = FakeServiceInspector::clean_mechrevo();
    svcs.services.insert(
        "GCUBridge".into(),
        ServiceStatusInfo {
            name: "GCUBridge".into(),
            state: ServiceRunState::Running,
            start_mode: ServiceStartMode::Auto,
            binary_path: None,
        },
    );
    let ctrl = StopAwareCtrl {
        inner: FakeOemController::new(),
        stopped,
    };

    execute_oem_takeover(&dir, &procs, &svcs, &ctrl, TakeoverOptions::default())
        .expect("takeover must skip GCUBridge.exe after SCM already stopped it");

    assert_eq!(
        ctrl.inner.actions(),
        vec![
            "set_start_mode:GCUBridge:Disabled",
            "stop_service:GCUBridge",
            "terminate_process:ControlCenterU.exe:4002",
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}
