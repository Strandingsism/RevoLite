//! L1 unit tests for v0.2 core modules:
//! - Pure Win32 display refresh-rate validation & switching
//! - Isolated `\RevoLite` autostart validation & lifecycle
//! - CPU temperature sanitization (EC live sensor priority + PDH Kelvin fallback + sentinel rejection)
//! - G-Helper tray popup blur-debounce, hidden-zero-poll, post-write cooldown, and screen clamping

use std::path::Path;
use std::time::{Duration, Instant};

use revolite_core::autostart::{set_autostart, validate_autostart_exe, AUTOSTART_TASK_NAME};
use revolite_core::display::{apply_display_brightness, apply_refresh_rate};
use revolite_core::error::{RevoError, SafetyViolation};
use revolite_core::fakes::{
    FakeAutostartManager, FakeBrightnessManager, FakeDisplayManager, FakeEcBus, FakeTelemetry,
};
use revolite_core::spec::ec;
use revolite_core::telemetry::{collect_system_status, decode_pdh_kelvin_temp, sanitize_cpu_temp};
use revolite_core::traits::BrightnessManager;
use revolite_core::tray_state::{compute_tray_popup_position, TrayPopupState, TrayToggleAction};

#[test]
fn display_refresh_rate_switches_supported_and_rejects_unsupported() {
    let disp = FakeDisplayManager::yaoshi_240hz();

    // No-op when already at 240Hz
    let same = apply_refresh_rate(&disp, 240).unwrap();
    assert_eq!(same.current_hz, 240);
    assert!(disp.set_log().is_empty());

    // Valid switch 240 -> 60 -> 240
    let low = apply_refresh_rate(&disp, 60).unwrap();
    assert_eq!(low.current_hz, 60);
    let high = apply_refresh_rate(&disp, 240).unwrap();
    assert_eq!(high.current_hz, 240);
    assert_eq!(disp.set_log(), vec![60, 240]);

    // Unsupported refresh rate rejected cleanly
    let err = apply_refresh_rate(&disp, 144).unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::InvalidParameter { .. })
    ));
    assert_eq!(disp.set_log(), vec![60, 240]);
}

#[test]
fn autostart_validates_absolute_path_and_toggles_cleanly() {
    assert!(validate_autostart_exe(Path::new("relative.exe")).is_err());

    let mgr = FakeAutostartManager::new();
    let exe = Path::new(if cfg!(windows) {
        r"C:\Program Files\RevoLite\RevoLite.exe"
    } else {
        "/opt/revolite/RevoLite.exe"
    });

    let on = set_autostart(&mgr, true, exe).unwrap();
    assert_eq!(on.task_name, AUTOSTART_TASK_NAME);
    assert!(on.enabled);
    assert_eq!(on.executable_path.as_deref(), Some(exe.to_str().unwrap()));

    let off = set_autostart(&mgr, false, exe).unwrap();
    assert!(!off.enabled);
    assert!(off.executable_path.is_none());
}

#[test]
fn cpu_temp_sanitizes_ec_and_pdh_and_never_fakes_invalid_values() {
    assert_eq!(sanitize_cpu_temp(0), None);
    assert_eq!(sanitize_cpu_temp(19), None);
    assert_eq!(sanitize_cpu_temp(58), Some(58));
    assert_eq!(sanitize_cpu_temp(116), None);

    // Real observed PDH Kelvin reading on YAOSHI XxAF55xx: 331.0 K -> 58 C
    assert_eq!(decode_pdh_kelvin_temp(331.0), Some(58));
    assert_eq!(decode_pdh_kelvin_temp(0.0), None);
    assert_eq!(decode_pdh_kelvin_temp(f64::NAN), None);

    // EC live thermal register (0x0701) takes priority when plausible
    let ec_bus = FakeEcBus::mechrevo_yaoshi_xxaf55();
    ec_bus.set_reg(ec::ADDR_LIVE_TEMP_1, 63);
    let mut tel = FakeTelemetry::active_5070ti();
    tel.cpu.temp_c = Some(58);
    let rep = collect_system_status(&ec_bus, &tel, &tel);
    assert_eq!(rep.cpu.temp_c, Some(63));

    // When EC temp is invalid (0), falls back to sanitized PDH reading (58)
    ec_bus.set_reg(ec::ADDR_LIVE_TEMP_1, 0);
    let rep2 = collect_system_status(&ec_bus, &tel, &tel);
    assert_eq!(rep2.cpu.temp_c, Some(58));

    // When both are unavailable/invalid, returns None (never a hardcoded fake 50C)
    tel.cpu.temp_c = Some(255);
    let rep3 = collect_system_status(&ec_bus, &tel, &tel);
    assert_eq!(rep3.cpu.temp_c, None);
}

#[test]
fn tray_popup_enforces_blur_debounce_zero_poll_when_hidden_and_write_cooldown() {
    let t0 = Instant::now();
    let mut state = TrayPopupState::new(Duration::from_millis(250), Duration::from_millis(1200));

    // Starts hidden: zero polling!
    assert!(!state.is_visible());
    assert!(!state.should_poll(t0));

    // Left-click tray icon -> shows window and enables polling
    assert_eq!(state.on_tray_left_click(t0), TrayToggleAction::Show);
    assert!(state.is_visible());
    assert!(state.should_poll(t0));

    // Post-write cooldown suspends polling briefly, then resumes
    state.mark_ec_write(t0 + Duration::from_millis(100));
    assert!(!state.should_poll(t0 + Duration::from_millis(500)));
    assert!(state.should_poll(t0 + Duration::from_millis(1400)));

    // Simulate clicking tray icon while visible: Windows fires focus_lost first, then tray click 40ms later
    assert!(state.on_focus_lost(t0 + Duration::from_millis(2000)));
    assert!(!state.is_visible());
    assert!(!state.should_poll(t0 + Duration::from_millis(2010)));
    assert_eq!(
        state.on_tray_left_click(t0 + Duration::from_millis(2040)),
        TrayToggleAction::IgnoreDebounced
    );
    assert!(!state.is_visible());

    // Subsequent click after debounce opens cleanly again
    assert_eq!(
        state.on_tray_left_click(t0 + Duration::from_millis(2500)),
        TrayToggleAction::Show
    );
    assert!(state.is_visible());
}

#[test]
fn tray_popup_position_anchors_bottom_right_and_clamps_within_work_area() {
    // Standard 2560x1600 monitor with 48px taskbar (work area 2560x1552)
    let (x, y) = compute_tray_popup_position(0, 0, 2560, 1552, 420, 480, 12);
    assert_eq!((x, y), (2128, 1060));

    // Small/scaled screen clamps cleanly inside work area
    let (cx, cy) = compute_tray_popup_position(100, 50, 380, 400, 420, 480, 12);
    assert_eq!((cx, cy), (100, 50));
}

#[test]
fn display_brightness_queries_clamps_and_applies_cleanly() {
    let mgr = FakeBrightnessManager::supported(65);
    assert_eq!(mgr.query_brightness().unwrap().level, 65);

    let updated = apply_display_brightness(&mgr, 40).unwrap();
    assert!(updated.supported);
    assert_eq!(updated.level, 40);

    // Out-of-range values clamp safely at 100.
    let clamped = apply_display_brightness(&mgr, 180).unwrap();
    assert_eq!(clamped.level, 100);
    assert_eq!(mgr.set_log(), vec![40, 100]);
}
