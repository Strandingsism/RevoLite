//! Strictly read-only deep hardware capability audit report & decoders.
//!
//! Captures all OS/BIOS/EC/HID capability ground truth needed to gate v0.3-v0.5 features
//! without guessing register semantics or writing a single hardware byte.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::display::DisplayInfo;
use crate::platform::PlatformProbeReport;
use crate::spec::{
    ec, mask, OEM_MAGIC_AP_VERSION_OFFSET, OEM_MAGIC_MUX_OFFSET, OEM_MAGIC_OFFSET_0X33,
    OEM_MAGIC_OFFSET_0X6E, OEM_MAGIC_OFFSET_0X6F,
};
use crate::traits::{EcBus, OsPowerStatus};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NvramAuditInfo {
    pub available: bool,
    pub payload_len: Option<usize>,
    pub offset_0x33: Option<u8>,
    pub offset_0x43_ap_version: Option<u8>,
    pub offset_0x62_mux: Option<u8>,
    pub offset_0x6e: Option<u8>,
    pub offset_0x6f: Option<u8>,
    pub raw_hex: Option<String>,
    pub error: Option<String>,
}

impl NvramAuditInfo {
    pub fn from_raw_bytes(bytes: &[u8]) -> Self {
        let raw_hex = bytes.iter().map(|b| format!("{b:02X}")).collect::<String>();
        Self {
            available: true,
            payload_len: Some(bytes.len()),
            offset_0x33: bytes.get(OEM_MAGIC_OFFSET_0X33).copied(),
            offset_0x43_ap_version: bytes.get(OEM_MAGIC_AP_VERSION_OFFSET).copied(),
            offset_0x62_mux: bytes.get(OEM_MAGIC_MUX_OFFSET).copied(),
            offset_0x6e: bytes.get(OEM_MAGIC_OFFSET_0X6E).copied(),
            offset_0x6f: bytes.get(OEM_MAGIC_OFFSET_0X6F).copied(),
            raw_hex: Some(raw_hex),
            error: None,
        }
    }

    pub fn unavailable(error: String) -> Self {
        Self {
            available: false,
            payload_len: None,
            offset_0x33: None,
            offset_0x43_ap_version: None,
            offset_0x62_mux: None,
            offset_0x6e: None,
            offset_0x6f: None,
            raw_hex: None,
            error: Some(error),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcBatteryAudit {
    pub platform_real_id: u8,
    pub battery_gate_status: u8,
    pub battery_gate_active: bool,
    pub battery_platform_override: u8,
    pub battery_protection_mode: u8,
    pub battery_limit_up: u8,
    pub battery_limit_down: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcTogglesAndLightingAudit {
    pub fn_lock_raw: u8,
    pub trigger_byte: u8,
    pub usb_charge_bit4: bool,
    pub status_byte: u8,
    pub win_lock_bit0: bool,
    pub fan_boost_bit2: bool,
    pub ac_recovery_raw: u8,
    pub ac_recovery_bit3: bool,
    pub camera_cutoff_raw: u8,
    pub camera_cutoff_bit3: bool,
    pub mode_index_raw: u8,
    pub logo_brightness_3bit: u8,
    pub lightbar_ctrl: u8,
    pub lightbar_rgb: [u8; 3],
    pub power_status_raw: u8,
    pub dc_jack_bit0: bool,
    pub type_c_bits: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcCapabilityAudit {
    pub support_byte1: u8,
    pub support_byte2: u8,
    pub support_byte6: u8,
    pub ap_bios_byte: u8,
    pub has_fan_boost: bool,
    pub has_lightbar: bool,
    pub has_win_lock: bool,
    pub has_liquid_cooling_bit7: bool,
    pub has_battery_limit_bit6: bool,
    pub has_lightbar_ec_bit4: bool,
    pub has_rgb_kb_bit2: bool,
    pub battery: EcBatteryAudit,
    pub toggles: EcTogglesAndLightingAudit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HidDeviceInfo {
    pub device_id: String,
    pub vid: String,
    pub pid: String,
    pub description: Option<String>,
    pub friendly_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum AuditEventRecord {
    WmiEvent {
        elapsed_ms: u64,
        properties: BTreeMap<String, String>,
    },
    EcChange {
        elapsed_ms: u64,
        addr: u16,
        hex_addr: String,
        reg_name: Option<String>,
        before: u8,
        after: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventWatchSummary {
    pub duration_s: u64,
    pub wmi_event_subscription_ok: bool,
    pub wmi_event_error: Option<String>,
    pub events: Vec<AuditEventRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareAuditReport {
    pub schema_version: u32,
    pub captured_at_utc: String,
    pub probe: PlatformProbeReport,
    pub item_support_registry: BTreeMap<String, String>,
    pub nvram_audit: NvramAuditInfo,
    pub ec_capabilities: Option<EcCapabilityAudit>,
    pub hid_devices: Vec<HidDeviceInfo>,
    pub display: Option<DisplayInfo>,
    pub os_power: OsPowerStatus,
    pub event_watch: Option<EventWatchSummary>,
}

pub fn now_utc_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// Parses `VID_XXXX` and `PID_YYYY` tokens from a Win32 PnP HID device ID.
pub fn parse_vid_pid(device_id: &str) -> Option<(String, String)> {
    let upper = device_id.to_ascii_uppercase();
    let vid_idx = upper.find("VID_")?;
    let pid_idx = upper.find("PID_")?;
    let vid = upper.get(vid_idx + 4..vid_idx + 8)?;
    let pid = upper.get(pid_idx + 4..pid_idx + 8)?;
    if vid.chars().all(|c| c.is_ascii_hexdigit()) && pid.chars().all(|c| c.is_ascii_hexdigit()) {
        Some((vid.to_string(), pid.to_string()))
    } else {
        None
    }
}

/// Reads and decodes all v0.3-v0.5 capability, battery, toggle, and lighting EC registers (read-only).
pub fn collect_ec_capability_audit(ec_bus: &dyn EcBus) -> Option<EcCapabilityAudit> {
    if !ec_bus.is_available() {
        return None;
    }

    let addrs = [
        ec::ADDR_SUPPORT_BYTE1,             // 0
        ec::ADDR_SUPPORT_BYTE2,             // 1
        ec::ADDR_SUPPORT_BYTE6,             // 2
        ec::ADDR_AP_BIOS_BYTE,              // 3
        ec::ADDR_PLATFORM_REAL_ID,          // 4
        ec::ADDR_BATTERY_GATE_STATUS,       // 5
        ec::ADDR_BATTERY_PLATFORM_OVERRIDE, // 6
        ec::ADDR_BATTERY_PROTECTION_MODE,   // 7
        ec::ADDR_BATTERY_LIMIT_UP,          // 8
        ec::ADDR_BATTERY_LIMIT_DOWN,        // 9
        ec::ADDR_FN_LOCK,                   // 10
        ec::ADDR_TRIGGER_BYTE,              // 11
        ec::ADDR_STATUS_BYTE,               // 12
        ec::ADDR_AC_RECOVERY,               // 13
        ec::ADDR_CAMERA_CUTOFF,             // 14
        ec::ADDR_MODE_INDEX,                // 15
        ec::ADDR_LIGHTBAR_CONTROL_BYTE,     // 16
        ec::ADDR_REDBAR,                    // 17
        ec::ADDR_GREENBAR,                  // 18
        ec::ADDR_BLUEBAR,                   // 19
        ec::ADDR_POWER_STATUS,              // 20
    ];

    let vals = ec_bus.read_bytes(&addrs).ok()?;
    if vals.len() != addrs.len() {
        return None;
    }

    let sup1 = vals[0];
    let sup2 = vals[1];
    let sup6 = vals[2];
    let ap_bios = vals[3];

    let battery = EcBatteryAudit {
        platform_real_id: vals[4],
        battery_gate_status: vals[5],
        battery_gate_active: (vals[5] & mask::BATTERY_GATE_ACTIVE_BIT) != 0,
        battery_platform_override: vals[6],
        battery_protection_mode: vals[7],
        battery_limit_up: vals[8],
        battery_limit_down: vals[9],
    };

    let toggles = EcTogglesAndLightingAudit {
        fn_lock_raw: vals[10],
        trigger_byte: vals[11],
        usb_charge_bit4: (vals[11] & mask::TRIGGER_USB_CHARGE_BIT) != 0,
        status_byte: vals[12],
        win_lock_bit0: (vals[12] & mask::STATUS_WINLOCK_BIT) != 0,
        fan_boost_bit2: (vals[12] & mask::STATUS_FANBOOST_BIT) != 0,
        ac_recovery_raw: vals[13],
        ac_recovery_bit3: (vals[13] & mask::AC_RECOVERY_BIT) != 0,
        camera_cutoff_raw: vals[14],
        camera_cutoff_bit3: (vals[14] & mask::CAMERA_CUTOFF_BIT) != 0,
        mode_index_raw: vals[15],
        logo_brightness_3bit: (vals[15] & mask::MODE_LOGO_BRIGHTNESS_BITS) >> 5,
        lightbar_ctrl: vals[16],
        lightbar_rgb: [vals[17], vals[18], vals[19]],
        power_status_raw: vals[20],
        dc_jack_bit0: (vals[20] & mask::POWER_STATUS_DC_JACK_BIT) != 0,
        type_c_bits: (vals[20] & mask::POWER_STATUS_TYPE_C_MASK) >> 1,
    };

    Some(EcCapabilityAudit {
        support_byte1: sup1,
        support_byte2: sup2,
        support_byte6: sup6,
        ap_bios_byte: ap_bios,
        has_fan_boost: (sup1 & mask::SUPPORT1_FAN_BOOST_BIT) != 0,
        has_lightbar: (sup1 & mask::SUPPORT1_LIGHTBAR_BIT) != 0,
        has_win_lock: (sup1 & mask::SUPPORT1_WINLOCK_BIT) != 0,
        has_liquid_cooling_bit7: (sup2 & mask::SUPPORT2_LIQUID_COOLING_BIT) != 0,
        has_battery_limit_bit6: (sup2 & mask::SUPPORT2_BATTERY_LIMIT_BIT) != 0,
        has_lightbar_ec_bit4: (sup2 & mask::SUPPORT2_LIGHTBAR_EC_BIT) != 0,
        has_rgb_kb_bit2: (sup2 & mask::SUPPORT2_RGB_KB_BIT) != 0,
        battery,
        toggles,
    })
}

/// Focused set of EC registers watched alongside WMI `AcpiTest_EventULong` during hotkey tests.
pub const HOTKEY_WATCH_EC_ADDRS: &[u16] = &[
    ec::ADDR_FN_LOCK,
    ec::ADDR_TRIGGER_BYTE,
    ec::ADDR_STATUS_BYTE,
    ec::ADDR_FAN_BOOST_CLAMP,
    ec::ADDR_MODE_INDEX,
    ec::ADDR_TURBO_TRIGGER,
    ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE,
    ec::ADDR_CUSTOM_MODE,
    ec::ADDR_AC_RECOVERY,
    ec::ADDR_CAMERA_CUTOFF,
    ec::ADDR_LIGHTBAR_CONTROL_BYTE,
    ec::ADDR_POWER_STATUS,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakes::FakeEcBus;
    use crate::snapshot::EcSnapshot;

    #[test]
    fn decodes_nvram_offsets_and_hex() {
        let mut raw = vec![0u8; 180];
        raw[0x33] = 0x12;
        raw[0x43] = 25;
        raw[0x62] = 0x01;
        raw[0x6E] = 0xAA;
        raw[0x6F] = 0x55;
        let info = NvramAuditInfo::from_raw_bytes(&raw);
        assert!(info.available);
        assert_eq!(info.payload_len, Some(180));
        assert_eq!(info.offset_0x33, Some(0x12));
        assert_eq!(info.offset_0x43_ap_version, Some(25));
        assert_eq!(info.offset_0x62_mux, Some(0x01));
        assert_eq!(info.offset_0x6e, Some(0xAA));
        assert_eq!(info.offset_0x6f, Some(0x55));
        assert_eq!(info.raw_hex.as_ref().unwrap().len(), 360);
    }

    #[test]
    fn parses_ite_hid_vid_pid_cleanly() {
        assert_eq!(
            parse_vid_pid(r"HID\VID_048D&PID_600B&REV_0001\7&1234&0&0000"),
            Some(("048D".to_string(), "600B".to_string()))
        );
        assert_eq!(
            parse_vid_pid(r"hid\vid_048d&pid_7001\6&abcd"),
            Some(("048D".to_string(), "7001".to_string()))
        );
        assert_eq!(parse_vid_pid(r"PCI\VEN_10DE&DEV_2F58"), None);
    }

    #[test]
    fn collects_ec_capability_audit_from_real_baseline_fixture() {
        let raw = include_str!("../tests/fixtures/mechrevo_yaoshi_xxaf55_baseline.json");
        let snap: EcSnapshot = serde_json::from_str(raw).expect("valid baseline");
        let bus = FakeEcBus::new(true);
        for (addr, val) in snap.registers {
            bus.set_reg(addr, val);
        }

        let audit = collect_ec_capability_audit(&bus).expect("ec audit");
        assert_eq!(audit.support_byte1, 0xE1);
        assert_eq!(audit.support_byte2, 0x90);
        assert!(audit.has_fan_boost);
        assert!(audit.has_lightbar);
        assert!(audit.has_win_lock);
        assert!(audit.has_liquid_cooling_bit7);
        assert!(!audit.has_battery_limit_bit6);
        assert!(audit.has_lightbar_ec_bit4);
        assert!(!audit.has_rgb_kb_bit2);

        assert_eq!(audit.battery.platform_real_id, 7);
        assert_eq!(audit.battery.battery_gate_status, 0x22);
        assert!(!audit.battery.battery_gate_active);
        assert_eq!(audit.battery.battery_platform_override, 0xFF);
        assert_eq!(audit.battery.battery_protection_mode, 0x29);
        assert_eq!(audit.battery.battery_limit_up, 60);
        assert_eq!(audit.battery.battery_limit_down, 55);

        assert_eq!(audit.toggles.logo_brightness_3bit, 3);
        assert!(audit.toggles.dc_jack_bit0);
        assert_eq!(audit.toggles.type_c_bits, 0);
    }
}
