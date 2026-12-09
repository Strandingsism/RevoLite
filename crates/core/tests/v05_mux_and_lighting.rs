//! L1/L2 offline regression tests for v0.5 GPU MUX (UEFI NVRAM) and ITE USB HID lighting.

use revolite_core::automation::{load_preferences, save_preferences, AppPreferences};
use revolite_core::error::{RevoError, SafetyViolation};
use revolite_core::fakes::{
    FakeEcBus, FakeHidLightingTransport, FakeNvramReader, FakeNvramStore, FakeProcessScanner,
    FakeServiceInspector, FakeSystemIdentityReader, FakeWmiTransport,
};
use revolite_core::lighting::{
    apply_all_lights_off, apply_ec_shield_logo_lighting, apply_keyboard_lighting,
    apply_lightbar_lighting, apply_logo_lighting, build_ite_7001_reports,
    build_keyboard_600b_reports, decode_ite_7001_capabilities, nearest_ec_shield_breath_code,
    resolve_lighting_capabilities, restore_saved_lighting, Ite7001Channel, LightingEffect,
    LightingHardwareCapabilities, LightingPreferences, LogoBackendKind, ZoneLightingConfig,
};
use revolite_core::mux::{
    apply_gpu_mux_mode, decode_mux_byte, encode_mux_byte, inspect_gpu_mux_state,
    nvram_mux_backup_path, GpuMuxMode, NvramMuxBackup,
};
use revolite_core::platform::probe_platform;
use revolite_core::safety::{SafeEcController, WriteGuardPolicy};
use revolite_core::spec::{
    ec, mask, CMD_IGPU_HOTSWITCH_STATUS, CMD_IGPU_HOTSWITCH_SUPPORT, OEM_MAGIC_MUX_OFFSET,
    SUBMODE_SUPPORT_MARKER,
};
use revolite_core::traits::{HidLightingTransport, ProcessInfo};

fn make_temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("revolite-v05-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn admitted_yaoshi_probe() -> revolite_core::platform::PlatformProbeReport {
    let ec = FakeEcBus::mechrevo_yaoshi_xxaf55();
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let nvram = FakeNvramReader::with_ap_version(25);
    let id = FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55();
    let probe = probe_platform(&ec, &wmi, &nvram, &id);
    assert!(probe.write_admitted);
    probe
}

#[test]
fn mux_encoding_matches_intel_and_amd_verified_tables() {
    // Intel (YAOSHI 16 Ultra / Core Ultra 9 290HX Plus)
    assert_eq!(encode_mux_byte(GpuMuxMode::Hybrid, false).unwrap(), 0x04);
    assert_eq!(encode_mux_byte(GpuMuxMode::Discrete, false).unwrap(), 0x02);
    assert_eq!(
        encode_mux_byte(GpuMuxMode::Integrated, false).unwrap(),
        0x01
    );
    assert_eq!(decode_mux_byte(0x04, false), GpuMuxMode::Hybrid);
    assert_eq!(decode_mux_byte(0x02, false), GpuMuxMode::Discrete);
    assert_eq!(decode_mux_byte(0x01, false), GpuMuxMode::Integrated);
    assert_eq!(decode_mux_byte(0x99, false), GpuMuxMode::Unknown);

    // AMD
    assert_eq!(encode_mux_byte(GpuMuxMode::Hybrid, true).unwrap(), 0x00);
    assert_eq!(encode_mux_byte(GpuMuxMode::Discrete, true).unwrap(), 0x01);
    assert_eq!(encode_mux_byte(GpuMuxMode::Integrated, true).unwrap(), 0x02);
    assert_eq!(decode_mux_byte(0x00, true), GpuMuxMode::Hybrid);
    assert_eq!(decode_mux_byte(0x01, true), GpuMuxMode::Discrete);
    assert_eq!(decode_mux_byte(0x02, true), GpuMuxMode::Integrated);
}

#[test]
fn mux_switch_unlocks_door_preserves_other_179_bytes_creates_backup_and_verifies_readback() {
    let probe = admitted_yaoshi_probe();
    let nvram = FakeNvramStore::mechrevo_yaoshi_hybrid();
    let before_payload = nvram.payload();
    assert_eq!(before_payload.len(), 180);
    assert_eq!(before_payload[OEM_MAGIC_MUX_OFFSET], 0x04);

    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let dir = make_temp_dir("mux_ok");

    // Dry-run writes nothing and creates no backup.
    let dry = apply_gpu_mux_mode(
        &nvram,
        &procs,
        &svcs,
        &probe,
        &dir,
        WriteGuardPolicy::default(),
        true,
        GpuMuxMode::Discrete,
    )
    .unwrap();
    assert!(dry.dry_run);
    assert!(!dry.applied);
    assert_eq!(dry.byte_before, 0x04);
    assert_eq!(dry.byte_after, 0x02);
    assert!(!nvram_mux_backup_path(&dir).exists());

    // Live apply writes backup -> OemMagicDoor -> OemMagicVariable -> readback.
    let rep = apply_gpu_mux_mode(
        &nvram,
        &procs,
        &svcs,
        &probe,
        &dir,
        WriteGuardPolicy::default(),
        false,
        GpuMuxMode::Discrete,
    )
    .unwrap();
    assert!(rep.applied);
    assert!(rep.reboot_required);
    assert_eq!(rep.previous_mode, GpuMuxMode::Hybrid);
    assert_eq!(rep.target_mode, GpuMuxMode::Discrete);
    assert_eq!(rep.byte_before, 0x04);
    assert_eq!(rep.byte_after, 0x02);
    assert_eq!(rep.payload_len, 180);

    // Exact call sequence check: read -> door unlock -> write -> readback.
    assert_eq!(
        nvram.ops(),
        vec![
            "read_oem_magic_raw", // dry-run read
            "read_oem_magic_raw", // live pre-read
            "write_oem_magic_door",
            "write_oem_magic_raw:len=180",
            "read_oem_magic_raw", // readback verification
        ]
    );

    // Verify ONLY offset 0x62 changed; every other byte of the 180B payload is untouched.
    let after_payload = nvram.payload();
    assert_eq!(after_payload.len(), 180);
    for idx in 0..180 {
        if idx == OEM_MAGIC_MUX_OFFSET {
            assert_eq!(after_payload[idx], 0x02);
        } else {
            assert_eq!(
                after_payload[idx], before_payload[idx],
                "byte {idx} mutated"
            );
        }
    }

    // Verify atomic backup JSON recorded exact original 180B payload hex.
    let backup_text = std::fs::read_to_string(nvram_mux_backup_path(&dir)).unwrap();
    let backup: NvramMuxBackup = serde_json::from_str(&backup_text).unwrap();
    assert_eq!(backup.payload_len, 180);
    assert_eq!(backup.offset_0x62_before, 0x04);
    assert_eq!(backup.offset_0x62_after, 0x02);
    assert_eq!(backup.raw_before_hex.len(), 360);

    // Inspecting state against boot_mode=Hybrid detects pending Discrete + reboot_required.
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let state = inspect_gpu_mux_state(&nvram, &wmi, &probe, Some(GpuMuxMode::Hybrid));
    assert_eq!(state.boot_mode, GpuMuxMode::Hybrid);
    assert_eq!(state.nvram_mode, GpuMuxMode::Discrete);
    assert_eq!(state.pending_mode, Some(GpuMuxMode::Discrete));
    assert!(state.reboot_required);
    assert!(!state.acpi_igpu_hotswitch_supported);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mux_rejects_competing_controller_short_payload_unsupported_mode_and_readback_mismatch() {
    let probe = admitted_yaoshi_probe();
    let dir = make_temp_dir("mux_guards");
    let svcs = FakeServiceInspector::clean_mechrevo();

    // 1. Rejects Integrated NVRAM write (safety policy only allows Hybrid / Discrete).
    let nvram = FakeNvramStore::mechrevo_yaoshi_hybrid();
    let clean_procs = FakeProcessScanner::clean();
    let err = apply_gpu_mux_mode(
        &nvram,
        &clean_procs,
        &svcs,
        &probe,
        &dir,
        WriteGuardPolicy::default(),
        false,
        GpuMuxMode::Integrated,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::InvalidParameter { .. })
    ));

    // 2. Rejects when competing OEM controller is running.
    let mut busy_procs = FakeProcessScanner::clean();
    busy_procs.procs.push(ProcessInfo {
        pid: 4242,
        name: "ControlCenterU.exe".to_string(),
    });
    let err = apply_gpu_mux_mode(
        &nvram,
        &busy_procs,
        &svcs,
        &probe,
        &dir,
        WriteGuardPolicy::default(),
        false,
        GpuMuxMode::Discrete,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::CompetingControllerActive { .. })
    ));

    // 3. Rejects short NVRAM payload (< 0x63).
    let short_nvram = FakeNvramStore::with_payload(vec![0u8; 64]);
    let err = apply_gpu_mux_mode(
        &short_nvram,
        &clean_procs,
        &svcs,
        &probe,
        &dir,
        WriteGuardPolicy::default(),
        false,
        GpuMuxMode::Discrete,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::InvalidParameter { .. })
    ));

    // 4. Flags readback mismatch if firmware ignored the write.
    let mismatch_nvram = FakeNvramStore::mechrevo_yaoshi_hybrid();
    mismatch_nvram.set_readback_override_0x62(Some(0x04));
    let err = apply_gpu_mux_mode(
        &mismatch_nvram,
        &clean_procs,
        &svcs,
        &probe,
        &dir,
        WriteGuardPolicy::default(),
        false,
        GpuMuxMode::Discrete,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::ReadbackMismatch {
            addr: 0x0062,
            expected: 0x02,
            actual: 0x04,
            ..
        })
    ));

    // 5. ACPI hot-switch capability probe detects 0x55 marker cleanly.
    let wmi = FakeWmiTransport::mechrevo_50_series();
    wmi.set_query_response(CMD_IGPU_HOTSWITCH_SUPPORT, SUBMODE_SUPPORT_MARKER as u64);
    wmi.set_query_response(CMD_IGPU_HOTSWITCH_STATUS, 1);
    let state = inspect_gpu_mux_state(&nvram, &wmi, &probe, None);
    assert!(state.acpi_igpu_hotswitch_supported);
    assert_eq!(state.acpi_igpu_active, Some(true));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ite_600b_keyboard_packet_builders_match_verified_hid_bytes() {
    // Off -> single 0x08 0x01 reset report.
    let off = build_keyboard_600b_reports(&ZoneLightingConfig {
        effect: LightingEffect::Off,
        brightness: 3,
        speed: 2,
        color_hex: "#FF0000".into(),
    });
    assert_eq!(off.len(), 1);
    assert_eq!(off[0].report, [0x00, 0x08, 0x01, 0, 0, 0, 0, 0, 0]);

    // Brightness 0 also turns off cleanly.
    let dim0 = build_keyboard_600b_reports(&ZoneLightingConfig {
        effect: LightingEffect::Static,
        brightness: 0,
        speed: 2,
        color_hex: "#FF0000".into(),
    });
    assert_eq!(dim0.len(), 1);
    assert_eq!(dim0[0].report[1..3], [0x08, 0x01]);

    // Static Cyan at brightness=4 (0x32), speed=2 (0x05).
    let static_steps = build_keyboard_600b_reports(&ZoneLightingConfig {
        effect: LightingEffect::Static,
        brightness: 4,
        speed: 2,
        color_hex: "#00D4FF".into(),
    });
    assert_eq!(static_steps.len(), 4);
    assert_eq!(static_steps[0].report, [0x00, 0x08, 0x01, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        static_steps[1].report,
        [0x00, 0x08, 0x02, 0, 0, 0x32, 0, 0, 0]
    );
    assert_eq!(
        static_steps[2].report,
        [0x00, 0x14, 0x00, 0x01, 0x00, 0xD4, 0xFF, 0x00, 0x00]
    );
    assert_eq!(
        static_steps[3].report,
        [0x00, 0x08, 0x02, 0x01, 0x05, 0x32, 0x01, 0x01, 0x00]
    );

    // Rainbow Wave uploads all 7 palette slots + color_idx = 0x08.
    let wave_steps = build_keyboard_600b_reports(&ZoneLightingConfig {
        effect: LightingEffect::Wave,
        brightness: 3, // 0x24
        speed: 4,      // 0x01 (fastest)
        color_hex: "#FFFFFF".into(),
    });
    assert_eq!(wave_steps.len(), 10);
    assert_eq!(
        wave_steps[2].report,
        [0x00, 0x14, 0x00, 0x01, 0xFF, 0x00, 0x00, 0, 0]
    );
    assert_eq!(
        wave_steps[8].report,
        [0x00, 0x14, 0x00, 0x07, 0x80, 0x00, 0x80, 0, 0]
    );
    assert_eq!(
        wave_steps[9].report,
        [0x00, 0x08, 0x02, 0x03, 0x01, 0x24, 0x08, 0x01, 0x00]
    );
}

#[test]
fn ite_7001_lightbar_and_logo_packets_and_capability_bitmasks_match_verified_spec() {
    // 0xA2 capability bitmask verification (0x0ABA lightbar, 0x0F20 logo).
    assert_eq!(decode_ite_7001_capabilities(Some(1)), (true, false));
    assert_eq!(decode_ite_7001_capabilities(Some(5)), (true, true));
    assert_eq!(decode_ite_7001_capabilities(Some(8)), (false, true));
    assert_eq!(decode_ite_7001_capabilities(Some(9)), (true, true));
    assert_eq!(decode_ite_7001_capabilities(None), (true, false));

    // Front lightbar Static uses palette 0x14 0x02 + commit 0x08 0x22 (with 100ms latch resend).
    let lb_static = build_ite_7001_reports(
        Ite7001Channel::FrontLightbar,
        &ZoneLightingConfig {
            effect: LightingEffect::Static,
            brightness: 3, // 0x4B (75)
            speed: 2,      // 0x03 (OEM MEZone_Lighbar4 default)
            color_hex: "#FF8800".into(),
        },
    );
    assert_eq!(lb_static.len(), 3);
    assert_eq!(
        lb_static[0].report,
        [0x00, 0x14, 0x02, 0x01, 0xFF, 0x88, 0x00, 0, 0]
    );
    assert_eq!(
        lb_static[1].report,
        [0x00, 0x08, 0x22, 0x01, 0x03, 0x4B, 0x01, 0x00, 0x00]
    );
    assert_eq!(lb_static[1].delay_ms, 100);
    assert_eq!(lb_static[2].report, lb_static[1].report);

    // Front lightbar Wave matches OEM HIDLightbar4 (`isCircular=false`, slot 1 + color_idx=0x01, dir=0x00)
    // and uses the fast 7001 speed divider table (speed=2 -> 0x03, speed=3 -> 0x02, speed=4 -> 0x01).
    let lb_wave = build_ite_7001_reports(
        Ite7001Channel::FrontLightbar,
        &ZoneLightingConfig {
            effect: LightingEffect::Wave,
            brightness: 3, // 0x4B (75)
            speed: 3,      // 0x02 (fast smooth wave)
            color_hex: "#00D4FF".into(),
        },
    );
    assert_eq!(lb_wave.len(), 2);
    assert_eq!(
        lb_wave[0].report,
        [0x00, 0x14, 0x02, 0x01, 0xFF, 0x00, 0x00, 0, 0]
    );
    assert_eq!(
        lb_wave[1].report,
        [0x00, 0x08, 0x22, 0x03, 0x02, 0x4B, 0x01, 0x00, 0x00]
    );

    // Front lightbar Rainbow uploads all 7 gradient palette slots 1..=7 + color_idx=0x08.
    let lb_rainbow = build_ite_7001_reports(
        Ite7001Channel::FrontLightbar,
        &ZoneLightingConfig {
            effect: LightingEffect::Rainbow,
            brightness: 4, // 0x64 (100)
            speed: 4,      // 0x01 (fastest hardware frequency)
            color_hex: "#00D4FF".into(),
        },
    );
    assert_eq!(lb_rainbow.len(), 8);
    assert_eq!(
        lb_rainbow[0].report,
        [0x00, 0x14, 0x02, 0x01, 0xFF, 0x00, 0x00, 0, 0]
    );
    assert_eq!(
        lb_rainbow[6].report,
        [0x00, 0x14, 0x02, 0x07, 0x8B, 0x00, 0xFF, 0, 0]
    );
    assert_eq!(
        lb_rainbow[7].report,
        [0x00, 0x08, 0x22, 0x04, 0x01, 0x64, 0x08, 0x00, 0x00]
    );

    // Front lightbar Off sends 0x08 0x22 0xFF 0x01 0x32.
    let lb_off = build_ite_7001_reports(
        Ite7001Channel::FrontLightbar,
        &ZoneLightingConfig {
            effect: LightingEffect::Off,
            brightness: 3,
            speed: 2,
            color_hex: "#000000".into(),
        },
    );
    assert_eq!(lb_off.len(), 1);
    assert_eq!(
        lb_off[0].report,
        [0x00, 0x08, 0x22, 0xFF, 0x01, 0x32, 0, 0, 0]
    );

    // A-lid Logo Breathing uses palette 0x14 0x03 + commit 0x08 0x23.
    let logo_breath = build_ite_7001_reports(
        Ite7001Channel::LidLogo,
        &ZoneLightingConfig {
            effect: LightingEffect::Breathing,
            brightness: 4, // 0x64 (100)
            speed: 1,      // 0x05
            color_hex: "#00FFFF".into(),
        },
    );
    assert_eq!(logo_breath.len(), 2);
    assert_eq!(
        logo_breath[0].report,
        [0x00, 0x14, 0x03, 0x01, 0x00, 0xFF, 0xFF, 0, 0]
    );
    assert_eq!(
        logo_breath[1].report,
        [0x00, 0x08, 0x23, 0x02, 0x05, 0x64, 0x01, 0x00, 0x00]
    );

    // Battery off + AC restore dispatches cleanly across all online zones.
    let hid = FakeHidLightingTransport::yaoshi_full();
    let caps = hid.probe_capabilities();
    apply_all_lights_off(&hid, &caps).unwrap();
    assert_eq!(hid.keyboard_log().len(), 1);
    assert_eq!(hid.lightbar_log().len(), 2); // 0x22 off + 0x23 off

    hid.clear_logs();
    let prefs = LightingPreferences::default();
    restore_saved_lighting(&hid, &caps, &prefs).unwrap();
    assert!(!hid.keyboard_log().is_empty());
    assert!(!hid.lightbar_log().is_empty());

    // Individual apply functions sanitize malformed color/brightness values.
    let sanitized = apply_keyboard_lighting(
        &hid,
        &ZoneLightingConfig {
            effect: LightingEffect::Static,
            brightness: 99,
            speed: 99,
            color_hex: "not-hex".into(),
        },
    )
    .unwrap();
    assert_eq!(sanitized.brightness, 4);
    assert_eq!(sanitized.speed, 4);
    assert_eq!(sanitized.color_hex, "#FFFFFF");

    let _ = apply_lightbar_lighting(&hid, &prefs.lightbar).unwrap();
    let _ = apply_logo_lighting(&hid, &prefs.logo).unwrap();
}

#[test]
fn preferences_persist_lighting_with_backward_compatibility() {
    let dir = make_temp_dir("prefs_lighting");

    // Legacy v0.4 JSON without `lighting` key loads cleanly with defaults.
    let legacy_json = r#"{
        "schema_version": 1,
        "auto_power_switch": true,
        "notify_on_background_switch": false,
        "ac_profile": { "mode": { "mode": "balance", "submode": null }, "refresh_hz": null },
        "battery_profile": { "mode": { "mode": "office", "submode": null }, "refresh_hz": 60 }
    }"#;
    std::fs::write(dir.join("preferences.json"), legacy_json).unwrap();
    let loaded = load_preferences(&dir);
    assert!(loaded.lighting.dim_on_battery);
    assert!(!loaded.lighting.user_configured);
    assert_eq!(loaded.lighting.keyboard.effect, LightingEffect::Static);

    // Saving updated lighting persists cleanly.
    let mut updated = AppPreferences::default();
    updated.lighting.keyboard.effect = LightingEffect::Wave;
    updated.lighting.keyboard.color_hex = "#FF2266".into();
    updated.lighting.dim_on_battery = false;
    updated.lighting.user_configured = true;
    save_preferences(&dir, &updated).unwrap();

    let reloaded = load_preferences(&dir);
    assert_eq!(reloaded.lighting.keyboard.effect, LightingEffect::Wave);
    assert_eq!(reloaded.lighting.keyboard.color_hex, "#FF2266");
    assert!(!reloaded.lighting.dim_on_battery);
    assert!(reloaded.lighting.user_configured);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn yaoshi_ec_shield_logo_detects_and_writes_safely_preserving_mode_fan_and_usb_bits() {
    let ec = FakeEcBus::mechrevo_yaoshi_xxaf55();
    // Simulate Turbo mode (bit 4 = 0x10), Custom isolated fan (bit 7 = 0x80), USB charge ON (bit 4 = 0x10).
    ec.set_reg(ec::ADDR_MODE_INDEX, 0x71);
    ec.set_reg(ec::ADDR_FAN_ISOLATED, 0x80);
    ec.set_reg(ec::ADDR_TRIGGER_BYTE, mask::TRIGGER_USB_CHARGE_BIT);

    let wmi = FakeWmiTransport::mechrevo_50_series();
    let nvram = FakeNvramReader::with_ap_version(25);
    let id = FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55();
    let probe = probe_platform(&ec, &wmi, &nvram, &id);
    assert!(probe.write_admitted);

    // Even when 048D:7001 reports no USB letter logo, YAOSHI project_id=26 resolves to EcShield.
    let usb_only_caps = LightingHardwareCapabilities {
        keyboard_rgb_supported: true,
        lightbar_supported: true,
        logo_supported: false,
        logo_backend: LogoBackendKind::None,
        ite_7001_model_byte: Some(1),
    };
    let resolved = resolve_lighting_capabilities(usb_only_caps, &probe, &ec);
    assert!(resolved.logo_supported);
    assert_eq!(resolved.logo_backend, LogoBackendKind::EcShield);

    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let ctrl = SafeEcController::new(&ec, &wmi, &procs, &svcs);

    // 1. Static Cyan at brightness 4 (0x80) -> RGB=(0, 50, 50), 0x07AB=0x91 (mode 0x10 + bit0 preserved!),
    // 0x07C5=0x80 (fan bit 7 preserved, [2:0]=0), 0x0767 preserves USB charge bit 4!
    apply_ec_shield_logo_lighting(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        &ZoneLightingConfig {
            effect: LightingEffect::Static,
            brightness: 4,
            speed: 2,
            color_hex: "#00FFFF".into(),
        },
    )
    .unwrap();
    assert_eq!(ec.get_reg(ec::ADDR_LOGO_EC_R), 0);
    assert_eq!(ec.get_reg(ec::ADDR_LOGO_EC_G), 50);
    assert_eq!(ec.get_reg(ec::ADDR_LOGO_EC_B), 50);
    assert_eq!(ec.get_reg(ec::ADDR_MODE_INDEX), 0x91); // 0x80 brightness | 0x10 Turbo | 0x01 support
    assert_eq!(ec.get_reg(ec::ADDR_FAN_ISOLATED), 0x80); // bit 7 preserved, palette=0
    assert_eq!(
        ec.get_reg(ec::ADDR_TRIGGER_BYTE) & mask::TRIGGER_USB_CHARGE_BIT,
        mask::TRIGGER_USB_CHARGE_BIT
    );

    // 2. Breathing Red -> nearest palette code 2 in 0x07C5 [2:0] while keeping bit 7 = 0x80!
    assert_eq!(nearest_ec_shield_breath_code(250, 10, 10), 2);
    assert_eq!(nearest_ec_shield_breath_code(0, 220, 240), 7);
    apply_ec_shield_logo_lighting(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        &ZoneLightingConfig {
            effect: LightingEffect::Breathing,
            brightness: 2, // 0x40
            speed: 2,
            color_hex: "#FF1010".into(),
        },
    )
    .unwrap();
    assert_eq!(ec.get_reg(ec::ADDR_FAN_ISOLATED), 0x82); // bit 7 preserved + palette code 2
    assert_eq!(ec.get_reg(ec::ADDR_MODE_INDEX), 0x51); // 0x40 | 0x10 Turbo | 0x01 support

    // 3. Rainbow -> sets 0x0767 [7:5] = 0xE0, clears 0x07C5 [2:0], preserves mode & fan bits.
    apply_ec_shield_logo_lighting(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        &ZoneLightingConfig {
            effect: LightingEffect::Rainbow,
            brightness: 3, // 0x60
            speed: 2,
            color_hex: "#FFFFFF".into(),
        },
    )
    .unwrap();
    assert_eq!(ec.get_reg(ec::ADDR_FAN_ISOLATED), 0x80);
    assert_eq!(ec.get_reg(ec::ADDR_MODE_INDEX), 0x71);
    assert_eq!(ec.get_reg(ec::ADDR_TRIGGER_BYTE) & 0xE0, 0xE0);
    assert_eq!(
        ec.get_reg(ec::ADDR_TRIGGER_BYTE) & mask::TRIGGER_USB_CHARGE_BIT,
        mask::TRIGGER_USB_CHARGE_BIT
    );

    // 4. Off -> clears brightness [7:5] & RGB & palette, preserves mode 0x10 & bit0 & fan bit 7.
    apply_ec_shield_logo_lighting(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        &ZoneLightingConfig {
            effect: LightingEffect::Off,
            brightness: 3,
            speed: 2,
            color_hex: "#00FFFF".into(),
        },
    )
    .unwrap();
    assert_eq!(ec.get_reg(ec::ADDR_LOGO_EC_R), 0);
    assert_eq!(ec.get_reg(ec::ADDR_LOGO_EC_G), 0);
    assert_eq!(ec.get_reg(ec::ADDR_LOGO_EC_B), 0);
    assert_eq!(ec.get_reg(ec::ADDR_MODE_INDEX), 0x11); // brightness 0 | 0x10 Turbo | 0x01 support
    assert_eq!(ec.get_reg(ec::ADDR_FAN_ISOLATED), 0x80);
}
