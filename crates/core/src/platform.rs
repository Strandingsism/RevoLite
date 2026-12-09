//! Read-only platform probe and 50-series write-admission arbitration.

use serde::{Deserialize, Serialize};

use crate::error::RevoError;
use crate::spec::{
    ec, mask, CMD_SUBMODE_SUPPORT, MIN_50_SERIES_AP_VERSION, SUBMODE_SUPPORT_MARKER,
    VERIFIED_MACHINE_PROFILES,
};
use crate::traits::{
    EcBus, NvramOemMagic, NvramReader, SystemIdentity, SystemIdentityReader, WmiTransport,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformTier {
    Blackwell50Series,
    Unsupported,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcProbeInfo {
    pub acpi_driver_available: bool,
    pub project_id: Option<u8>,
    pub platform_real_id: Option<u8>,
    pub ap_oem_byte: Option<u8>,
    pub ap_exist: Option<bool>,
    pub support_byte1: Option<u8>,
    pub support_byte2: Option<u8>,
    pub ap_bios_byte: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WmiProbeInfo {
    pub mulong_available: bool,
    pub turbo_submode_raw: Option<u64>,
    pub turbo_submode_supported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NvramProbeInfo {
    pub available: bool,
    pub ap_version: Option<u8>,
    pub payload_len: Option<usize>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformProbeReport {
    pub identity: SystemIdentity,
    pub nvram: NvramProbeInfo,
    pub ec: EcProbeInfo,
    pub wmi: WmiProbeInfo,
    pub tier: PlatformTier,
    pub matched_profile: Option<String>,
    pub write_admitted: bool,
    pub admission_reasons: Vec<String>,
}

pub fn probe_platform(
    ec_bus: &dyn EcBus,
    wmi: &dyn WmiTransport,
    nvram: &dyn NvramReader,
    identity_reader: &dyn SystemIdentityReader,
) -> PlatformProbeReport {
    let identity = identity_reader.read_identity().unwrap_or_default();

    let nvram_info = match nvram.read_oem_magic() {
        Ok(NvramOemMagic {
            payload_len,
            ap_version,
            ..
        }) => NvramProbeInfo {
            available: true,
            ap_version: Some(ap_version),
            payload_len: Some(payload_len),
            error: None,
        },
        Err(RevoError::PrivilegeRequired(msg)) => NvramProbeInfo {
            available: false,
            ap_version: None,
            payload_len: None,
            error: Some(format!("privilege_required: {msg}")),
        },
        Err(err) => NvramProbeInfo {
            available: false,
            ap_version: None,
            payload_len: None,
            error: Some(err.to_string()),
        },
    };

    let acpi_available = ec_bus.is_available();
    let ec_info = if acpi_available {
        let project_id = ec_bus.read_byte(ec::ADDR_PROJECT_ID).ok();
        let platform_real_id = ec_bus.read_byte(ec::ADDR_PLATFORM_REAL_ID).ok();
        let ap_oem_byte = ec_bus.read_byte(ec::ADDR_AP_OEM_BYTE).ok();
        let support_byte1 = ec_bus.read_byte(ec::ADDR_SUPPORT_BYTE1).ok();
        let support_byte2 = ec_bus.read_byte(ec::ADDR_SUPPORT_BYTE2).ok();
        let ap_bios_byte = ec_bus.read_byte(ec::ADDR_AP_BIOS_BYTE).ok();
        EcProbeInfo {
            acpi_driver_available: true,
            project_id,
            platform_real_id,
            ap_oem_byte,
            ap_exist: ap_oem_byte.map(|b| (b & mask::AP_EXIST_BIT) != 0),
            support_byte1,
            support_byte2,
            ap_bios_byte,
        }
    } else {
        EcProbeInfo {
            acpi_driver_available: false,
            project_id: None,
            platform_real_id: None,
            ap_oem_byte: None,
            ap_exist: None,
            support_byte1: None,
            support_byte2: None,
            ap_bios_byte: None,
        }
    };

    let mulong_available = wmi.is_available();
    let turbo_submode_raw = if mulong_available {
        wmi.query_raw(CMD_SUBMODE_SUPPORT).ok()
    } else {
        None
    };
    let turbo_submode_wmi_ok = turbo_submode_raw
        .map(|v| (v & 0xFF) as u8 == SUBMODE_SUPPORT_MARKER)
        .unwrap_or(false);
    let turbo_submode_supported =
        turbo_submode_wmi_ok || identity.oem_registry_turbo_submode_support.unwrap_or(false);

    let wmi_info = WmiProbeInfo {
        mulong_available,
        turbo_submode_raw,
        turbo_submode_supported,
    };

    // Determine effective APVersion (NVRAM authoritative; OEM registry noted as secondary info).
    let effective_ap_version = nvram_info.ap_version.or(identity.oem_registry_ap_version);
    let tier = match effective_ap_version {
        Some(v) if v >= MIN_50_SERIES_AP_VERSION => PlatformTier::Blackwell50Series,
        Some(_) => PlatformTier::Unsupported,
        None => PlatformTier::Unknown,
    };

    // Strict dual-lock write admission evaluation.
    let mut reasons = Vec::new();
    if !ec_info.acpi_driver_available {
        reasons.push(r"\\.\ACPIDriver is not available".to_string());
    }
    match nvram_info.ap_version {
        Some(v) if v >= MIN_50_SERIES_AP_VERSION => {}
        Some(v) => reasons.push(format!(
            "UEFI NVRAM APVersion={v} < {MIN_50_SERIES_AP_VERSION} (not 50-series)"
        )),
        None => reasons.push(
            "UEFI NVRAM OemMagicVariable unreadable (run as Administrator to verify APVersion >= 25)"
                .to_string(),
        ),
    }

    let matched = VERIFIED_MACHINE_PROFILES.iter().find(|profile| {
        let mfg_ok = identity
            .manufacturer
            .to_ascii_uppercase()
            .starts_with(profile.manufacturer_prefix);
        let board_ok = identity
            .baseboard_product
            .starts_with(profile.baseboard_prefix);
        let ec_pid_ok = ec_info.project_id == Some(profile.ec_project_id);
        let bios_pid_ok = identity
            .bios_project_id
            .as_deref()
            .map(|pid| pid.eq_ignore_ascii_case(profile.bios_project_id))
            .unwrap_or(false);
        mfg_ok && board_ok && ec_pid_ok && bios_pid_ok
    });

    let matched_profile = matched.map(|p| p.id.to_string());
    if matched.is_none() {
        reasons.push(format!(
            "machine fingerprint not in verified MVP profile list (mfg='{}', board='{}', bios_pid={:?}, ec_project_id={:?})",
            identity.manufacturer,
            identity.baseboard_product,
            identity.bios_project_id,
            ec_info.project_id
        ));
    }

    let write_admitted = reasons.is_empty();

    PlatformProbeReport {
        identity,
        nvram: nvram_info,
        ec: ec_info,
        wmi: wmi_info,
        tier,
        matched_profile,
        write_admitted,
        admission_reasons: reasons,
    }
}
