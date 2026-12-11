//! v0.4 L1 & L2 tests for Custom Performance & 16-point RamFan1p5 Fan Curve engine:
//! - Hard hardware redline rejections at SafeEcController boundary
//! - PL1 <= PL2 <= 210W & automatic PL4 >= PL2 + 25W VRM protection
//! - Intel TjMax=105C TCC offset encoding & safe disable (never 0x00)
//! - RTX 5070 Ti Wide cTGP 3-register envelope (never touches mirror registers 0x07C4/0x07D4/0x07D5)
//! - 8-pt -> 16-pt RamFan1p5 interpolation, hysteresis, high-temp floor, Step 0=0x00, 0x0F5F>=0xA0
//! - FanBoost exclusion, Custom -> Standard clean latch/isolated release on real YAOSHI baseline

use revolite_core::automation::{load_preferences, save_preferences, AppPreferences};
use revolite_core::control::{apply_performance_mode, apply_reset, PerformanceMode};
use revolite_core::custom_profile::{
    apply_custom_profile, build_ramfan1p5_table, compute_auto_pl4, default_custom_profiles,
    detect_cpu_native_tjmax_c, encode_intel_tcc, sanitize_custom_profile, sanitize_custom_profiles,
    CustomProfileConfig, FanCurvePoint, NamedCustomProfile, CURVE_TEMPS_C,
    CUSTOM_PROFILE_SLOT_COUNT,
};
use revolite_core::error::{RevoError, SafetyViolation};
use revolite_core::fakes::{
    FakeEcBus, FakeNvramReader, FakeProcessScanner, FakeServiceInspector, FakeSystemIdentityReader,
    FakeWmiTransport,
};
use revolite_core::platform::probe_platform;
use revolite_core::safety::{validate_write_op, EcWriteOp, SafeEcController, WriteGuardPolicy};
use revolite_core::snapshot::EcSnapshot;
use revolite_core::spec::{ec, mask};

fn real_baseline_bus() -> FakeEcBus {
    let raw = include_str!("fixtures/mechrevo_yaoshi_xxaf55_baseline.json");
    let snap: EcSnapshot = serde_json::from_str(raw).expect("valid YAOSHI baseline");
    let bus = FakeEcBus::new(true);
    for (addr, val) in snap.registers {
        bus.set_reg(addr, val);
    }
    bus.set_readback_override(ec::ADDR_TRIGGER_BYTE, 0x00);
    bus.set_readback_override(ec::ADDR_TURBO_TRIGGER, 0x00);
    bus
}

#[test]
fn safe_ec_controller_unconditionally_rejects_v04_hardware_redlines() {
    // 1. Writing 0x00 to ADDR_RAMFAN_TABLE_CTRL (0x0F5F) triggers 5000+ RPM watchdog panic.
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(
            ec::ADDR_RAMFAN_TABLE_CTRL,
            0xFF,
            0x00,
            "zero ctrl"
        )),
        Err(SafetyViolation::InvalidParameter { .. })
    ));
    // 2. Writing non-zero to Step 0 standby duty (0x0F20 / 0x0F50) locks EC fan FSM.
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(
            ec::ADDR_RAMFAN_CPU_DUTY_BASE,
            0xFF,
            20,
            "bad step0"
        )),
        Err(SafetyViolation::InvalidParameter { .. })
    ));
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(
            ec::ADDR_RAMFAN_GPU_DUTY_BASE,
            0xFF,
            20,
            "bad step0"
        )),
        Err(SafetyViolation::InvalidParameter { .. })
    ));
    // 3. Writing 0x00 to ADDR_CUSTOM_TCC (0x0786) risks 0.8GHz BD PROCHOT freeze.
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(ec::ADDR_CUSTOM_TCC, 0xFF, 0x00, "zero tcc")),
        Err(SafetyViolation::InvalidParameter { .. })
    ));
    // 4. Writing != 0xFF to ADDR_DB_FLAG1 (0x0745) breaks GPU handshake.
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(
            ec::ADDR_DB_FLAG1,
            0xFF,
            0x00,
            "drop handshake"
        )),
        Err(SafetyViolation::InvalidParameter { .. })
    ));
    // 5. Writing upper bits of ADDR_DB_CTRL1 (0x0743) or non-bit2 of ADDR_FAN_TABLE_LATCH (0x07C6) rejected.
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(ec::ADDR_DB_CTRL1, 0x08, 0x08, "upper bit")),
        Err(SafetyViolation::BitmaskNotAllowed { .. })
    ));
    assert!(matches!(
        validate_write_op(&EcWriteOp::new(
            ec::ADDR_FAN_TABLE_LATCH,
            0x01,
            0x01,
            "wrong latch bit"
        )),
        Err(SafetyViolation::BitmaskNotAllowed { .. })
    ));
}

#[test]
fn sanitize_enforces_pl_invariants_tcc_encoding_and_high_temp_fan_floor() {
    // Inverted PL1 > PL2, out-of-range GPU watts, and dangerous 0% at 90C/100C fan curve
    let dangerous = CustomProfileConfig {
        cpu_pl1_w: 160,
        cpu_pl2_w: 100, // < PL1!
        cpu_tcc_enabled: true,
        cpu_tcc_target_c: 120, // > 100C!
        gpu_base_tgp_w: 200,   // > 115W!
        gpu_db_enabled: true,
        gpu_db_watts: 50, // > 25W!
        custom_fan_curve_enabled: true,
        cpu_fan_curve: CURVE_TEMPS_C
            .iter()
            .map(|&temp_c| FanCurvePoint {
                temp_c,
                duty_pct: if temp_c == 50 { 40 } else { 0 }, // non-monotonic & 0% at 100C!
            })
            .collect(),
        gpu_fan_curve: CURVE_TEMPS_C
            .iter()
            .map(|&temp_c| FanCurvePoint {
                temp_c,
                duty_pct: 0,
            })
            .collect(),
    };

    let safe = sanitize_custom_profile(&dangerous);
    assert_eq!(safe.cpu_pl1_w, 160);
    assert_eq!(safe.cpu_pl2_w, 160);
    assert_eq!(compute_auto_pl4(safe.cpu_pl2_w), 185);
    assert_eq!(compute_auto_pl4(210), 235);
    assert_eq!(safe.cpu_tcc_target_c, 105);
    assert_eq!(encode_intel_tcc(true, 105), 0x80); // 105 - 105 = 0, bit 7 set (never 0x00!)
    assert_eq!(encode_intel_tcc(true, 100), 0x85); // 105 - 100 = 5, bit 7 set
    assert_eq!(encode_intel_tcc(true, 95), 0x8A); // 105 - 95 = 10, bit 7 set
    assert_eq!(encode_intel_tcc(false, 95), 0x07); // factory offset, bit 7 cleared, never 0x00!

    assert_eq!(
        detect_cpu_native_tjmax_c("Intel(R) Core(TM) Ultra 9 290HX Plus", "ARL"),
        105
    );
    assert_eq!(
        detect_cpu_native_tjmax_c("Intel(R) Core(TM) Ultra 9 185H", "MTL"),
        110
    );
    assert_eq!(
        detect_cpu_native_tjmax_c("Intel(R) Core(TM) i9-14900HX", ""),
        100
    );

    assert_eq!(safe.gpu_base_tgp_w, 115);
    assert_eq!(safe.gpu_db_watts, 25);

    // High-temp floor and monotonicity
    assert!(safe.cpu_fan_curve[6].duty_pct >= 60); // 90C
    assert!(safe.cpu_fan_curve[7].duty_pct >= 80); // 100C
    for w in safe.cpu_fan_curve.windows(2) {
        assert!(w[1].duty_pct >= w[0].duty_pct);
    }

    let table = build_ramfan1p5_table(&safe.cpu_fan_curve, &safe.gpu_fan_curve);
    assert_eq!(table.cpu_duty[0], 0);
    assert_eq!(table.gpu_duty[0], 0);
    assert!(table.table_ctrl >= 0xA0);
    // Verify widened anti-hunting hysteresis: 10°C for <=65C, 8°C for 70..=85C, 5°C for >=90C
    assert_eq!(table.cpu_upt[1], 30);
    assert_eq!(table.cpu_downt[1], 20);
    assert_eq!(table.cpu_upt[8], 65);
    assert_eq!(table.cpu_downt[8], 55);
    assert_eq!(table.cpu_upt[9], 70);
    assert_eq!(table.cpu_downt[9], 62);
    assert_eq!(table.cpu_upt[13], 90);
    assert_eq!(table.cpu_downt[13], 85);
    for i in 1..16 {
        assert!(table.cpu_downt[i] < table.cpu_upt[i]);
        assert!(table.cpu_downt[i] >= table.cpu_downt[i - 1]);
    }
}

#[test]
fn l2_custom_profile_applies_atomically_and_exits_cleanly_on_standard_mode_and_reset() {
    let ec_bus = real_baseline_bus();
    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let probe = probe_platform(
        &ec_bus,
        &wmi,
        &FakeNvramReader::with_ap_version(25),
        &FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55(),
    );
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);

    // Start from Balance mode first so Custom entry actually mutates registers from clean standard state.
    apply_performance_mode(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        PerformanceMode::Balance,
        None,
    )
    .unwrap();
    assert_eq!(ec_bus.get_reg(ec::ADDR_CUSTOM_MODE) & 0x01, 0);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_ISOLATED) & 0x80, 0);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_TABLE_LATCH) & 0x04, 0);

    // Set USB charge bit 4 and AC recovery bit 3 to prove Custom Mode preserves both!
    ec_bus.set_reg(ec::ADDR_AC_RECOVERY, mask::AC_RECOVERY_BIT);

    let profile = CustomProfileConfig {
        cpu_pl1_w: 95,
        cpu_pl2_w: 135,
        cpu_tcc_enabled: true,
        cpu_tcc_target_c: 90,
        gpu_base_tgp_w: 100, // 65 + 35 offset
        gpu_db_enabled: true,
        gpu_db_watts: 20,
        custom_fan_curve_enabled: true,
        ..Default::default()
    };

    let (applied, rep) =
        apply_custom_profile(&ctrl, &probe, WriteGuardPolicy::default(), false, &profile)
            .expect("apply custom profile must succeed");
    assert!(!rep.dry_run);
    assert_eq!(applied.cpu_pl1_w, 95);
    assert_eq!(ec_bus.get_reg(ec::ADDR_CUSTOM_MODE) & 0x01, 1);
    assert_eq!(ec_bus.get_reg(ec::ADDR_CUSTOM_PL1), 95);
    assert_eq!(ec_bus.get_reg(ec::ADDR_CUSTOM_PL2), 135);
    assert_eq!(ec_bus.get_reg(ec::ADDR_CUSTOM_PL4), 160); // 135 + 25
    assert_eq!(ec_bus.get_reg(ec::ADDR_CUSTOM_TCC), 0x8F); // 0x80 | (105 - 90 = 15)
    assert_eq!(ec_bus.get_reg(ec::ADDR_DB_CTRL1), 0x07);
    assert_eq!(ec_bus.get_reg(ec::ADDR_TGP_OFFSET), 35); // 100 - 65
    assert_eq!(ec_bus.get_reg(ec::ADDR_DB_FLAG1), 0xFF);
    assert_eq!(ec_bus.get_reg(ec::ADDR_DB_WATTS1), 20);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_RAMP_RATE), 0x85);
    assert_eq!(
        ec_bus.get_reg(ec::ADDR_AC_RECOVERY),
        mask::QKEY_WHITE_AC_RECOVERY_BIT | mask::AC_RECOVERY_BIT
    );
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_ISOLATED) & 0x80, 0x80);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_TABLE_LATCH) & 0x04, 0x04);
    assert_eq!(ec_bus.get_reg(ec::ADDR_RAMFAN_CPU_DUTY_BASE), 0x00);
    assert_eq!(ec_bus.get_reg(ec::ADDR_RAMFAN_GPU_DUTY_BASE), 0x00);
    assert!(ec_bus.get_reg(ec::ADDR_RAMFAN_TABLE_CTRL) >= 0xA0);

    // Ensure mirror GPU registers (0x07C4 / 0x07D4 / 0x07D5) were NEVER written!
    for (addr, _) in ec_bus.write_log() {
        assert!(
            !matches!(
                addr,
                ec::ADDR_DB_CTRL2 | ec::ADDR_DB_FLAG2 | ec::ADDR_DB_WATTS2
            ),
            "Wide cTGP must never write mirror register 0x{addr:04X}"
        );
    }

    // One-click Reset cleanly exits Custom Mode, releases latch & isolated fan, preserves AC recovery bit 3!
    apply_reset(&ctrl, &probe, WriteGuardPolicy::default(), false).unwrap();
    assert_eq!(ec_bus.get_reg(ec::ADDR_CUSTOM_MODE) & 0x01, 0);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_ISOLATED) & 0x80, 0);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_TABLE_LATCH) & 0x04, 0);
    assert_eq!(ec_bus.get_reg(ec::ADDR_AC_RECOVERY), mask::AC_RECOVERY_BIT);
}

#[test]
fn custom_profile_skips_fan_latch_when_fan_boost_is_active_or_curve_unchecked() {
    let ec_bus = real_baseline_bus();
    ec_bus.set_reg(ec::ADDR_FAN_BOOST_CLAMP, 0x50); // FanBoost bit 6 ON!
    ec_bus.set_reg(ec::ADDR_FAN_TABLE_LATCH, 0x00);
    ec_bus.set_reg(ec::ADDR_FAN_ISOLATED, 0x00);

    let wmi = FakeWmiTransport::mechrevo_50_series();
    let procs = FakeProcessScanner::clean();
    let svcs = FakeServiceInspector::clean_mechrevo();
    let probe = probe_platform(
        &ec_bus,
        &wmi,
        &FakeNvramReader::with_ap_version(25),
        &FakeSystemIdentityReader::mechrevo_yaoshi_xxaf55(),
    );
    let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);

    let profile = CustomProfileConfig::default();
    let (_, rep) =
        apply_custom_profile(&ctrl, &probe, WriteGuardPolicy::default(), false, &profile).unwrap();
    assert!(!rep.dry_run);
    // FanBoost bit 6 preserved, and RamFan1p5 latch stayed 0x00!
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_BOOST_CLAMP) & 0x40, 0x40);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_TABLE_LATCH), 0x00);

    // Now disable FanBoost and apply with custom_fan_curve_enabled = false -> power applied, fans stay EC auto.
    ec_bus.set_reg(ec::ADDR_FAN_BOOST_CLAMP, 0x10);
    ec_bus.set_reg(ec::ADDR_FAN_ISOLATED, 0x80);
    ec_bus.set_reg(ec::ADDR_FAN_TABLE_LATCH, 0x04);
    let power_only = CustomProfileConfig {
        custom_fan_curve_enabled: false,
        ..Default::default()
    };
    apply_custom_profile(
        &ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        &power_only,
    )
    .unwrap();
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_ISOLATED), 0x00);
    assert_eq!(ec_bus.get_reg(ec::ADDR_FAN_TABLE_LATCH), 0x00);

    // Competing controller still blocks custom profile writes safely!
    let busy_procs = FakeProcessScanner {
        self_pid: 9999,
        procs: vec![revolite_core::traits::ProcessInfo {
            pid: 1234,
            name: "ControlCenterU.exe".into(),
        }],
    };
    let busy_ctrl = SafeEcController::new(&ec_bus, &wmi, &busy_procs, &svcs);
    let err = apply_custom_profile(
        &busy_ctrl,
        &probe,
        WriteGuardPolicy::default(),
        false,
        &profile,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::CompetingControllerActive { .. })
    ));
}

#[test]
fn four_custom_profile_slots_sanitize_and_round_trip_in_preferences() {
    let partial = vec![
        NamedCustomProfile {
            name: "   ".to_string(),
            config: CustomProfileConfig {
                cpu_pl1_w: 180,
                cpu_pl2_w: 120,
                ..Default::default()
            },
        },
        NamedCustomProfile {
            name: "超长自定义游戏方案名称超出十二字".to_string(),
            config: CustomProfileConfig::default(),
        },
    ];
    let normalized = sanitize_custom_profiles(&partial);
    assert_eq!(normalized.len(), CUSTOM_PROFILE_SLOT_COUNT);
    assert_eq!(normalized[0].name, "方案 1");
    assert_eq!(normalized[0].config.cpu_pl2_w, 180);
    assert_eq!(normalized[1].name.chars().count(), 12);
    assert_eq!(normalized[2].name, "方案 3");
    assert_eq!(normalized[3].name, "方案 4");

    let dir = std::env::temp_dir().join(format!("revolite-v04-slots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut prefs = AppPreferences {
        custom_active_on_ac: true,
        active_custom_slot: 99, // out-of-bounds should clamp to 0 on load
        custom_profiles: default_custom_profiles(),
        ..Default::default()
    };
    prefs.custom_profiles[2].name = "游戏高能".to_string();
    prefs.custom_profiles[2].config.cpu_pl1_w = 110;
    save_preferences(&dir, &prefs).unwrap();

    let loaded = load_preferences(&dir);
    assert!(loaded.custom_active_on_ac);
    assert_eq!(loaded.active_custom_slot, 0);
    assert_eq!(loaded.custom_profiles.len(), 4);
    assert_eq!(loaded.custom_profiles[2].name, "游戏高能");
    assert_eq!(loaded.custom_profiles[2].config.cpu_pl1_w, 110);
    let _ = std::fs::remove_dir_all(&dir);
}
