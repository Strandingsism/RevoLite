//! Ground-truth TongFang RTX 50-series Custom Performance & Fan Curve engine (v0.4).
//!
//! Verified against MECHREVO YAOSHI Series-XxAF55xx (`baseline.json`, `audit.json`) and
//! `refernce/02_transport/wmi_ec.rs`, `refernce/03_power_fan/{wide_ctgp,fan_table,ec_mode}.rs`:
//! - CPU PL1/PL2/PL4 (`0x0783..=0x0785`): `15 <= PL1 <= PL2 <= 210W`, `PL4 = min(PL2 + 25, 250)`.
//! - CPU Intel TCC (`0x0786`): `0x80 | (105 - target_c)` when enabled; factory offset `0x07`
//!   (bit 7 cleared) when disabled — NEVER writes `0x00`.
//! - RTX 5070 Ti Wide cTGP (`0x0743..=0x0746`): 3-register envelope + `0x0745 = 0xFF` handshake;
//!   NEVER writes mirror registers `0x07C4 / 0x07D4 / 0x07D5`.
//! - 16-point `RamFan1p5` table (`0x0F00..=0x0F5F`): 8-point G-Helper curve linearly interpolated
//!   to 16 steps (`30..=100°C`), anti-hunting hysteresis (`10°C` <= 65°C, `8°C` 70..=85°C, `5°C` >= 90°C),
//!   monotonic non-decreasing duty (`0..=200` = `0..=100%`), high-temp floor (`90°C >= 60%`,
//!   `100°C >= 80%`), `Step 0 = 0x00`, `0x0F5F >= 0xA0`, pre-latch/post-latch on `0x07C6`.

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::platform::PlatformProbeReport;
use crate::safety::{EcWriteOp, SafeEcController, TransactionReport, WriteGuardPolicy};
use crate::spec::{ec, mask};
use crate::traits::{EcBus, ProcessScanner, ServiceInspector, WmiTransport};

/// Q-key mode indicator bits inside `ADDR_FAN_BOOST_CLAMP (0x0751)`: preserves Bit 6 (FanBoost).
const FAN_BOOST_MODE_NIBBLE_MASK: u8 = 0xF0 & !mask::FAN_BOOST_CLAMP_BIT; // 0xB0

pub const INTEL_NATIVE_TJMAX_C: u8 = 105;
pub const FACTORY_TURBO_TCC_OFFSET: u8 = 7; // 0x07 observed in YAOSHI baseline.json (0x07DA)
pub const CPU_PL_MIN_W: u8 = 15;
pub const CPU_PL_MAX_W: u8 = 210;
pub const CPU_PL4_AUTO_MARGIN_W: u16 = 25;
pub const CPU_PL4_CEILING_W: u16 = 250;
pub const CPU_TCC_MIN_C: u8 = 75;
pub const CPU_TCC_MAX_C: u8 = 105;
pub const CPU_TCC_ABS_MAX_C: u8 = 110;

/// Resolves official manufacturer CPU `Tjunction` (TjMax) purely in user-mode from CPU brand/family.
///
/// Windows blocks user-mode `RDMSR 0x1A2` (`IA32_TEMPERATURE_TARGET`) without a Ring-0 driver,
/// so we strictly follow official Intel ARK / AMD mobile specifications:
/// - Intel Core Ultra 100H/U (Meteor Lake, e.g. 185H/165H/155H): 110°C
/// - Intel Core Ultra 200HX/H/V (Arrow Lake / Lunar Lake, e.g. 290HX Plus/285HX/275HX): 105°C
/// - Intel 12th–14th Gen HX/H (e.g. 14900HX) & standard fallback: 100°C
pub fn detect_cpu_native_tjmax_c(cpu_brand: &str, system_family: &str) -> u8 {
    let brand = cpu_brand.to_ascii_uppercase();
    let family = system_family.trim().to_ascii_uppercase();

    if brand.contains("AMD") || brand.contains("RYZEN") {
        return 100;
    }

    if brand.contains("ULTRA") {
        if brand.contains("185H")
            || brand.contains("165H")
            || brand.contains("155H")
            || brand.contains("135H")
            || brand.contains("125H")
            || brand.contains("165U")
            || brand.contains("155U")
            || brand.contains("135U")
            || brand.contains("125U")
            || brand.contains("METEOR LAKE")
        {
            return 110;
        }
        if brand.contains("290")
            || brand.contains("285")
            || brand.contains("275")
            || brand.contains("265")
            || brand.contains("255")
            || brand.contains("245")
            || brand.contains("235")
            || brand.contains("225")
            || brand.contains("288")
            || brand.contains("268")
            || brand.contains("258")
            || brand.contains("256")
            || brand.contains("238")
            || brand.contains("236")
            || brand.contains("228")
            || brand.contains("226")
            || brand.contains("ARROW LAKE")
            || brand.contains("LUNAR LAKE")
        {
            return 105;
        }
    }

    if family == "ARL" || family == "LNL" {
        return 105;
    }
    if family == "MTL" {
        return 110;
    }

    100
}

/// Verified RTX 5070 Ti Wide cTGP bounds (65W floor + 0..=50W offset = 65..=115W base; + 0..=25W DB = 140W max).
pub const GPU_CTGP_FLOOR_W: u8 = 65;
pub const GPU_BASE_TGP_MAX_W: u8 = 115;
pub const GPU_DB_MIN_W: u8 = 5;
pub const GPU_DB_MAX_W: u8 = 25;

/// Canonical 8 temperature anchor points for the G-Helper style fan curve editor.
pub const CURVE_TEMPS_C: [u8; 8] = [30, 40, 50, 60, 70, 80, 90, 100];

/// Number of independent custom performance & fan profile slots.
pub const CUSTOM_PROFILE_SLOT_COUNT: usize = 4;

/// Maximum UTF-8 character count for a user-assigned custom profile slot name.
pub const CUSTOM_PROFILE_NAME_MAX_CHARS: usize = 12;

/// Safe minimum fan percentage at high temperatures to prevent accidental 0% thermal damage.
pub fn high_temp_min_duty_pct(temp_c: u8) -> u8 {
    if temp_c >= 100 {
        80
    } else if temp_c >= 90 {
        60
    } else {
        0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanCurvePoint {
    pub temp_c: u8,
    /// Fan duty percentage (`0..=100`).
    pub duty_pct: u8,
}

/// Verified factory EC fan ramp smoothing rate written to `ADDR_FAN_RAMP_RATE (0x0787)`.
///
/// Bit 7 enables the EC hardware slew-rate filter; bits `[6:0]` set the step interval
/// in units of `100ms` per `0.5%` duty change (`0x85` = 500ms/0.5% ≈ 1.0%/s, matching
/// MECHREVO YAOSHI 16 Ultra `baseline.json` to filter transient temperature spikes smoothly).
pub const FACTORY_SMOOTH_FAN_RAMP_RATE: u8 = 0x85;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomProfileConfig {
    pub cpu_pl1_w: u8,
    pub cpu_pl2_w: u8,
    pub cpu_tcc_enabled: bool,
    pub cpu_tcc_target_c: u8,
    pub gpu_base_tgp_w: u8,
    pub gpu_db_enabled: bool,
    pub gpu_db_watts: u8,
    pub custom_fan_curve_enabled: bool,
    pub cpu_fan_curve: Vec<FanCurvePoint>,
    pub gpu_fan_curve: Vec<FanCurvePoint>,
}

impl Default for CustomProfileConfig {
    fn default() -> Self {
        Self {
            cpu_pl1_w: 85,
            cpu_pl2_w: 115,
            cpu_tcc_enabled: true,
            cpu_tcc_target_c: 95,
            gpu_base_tgp_w: GPU_BASE_TGP_MAX_W,
            gpu_db_enabled: true,
            gpu_db_watts: GPU_DB_MAX_W,
            custom_fan_curve_enabled: true,
            cpu_fan_curve: default_fan_curve(),
            gpu_fan_curve: default_fan_curve(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedCustomProfile {
    pub name: String,
    pub config: CustomProfileConfig,
}

/// Sanitizes a custom profile slot name, trimming whitespace and clamping length.
pub fn sanitize_profile_name(raw: &str, slot_idx: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return format!("方案 {}", slot_idx + 1);
    }
    trimmed
        .chars()
        .take(CUSTOM_PROFILE_NAME_MAX_CHARS)
        .collect()
}

/// Four distinct, hardware-safe starter custom profiles for the 4 tuning slots.
pub fn default_custom_profiles() -> Vec<NamedCustomProfile> {
    let quiet_curve: Vec<FanCurvePoint> = CURVE_TEMPS_C
        .iter()
        .zip([10u8, 12, 18, 28, 42, 62, 75, 90].iter())
        .map(|(&temp_c, &duty_pct)| FanCurvePoint { temp_c, duty_pct })
        .collect();
    let perf_curve: Vec<FanCurvePoint> = CURVE_TEMPS_C
        .iter()
        .zip([20u8, 25, 35, 50, 70, 88, 95, 100].iter())
        .map(|(&temp_c, &duty_pct)| FanCurvePoint { temp_c, duty_pct })
        .collect();
    let max_curve: Vec<FanCurvePoint> = CURVE_TEMPS_C
        .iter()
        .zip([25u8, 30, 45, 60, 80, 95, 100, 100].iter())
        .map(|(&temp_c, &duty_pct)| FanCurvePoint { temp_c, duty_pct })
        .collect();

    vec![
        NamedCustomProfile {
            name: "方案 1".to_string(),
            config: CustomProfileConfig::default(),
        },
        NamedCustomProfile {
            name: "方案 2".to_string(),
            config: CustomProfileConfig {
                cpu_pl1_w: 55,
                cpu_pl2_w: 80,
                cpu_tcc_enabled: true,
                cpu_tcc_target_c: 85,
                gpu_base_tgp_w: 85,
                gpu_db_enabled: true,
                gpu_db_watts: 15,
                custom_fan_curve_enabled: true,
                cpu_fan_curve: quiet_curve.clone(),
                gpu_fan_curve: quiet_curve,
            },
        },
        NamedCustomProfile {
            name: "方案 3".to_string(),
            config: CustomProfileConfig {
                cpu_pl1_w: 120,
                cpu_pl2_w: 160,
                cpu_tcc_enabled: true,
                cpu_tcc_target_c: 95,
                gpu_base_tgp_w: GPU_BASE_TGP_MAX_W,
                gpu_db_enabled: true,
                gpu_db_watts: GPU_DB_MAX_W,
                custom_fan_curve_enabled: true,
                cpu_fan_curve: perf_curve.clone(),
                gpu_fan_curve: perf_curve,
            },
        },
        NamedCustomProfile {
            name: "方案 4".to_string(),
            config: CustomProfileConfig {
                cpu_pl1_w: 150,
                cpu_pl2_w: 190,
                cpu_tcc_enabled: true,
                cpu_tcc_target_c: 98,
                gpu_base_tgp_w: GPU_BASE_TGP_MAX_W,
                gpu_db_enabled: true,
                gpu_db_watts: GPU_DB_MAX_W,
                custom_fan_curve_enabled: true,
                cpu_fan_curve: max_curve.clone(),
                gpu_fan_curve: max_curve,
            },
        },
    ]
}

/// Ensures exactly 4 sanitized named custom profile slots exist.
pub fn sanitize_custom_profiles(raw: &[NamedCustomProfile]) -> Vec<NamedCustomProfile> {
    let defaults = default_custom_profiles();
    (0..CUSTOM_PROFILE_SLOT_COUNT)
        .map(|idx| match raw.get(idx) {
            Some(entry) => NamedCustomProfile {
                name: sanitize_profile_name(&entry.name, idx),
                config: sanitize_custom_profile(&entry.config),
            },
            None => defaults[idx].clone(),
        })
        .collect()
}

/// Calm, balanced 8-point default curve derived from verified YAOSHI `baseline.json` fan table.
pub fn default_fan_curve() -> Vec<FanCurvePoint> {
    let pcts: [u8; 8] = [15, 15, 25, 35, 55, 80, 90, 100];
    CURVE_TEMPS_C
        .iter()
        .zip(pcts.iter())
        .map(|(&temp_c, &duty_pct)| FanCurvePoint { temp_c, duty_pct })
        .collect()
}

/// Computes automatic PL4 ceiling enforcing `PL4 >= PL2 + 25W` (clamped to `250W`).
pub fn compute_auto_pl4(pl2_w: u8) -> u8 {
    (pl2_w as u16 + CPU_PL4_AUTO_MARGIN_W).min(CPU_PL4_CEILING_W) as u8
}

/// Sanitizes an 8-point fan curve: canonical 8 temperatures, clamped `0..=100%`,
/// high-temp safety floor (`90°C >= 60%`, `100°C >= 80%`), and monotonic non-decreasing order.
pub fn sanitize_fan_curve(raw: &[FanCurvePoint]) -> Vec<FanCurvePoint> {
    let mut out = Vec::with_capacity(CURVE_TEMPS_C.len());
    let fallback = default_fan_curve();
    let mut prev_duty = 0u8;

    for (idx, &temp_c) in CURVE_TEMPS_C.iter().enumerate() {
        let candidate = raw
            .iter()
            .find(|p| p.temp_c == temp_c)
            .or_else(|| raw.get(idx))
            .map(|p| p.duty_pct)
            .unwrap_or(fallback[idx].duty_pct);

        let floor = high_temp_min_duty_pct(temp_c);
        let duty_pct = candidate.clamp(floor, 100).max(prev_duty);
        prev_duty = duty_pct;
        out.push(FanCurvePoint { temp_c, duty_pct });
    }
    out
}

/// Sanitizes every field of a `CustomProfileConfig` against verified hardware safety limits
/// using the specified CPU official `native_tjmax_c` ceiling.
pub fn sanitize_custom_profile_for_tjmax(
    raw: &CustomProfileConfig,
    native_tjmax_c: u8,
) -> CustomProfileConfig {
    let tjmax = native_tjmax_c.clamp(95, CPU_TCC_ABS_MAX_C);
    let cpu_pl1_w = raw.cpu_pl1_w.clamp(CPU_PL_MIN_W, CPU_PL_MAX_W);
    let cpu_pl2_w = raw.cpu_pl2_w.clamp(cpu_pl1_w, CPU_PL_MAX_W);
    let cpu_tcc_target_c = raw.cpu_tcc_target_c.clamp(CPU_TCC_MIN_C, tjmax);

    let gpu_base_tgp_w = raw
        .gpu_base_tgp_w
        .clamp(GPU_CTGP_FLOOR_W, GPU_BASE_TGP_MAX_W);
    let gpu_db_watts = raw.gpu_db_watts.clamp(GPU_DB_MIN_W, GPU_DB_MAX_W);

    CustomProfileConfig {
        cpu_pl1_w,
        cpu_pl2_w,
        cpu_tcc_enabled: raw.cpu_tcc_enabled,
        cpu_tcc_target_c,
        gpu_base_tgp_w,
        gpu_db_enabled: raw.gpu_db_enabled,
        gpu_db_watts,
        custom_fan_curve_enabled: raw.custom_fan_curve_enabled,
        cpu_fan_curve: sanitize_fan_curve(&raw.cpu_fan_curve),
        gpu_fan_curve: sanitize_fan_curve(&raw.gpu_fan_curve),
    }
}

/// Sanitizes every field of a `CustomProfileConfig` against verified hardware safety limits.
pub fn sanitize_custom_profile(raw: &CustomProfileConfig) -> CustomProfileConfig {
    sanitize_custom_profile_for_tjmax(raw, INTEL_NATIVE_TJMAX_C)
}

/// Encodes Intel TCC byte for `ADDR_CUSTOM_TCC (0x0786)` against a given official `native_tjmax_c`:
/// - Enabled: `0x80 | (native_tjmax_c - target_c)` (e.g. on 105°C TjMax: 105°C -> `0x80`, 95°C -> `0x8A`).
/// - Disabled: clears Bit 7 and restores factory Turbo offset (`0x07`), NEVER `0x00`.
pub fn encode_intel_tcc_for_tjmax(enabled: bool, target_c: u8, native_tjmax_c: u8) -> u8 {
    let tjmax = native_tjmax_c.clamp(95, CPU_TCC_ABS_MAX_C);
    if enabled {
        let clamped = target_c.clamp(CPU_TCC_MIN_C, tjmax);
        let offset = tjmax.saturating_sub(clamped);
        mask::CUSTOM_TCC_ENABLE_BIT | (offset & 0x7F)
    } else {
        FACTORY_TURBO_TCC_OFFSET
    }
}

/// Encodes Intel TCC byte for `ADDR_CUSTOM_TCC (0x0786)` using default 105°C TjMax.
pub fn encode_intel_tcc(enabled: bool, target_c: u8) -> u8 {
    encode_intel_tcc_for_tjmax(enabled, target_c, INTEL_NATIVE_TJMAX_C)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RamFan1p5Table {
    pub cpu_upt: [u8; 16],
    pub cpu_downt: [u8; 16],
    pub cpu_duty: [u8; 16],
    pub gpu_upt: [u8; 16],
    pub gpu_downt: [u8; 16],
    pub gpu_duty: [u8; 13],
    pub gpu_max_threshold1: u8,
    pub gpu_max_threshold2: u8,
    pub table_ctrl: u8,
}

fn interpolate_16_step_duties(curve: &[FanCurvePoint], upt: &[u8; 16]) -> [u8; 16] {
    let mut duty = [0u8; 16];
    let last_idx = curve.len() - 1;

    for step in 1..16 {
        let t = upt[step];
        let pct = if t <= curve[0].temp_c {
            curve[0].duty_pct as f32
        } else if t >= curve[last_idx].temp_c {
            curve[last_idx].duty_pct as f32
        } else {
            let mut val = curve[last_idx].duty_pct as f32;
            for i in 0..last_idx {
                let p1 = curve[i];
                let p2 = curve[i + 1];
                if t >= p1.temp_c && t <= p2.temp_c {
                    let span = (p2.temp_c - p1.temp_c) as f32;
                    let ratio = if span > 0.0 {
                        (t - p1.temp_c) as f32 / span
                    } else {
                        0.0
                    };
                    val = p1.duty_pct as f32 + ratio * (p2.duty_pct as f32 - p1.duty_pct as f32);
                    break;
                }
            }
            val
        };
        // TongFang RamFan1p5 duty scale: 0..=200 maps 0%..=100% (1% = 2 counts).
        duty[step] = ((pct * 2.0).round() as u16).min(200) as u8;
    }

    // Enforce strict monotonic non-decreasing steps and Step 0 = 0x00 standby invariant.
    duty[0] = 0;
    let mut running = 0u8;
    for slot in duty.iter_mut().skip(1) {
        if *slot < running {
            *slot = running;
        } else {
            running = *slot;
        }
    }
    duty
}

/// Builds a complete 96-byte `RamFan1p5` table from sanitized 8-point CPU/GPU fan curves.
pub fn build_ramfan1p5_table(
    cpu_curve: &[FanCurvePoint],
    gpu_curve: &[FanCurvePoint],
) -> RamFan1p5Table {
    let safe_cpu = sanitize_fan_curve(cpu_curve);
    let safe_gpu = sanitize_fan_curve(gpu_curve);

    let mut upt = [0u8; 16];
    let mut downt = [0u8; 16];
    for i in 1..16 {
        let t = (30 + (i - 1) * 5) as u8; // 30, 35, ..., 100°C
        upt[i] = t;
        // Anti-hunting hysteresis widened across Core Ultra's frequent 50-85°C burst band:
        // 10°C at <=65°C, 8°C at 70..=85°C, 5°C at >=90°C (strictly monotonic & < UpT).
        let hyst = if t <= 65 {
            10
        } else if t <= 85 {
            8
        } else {
            5
        };
        downt[i] = t.saturating_sub(hyst).max(downt[i - 1]);
    }

    let cpu_duty = interpolate_16_step_duties(&safe_cpu, &upt);
    let gpu_duty_full = interpolate_16_step_duties(&safe_gpu, &upt);

    let mut gpu_duty = [0u8; 13];
    gpu_duty.copy_from_slice(&gpu_duty_full[..13]);

    // Tail registers 0x0F5D..=0x0F5F: max GPU duty & non-zero control byte (>= 0xA0).
    let max_gpu = gpu_duty_full[12].max(gpu_duty_full[15]);
    let table_ctrl = max_gpu.max(0xA0);

    RamFan1p5Table {
        cpu_upt: upt,
        cpu_downt: downt,
        cpu_duty,
        gpu_upt: upt,
        gpu_downt: downt,
        gpu_duty,
        gpu_max_threshold1: max_gpu,
        gpu_max_threshold2: max_gpu,
        table_ctrl,
    }
}

/// Builds the strictly ordered EC write plan for entering Custom Mode and applying power/fan settings.
///
/// Order verified against `refernce/03_power_fan/ec_mode.rs` + `wide_ctgp.rs` + `fan_table.rs`:
/// 1. Assert `APExist` (`0x0741` bit 0) and `ADDR_CUSTOM_MODE` (`0x0706` bit 0) FIRST so EC does not
///    overwrite custom PL limits with factory Turbo presets on trigger.
/// 2. Set Q-key white LED overrides (`0x0726` bit 7, `0x0727` bit 6 — preserving bit 3 AC/camera),
///    clear Office indicator on `0x0751` (preserving FanBoost bit 6), assert `0x07AB` Turbo bit `0x10`,
///    and clear `0x045B`.
/// 3. Write CPU `PL1 / PL2 / auto-PL4 / Intel TCC` (`0x0783..=0x0786`).
/// 4. Write RTX 5070 Ti Wide cTGP 3-register envelope (`0x0743`, `0x0744`, `0x0746`) + `0x0745 = 0xFF`.
/// 5. Write factory smooth fan ramp rate (`0x0787 = 0x85`, never `0x00`) and pulse `0x0767 = 0x20`
///    (preserving bit 4 USB always-on charge).
/// 6. If `fan_boost_active` is false:
///    - If `custom_fan_curve_enabled`: assert `0x07C5` bit 7, pre-latch `0x07C6` (`0x04 -> 0x00`),
///      write all 96 bytes `0x0F00..=0x0F5F`, and post-latch commit `0x07C6 = 0x04`.
///    - Otherwise: clear `0x07C5` bit 7 and release `0x07C6 = 0x00` so EC uses native auto fans.
pub fn build_custom_profile_plan(
    profile: &CustomProfileConfig,
    fan_boost_active: bool,
) -> (CustomProfileConfig, Vec<EcWriteOp>) {
    build_custom_profile_plan_for_tjmax(profile, fan_boost_active, INTEL_NATIVE_TJMAX_C)
}

pub fn build_custom_profile_plan_for_tjmax(
    profile: &CustomProfileConfig,
    fan_boost_active: bool,
    native_tjmax_c: u8,
) -> (CustomProfileConfig, Vec<EcWriteOp>) {
    let safe = sanitize_custom_profile_for_tjmax(profile, native_tjmax_c);
    let pl4 = compute_auto_pl4(safe.cpu_pl2_w);
    let tcc_byte =
        encode_intel_tcc_for_tjmax(safe.cpu_tcc_enabled, safe.cpu_tcc_target_c, native_tjmax_c);

    let tgp_offset = safe.gpu_base_tgp_w.saturating_sub(GPU_CTGP_FLOOR_W);
    let db_watts = if safe.gpu_db_enabled {
        safe.gpu_db_watts
    } else {
        0
    };
    let db_ctrl = if safe.gpu_db_enabled && db_watts > 0 {
        0x07
    } else {
        0x05
    };

    let mut ops = Vec::with_capacity(120);

    // 1. Keep-alive & Custom Mode enable FIRST (before trigger or mode index!)
    ops.push(EcWriteOp::new(
        ec::ADDR_AP_OEM_BYTE,
        mask::AP_EXIST_BIT,
        mask::AP_EXIST_BIT,
        "assert APExist keep-alive (bit 0)",
    ));
    ops.push(EcWriteOp::new(
        ec::ADDR_CUSTOM_MODE,
        mask::CUSTOM_MODE_ENABLE_BIT,
        mask::CUSTOM_MODE_ENABLE_BIT,
        "enable Custom mode flag (0x0706 bit 0 = 1) before power writes",
    ));

    // 2. Mode indicator & white Q-key LED (strictly preserving neighbor bits)
    ops.push(EcWriteOp::new(
        ec::ADDR_FAN_BOOST_CLAMP,
        FAN_BOOST_MODE_NIBBLE_MASK,
        0x10,
        "set Custom base indicator 0x10 on 0x0751 (preserves FanBoost bit 6)",
    ));
    ops.push(EcWriteOp::new(
        ec::ADDR_MODE_INDEX,
        mask::MODE_INDEX_BITS,
        mask::MODE_TURBO_BIT,
        "set Custom/Turbo base bit 4 (0x10; preserves Logo [7:5] and bit 0)",
    ));
    ops.push(EcWriteOp::new(
        ec::ADDR_AC_RECOVERY,
        mask::QKEY_WHITE_AC_RECOVERY_BIT,
        mask::QKEY_WHITE_AC_RECOVERY_BIT,
        "set Custom white Q-key LED override (bit 7; preserves bit 3 AC recovery)",
    ));
    ops.push(EcWriteOp::new(
        ec::ADDR_CAMERA_CUTOFF,
        mask::QKEY_WHITE_CAMERA_CUTOFF_BIT,
        mask::QKEY_WHITE_CAMERA_CUTOFF_BIT,
        "set Custom white Q-key LED override (bit 6; preserves bit 3 camera cutoff)",
    ));
    ops.push(EcWriteOp::pulse(
        ec::ADDR_TURBO_TRIGGER,
        0xFF,
        0x00,
        "clear silent/office trigger marker",
    ));

    // 3. CPU power & thermal limits
    ops.push(EcWriteOp::new(
        ec::ADDR_CUSTOM_PL1,
        0xFF,
        safe.cpu_pl1_w,
        format!("set custom CPU PL1 = {}W", safe.cpu_pl1_w),
    ));
    ops.push(EcWriteOp::new(
        ec::ADDR_CUSTOM_PL2,
        0xFF,
        safe.cpu_pl2_w,
        format!("set custom CPU PL2 = {}W", safe.cpu_pl2_w),
    ));
    ops.push(EcWriteOp::new(
        ec::ADDR_CUSTOM_PL4,
        0xFF,
        pl4,
        format!(
            "set auto-guarded CPU PL4 = {}W (PL2 + {}W buffer)",
            pl4, CPU_PL4_AUTO_MARGIN_W
        ),
    ));
    ops.push(EcWriteOp::new(
        ec::ADDR_CUSTOM_TCC,
        0xFF,
        tcc_byte,
        if safe.cpu_tcc_enabled {
            format!(
                "set Intel CPU TCC target {}°C (0x{:02X})",
                safe.cpu_tcc_target_c, tcc_byte
            )
        } else {
            format!("disable custom CPU TCC, restore factory offset (0x{tcc_byte:02X})")
        },
    ));

    // 4. GPU Wide cTGP power envelope (NEVER touches mirror registers 0x07C4/0x07D4/0x07D5)
    ops.push(EcWriteOp::new(
        ec::ADDR_DB_FLAG1,
        0xFF,
        0xFF,
        "ensure GPU driver handshake flag 0x0745 = 0xFF",
    ));
    ops.push(EcWriteOp::new(
        ec::ADDR_DB_CTRL1,
        mask::DB_CTRL1_ALLOWED_MASK,
        db_ctrl,
        format!(
            "set GPU Wide cTGP ctrl = 0x{db_ctrl:02X} (DB={})",
            safe.gpu_db_enabled
        ),
    ));
    ops.push(EcWriteOp::new(
        ec::ADDR_TGP_OFFSET,
        0xFF,
        tgp_offset,
        format!(
            "set GPU cTGP offset = {}W (Base TGP = {}W)",
            tgp_offset, safe.gpu_base_tgp_w
        ),
    ));
    ops.push(EcWriteOp::new(
        ec::ADDR_DB_WATTS1,
        0xFF,
        db_watts,
        format!("set GPU Dynamic Boost = {db_watts}W"),
    ));

    // 5. Factory smooth fan ramp rate & trigger latch (preserving bit 4 USB charging!)
    ops.push(EcWriteOp::new(
        ec::ADDR_FAN_RAMP_RATE,
        0xFF,
        FACTORY_SMOOTH_FAN_RAMP_RATE,
        format!(
            "set factory smooth EC fan ramp rate 0x{FACTORY_SMOOTH_FAN_RAMP_RATE:02X} (never 0x00)"
        ),
    ));
    ops.push(EcWriteOp::pulse(
        ec::ADDR_TRIGGER_BYTE,
        !mask::TRIGGER_USB_CHARGE_BIT,
        0x20,
        "pulse EC apply trigger to commit custom power limits (preserves USB charge bit 4)",
    ));

    // 6. Optional dual-channel 16-point RamFan1p5 custom fan table (skipped if Fan Boost is ON)
    if !fan_boost_active {
        if safe.custom_fan_curve_enabled {
            let table = build_ramfan1p5_table(&safe.cpu_fan_curve, &safe.gpu_fan_curve);

            ops.push(EcWriteOp::new(
                ec::ADDR_FAN_ISOLATED,
                mask::FAN_ISOLATED_ENABLE_BIT,
                mask::FAN_ISOLATED_ENABLE_BIT,
                "enable dual-channel independent fan curves (0x07C5 bit 7 = 1)",
            ));
            // Pre-latch reset pulse before writing 96-byte RAM fan table
            ops.push(EcWriteOp::pulse(
                ec::ADDR_FAN_TABLE_LATCH,
                mask::FAN_TABLE_LATCH_BIT,
                mask::FAN_TABLE_LATCH_BIT,
                "pre-latch RamFan1p5 assert",
            ));
            ops.push(EcWriteOp::pulse(
                ec::ADDR_FAN_TABLE_LATCH,
                mask::FAN_TABLE_LATCH_BIT,
                0x00,
                "pre-latch RamFan1p5 reset before table write",
            ));

            for (i, &val) in table.cpu_upt.iter().enumerate() {
                ops.push(EcWriteOp::new(
                    ec::ADDR_RAMFAN_CPU_UPT_BASE + i as u16,
                    0xFF,
                    val,
                    format!("RamFan CPU UpT[{i}]"),
                ));
            }
            for (i, &val) in table.cpu_downt.iter().enumerate() {
                ops.push(EcWriteOp::new(
                    ec::ADDR_RAMFAN_CPU_DOWNT_BASE + i as u16,
                    0xFF,
                    val,
                    format!("RamFan CPU DownT[{i}]"),
                ));
            }
            for (i, &val) in table.cpu_duty.iter().enumerate() {
                ops.push(EcWriteOp::new(
                    ec::ADDR_RAMFAN_CPU_DUTY_BASE + i as u16,
                    0xFF,
                    val,
                    format!("RamFan CPU Duty[{i}]"),
                ));
            }
            for (i, &val) in table.gpu_upt.iter().enumerate() {
                ops.push(EcWriteOp::new(
                    ec::ADDR_RAMFAN_GPU_UPT_BASE + i as u16,
                    0xFF,
                    val,
                    format!("RamFan GPU UpT[{i}]"),
                ));
            }
            for (i, &val) in table.gpu_downt.iter().enumerate() {
                ops.push(EcWriteOp::new(
                    ec::ADDR_RAMFAN_GPU_DOWNT_BASE + i as u16,
                    0xFF,
                    val,
                    format!("RamFan GPU DownT[{i}]"),
                ));
            }
            for (i, &val) in table.gpu_duty.iter().enumerate() {
                ops.push(EcWriteOp::new(
                    ec::ADDR_RAMFAN_GPU_DUTY_BASE + i as u16,
                    0xFF,
                    val,
                    format!("RamFan GPU Duty[{i}]"),
                ));
            }
            ops.push(EcWriteOp::new(
                ec::ADDR_RAMFAN_GPU_MAX_THRESHOLD1,
                0xFF,
                table.gpu_max_threshold1,
                "RamFan GPU max threshold 1",
            ));
            ops.push(EcWriteOp::new(
                ec::ADDR_RAMFAN_GPU_MAX_THRESHOLD2,
                0xFF,
                table.gpu_max_threshold2,
                "RamFan GPU max threshold 2",
            ));
            ops.push(EcWriteOp::new(
                ec::ADDR_RAMFAN_TABLE_CTRL,
                0xFF,
                table.table_ctrl,
                "RamFan table control byte (non-zero >= 0xA0)",
            ));

            // Post-latch commit
            ops.push(EcWriteOp::new(
                ec::ADDR_FAN_TABLE_LATCH,
                mask::FAN_TABLE_LATCH_BIT,
                mask::FAN_TABLE_LATCH_BIT,
                "post-latch commit RamFan1p5 table (0x07C6 bit 2 = 1)",
            ));
        } else {
            ops.push(EcWriteOp::new(
                ec::ADDR_FAN_ISOLATED,
                mask::FAN_ISOLATED_ENABLE_BIT,
                0x00,
                "disable custom isolated fan curve (return fans to EC auto)",
            ));
            ops.push(EcWriteOp::new(
                ec::ADDR_FAN_TABLE_LATCH,
                mask::FAN_TABLE_LATCH_BIT,
                0x00,
                "release RamFan1p5 latch (return fans to EC auto)",
            ));
        }
    }

    (safe, ops)
}

/// Applies a sanitized custom power & fan profile atomically through `SafeEcController`.
pub fn apply_custom_profile<E, W, P, S>(
    ctrl: &SafeEcController<'_, E, W, P, S>,
    probe: &PlatformProbeReport,
    policy: WriteGuardPolicy,
    dry_run: bool,
    profile: &CustomProfileConfig,
) -> Result<(CustomProfileConfig, TransactionReport)>
where
    E: EcBus,
    W: WmiTransport,
    P: ProcessScanner,
    S: ServiceInspector,
{
    let fan_boost_clamp = ctrl
        .read_ec_byte(ec::ADDR_FAN_BOOST_CLAMP)
        .map(|b| (b & mask::FAN_BOOST_CLAMP_BIT) != 0)
        .unwrap_or(false);
    let native_tjmax_c =
        detect_cpu_native_tjmax_c(&probe.identity.cpu_brand, &probe.identity.system_family);
    let (safe, ops) = build_custom_profile_plan_for_tjmax(profile, fan_boost_clamp, native_tjmax_c);
    let rep = ctrl.execute_transaction(probe, policy, dry_run, &ops, &[])?;
    Ok((safe, rep))
}
