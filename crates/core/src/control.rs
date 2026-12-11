//! Ground-truth TongFang RTX 50-series controlled EC write operations:
//! - Standard performance modes (`Office`, `Balance`, `Turbo` + `TurboSubmode`)
//! - Hardware Fan Boost (`on` / `off`)
//! - One-command safe `reset` (Balance + FanBoost OFF + clear Custom/IsolatedFan)
//!
//! All register masks and sequences strictly match real-hardware capture in
//! `docs/hardware-ground-truth-yaoshi-xxaf55.md` and pass through `SafeEcController`.

use serde::{Deserialize, Serialize};

use crate::error::{Result, RevoError, SafetyViolation};
use crate::platform::PlatformProbeReport;
use crate::safety::{EcWriteOp, SafeEcController, TransactionReport, WriteGuardPolicy};
use crate::spec::{ec, mask, CMD_SUBMODE_EXTREME, CMD_SUBMODE_SILENT};
use crate::traits::{EcBus, ProcessScanner, ServiceInspector, WmiTransport};

/// Q-key mode indicator bits inside `ADDR_FAN_BOOST_CLAMP (0x0751)`:
/// preserves Bit 6 (`FAN_BOOST_CLAMP_BIT = 0x40`) and lower nibble `[3:0]`.
const FAN_BOOST_MODE_NIBBLE_MASK: u8 = 0xF0 & !mask::FAN_BOOST_CLAMP_BIT; // 0xB0

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceMode {
    Office,
    Balance,
    Turbo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurboSubmode {
    Silent,
    Extreme,
}

/// Builds the verified EC write ops and trailing WMI commands for switching standard performance mode.
///
/// Design invariants verified on MECHREVO YAOSHI Series-XxAF55xx:
/// - Does NOT overwrite CPU PL1/PL2/PL4/TCC (EC firmware automatically loads factory tables).
/// - Does NOT overwrite 96-byte `RamFan1p5` (EC firmware manages native curves).
/// - Clears `ADDR_CUSTOM_MODE` bit 0 and `ADDR_FAN_ISOLATED` bit 7 when leaving Custom mode.
/// - Preserves `ADDR_FAN_BOOST_CLAMP` bit 6 (Fan Boost), `ADDR_MODE_INDEX` Logo bits `[7:5,0]`,
///   `ADDR_TRIGGER_BYTE` bit 4 (USB charge), `ADDR_AC_RECOVERY` bit 3, `ADDR_CAMERA_CUTOFF` bit 3.
/// - Marks self-clearing `ADDR_TRIGGER_BYTE (0x0767)` and `ADDR_TURBO_TRIGGER (0x045B)` as pulse ops.
pub fn build_mode_plan(
    probe: &PlatformProbeReport,
    mode: PerformanceMode,
    submode: Option<TurboSubmode>,
) -> Result<(Vec<EcWriteOp>, Vec<u64>)> {
    if submode.is_some() && mode != PerformanceMode::Turbo {
        return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: "--submode is only valid with `turbo` mode".to_string(),
        }));
    }

    if submode.is_some() && !probe.wmi.turbo_submode_supported {
        return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: "turbo submode is not supported on this platform".to_string(),
        }));
    }

    let mut ops = vec![
        EcWriteOp::new(
            ec::ADDR_AP_OEM_BYTE,
            mask::AP_EXIST_BIT,
            mask::AP_EXIST_BIT,
            "assert APExist keep-alive (bit 0)",
        ),
        EcWriteOp::new(
            ec::ADDR_CUSTOM_MODE,
            mask::CUSTOM_MODE_ENABLE_BIT,
            0x00,
            "clear Custom mode flag (bit 0)",
        ),
        EcWriteOp::new(
            ec::ADDR_FAN_ISOLATED,
            mask::FAN_ISOLATED_ENABLE_BIT,
            0x00,
            "clear isolated fan lock (bit 7) to return fans to EC control",
        ),
        EcWriteOp::new(
            ec::ADDR_FAN_TABLE_LATCH,
            mask::FAN_TABLE_LATCH_BIT,
            0x00,
            "release RamFan1p5 latch (bit 2) to return to EC ROM fan curve",
        ),
        EcWriteOp::new(
            ec::ADDR_AC_RECOVERY,
            mask::QKEY_WHITE_AC_RECOVERY_BIT,
            0x00,
            "clear Custom white Q-key LED override (bit 7; preserves bit 3 AC recovery)",
        ),
        EcWriteOp::new(
            ec::ADDR_CAMERA_CUTOFF,
            mask::QKEY_WHITE_CAMERA_CUTOFF_BIT,
            0x00,
            "clear Custom white Q-key LED override (bit 6; preserves bit 3 camera cutoff)",
        ),
    ];

    let mut wmi_cmds = Vec::new();

    match mode {
        PerformanceMode::Office => {
            ops.push(EcWriteOp::new(
                ec::ADDR_FAN_BOOST_CLAMP,
                FAN_BOOST_MODE_NIBBLE_MASK,
                0xA0,
                "set Office Q-key indicator 0xA0 (preserves FanBoost bit 6)",
            ));
            ops.push(EcWriteOp::new(
                ec::ADDR_MODE_INDEX,
                mask::MODE_INDEX_BITS,
                0x00,
                "set Office mode bits 0x00 (preserves Logo brightness [7:5] and bit 0)",
            ));
            ops.push(EcWriteOp::pulse(
                ec::ADDR_TURBO_TRIGGER,
                0xFF,
                0x01,
                "mark silent/office trigger",
            ));
            ops.push(EcWriteOp::pulse(
                ec::ADDR_TRIGGER_BYTE,
                !mask::TRIGGER_USB_CHARGE_BIT,
                0x28,
                "pulse Office silent trigger (preserves bit 4 USB charge)",
            ));
        }
        PerformanceMode::Balance => {
            ops.push(EcWriteOp::new(
                ec::ADDR_FAN_BOOST_CLAMP,
                FAN_BOOST_MODE_NIBBLE_MASK,
                0x00,
                "set Balance Q-key indicator 0x00 (preserves FanBoost bit 6)",
            ));
            ops.push(EcWriteOp::new(
                ec::ADDR_MODE_INDEX,
                mask::MODE_INDEX_BITS,
                0x00,
                "set Balance mode bits 0x00 (preserves Logo brightness [7:5] and bit 0)",
            ));
            ops.push(EcWriteOp::pulse(
                ec::ADDR_TURBO_TRIGGER,
                0xFF,
                0x00,
                "clear silent/turbo trigger marker",
            ));
            ops.push(EcWriteOp::pulse(
                ec::ADDR_TRIGGER_BYTE,
                !mask::TRIGGER_USB_CHARGE_BIT,
                0x20,
                "pulse Balance mode apply trigger (preserves bit 4 USB charge)",
            ));
        }
        PerformanceMode::Turbo => {
            ops.push(EcWriteOp::new(
                ec::ADDR_FAN_BOOST_CLAMP,
                FAN_BOOST_MODE_NIBBLE_MASK,
                0x10,
                "set Turbo Q-key indicator 0x10 (preserves FanBoost bit 6)",
            ));
            ops.push(EcWriteOp::new(
                ec::ADDR_MODE_INDEX,
                mask::MODE_INDEX_BITS,
                mask::MODE_TURBO_BIT,
                "set Turbo mode bit 4 (0x10; preserves Logo brightness [7:5] and bit 0)",
            ));
            ops.push(EcWriteOp::pulse(
                ec::ADDR_TURBO_TRIGGER,
                0xFF,
                0x00,
                "clear silent/turbo trigger marker",
            ));
            if let Some(sub) = submode {
                let (bit_val, cmd, label) = match sub {
                    TurboSubmode::Silent => (
                        mask::TURBO_SUBMODE_SILENT_BIT,
                        CMD_SUBMODE_SILENT,
                        "set Turbo Silent submode (0x0735 bit 0 = 1)",
                    ),
                    TurboSubmode::Extreme => (
                        0x00,
                        CMD_SUBMODE_EXTREME,
                        "set Turbo Extreme submode (0x0735 bit 0 = 0)",
                    ),
                };
                ops.push(EcWriteOp::new(
                    ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE,
                    mask::TURBO_SUBMODE_SILENT_BIT,
                    bit_val,
                    label,
                ));
                wmi_cmds.push(cmd);
            }
            ops.push(EcWriteOp::pulse(
                ec::ADDR_TRIGGER_BYTE,
                !mask::TRIGGER_USB_CHARGE_BIT,
                0x20,
                "pulse Turbo mode apply trigger (preserves bit 4 USB charge)",
            ));
        }
    }

    Ok((ops, wmi_cmds))
}

/// Builds the verified single-bit Fan Boost toggle plan (`ADDR_FAN_BOOST_CLAMP` bit 6).
pub fn build_fan_boost_plan(enable: bool) -> Vec<EcWriteOp> {
    let val = if enable {
        mask::FAN_BOOST_CLAMP_BIT
    } else {
        0x00
    };
    let desc = if enable {
        "enable Fan Boost clamp (0x0751 bit 6 = 1; preserves mode indicator)"
    } else {
        "disable Fan Boost clamp (0x0751 bit 6 = 0; returns to automatic EC fan curve)"
    };
    vec![
        EcWriteOp::new(
            ec::ADDR_AP_OEM_BYTE,
            mask::AP_EXIST_BIT,
            mask::AP_EXIST_BIT,
            "assert APExist keep-alive (bit 0)",
        ),
        EcWriteOp::new(
            ec::ADDR_FAN_BOOST_CLAMP,
            mask::FAN_BOOST_CLAMP_BIT,
            val,
            desc,
        ),
    ]
}

/// Builds the safe panic-recovery reset plan: Balance mode + Fan Boost OFF + Auto EC fans.
pub fn build_reset_plan() -> Vec<EcWriteOp> {
    vec![
        EcWriteOp::new(
            ec::ADDR_AP_OEM_BYTE,
            mask::AP_EXIST_BIT,
            mask::AP_EXIST_BIT,
            "assert APExist keep-alive (bit 0)",
        ),
        EcWriteOp::new(
            ec::ADDR_CUSTOM_MODE,
            mask::CUSTOM_MODE_ENABLE_BIT,
            0x00,
            "clear Custom mode flag (bit 0)",
        ),
        EcWriteOp::new(
            ec::ADDR_FAN_ISOLATED,
            mask::FAN_ISOLATED_ENABLE_BIT,
            0x00,
            "clear isolated fan lock (bit 7)",
        ),
        EcWriteOp::new(
            ec::ADDR_FAN_TABLE_LATCH,
            mask::FAN_TABLE_LATCH_BIT,
            0x00,
            "release RamFan1p5 latch (bit 2)",
        ),
        EcWriteOp::new(
            ec::ADDR_AC_RECOVERY,
            mask::QKEY_WHITE_AC_RECOVERY_BIT,
            0x00,
            "clear Custom white Q-key LED override (bit 7)",
        ),
        EcWriteOp::new(
            ec::ADDR_CAMERA_CUTOFF,
            mask::QKEY_WHITE_CAMERA_CUTOFF_BIT,
            0x00,
            "clear Custom white Q-key LED override (bit 6)",
        ),
        EcWriteOp::new(
            ec::ADDR_FAN_BOOST_CLAMP,
            0xF0,
            0x00,
            "reset to Balance indicator (0x00) and disable Fan Boost clamp (bit 6 = 0)",
        ),
        EcWriteOp::new(
            ec::ADDR_MODE_INDEX,
            mask::MODE_INDEX_BITS,
            0x00,
            "reset mode bits to Balance 0x00 (preserves Logo bits [7:5,0])",
        ),
        EcWriteOp::pulse(
            ec::ADDR_TURBO_TRIGGER,
            0xFF,
            0x00,
            "clear silent/turbo trigger marker",
        ),
        EcWriteOp::pulse(
            ec::ADDR_TRIGGER_BYTE,
            !mask::TRIGGER_USB_CHARGE_BIT,
            0x20,
            "pulse EC apply trigger to restore factory Balance table",
        ),
    ]
}

pub fn apply_performance_mode<E, W, P, S>(
    ctrl: &SafeEcController<'_, E, W, P, S>,
    probe: &PlatformProbeReport,
    policy: WriteGuardPolicy,
    dry_run: bool,
    mode: PerformanceMode,
    submode: Option<TurboSubmode>,
) -> Result<TransactionReport>
where
    E: EcBus,
    W: WmiTransport,
    P: ProcessScanner,
    S: ServiceInspector,
{
    let (ops, wmi_cmds) = build_mode_plan(probe, mode, submode)?;
    ctrl.execute_transaction(probe, policy, dry_run, &ops, &wmi_cmds)
}

pub fn apply_fan_boost<E, W, P, S>(
    ctrl: &SafeEcController<'_, E, W, P, S>,
    probe: &PlatformProbeReport,
    policy: WriteGuardPolicy,
    dry_run: bool,
    enable: bool,
) -> Result<TransactionReport>
where
    E: EcBus,
    W: WmiTransport,
    P: ProcessScanner,
    S: ServiceInspector,
{
    let ops = build_fan_boost_plan(enable);
    ctrl.execute_transaction(probe, policy, dry_run, &ops, &[])
}

pub fn apply_reset<E, W, P, S>(
    ctrl: &SafeEcController<'_, E, W, P, S>,
    probe: &PlatformProbeReport,
    policy: WriteGuardPolicy,
    dry_run: bool,
) -> Result<TransactionReport>
where
    E: EcBus,
    W: WmiTransport,
    P: ProcessScanner,
    S: ServiceInspector,
{
    let ops = build_reset_plan();
    ctrl.execute_transaction(probe, policy, dry_run, &ops, &[])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareToggleState {
    pub win_lock: bool,
    pub usb_charge: bool,
    pub ac_recovery: bool,
    pub win_lock_supported: bool,
    pub usb_charge_supported: bool,
    pub ac_recovery_supported: bool,
}

/// Reads current hardware toggle bits and capability flags (strictly read-only).
pub fn read_hardware_toggles(
    ec_bus: &dyn EcBus,
    probe: &PlatformProbeReport,
) -> Option<HardwareToggleState> {
    if !ec_bus.is_available() {
        return None;
    }
    let vals = ec_bus
        .read_bytes(&[
            ec::ADDR_STATUS_BYTE,
            ec::ADDR_TRIGGER_BYTE,
            ec::ADDR_AC_RECOVERY,
        ])
        .ok()?;
    if vals.len() != 3 {
        return None;
    }

    let win_lock_supported = probe
        .ec
        .support_byte1
        .map(|b| (b & mask::SUPPORT1_WINLOCK_BIT) != 0)
        .unwrap_or(false);
    let ac_recovery_supported = probe
        .identity
        .oem_registry_ac_recovery_support
        .unwrap_or(false);
    let usb_charge_supported = probe.tier == crate::platform::PlatformTier::Blackwell50Series;

    Some(HardwareToggleState {
        win_lock: (vals[0] & mask::STATUS_WINLOCK_BIT) != 0,
        usb_charge: (vals[1] & mask::TRIGGER_USB_CHARGE_BIT) != 0,
        ac_recovery: (vals[2] & mask::AC_RECOVERY_BIT) != 0,
        win_lock_supported,
        usb_charge_supported,
        ac_recovery_supported,
    })
}

/// Toggles hardware Win-Key lock using `ADDR_TRIGGER_BYTE` bit 0 pulse only if current state differs.
pub fn apply_win_lock<E, W, P, S>(
    ctrl: &SafeEcController<'_, E, W, P, S>,
    probe: &PlatformProbeReport,
    policy: WriteGuardPolicy,
    dry_run: bool,
    enable: bool,
) -> Result<TransactionReport>
where
    E: EcBus,
    W: WmiTransport,
    P: ProcessScanner,
    S: ServiceInspector,
{
    let supported = probe
        .ec
        .support_byte1
        .map(|b| (b & mask::SUPPORT1_WINLOCK_BIT) != 0)
        .unwrap_or(false);
    if !supported {
        return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: "Win-key lock is not supported by motherboard EC flags".to_string(),
        }));
    }

    let status_byte = ctrl.read_ec_byte(ec::ADDR_STATUS_BYTE)?;
    let currently_locked = (status_byte & mask::STATUS_WINLOCK_BIT) != 0;
    if currently_locked == enable {
        return ctrl.execute_transaction(probe, policy, dry_run, &[], &[]);
    }

    let ops = vec![
        EcWriteOp::new(
            ec::ADDR_AP_OEM_BYTE,
            mask::AP_EXIST_BIT,
            mask::AP_EXIST_BIT,
            "assert APExist keep-alive (bit 0)",
        ),
        EcWriteOp::pulse(
            ec::ADDR_TRIGGER_BYTE,
            mask::TRIGGER_WINLOCK_BIT,
            mask::TRIGGER_WINLOCK_BIT,
            if enable {
                "pulse Win-key lock ON (0x0767 bit 0)"
            } else {
                "pulse Win-key lock OFF (0x0767 bit 0)"
            },
        ),
    ];
    ctrl.execute_transaction(probe, policy, dry_run, &ops, &[])
}

/// Toggles persistent USB always-on charging (`ADDR_TRIGGER_BYTE` bit 4 = `0x10`) with readback check.
pub fn apply_usb_charge<E, W, P, S>(
    ctrl: &SafeEcController<'_, E, W, P, S>,
    probe: &PlatformProbeReport,
    policy: WriteGuardPolicy,
    dry_run: bool,
    enable: bool,
) -> Result<TransactionReport>
where
    E: EcBus,
    W: WmiTransport,
    P: ProcessScanner,
    S: ServiceInspector,
{
    let val = if enable {
        mask::TRIGGER_USB_CHARGE_BIT
    } else {
        0x00
    };
    let ops = vec![
        EcWriteOp::new(
            ec::ADDR_AP_OEM_BYTE,
            mask::AP_EXIST_BIT,
            mask::AP_EXIST_BIT,
            "assert APExist keep-alive (bit 0)",
        ),
        EcWriteOp::new(
            ec::ADDR_TRIGGER_BYTE,
            mask::TRIGGER_USB_CHARGE_BIT,
            val,
            if enable {
                "enable USB always-on charging (0x0767 bit 4 = 1)"
            } else {
                "disable USB always-on charging (0x0767 bit 4 = 0)"
            },
        ),
    ];
    ctrl.execute_transaction(probe, policy, dry_run, &ops, &[])
}

/// Toggles AC power recovery (`ADDR_AC_RECOVERY` bit 3 = `0x08`) while preserving bit 7 Q-key white LED.
pub fn apply_ac_recovery<E, W, P, S>(
    ctrl: &SafeEcController<'_, E, W, P, S>,
    probe: &PlatformProbeReport,
    policy: WriteGuardPolicy,
    dry_run: bool,
    enable: bool,
) -> Result<TransactionReport>
where
    E: EcBus,
    W: WmiTransport,
    P: ProcessScanner,
    S: ServiceInspector,
{
    if !probe
        .identity
        .oem_registry_ac_recovery_support
        .unwrap_or(false)
    {
        return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: "AC power recovery switch is not supported on this platform".to_string(),
        }));
    }
    let val = if enable { mask::AC_RECOVERY_BIT } else { 0x00 };
    let ops = vec![
        EcWriteOp::new(
            ec::ADDR_AP_OEM_BYTE,
            mask::AP_EXIST_BIT,
            mask::AP_EXIST_BIT,
            "assert APExist keep-alive (bit 0)",
        ),
        EcWriteOp::new(
            ec::ADDR_AC_RECOVERY,
            mask::AC_RECOVERY_BIT,
            val,
            if enable {
                "enable AC power recovery (0x0726 bit 3 = 1; preserves bit 7)"
            } else {
                "disable AC power recovery (0x0726 bit 3 = 0; preserves bit 7)"
            },
        ),
    ];
    ctrl.execute_transaction(probe, policy, dry_run, &ops, &[])
}

/// Asserts or clears `ADDR_AP_OEM_BYTE (0x0741)` Bit 0 (`APExist`) via `SafeEcController`.
///
/// When `APExist = 1`, TongFang EC delegates physical mode-key presses (`WMI 0xB0`)
/// to software instead of autonomously cycling only the 3 ROM modes (Office / Balance / Turbo).
/// Clearing `APExist = 0` on clean exit hands physical mode switching back to EC firmware.
pub fn apply_ap_exist<E, W, P, S>(
    ctrl: &SafeEcController<'_, E, W, P, S>,
    probe: &PlatformProbeReport,
    policy: WriteGuardPolicy,
    dry_run: bool,
    enable: bool,
) -> Result<TransactionReport>
where
    E: EcBus,
    W: WmiTransport,
    P: ProcessScanner,
    S: ServiceInspector,
{
    let val = if enable { mask::AP_EXIST_BIT } else { 0x00 };
    let ops = vec![EcWriteOp::new(
        ec::ADDR_AP_OEM_BYTE,
        mask::AP_EXIST_BIT,
        val,
        if enable {
            "assert APExist keep-alive (0x0741 bit 0 = 1)"
        } else {
            "clear APExist keep-alive (0x0741 bit 0 = 0)"
        },
    )];
    ctrl.execute_transaction(probe, policy, dry_run, &ops, &[])
}
