//! Comprehensive L1 offline safety, regression, concurrency, rollback, telemetry,
//! snapshot/diff, OEM status, and atomic config test suite.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use revolite_core::config::{atomic_write, load_json_optional, save_json_atomic};
use revolite_core::error::{RevoError, SafetyViolation};
use revolite_core::fakes::{
    FakeEcBus, FakeNvramReader, FakeProcessScanner, FakeServiceInspector, FakeSystemIdentityReader,
    FakeTelemetry, FakeWmiTransport,
};
use revolite_core::oem::{inspect_oem_status, resolve_data_dir, OemStateAssessment};
use revolite_core::platform::{probe_platform, PlatformTier};
use revolite_core::safety::{validate_write_op, EcWriteOp, SafeEcController, WriteGuardPolicy};
use revolite_core::snapshot::{capture_ec_snapshot, diff_snapshots, SnapshotOptions};
use revolite_core::spec::{ec, mask, CMD_SUBMODE_SILENT};
use revolite_core::telemetry::{
    collect_system_status, decode_ec_mode, decode_fan_rpm, InferredMode, QueryCache, RawModeRegs,
};
use revolite_core::traits::{
    GpuStatus, ProcessInfo, ScheduledTaskInfo, ServiceRunState, ServiceStartMode,
    ServiceStatusInfo, SystemIdentity,
};

fn admitted_probe() -> revolite_core::platform::PlatformProbeReport {
    let ec = FakeEcBus::mechrevo_yaoshi_xxaf55();
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let nvram = FakeNvramReader::with_ap_version(25);
    let id = FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55();
    probe_platform(&ec, &wmi, &nvram, &id)
}

// =========================================================================
// 1. Platform Probe & Dual-Lock Write Admission
// =========================================================================

#[test]
fn probe_admits_verified_mechrevo_yaoshi_xxaf55() {
    let report = admitted_probe();
    assert_eq!(report.tier, PlatformTier::Blackwell50Series);
    assert_eq!(
        report.matched_profile.as_deref(),
        Some("mechrevo-yaoshi-xxaf55")
    );
    assert!(report.write_admitted);
    assert!(report.admission_reasons.is_empty());
    assert!(report.wmi.turbo_submode_supported);
    assert_eq!(report.ec.project_id, Some(26));
    assert_eq!(report.ec.ap_exist, Some(true));
}

#[test]
fn probe_rejects_old_ap_version_for_writes() {
    let ec = FakeEcBus::mechrevo_yaoshi_xxaf55();
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let nvram = FakeNvramReader::with_ap_version(24);
    let id = FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55();

    let report = probe_platform(&ec, &wmi, &nvram, &id);
    assert_eq!(report.tier, PlatformTier::Unsupported);
    assert!(!report.write_admitted);
    assert!(report
        .admission_reasons
        .iter()
        .any(|r| r.contains("APVersion=24")));
}

#[test]
fn probe_handles_missing_admin_privilege_gracefully_and_blocks_writes() {
    let ec = FakeEcBus::mechrevo_yaoshi_xxaf55();
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let nvram = FakeNvramReader::privilege_denied();
    let id = FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55();

    let report = probe_platform(&ec, &wmi, &nvram, &id);
    assert!(!report.nvram.available);
    assert!(report
        .nvram
        .error
        .as_deref()
        .unwrap_or("")
        .contains("privilege_required"));
    // Still detects 50-series tier from OEM registry for read-only display,
    // but STRICTLY refuses write admission without verified NVRAM APVersion!
    assert_eq!(report.tier, PlatformTier::Blackwell50Series);
    assert!(!report.write_admitted);
}

#[test]
fn probe_rejects_unknown_machine_or_mismatched_bios_project_id() {
    let ec = FakeEcBus::mechrevo_yaoshi_xxaf55();
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let nvram = FakeNvramReader::with_ap_version(25);

    let mut wrong_bios_pid = FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55();
    wrong_bios_pid.identity.bios_project_id = Some("TRX1".to_string());
    let report = probe_platform(&ec, &wmi, &nvram, &wrong_bios_pid);
    assert!(!report.write_admitted);
    assert!(report.matched_profile.is_none());

    let mut missing_bios_pid = FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55();
    missing_bios_pid.identity.bios_project_id = None;
    let report2 = probe_platform(&ec, &wmi, &nvram, &missing_bios_pid);
    assert!(!report2.write_admitted);

    let wrong_ec_pid = FakeEcBus::mechrevo_yaoshi_xxaf55();
    wrong_ec_pid.set_reg(ec::ADDR_PROJECT_ID, 99);
    let report3 = probe_platform(
        &wrong_ec_pid,
        &wmi,
        &nvram,
        &FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55(),
    );
    assert!(!report3.write_admitted);
}

#[test]
fn probe_blocks_writes_when_acpi_driver_unavailable() {
    let ec = FakeEcBus::new(false);
    let wmi = FakeWmiTransport::unavailable();
    let nvram = FakeNvramReader::with_ap_version(25);
    let id = FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55();

    let report = probe_platform(&ec, &wmi, &nvram, &id);
    assert!(!report.ec.acpi_driver_available);
    assert!(!report.write_admitted);
}

// =========================================================================
// 2. Static EC Write Allowlist & Bitmask Enforcement
// =========================================================================

#[test]
fn allowlist_blocks_all_non_mvp_and_high_risk_addresses() {
    let forbidden = [
        ec::ADDR_PROJECT_ID,
        ec::ADDR_OFFICE_PL1,
        ec::ADDR_BALANCE_PL1,
        ec::ADDR_TURBO_PL1,
        ec::ADDR_DB_CTRL2,
        ec::ADDR_DB_FLAG2,
        ec::ADDR_DB_WATTS2,
        ec::ADDR_WATER_COOLER_FLAG,
        ec::ADDR_BATTERY_LIMIT_UP,
        ec::ADDR_BATTERY_PLATFORM_OVERRIDE,
        ec::ADDR_MAIN_FAN_RPM_B1,
        ec::RAMFAN_START - 1,
        ec::RAMFAN_END + 1,
        0x0000,
        0xFFFF,
    ];
    for addr in forbidden {
        let op = EcWriteOp::new(addr, 0x01, 0x01, "forbidden test");
        let res = validate_write_op(&op);
        assert!(
            matches!(res, Err(SafetyViolation::AddressNotAllowlisted { addr: a, .. }) if a == addr),
            "expected AddressNotAllowlisted for 0x{addr:04X}, got {res:?}"
        );
    }
}

#[test]
fn allowlist_blocks_zero_mask_and_protected_neighbor_bits() {
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(ec::ADDR_MODE_INDEX, 0x00, 0x00, "zero")),
        Err(SafetyViolation::InvalidParameter { .. })
    ));

    // MODE_INDEX: mode ops touch [4:1] (0x1E) and EC Shield Logo ops touch [7:5,0] (0xE1);
    // combined allowlist is 0xFF while each write path masks strictly to its own field.
    assert!(validate_write_op(&EcWriteOp::new(
        ec::ADDR_MODE_INDEX,
        mask::MODE_INDEX_BITS,
        0x10,
        "mode bits"
    ))
    .is_ok());
    assert!(validate_write_op(&EcWriteOp::new(
        ec::ADDR_MODE_INDEX,
        mask::MODE_LOGO_CONTROL_BITS,
        0x61,
        "ec shield logo bits"
    ))
    .is_ok());

    // EC Shield Logo RGB channels reject values > 50 (hardware scale 0..=50).
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(ec::ADDR_LOGO_EC_R, 0xFF, 51, "rgb over 50")),
        Err(SafetyViolation::InvalidParameter { .. })
    ));
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(
            ec::ADDR_LOGO_EC_CTRL,
            0x04,
            0x04,
            "protected logo ctrl bit"
        )),
        Err(SafetyViolation::BitmaskNotAllowed {
            addr: ec::ADDR_LOGO_EC_CTRL,
            allowed_mask: 0x12,
            ..
        })
    ));

    // TRIGGER_BYTE: bit 4 (0x10 USB charging) is explicitly allowlisted for v0.3 USB charge toggle
    // (standard mode switches still mask !0x10 to preserve USB charging).
    assert!(validate_write_op(&EcWriteOp::new(
        ec::ADDR_TRIGGER_BYTE,
        mask::TRIGGER_USB_CHARGE_BIT,
        mask::TRIGGER_USB_CHARGE_BIT,
        "usb charge toggle"
    ))
    .is_ok());

    // ADDR_OFFICE_PL2_OR_TURBO_SUBMODE (1845): ONLY bit 0 (0x01) allowed.
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(
            ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE,
            0x02,
            0x02,
            "bit 1"
        )),
        Err(SafetyViolation::BitmaskNotAllowed {
            allowed_mask: 0x01,
            ..
        })
    ));

    // AC_RECOVERY (1830): allows bit 7 (Q-key white) + bit 3 (AC recovery) = 0x88; all other bits protected.
    assert!(validate_write_op(&EcWriteOp::new(ec::ADDR_AC_RECOVERY, 0x08, 0x08, "ac rec")).is_ok());
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(
            ec::ADDR_AC_RECOVERY,
            0x04,
            0x00,
            "other bit"
        )),
        Err(SafetyViolation::BitmaskNotAllowed {
            allowed_mask: 0x88,
            ..
        })
    ));
    // CAMERA_CUTOFF (1831): bit 3 camera cutoff remains strictly protected.
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(ec::ADDR_CAMERA_CUTOFF, 0x08, 0x00, "cam")),
        Err(SafetyViolation::BitmaskNotAllowed { .. })
    ));

    // FAN_ISOLATED (1989 / 0x07C5): bit 7 (0x80 fan isolated) + bits [2:0] (0x07 EC shield logo breathing palette)
    // allowed (0x87); middle bits [6:3] (0x78) remain strictly protected.
    assert!(validate_write_op(&EcWriteOp::new(
        ec::ADDR_FAN_ISOLATED,
        mask::FAN_ISOLATED_ENABLE_BIT,
        0x00,
        "clear isolated fan bit 7"
    ))
    .is_ok());
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(
            ec::ADDR_FAN_ISOLATED,
            0x78,
            0x00,
            "protected mid bits"
        )),
        Err(SafetyViolation::BitmaskNotAllowed {
            addr: ec::ADDR_FAN_ISOLATED,
            allowed_mask: 0x87,
            ..
        })
    ));
}

#[test]
fn rmw_write_preserves_all_protected_neighbor_bits() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);
    let probe = admitted_probe();

    // Baseline: MODE_INDEX = 0x61 (Logo 0x60 + support bit 0x01),
    // TRIGGER_BYTE = 0x10 (USB charge bit 4),
    // SUBMODE (1845) = 0x5A (upper bits 0x5A, bit 0 = 0).
    let ops = [
        EcWriteOp::new(
            ec::ADDR_MODE_INDEX,
            mask::MODE_INDEX_BITS,
            mask::MODE_TURBO_BIT,
            "set turbo mode bit 4 (0x10)",
        ),
        EcWriteOp::pulse(
            ec::ADDR_TRIGGER_BYTE,
            !mask::TRIGGER_USB_CHARGE_BIT,
            0x20,
            "trigger pulse",
        ),
        EcWriteOp::new(
            ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE,
            mask::TURBO_SUBMODE_SILENT_BIT,
            0x01,
            "silent turbo submode",
        ),
    ];

    let report = ctrl
        .execute_transaction(
            &probe,
            WriteGuardPolicy::default(),
            false,
            &ops,
            &[CMD_SUBMODE_SILENT],
        )
        .expect("transaction should succeed");

    assert!(!report.dry_run);
    assert_eq!(report.applied_writes, 3);
    assert_eq!(ec_bus.get_reg(ec::ADDR_MODE_INDEX), 0x71); // 0x61 -> 0x71 (Logo 0x60 + bit0 preserved!)
    assert_eq!(ec_bus.get_reg(ec::ADDR_TRIGGER_BYTE), 0x30); // USB bit 0x10 preserved!
    assert_eq!(ec_bus.get_reg(ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE), 0x5B); // upper 7 bits 0x5A preserved!
    assert_eq!(wmi.exec_log(), vec![CMD_SUBMODE_SILENT]);
}

#[test]
fn pulse_register_skips_readback_and_rollback_while_stateful_regs_stay_verified() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    // Real TongFang EC auto-clears ADDR_TRIGGER_BYTE (0x0767) back to 0x00 within milliseconds.
    ec_bus.set_readback_override(ec::ADDR_TRIGGER_BYTE, 0x00);
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);
    let probe = admitted_probe();

    let ops = [
        EcWriteOp::new(
            ec::ADDR_MODE_INDEX,
            mask::MODE_INDEX_BITS,
            mask::MODE_TURBO_BIT,
            "set turbo mode",
        ),
        EcWriteOp::pulse(
            ec::ADDR_TRIGGER_BYTE,
            !mask::TRIGGER_USB_CHARGE_BIT,
            0x20,
            "self-clearing trigger pulse",
        ),
    ];

    let report = ctrl
        .execute_transaction(&probe, WriteGuardPolicy::default(), false, &ops, &[])
        .expect("self-clearing pulse register must not trigger false readback mismatch");
    assert_eq!(report.applied_writes, 2);
    assert_eq!(ec_bus.get_reg(ec::ADDR_MODE_INDEX), 0x71);

    // If trailing WMI fails, stateful MODE_INDEX rolls back to 0x71->0x61 without re-firing pulse!
    ec_bus.set_reg(ec::ADDR_MODE_INDEX, 0x61);
    wmi.set_fail_exec(true);
    let log_len_before = ec_bus.write_log().len();
    let err = ctrl
        .execute_transaction(
            &probe,
            WriteGuardPolicy::default(),
            false,
            &ops,
            &[CMD_SUBMODE_SILENT],
        )
        .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::WriteFailedRolledBack { .. })
    ));
    assert_eq!(ec_bus.get_reg(ec::ADDR_MODE_INDEX), 0x61);
    let new_writes = &ec_bus.write_log()[log_len_before..];
    // Expected: write MODE_INDEX=0x71, write TRIGGER=0x20, rollback MODE_INDEX=0x61 (no pulse rollback!)
    assert_eq!(
        new_writes,
        &[
            (ec::ADDR_MODE_INDEX, 0x71),
            (ec::ADDR_TRIGGER_BYTE, 0x20),
            (ec::ADDR_MODE_INDEX, 0x61),
        ]
    );
}

// =========================================================================
// 3. Competing Controller Guard
// =========================================================================

#[test]
fn competing_process_or_oem_service_blocks_writes() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let probe = admitted_probe();
    let ops = [EcWriteOp::new(
        ec::ADDR_FAN_BOOST_CLAMP,
        mask::FAN_BOOST_CLAMP_BIT,
        mask::FAN_BOOST_CLAMP_BIT,
        "fan boost on",
    )];

    // Case A: legacy open-revo.exe running
    let procs = FakeProcessScanner {
        self_pid: 9999,
        procs: vec![
            ProcessInfo {
                pid: 9999,
                name: "revolite.exe".into(),
            },
            ProcessInfo {
                pid: 14200,
                name: "open-revo.exe".into(),
            },
        ],
    };
    let svcs = FakeServiceInspector::clean_mechrevo();
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);

    let err = ctrl
        .execute_transaction(&probe, WriteGuardPolicy::default(), false, &ops, &[])
        .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::CompetingControllerActive { ref processes, .. })
            if processes.iter().any(|p| p.contains("open-revo.exe"))
    ));
    assert!(
        ec_bus.write_log().is_empty(),
        "must perform zero writes when blocked"
    );

    // Case B: GCUBridge service running even with empty process list
    let clean_procs = FakeProcessScanner::clean();
    let mut active_svcs = FakeServiceInspector::clean_mechrevo();
    active_svcs.services.get_mut("GCUBridge").unwrap().state = ServiceRunState::Running;
    let ctrl2 = SafeEcController::new(&ec_bus, &wmi, &clean_procs, &active_svcs);

    let err2 = ctrl2
        .execute_transaction(&probe, WriteGuardPolicy::default(), false, &ops, &[])
        .unwrap_err();
    assert!(matches!(
        err2,
        RevoError::Safety(SafetyViolation::CompetingControllerActive { ref services, .. })
            if services.contains(&"GCUBridge".to_string())
    ));
    assert!(ec_bus.write_log().is_empty());
}

// =========================================================================
// 4. Dry-Run, Rollback, Readback Mismatch & Concurrency (Zero Deadlock)
// =========================================================================

#[test]
fn dry_run_plans_changes_with_zero_hardware_writes() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);
    let probe = admitted_probe();

    let ops = [
        EcWriteOp::new(
            ec::ADDR_AP_OEM_BYTE,
            mask::AP_EXIST_BIT,
            0x01,
            "already set (noop)",
        ),
        EcWriteOp::new(
            ec::ADDR_FAN_BOOST_CLAMP,
            mask::FAN_BOOST_CLAMP_BIT,
            mask::FAN_BOOST_CLAMP_BIT,
            "enable fan boost",
        ),
    ];

    let report = ctrl
        .execute_transaction(
            &probe,
            WriteGuardPolicy::default(),
            true,
            &ops,
            &[CMD_SUBMODE_SILENT],
        )
        .expect("dry-run should succeed");

    assert!(report.dry_run);
    assert_eq!(report.applied_writes, 0);
    assert_eq!(report.steps.len(), 2);
    assert!(report.steps[0].noop);
    assert!(!report.steps[1].noop);
    assert_eq!(report.steps[1].before, 0x00);
    assert_eq!(report.steps[1].after, 0x40);
    assert!(ec_bus.write_log().is_empty());
    assert!(wmi.exec_log().is_empty());
}

#[test]
fn partial_ec_write_failure_rolls_back_prior_writes() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    ec_bus.fail_write_on_call(Some(1)); // 1st write succeeds, 2nd fails!
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);
    let probe = admitted_probe();

    let orig_mode = ec_bus.get_reg(ec::ADDR_MODE_INDEX);
    let orig_clamp = ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP);

    let ops = [
        EcWriteOp::new(ec::ADDR_MODE_INDEX, mask::MODE_INDEX_BITS, 0x02, "step 1"),
        EcWriteOp::new(
            ec::ADDR_FAN_BOOST_CLAMP,
            mask::FAN_BOOST_CLAMP_BIT,
            mask::FAN_BOOST_CLAMP_BIT,
            "step 2 fails",
        ),
    ];

    let err = ctrl
        .execute_transaction(&probe, WriteGuardPolicy::default(), false, &ops, &[])
        .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::WriteFailedRolledBack {
            addr: ec::ADDR_FAN_BOOST_CLAMP,
            ..
        })
    ));
    assert_eq!(
        ec_bus.get_reg(ec::ADDR_MODE_INDEX),
        orig_mode,
        "step 1 must be rolled back"
    );
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP), orig_clamp);
}

#[test]
fn wmi_exec_failure_rolls_back_ec_register_changes() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    let wmi = FakeWmiTransport::mechrevo_50_series();
    wmi.set_fail_exec(true);
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);
    let probe = admitted_probe();

    let orig = ec_bus.get_reg(ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE);
    let ops = [EcWriteOp::new(
        ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE,
        mask::TURBO_SUBMODE_SILENT_BIT,
        0x01,
        "set silent bit",
    )];

    let err = ctrl
        .execute_transaction(
            &probe,
            WriteGuardPolicy::default(),
            false,
            &ops,
            &[CMD_SUBMODE_SILENT],
        )
        .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::WriteFailedRolledBack { .. })
    ));
    assert_eq!(
        ec_bus.get_reg(ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE),
        orig,
        "EC submode bit must roll back when WMI fails"
    );
}

#[test]
fn readback_mismatch_triggers_rollback_and_returns_error() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    // Simulate EC silently ignoring/overriding write to FAN_BOOST_CLAMP (always reads back 0x00).
    ec_bus.set_readback_override(ec::ADDR_FAN_BOOST_CLAMP, 0x00);
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);
    let probe = admitted_probe();

    let ops = [
        EcWriteOp::new(ec::ADDR_MODE_INDEX, mask::MODE_INDEX_BITS, 0x02, "mode"),
        EcWriteOp::new(
            ec::ADDR_FAN_BOOST_CLAMP,
            mask::FAN_BOOST_CLAMP_BIT,
            mask::FAN_BOOST_CLAMP_BIT,
            "boost",
        ),
    ];

    let err = ctrl
        .execute_transaction(&probe, WriteGuardPolicy::default(), false, &ops, &[])
        .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::ReadbackMismatch {
            addr: ec::ADDR_FAN_BOOST_CLAMP,
            expected: 0x40,
            actual: 0x00,
            rolled_back: true
        })
    ));
    // Verify MODE_INDEX was also rolled back to 0x61!
    assert_eq!(ec_bus.get_reg(ec::ADDR_MODE_INDEX), 0x61);
}

#[test]
fn rollback_failure_is_explicitly_reported_never_swallowed() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    // Write 0 succeeds (MODE_INDEX), Write 1 fails (FAN_BOOST_CLAMP), then rollback fails because
    // we inject failure on ADDR_MODE_INDEX after initial write? Easier: fail on ADDR_FAN_BOOST_CLAMP
    // only after call 0... Instead inject failure on WMI exec AND fail write on ADDR_MODE_INDEX?
    // Even simpler: fail_write_on_call(Some(1)) fails write #1, then fail_write_on_addr(MODE_INDEX)
    // wouldn't let write #0 succeed; instead use two ops on different addrs where op 0 writes MODE_INDEX
    // and fails on rollback via call index! Wait: call #0 = write MODE_INDEX (ok), call #1 = write CLAMP (fail),
    // call #2 = rollback MODE_INDEX. Let's test via WMI fail + addr failure? No, write #0 needs MODE_INDEX ok.
    // Let's test WMI failure with readback-independent addr failure on a 2nd op:
    // Actually: if `fail_write_on_addr` is set on ADDR_FAN_BOOST_CLAMP, write #0 (MODE_INDEX) ok,
    // write #1 (FAN_BOOST_CLAMP) fails, rollback writes MODE_INDEX (ok). To fail rollback, we set
    // fail_write_on_call(Some(1)) AND WMI fails -> call #0 writes MODE_INDEX (ok), WMI fails -> rollback is call #1 (FAILS)!
    ec_bus.fail_write_on_call(Some(1));
    let wmi = FakeWmiTransport::mechrevo_50_series();
    wmi.set_fail_exec(true);
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);
    let probe = admitted_probe();

    let ops = [EcWriteOp::new(
        ec::ADDR_MODE_INDEX,
        mask::MODE_INDEX_BITS,
        0x02,
        "mode",
    )];

    let err = ctrl
        .execute_transaction(
            &probe,
            WriteGuardPolicy::default(),
            false,
            &ops,
            &[CMD_SUBMODE_SILENT],
        )
        .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::RollbackFailed { .. })
    ));
}

#[test]
fn concurrent_transactions_serialize_without_deadlock() {
    let ec_bus = Arc::new(FakeEcBus::mechrevo_yaoshi_xxaf55());
    let wmi = Arc::new(FakeWmiTransport::mechrevo_50_series());
    let procs = Arc::new(FakeProcessScanner::clean());
    let svcs = Arc::new(FakeServiceInspector::clean_mechrevo());
    let probe = Arc::new(admitted_probe());

    // Leak-free scoped threads borrowing one shared SafeEcController.
    let ctrl = SafeEcController::new(ec_bus.as_ref(), wmi.as_ref(), procs.as_ref(), svcs.as_ref());
    thread::scope(|s| {
        for tid in 0..8u8 {
            let ctrl_ref = &ctrl;
            let probe_ref = &probe;
            s.spawn(move || {
                for i in 0..20u8 {
                    let mode_bits = if (tid + i) % 2 == 0 { 0x02 } else { 0x00 };
                    let boost_bits = if i % 2 == 0 {
                        mask::FAN_BOOST_CLAMP_BIT
                    } else {
                        0x00
                    };
                    let ops = [
                        EcWriteOp::new(ec::ADDR_MODE_INDEX, mask::MODE_INDEX_BITS, mode_bits, "t"),
                        EcWriteOp::new(
                            ec::ADDR_FAN_BOOST_CLAMP,
                            mask::FAN_BOOST_CLAMP_BIT,
                            boost_bits,
                            "b",
                        ),
                    ];
                    ctrl_ref
                        .execute_transaction(
                            probe_ref,
                            WriteGuardPolicy::default(),
                            false,
                            &ops,
                            &[],
                        )
                        .expect("concurrent tx must not deadlock or fail");
                }
            });
        }
    });

    // Protected Logo bits [7:5]=0x60 and bit 0=0x01 must remain completely intact!
    let final_mode = ec_bus.get_reg(ec::ADDR_MODE_INDEX);
    assert_eq!(final_mode & 0xE1, 0x61);
}

// =========================================================================
// 5. EC Snapshot & Bit-Level Diff Engine
// =========================================================================

#[test]
fn snapshot_and_diff_capture_regions_and_bit_changes() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    let id = SystemIdentity {
        manufacturer: "MECHREVO".into(),
        baseboard_product: "YAOSHI Series-XxAF55xx".into(),
        ..Default::default()
    };

    let before = capture_ec_snapshot(
        &ec_bus,
        id.clone(),
        &SnapshotOptions {
            include_ramfan: false,
            label: Some("balance".into()),
        },
    )
    .unwrap();
    // 0x0458..=0x0470 (25) + 0x0700..=0x07FF (256) = 281 registers
    assert_eq!(before.registers.len(), 281);

    let full = capture_ec_snapshot(
        &ec_bus,
        id.clone(),
        &SnapshotOptions {
            include_ramfan: true,
            label: Some("full".into()),
        },
    )
    .unwrap();
    // + 96 RamFan1p5 bytes = 377 registers
    assert_eq!(full.registers.len(), 377);

    // Mutate two registers and capture after
    ec_bus.set_reg(ec::ADDR_MODE_INDEX, 0x63); // 0x61 -> 0x63 (+bit1)
    ec_bus.set_reg(ec::ADDR_FAN_BOOST_CLAMP, 0x50); // 0x00 -> 0x50 (+0x50)
    let after = capture_ec_snapshot(
        &ec_bus,
        id,
        &SnapshotOptions {
            include_ramfan: false,
            label: Some("turbo+boost".into()),
        },
    )
    .unwrap();

    let diffs = diff_snapshots(&before, &after);
    assert_eq!(diffs.len(), 2);

    let boost_diff = diffs
        .iter()
        .find(|d| d.addr == ec::ADDR_FAN_BOOST_CLAMP)
        .unwrap();
    assert_eq!(boost_diff.reg_name.as_deref(), Some("ADDR_FAN_BOOST_CLAMP"));
    assert_eq!(boost_diff.before, 0x00);
    assert_eq!(boost_diff.after, 0x50);
    assert_eq!(boost_diff.bits_set, 0x50);
    assert_eq!(boost_diff.bits_cleared, 0x00);

    let mode_diff = diffs
        .iter()
        .find(|d| d.addr == ec::ADDR_MODE_INDEX)
        .unwrap();
    assert_eq!(mode_diff.before, 0x61);
    assert_eq!(mode_diff.after, 0x63);
    assert_eq!(mode_diff.xor_mask, 0x02);
}

// =========================================================================
// 6. Telemetry Decoding, D3Cold Safety & QueryCache
// =========================================================================

#[test]
fn fan_rpm_decoding_clamps_noise_floor_and_flags_invalid_sentinels() {
    let normal = decode_fan_rpm(0x09, 0x60);
    assert!(normal.valid);
    assert_eq!(normal.rpm, 2400);

    let noise = decode_fan_rpm(0x00, 149);
    assert!(noise.valid);
    assert_eq!(noise.raw_rpm, 149);
    assert_eq!(noise.rpm, 0);

    let threshold = decode_fan_rpm(0x00, 150);
    assert!(threshold.valid);
    assert_eq!(threshold.rpm, 150);

    let sentinel = decode_fan_rpm(0xFF, 0xFF);
    assert!(!sentinel.valid);
    assert_eq!(sentinel.rpm, 0);
}

#[test]
fn ec_mode_decoding_distinguishes_all_standard_and_custom_modes() {
    let balance = decode_ec_mode(RawModeRegs {
        ap_oem_byte: 0x01,
        mode_index: 0x61,
        ..Default::default()
    });
    assert_eq!(balance.inferred_mode, InferredMode::Balance);

    let office = decode_ec_mode(RawModeRegs {
        ap_oem_byte: 0x01,
        mode_index: 0x61,
        trigger_byte: 0x28,
        fan_boost_clamp: 0xA0,
        ..Default::default()
    });
    assert_eq!(office.inferred_mode, InferredMode::Office);

    let turbo = decode_ec_mode(RawModeRegs {
        ap_oem_byte: 0x81,
        mode_index: 0x71, // real 50-series Turbo: bit 4 (0x10) + Logo 0x60 + bit 0
        fan_boost_clamp: 0x50,
        status_byte: 0x04,
        turbo_submode_byte: 0x2D,
        ..Default::default()
    });
    assert_eq!(turbo.inferred_mode, InferredMode::Turbo);
    assert!(turbo.fan_boost_clamp);
    assert!(turbo.fan_boost_status);
    assert!(turbo.turbo_submode_bit0);

    // Turbo detected from ADDR_MODE_INDEX bit 4 even if clamp is 0x00
    let turbo_from_index_only = decode_ec_mode(RawModeRegs {
        ap_oem_byte: 0x81,
        mode_index: 0x71,
        fan_boost_clamp: 0x00,
        ..Default::default()
    });
    assert_eq!(turbo_from_index_only.inferred_mode, InferredMode::Turbo);

    let custom = decode_ec_mode(RawModeRegs {
        ap_oem_byte: 0x01,
        custom_mode: 0x01,
        ..Default::default()
    });
    assert_eq!(custom.inferred_mode, InferredMode::Custom);
}

#[test]
fn telemetry_collects_active_and_sleeping_d3_gpu_cleanly() {
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    let mut tel = FakeTelemetry::active_5070ti();
    let active_report = collect_system_status(&ec_bus, &tel, &tel);
    assert!(active_report.ec_available);
    assert_eq!(active_report.cpu_fan.unwrap().rpm, 2400);
    assert_eq!(active_report.gpu_fan.unwrap().rpm, 2100);
    assert!(matches!(active_report.gpu, GpuStatus::Active { .. }));

    tel.gpu = GpuStatus::SleepingD3 {
        adapter_name: Some("NVIDIA GeForce RTX 5070 Ti Laptop GPU".into()),
    };
    let sleeping_report = collect_system_status(&ec_bus, &tel, &tel);
    assert!(matches!(sleeping_report.gpu, GpuStatus::SleepingD3 { .. }));
    assert!(sleeping_report.warnings.is_empty());
}

#[test]
fn query_cache_reuses_value_within_ttl_and_refreshes_on_invalidate() {
    let cache = QueryCache::new(Duration::from_secs(60));
    let mut calls = 0u32;
    let v1 = cache.get_or_refresh(|| {
        calls += 1;
        42u32
    });
    let v2 = cache.get_or_refresh(|| {
        calls += 1;
        99u32
    });
    assert_eq!((v1, v2, calls), (42, 42, 1));

    cache.invalidate();
    let v3 = cache.get_or_refresh(|| {
        calls += 1;
        99u32
    });
    assert_eq!((v3, calls), (99, 2));
}

// =========================================================================
// 7. OEM Status Inspection & Data Directory Isolation
// =========================================================================

#[test]
fn oem_status_detects_legacy_openrevo_takeover_provenance() {
    let procs = FakeProcessScanner {
        self_pid: 9999,
        procs: vec![
            ProcessInfo {
                pid: 9999,
                name: "revolite.exe".into(),
            },
            ProcessInfo {
                pid: 14200,
                name: "open-revo.exe".into(),
            },
        ],
    };
    let mut svcs = FakeServiceInspector::clean_mechrevo();
    svcs.tasks.insert(
        "OpenRevo".into(),
        ScheduledTaskInfo {
            name: "OpenRevo".into(),
            exists: true,
            state: "Running".into(),
        },
    );

    let report = inspect_oem_status(&procs, &svcs).unwrap();
    assert_eq!(
        report.assessment,
        OemStateAssessment::TakenOverByLegacyOpenRevo
    );
    assert!(report.write_blocked_by_conflict);
    assert!(report.notes.iter().any(|n| n.contains("GCUBridge")));
    assert!(report.data_dir.ends_with("revolite"));
    assert!(!report.data_dir.to_ascii_lowercase().contains("openrevo"));
}

#[test]
fn oem_status_detects_mixed_conflict_and_stopped_kernel_driver() {
    let procs = FakeProcessScanner {
        self_pid: 9999,
        procs: vec![
            ProcessInfo {
                pid: 14200,
                name: "open-revo.exe".into(),
            },
            ProcessInfo {
                pid: 5000,
                name: "ControlCenterU.exe".into(),
            },
        ],
    };
    let mut svcs = FakeServiceInspector::clean_mechrevo();
    svcs.services.insert(
        "UWACPIDriver".into(),
        ServiceStatusInfo {
            name: "UWACPIDriver".into(),
            state: ServiceRunState::Stopped,
            start_mode: ServiceStartMode::Manual,
            binary_path: None,
        },
    );

    let report = inspect_oem_status(&procs, &svcs).unwrap();
    assert_eq!(report.assessment, OemStateAssessment::MixedConflict);
    assert!(report.notes.iter().any(|n| n.contains("UWACPIDriver")));
    assert!(resolve_data_dir().ends_with("revolite"));
}

// =========================================================================
// 8. Atomic Config / Snapshot File I/O
// =========================================================================

#[test]
fn atomic_config_write_is_clean_and_rejects_corrupt_json() {
    let dir = std::env::temp_dir().join(format!("revolite_cfg_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("nested").join("state.json");

    // Missing file returns Ok(None)
    assert!(load_json_optional::<serde_json::Value>(&file)
        .unwrap()
        .is_none());

    // Atomic save creates parent dir and leaves no temp artifacts
    let payload = serde_json::json!({"mode": "balance", "version": 1});
    save_json_atomic(&file, &payload).unwrap();
    let loaded: serde_json::Value = load_json_optional(&file).unwrap().unwrap();
    assert_eq!(loaded, payload);

    // Overwrite atomically
    let payload2 = serde_json::json!({"mode": "turbo", "version": 2});
    save_json_atomic(&file, &payload2).unwrap();
    let loaded2: serde_json::Value = load_json_optional(&file).unwrap().unwrap();
    assert_eq!(loaded2, payload2);

    let entries: Vec<_> = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(entries, vec!["state.json"]);

    // Corrupt JSON returns error cleanly
    atomic_write(&file, b"{corrupt json").unwrap();
    assert!(load_json_optional::<serde_json::Value>(&file).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

// =========================================================================
// 9. L2 Offline Replay Against Real Captured MECHREVO YAOSHI XxAF55xx Snapshot
// =========================================================================

#[test]
fn l2_replay_real_mechrevo_yaoshi_xxaf55_baseline_and_watch_transitions() {
    let raw_json = include_str!("fixtures/mechrevo_yaoshi_xxaf55_baseline.json");
    let snap: revolite_core::snapshot::EcSnapshot =
        serde_json::from_str(raw_json).expect("baseline fixture must deserialize");

    assert_eq!(snap.identity.manufacturer, "MECHREVO");
    assert_eq!(snap.identity.baseboard_product, "YAOSHI Series-XxAF55xx");
    assert_eq!(snap.identity.bios_project_id.as_deref(), Some("IDY"));
    assert_eq!(snap.registers.len(), 377);

    let reg = |addr: u16| {
        *snap
            .registers
            .get(&addr)
            .expect("register present in snapshot")
    };

    // Verify real tachometer decoding matches captured bytes ([11, 225] = 3041, [5, 165] = 1445)
    let cpu_fan = decode_fan_rpm(reg(ec::ADDR_MAIN_FAN_RPM_B1), reg(ec::ADDR_MAIN_FAN_RPM_B2));
    let gpu_fan = decode_fan_rpm(
        reg(ec::ADDR_SECOND_FAN_RPM_B1),
        reg(ec::ADDR_SECOND_FAN_RPM_B2),
    );
    assert!(cpu_fan.valid && cpu_fan.rpm == 3041);
    assert!(gpu_fan.valid && gpu_fan.rpm == 1445);

    // Baseline was captured in Custom mode (0x0706=0x41, 0x07AB=0x71, 0x0751=0xB0, 0x0735=0x2D)
    let base_regs = RawModeRegs {
        ap_oem_byte: reg(ec::ADDR_AP_OEM_BYTE),
        mode_index: reg(ec::ADDR_MODE_INDEX),
        trigger_byte: reg(ec::ADDR_TRIGGER_BYTE),
        status_byte: reg(ec::ADDR_STATUS_BYTE),
        fan_boost_clamp: reg(ec::ADDR_FAN_BOOST_CLAMP),
        turbo_trigger: reg(ec::ADDR_TURBO_TRIGGER),
        turbo_submode_byte: reg(ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE),
        custom_mode: reg(ec::ADDR_CUSTOM_MODE),
    };
    let decoded_base = decode_ec_mode(base_regs);
    assert_eq!(decoded_base.inferred_mode, InferredMode::Custom);
    assert!(decoded_base.ap_exist);
    assert!(!decoded_base.fan_boost_clamp);

    // Replay real observed Office state from watch.txt (+2081 ms settled): 0x0706=0x40, 0x07AB=0x61, 0x0751=0xA0
    let office = decode_ec_mode(RawModeRegs {
        custom_mode: 0x40,
        mode_index: 0x61,
        fan_boost_clamp: 0xA0,
        trigger_byte: 0x00,
        ..base_regs
    });
    assert_eq!(office.inferred_mode, InferredMode::Office);

    // Replay real observed Balance state (+5760 ms settled): 0x07AB=0x61, 0x0751=0x00
    let balance = decode_ec_mode(RawModeRegs {
        custom_mode: 0x40,
        mode_index: 0x61,
        fan_boost_clamp: 0x00,
        trigger_byte: 0x00,
        ..base_regs
    });
    assert_eq!(balance.inferred_mode, InferredMode::Balance);

    // Replay real observed Turbo Extreme (+11543 ms): 0x07AB=0x71, 0x0751=0x10, 0x0735=0x2C
    let turbo_extreme = decode_ec_mode(RawModeRegs {
        custom_mode: 0x40,
        mode_index: 0x71,
        fan_boost_clamp: 0x10,
        turbo_submode_byte: 0x2C,
        ..base_regs
    });
    assert_eq!(turbo_extreme.inferred_mode, InferredMode::Turbo);
    assert!(!turbo_extreme.turbo_submode_bit0);

    // Replay real observed Turbo Silent (+16804 ms): 0x0735=0x2D
    let turbo_silent = decode_ec_mode(RawModeRegs {
        custom_mode: 0x40,
        mode_index: 0x71,
        fan_boost_clamp: 0x10,
        turbo_submode_byte: 0x2D,
        ..base_regs
    });
    assert_eq!(turbo_silent.inferred_mode, InferredMode::Turbo);
    assert!(turbo_silent.turbo_submode_bit0);

    // Replay real observed FanBoost ON (+21542 ms) & OFF (+27326 ms)
    let boost_on = decode_ec_mode(RawModeRegs {
        custom_mode: 0x40,
        mode_index: 0x71,
        fan_boost_clamp: 0x50,
        status_byte: 0x04,
        ..base_regs
    });
    assert!(boost_on.fan_boost_clamp && boost_on.fan_boost_status);

    let boost_off = decode_ec_mode(RawModeRegs {
        custom_mode: 0x40,
        mode_index: 0x71,
        fan_boost_clamp: 0x10,
        status_byte: 0x00,
        ..base_regs
    });
    assert!(!boost_off.fan_boost_clamp && !boost_off.fan_boost_status);
}
