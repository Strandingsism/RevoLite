//! v0.3 L1/L2 tests for hardware toggles (Win-Lock, USB charge, AC recovery)
//! and AC/Battery profile persistence.

use std::path::PathBuf;

use revolite_core::automation::{
    load_preferences, record_mode_selection, record_refresh_rate_selection, save_preferences,
    ModePreset, PowerSourceKind,
};
use revolite_core::control::{
    apply_ac_recovery, apply_usb_charge, apply_win_lock, read_hardware_toggles, PerformanceMode,
    TurboSubmode,
};
use revolite_core::error::{RevoError, SafetyViolation};
use revolite_core::fakes::{
    FakeEcBus, FakeNvramReader, FakeProcessScanner, FakeServiceInspector, FakeSystemIdentityReader,
    FakeWmiTransport,
};
use revolite_core::platform::probe_platform;
use revolite_core::safety::{SafeEcController, WriteGuardPolicy};
use revolite_core::spec::{ec, mask};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("revolite_v03_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn win_lock_is_idempotent_and_preserves_usb_charge_bit() {
    let ec = FakeEcBus::mechrevo_yaoshi_xxaf55();
    ec.set_reg(ec::ADDR_STATUS_BYTE, 0x00); // WinLock OFF
    ec.set_reg(ec::ADDR_TRIGGER_BYTE, mask::TRIGGER_USB_CHARGE_BIT); // USB charge ON
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let probe = probe_platform(
        &ec,
        &wmi,
        &FakeNvramReader::with_ap_version(25),
        &FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55(),
    );
    let ctrl = SafeEcController::new(&ec, &wmi, &procs, &svcs);

    // Already OFF -> requesting OFF is a strict no-op (zero writes!).
    let noop = apply_win_lock(&ctrl, &probe, WriteGuardPolicy::default(), false, false).unwrap();
    assert_eq!(noop.applied_writes, 0);

    // Request ON -> pulses bit 0 while keeping bit 4 (USB charge) intact.
    let on = apply_win_lock(&ctrl, &probe, WriteGuardPolicy::default(), false, true).unwrap();
    assert_eq!(on.applied_writes, 1);
    assert_eq!(
        ec.get_reg(ec::ADDR_TRIGGER_BYTE),
        mask::TRIGGER_USB_CHARGE_BIT | mask::TRIGGER_WINLOCK_BIT
    );
}

#[test]
fn usb_charge_and_ac_recovery_modify_only_target_bits_and_gate_unsupported() {
    let ec = FakeEcBus::mechrevo_yaoshi_xxaf55();
    ec.set_reg(ec::ADDR_TRIGGER_BYTE, 0x00);
    ec.set_reg(ec::ADDR_AC_RECOVERY, mask::QKEY_WHITE_AC_RECOVERY_BIT); // bit 7 ON, bit 3 OFF
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let mut probe = probe_platform(
        &ec,
        &wmi,
        &FakeNvramReader::with_ap_version(25),
        &FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55(),
    );
    let ctrl = SafeEcController::new(&ec, &wmi, &procs, &svcs);

    // Toggle USB charge ON -> OFF
    apply_usb_charge(&ctrl, &probe, WriteGuardPolicy::default(), false, true).unwrap();
    assert_eq!(
        ec.get_reg(ec::ADDR_TRIGGER_BYTE),
        mask::TRIGGER_USB_CHARGE_BIT
    );
    apply_usb_charge(&ctrl, &probe, WriteGuardPolicy::default(), false, false).unwrap();
    assert_eq!(ec.get_reg(ec::ADDR_TRIGGER_BYTE), 0x00);

    // Toggle AC recovery ON -> bit 7 preserved (0x80 -> 0x88), then OFF (0x88 -> 0x80)
    apply_ac_recovery(&ctrl, &probe, WriteGuardPolicy::default(), false, true).unwrap();
    assert_eq!(
        ec.get_reg(ec::ADDR_AC_RECOVERY),
        mask::QKEY_WHITE_AC_RECOVERY_BIT | mask::AC_RECOVERY_BIT
    );
    let toggles = read_hardware_toggles(&ec, &probe).unwrap();
    assert!(toggles.ac_recovery);
    assert!(toggles.ac_recovery_supported);
    assert!(toggles.win_lock_supported);
    assert!(toggles.usb_charge_supported);

    apply_ac_recovery(&ctrl, &probe, WriteGuardPolicy::default(), false, false).unwrap();
    assert_eq!(
        ec.get_reg(ec::ADDR_AC_RECOVERY),
        mask::QKEY_WHITE_AC_RECOVERY_BIT
    );

    // Unsupported platform gate rejects AC recovery cleanly.
    probe.identity.oem_registry_ac_recovery_support = Some(false);
    let err =
        apply_ac_recovery(&ctrl, &probe, WriteGuardPolicy::default(), false, true).unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::InvalidParameter { .. })
    ));
}

#[test]
fn preferences_round_trip_atomically_across_ac_and_battery_slots() {
    let dir = temp_dir("prefs_roundtrip");
    let mut prefs = load_preferences(&dir);
    assert!(prefs.auto_power_switch);
    assert!(!prefs.notify_on_background_switch);

    record_mode_selection(
        &mut prefs,
        PowerSourceKind::AcFull,
        ModePreset {
            mode: PerformanceMode::Turbo,
            submode: Some(TurboSubmode::Silent),
        },
    );
    record_refresh_rate_selection(&mut prefs, PowerSourceKind::Battery, 60, Some(240));
    record_refresh_rate_selection(&mut prefs, PowerSourceKind::AcFull, 240, Some(240));
    prefs.notify_on_background_switch = true;
    save_preferences(&dir, &prefs).unwrap();

    let reloaded = load_preferences(&dir);
    assert_eq!(reloaded, prefs);
    assert_eq!(reloaded.ac_profile.refresh_hz, None);
    assert_eq!(reloaded.battery_profile.refresh_hz, Some(60));

    let _ = std::fs::remove_dir_all(&dir);
}
