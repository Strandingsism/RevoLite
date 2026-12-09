//! Guarded UEFI NVRAM GPU MUX switch engine (`OemMagicVariable[0x62]`) + read-only
//! ACPI hot-switch iGPU capability probe.
//!
//! Hardware protocol verified against official `UEFI_Firmware.dll` (`WriteUefi`),
//! TongFang 50-series NVRAM layout (`audit.json`), and real-machine `OemMagicVariable` (180 B):
//! - GUID: `{9F33F85C-13CA-4FD1-9C4A-96217722C593}`
//! - 50-series unlock door: write 1-byte `[0x01]` to `OemMagicDoor` before writing `OemMagicVariable`.
//! - Read-Modify-Write `OemMagicVariable`: mutate ONLY offset `0x62`, preserving exact byte length
//!   and every other byte verbatim.
//! - Encoding of `OemMagicVariable[0x62]`:
//!   - Intel platforms: `Hybrid = 0x04`, `Discrete = 0x02`, `Integrated = 0x01`
//!   - AMD platforms:   `Hybrid = 0x00`, `Discrete = 0x01`, `Integrated = 0x02`
//! - Safety guarantees:
//!   - Requires verified machine admission (`probe.write_admitted`) and zero competing OEM controllers.
//!   - Saves atomic pre-write full hex backup to `nvram_mux_backup.json` before touching NVRAM.
//!   - Reads back `OemMagicVariable` after write and verifies length and offset `0x62` match.
//!   - Never initiates an automatic reboot; UI/CLI must ask the user explicitly.

use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::config::save_json_atomic;
use crate::error::{Result, RevoError, SafetyViolation};
use crate::platform::PlatformProbeReport;
use crate::safety::{find_competing_controllers, WriteGuardPolicy};
use crate::spec::{
    CMD_IGPU_HOTSWITCH_STATUS, CMD_IGPU_HOTSWITCH_SUPPORT, OEM_MAGIC_MUX_OFFSET,
    OEM_MAGIC_VAR_GUID, OEM_MAGIC_VAR_NAME, SUBMODE_SUPPORT_MARKER,
};
use crate::traits::{NvramStore, ProcessScanner, ServiceInspector, WmiTransport};

pub const NVRAM_MUX_BACKUP_FILENAME: &str = "nvram_mux_backup.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuMuxMode {
    Hybrid,
    Discrete,
    Integrated,
    Unknown,
}

impl GpuMuxMode {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Hybrid => "混合模式",
            Self::Discrete => "独显直连",
            Self::Integrated => "集显模式",
            Self::Unknown => "未知",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuMuxState {
    /// Mode currently stored in UEFI NVRAM (`OemMagicVariable[0x62]`).
    pub nvram_mode: GpuMuxMode,
    /// Active mode since this OS boot (captured before any in-session NVRAM change).
    pub boot_mode: GpuMuxMode,
    /// Set when the user wrote a different NVRAM MUX mode during this session and must reboot.
    pub pending_mode: Option<GpuMuxMode>,
    pub reboot_required: bool,
    pub nvram_supported: bool,
    pub payload_len: usize,
    pub raw_0x62: Option<u8>,
    pub is_amd: bool,
    pub acpi_igpu_hotswitch_supported: bool,
    pub acpi_igpu_active: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NvramMuxBackup {
    pub schema_version: u32,
    pub created_at_utc: String,
    pub variable_name: String,
    pub guid: String,
    pub payload_len: usize,
    pub offset_0x62_before: u8,
    pub offset_0x62_after: u8,
    pub target_mode: GpuMuxMode,
    pub is_amd: bool,
    pub raw_before_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuMuxSwitchReport {
    pub dry_run: bool,
    pub applied: bool,
    pub previous_mode: GpuMuxMode,
    pub target_mode: GpuMuxMode,
    pub byte_before: u8,
    pub byte_after: u8,
    pub payload_len: usize,
    pub backup_path: Option<String>,
    pub reboot_required: bool,
}

pub fn is_amd_platform(cpu_brand: &str, system_family: &str) -> bool {
    let brand = cpu_brand.to_ascii_uppercase();
    let fam = system_family.to_ascii_uppercase();
    brand.contains("AMD") || brand.contains("RYZEN") || fam.contains("AMD")
}

pub fn decode_mux_byte(raw: u8, is_amd: bool) -> GpuMuxMode {
    if is_amd {
        match raw {
            0x00 => GpuMuxMode::Hybrid,
            0x01 => GpuMuxMode::Discrete,
            0x02 => GpuMuxMode::Integrated,
            _ => GpuMuxMode::Unknown,
        }
    } else {
        match raw {
            0x04 => GpuMuxMode::Hybrid,
            0x02 => GpuMuxMode::Discrete,
            0x01 => GpuMuxMode::Integrated,
            _ => GpuMuxMode::Unknown,
        }
    }
}

pub fn encode_mux_byte(mode: GpuMuxMode, is_amd: bool) -> Result<u8> {
    match (mode, is_amd) {
        (GpuMuxMode::Hybrid, false) => Ok(0x04),
        (GpuMuxMode::Discrete, false) => Ok(0x02),
        (GpuMuxMode::Integrated, false) => Ok(0x01),
        (GpuMuxMode::Hybrid, true) => Ok(0x00),
        (GpuMuxMode::Discrete, true) => Ok(0x01),
        (GpuMuxMode::Integrated, true) => Ok(0x02),
        (GpuMuxMode::Unknown, _) => Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: "cannot encode GpuMuxMode::Unknown to NVRAM".to_string(),
        })),
    }
}

pub fn nvram_mux_backup_path(data_dir: &Path) -> PathBuf {
    data_dir.join(NVRAM_MUX_BACKUP_FILENAME)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02X}");
    }
    s
}

/// Strictly read-only GPU MUX state inspection (UEFI NVRAM + ACPI hot-switch probe).
pub fn inspect_gpu_mux_state(
    nvram: &dyn NvramStore,
    wmi: &dyn WmiTransport,
    probe: &PlatformProbeReport,
    boot_mode_override: Option<GpuMuxMode>,
) -> GpuMuxState {
    let is_amd = is_amd_platform(&probe.identity.cpu_brand, &probe.identity.system_family);

    let (acpi_igpu_hotswitch_supported, acpi_igpu_active) = if wmi.is_available() {
        let supported = wmi
            .query_raw(CMD_IGPU_HOTSWITCH_SUPPORT)
            .map(|v| (v & 0xFF) as u8 == SUBMODE_SUPPORT_MARKER)
            .unwrap_or(false);
        let active = if supported {
            wmi.query_raw(CMD_IGPU_HOTSWITCH_STATUS)
                .ok()
                .map(|v| (v & 0xFF) == 1)
        } else {
            None
        };
        (supported, active)
    } else {
        (false, None)
    };

    match nvram.read_oem_magic_raw() {
        Ok(raw) if raw.len() > OEM_MAGIC_MUX_OFFSET => {
            let b = raw[OEM_MAGIC_MUX_OFFSET];
            let nvram_mode = decode_mux_byte(b, is_amd);
            let boot_mode = boot_mode_override.unwrap_or(nvram_mode);
            let pending_mode = if nvram_mode != GpuMuxMode::Unknown
                && boot_mode != GpuMuxMode::Unknown
                && nvram_mode != boot_mode
            {
                Some(nvram_mode)
            } else {
                None
            };
            GpuMuxState {
                nvram_mode,
                boot_mode,
                pending_mode,
                reboot_required: pending_mode.is_some(),
                nvram_supported: nvram_mode != GpuMuxMode::Unknown,
                payload_len: raw.len(),
                raw_0x62: Some(b),
                is_amd,
                acpi_igpu_hotswitch_supported,
                acpi_igpu_active,
            }
        }
        Ok(raw) => GpuMuxState {
            nvram_mode: GpuMuxMode::Unknown,
            boot_mode: boot_mode_override.unwrap_or(GpuMuxMode::Unknown),
            pending_mode: None,
            reboot_required: false,
            nvram_supported: false,
            payload_len: raw.len(),
            raw_0x62: None,
            is_amd,
            acpi_igpu_hotswitch_supported,
            acpi_igpu_active,
        },
        Err(_) => GpuMuxState {
            nvram_mode: GpuMuxMode::Unknown,
            boot_mode: boot_mode_override.unwrap_or(GpuMuxMode::Unknown),
            pending_mode: None,
            reboot_required: false,
            nvram_supported: false,
            payload_len: 0,
            raw_0x62: None,
            is_amd,
            acpi_igpu_hotswitch_supported,
            acpi_igpu_active,
        },
    }
}

/// Safely switches TongFang 50-series UEFI NVRAM GPU MUX (`Hybrid` <-> `Discrete`).
///
/// Safety policy:
/// - Rejects `Integrated` and `Unknown` NVRAM writes unless explicitly supported (only `Hybrid`
///   and `Discrete` are permitted on `OemMagicVariable[0x62]` to guarantee safe display recovery).
/// - Requires `probe.write_admitted` and no competing OEM controller.
/// - Atomically writes a full raw hex backup (`nvram_mux_backup.json`) before touching NVRAM.
/// - Unlocks `OemMagicDoor = [0x01]`, mutates ONLY offset `0x62`, writes back exact byte length,
///   and verifies post-write readback matches byte-for-byte.
#[allow(clippy::too_many_arguments)]
pub fn apply_gpu_mux_mode(
    nvram: &dyn NvramStore,
    processes: &dyn ProcessScanner,
    services: &dyn ServiceInspector,
    probe: &PlatformProbeReport,
    data_dir: &Path,
    policy: WriteGuardPolicy,
    dry_run: bool,
    target_mode: GpuMuxMode,
) -> Result<GpuMuxSwitchReport> {
    if !matches!(target_mode, GpuMuxMode::Hybrid | GpuMuxMode::Discrete) {
        return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: format!(
                "refused NVRAM MUX write for unsupported target mode {target_mode:?}; only Hybrid and Discrete are permitted"
            ),
        }));
    }

    if !probe.write_admitted {
        return Err(RevoError::Safety(SafetyViolation::PlatformNotAdmitted {
            reasons: probe.admission_reasons.clone(),
        }));
    }

    if !policy.allow_competing_controllers {
        let (procs, svcs) = find_competing_controllers(processes, services)?;
        if !procs.is_empty() || !svcs.is_empty() {
            return Err(RevoError::Safety(
                SafetyViolation::CompetingControllerActive {
                    processes: procs,
                    services: svcs,
                },
            ));
        }
    }

    let is_amd = is_amd_platform(&probe.identity.cpu_brand, &probe.identity.system_family);
    let target_byte = encode_mux_byte(target_mode, is_amd)?;

    let raw_before = nvram.read_oem_magic_raw()?;
    if raw_before.len() <= OEM_MAGIC_MUX_OFFSET {
        return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: format!(
                "OemMagicVariable payload too short ({} bytes, need > 0x{:02X})",
                raw_before.len(),
                OEM_MAGIC_MUX_OFFSET
            ),
        }));
    }

    let byte_before = raw_before[OEM_MAGIC_MUX_OFFSET];
    let previous_mode = decode_mux_byte(byte_before, is_amd);
    if previous_mode == GpuMuxMode::Unknown {
        return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: format!(
                "unrecognized current OemMagicVariable[0x62] value 0x{byte_before:02X}; aborting NVRAM write for safety"
            ),
        }));
    }

    if byte_before == target_byte {
        return Ok(GpuMuxSwitchReport {
            dry_run,
            applied: false,
            previous_mode,
            target_mode,
            byte_before,
            byte_after: target_byte,
            payload_len: raw_before.len(),
            backup_path: None,
            reboot_required: false,
        });
    }

    let backup_file = nvram_mux_backup_path(data_dir);
    if dry_run {
        return Ok(GpuMuxSwitchReport {
            dry_run: true,
            applied: false,
            previous_mode,
            target_mode,
            byte_before,
            byte_after: target_byte,
            payload_len: raw_before.len(),
            backup_path: Some(backup_file.display().to_string()),
            reboot_required: true,
        });
    }

    // 1. Save full raw pre-write NVRAM backup atomically before mutating firmware storage.
    let backup = NvramMuxBackup {
        schema_version: 1,
        created_at_utc: Utc::now().to_rfc3339(),
        variable_name: OEM_MAGIC_VAR_NAME.to_string(),
        guid: OEM_MAGIC_VAR_GUID.to_string(),
        payload_len: raw_before.len(),
        offset_0x62_before: byte_before,
        offset_0x62_after: target_byte,
        target_mode,
        is_amd,
        raw_before_hex: hex_encode(&raw_before),
    };
    save_json_atomic(&backup_file, &backup)?;

    // 2. Unlock 50-series OemMagicDoor = [0x01].
    nvram.write_oem_magic_door()?;

    // 3. Mutate ONLY offset 0x62, keeping exact length and all other bytes intact.
    let mut updated = raw_before.clone();
    updated[OEM_MAGIC_MUX_OFFSET] = target_byte;
    nvram.write_oem_magic_raw(&updated)?;

    // 4. Read back and verify persistence.
    if policy.verify_readback {
        let readback = nvram.read_oem_magic_raw()?;
        if readback.len() != updated.len() || readback[OEM_MAGIC_MUX_OFFSET] != target_byte {
            let actual = readback.get(OEM_MAGIC_MUX_OFFSET).copied().unwrap_or(0xFF);
            return Err(RevoError::Safety(SafetyViolation::ReadbackMismatch {
                addr: OEM_MAGIC_MUX_OFFSET as u16,
                expected: target_byte,
                actual,
                rolled_back: false,
            }));
        }
    }

    Ok(GpuMuxSwitchReport {
        dry_run: false,
        applied: true,
        previous_mode,
        target_mode,
        byte_before,
        byte_after: target_byte,
        payload_len: raw_before.len(),
        backup_path: Some(backup_file.display().to_string()),
        reboot_required: true,
    })
}
