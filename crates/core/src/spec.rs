//! TongFang RTX 50-series hardware register dictionary, verified machine profiles,
//! and static MVP write allowlist.

use serde::{Deserialize, Serialize};

pub const IOCTL_ECREAD: u32 = 0x9C40_A488;
pub const IOCTL_ECWRITE: u32 = 0x9C40_A48C;
pub const ACPI_DRIVER_PATH: &str = r"\\.\ACPIDriver";

pub const OEM_MAGIC_VAR_NAME: &str = "OemMagicVariable";
pub const OEM_MAGIC_DOOR_NAME: &str = "OemMagicDoor";
pub const OEM_MAGIC_VAR_GUID: &str = "{9F33F85C-13CA-4FD1-9C4A-96217722C593}";
pub const OEM_MAGIC_OFFSET_0X33: usize = 0x33;
pub const OEM_MAGIC_AP_VERSION_OFFSET: usize = 0x43;
pub const OEM_MAGIC_MUX_OFFSET: usize = 0x62;
pub const OEM_MAGIC_OFFSET_0X6E: usize = 0x6E;
pub const OEM_MAGIC_OFFSET_0X6F: usize = 0x6F;
pub const MIN_50_SERIES_AP_VERSION: u8 = 25;

pub const CMD_IGPU_HOTSWITCH_OFF: u64 = 0x0000_0003_0000_0000;
pub const CMD_IGPU_HOTSWITCH_ON: u64 = 0x0000_0003_0000_0001;
pub const CMD_IGPU_HOTSWITCH_STATUS: u64 = 0x0000_0003_0000_0002;
pub const CMD_IGPU_HOTSWITCH_SUPPORT: u64 = 0x0000_0003_0000_0003;

pub const CMD_SUBMODE_SUPPORT: u64 = 0x0000_0005_0000_0008;
pub const CMD_SUBMODE_SILENT: u64 = 0x0000_0005_0000_0009;
pub const CMD_SUBMODE_EXTREME: u64 = 0x0000_0005_0000_000A;
pub const SUBMODE_SUPPORT_MARKER: u8 = 0x55;

/// Verified ITE USB HID lighting device identifiers on TongFang 50-series.
pub const ITE_VID: u16 = 0x048D;
pub const ITE_KB_PID_MIN: u16 = 0x6000;
pub const ITE_KB_PID_MAX: u16 = 0x600B;
pub const ITE_KB_PID_ALT: u16 = 0xCE00;
pub const ITE_LIGHTBAR_PID: u16 = 0x7001;

/// Verified WMI `AcpiTest_EventULong.ULong` event codes on TongFang 50-series.
pub const WMI_EVENT_PHYSICAL_MODE_KEY: u32 = 0xB0; // 176
pub const WMI_EVENT_FN_COMBO: u32 = 0xA8; // 168

pub const FAN_RPM_NOISE_FLOOR: u16 = 150;
pub const FAN_RPM_MAX_VALID: u16 = 12_000;

/// Competing user-mode EC controller process names (lowercase).
pub const COMPETING_PROCESS_NAMES: &[&str] = &[
    "open-revo.exe",
    "controlcenteru.exe",
    "gamingcenteru.exe",
    "gcubridge.exe",
    "gcuservice.exe",
    "osdservice.exe",
];

/// Competing user-mode OEM Windows service names.
pub const COMPETING_SERVICE_NAMES: &[&str] = &["GCUBridge"];

/// Kernel driver services that MUST NEVER be stopped or disabled by takeover logic.
pub const PROTECTED_KERNEL_SERVICES: &[&str] = &["UWACPIDriver"];

/// Scheduled task used by legacy OpenRevo installation.
pub const LEGACY_OPENREVO_TASK_NAME: &str = "OpenRevo";

/// Isolated directory name under `%LOCALAPPDATA%` (never collides with legacy `OpenRevo`).
pub const APP_DATA_DIR_NAME: &str = "revolite";

/// TongFang 50-series EC register addresses (16-bit EC RAM offsets).
pub mod ec {
    pub const ADDR_TURBO_TRIGGER: u16 = 1115; // 0x045B
    pub const ADDR_MAIN_FAN_RPM_B1: u16 = 1124; // 0x0464 (high byte)
    pub const ADDR_MAIN_FAN_RPM_B2: u16 = 1125; // 0x0465 (low byte)
    pub const ADDR_SECOND_FAN_RPM_B2: u16 = 1131; // 0x046B (low byte)
    pub const ADDR_SECOND_FAN_RPM_B1: u16 = 1132; // 0x046C (high byte)
    pub const ADDR_LIVE_TACH_COUNTER: u16 = 1133; // 0x046D (live tach/sensor noise)

    pub const ADDR_LIVE_TEMP_1: u16 = 1793; // 0x0701 (live EC thermal sensor)
    pub const ADDR_LIVE_TEMP_2: u16 = 1795; // 0x0703 (live EC thermal sensor)
    pub const ADDR_CUSTOM_MODE: u16 = 1798; // 0x0706
    pub const ADDR_AC_RECOVERY: u16 = 1830; // 0x0726
    pub const ADDR_CAMERA_CUTOFF: u16 = 1831; // 0x0727 (also FAN_MANUAL_BYTE bit 6)
    pub const ADDR_BALANCE_PL1: u16 = 1840; // 0x0730
    pub const ADDR_BALANCE_PL2: u16 = 1841; // 0x0731
    pub const ADDR_BALANCE_PL4: u16 = 1842; // 0x0732
    pub const ADDR_OFFICE_PL1: u16 = 1844; // 0x0734
    pub const ADDR_OFFICE_PL2_OR_TURBO_SUBMODE: u16 = 1845; // 0x0735 (shared in legacy map; verify via diff!)
    pub const ADDR_OFFICE_PL4: u16 = 1846; // 0x0736

    pub const ADDR_PROJECT_ID: u16 = 1856; // 0x0740
    pub const ADDR_AP_OEM_BYTE: u16 = 1857; // 0x0741 (bit 0 = APExist)
    pub const ADDR_BATTERY_GATE_STATUS: u16 = 1858; // 0x0742
    pub const ADDR_DB_CTRL1: u16 = 1859; // 0x0743
    pub const ADDR_TGP_OFFSET: u16 = 1860; // 0x0744
    pub const ADDR_DB_FLAG1: u16 = 1861; // 0x0745
    pub const ADDR_DB_WATTS1: u16 = 1862; // 0x0746
    pub const ADDR_LIGHTBAR_CONTROL_BYTE: u16 = 1864; // 0x0748
    pub const ADDR_REDBAR: u16 = 1865; // 0x0749
    pub const ADDR_GREENBAR: u16 = 1866; // 0x074A
    pub const ADDR_BLUEBAR: u16 = 1867; // 0x074B
    pub const ADDR_FN_LOCK: u16 = 1870; // 0x074E
    pub const ADDR_FAN_BOOST_CLAMP: u16 = 1873; // 0x0751 (bit 6 = FanBoost clamp)
    pub const ADDR_MAIN_FAN_L_DUTY_BYTE: u16 = 1883; // 0x075B
    pub const ADDR_MAIN_FAN_R_DUTY_BYTE: u16 = 1884; // 0x075C
    pub const ADDR_SUPPORT_BYTE1: u16 = 1893; // 0x0765
    pub const ADDR_SUPPORT_BYTE2: u16 = 1894; // 0x0766
    pub const ADDR_TRIGGER_BYTE: u16 = 1895; // 0x0767
    pub const ADDR_STATUS_BYTE: u16 = 1896; // 0x0768
    pub const ADDR_LOGO_EC_R: u16 = 1897; // 0x0769 (A-lid EC Shield Logo R, 0..=50)
    pub const ADDR_LOGO_EC_G: u16 = 1898; // 0x076A (A-lid EC Shield Logo G, 0..=50)
    pub const ADDR_LOGO_EC_B: u16 = 1899; // 0x076B (A-lid EC Shield Logo B, 0..=50)
    pub const ADDR_BATTERY_PLATFORM_OVERRIDE: u16 = 1904; // 0x0770
    pub const ADDR_CUSTOM_PL1: u16 = 1923; // 0x0783
    pub const ADDR_CUSTOM_PL2: u16 = 1924; // 0x0784
    pub const ADDR_CUSTOM_PL4: u16 = 1925; // 0x0785
    pub const ADDR_CUSTOM_TCC: u16 = 1926; // 0x0786
    pub const ADDR_FAN_RAMP_RATE: u16 = 1927; // 0x0787
    pub const ADDR_LOGO_EC_CTRL: u16 = 1932; // 0x078C (A-lid EC Shield Logo ctrl bits 4 & 1)
    pub const ADDR_SUPPORT_BYTE6: u16 = 1934; // 0x078E
    pub const ADDR_FAN_HANDSHAKE: u16 = 1955; // 0x07A3
    pub const ADDR_AP_BIOS_BYTE: u16 = 1956; // 0x07A4
    pub const ADDR_BATTERY_PROTECTION_MODE: u16 = 1958; // 0x07A6
    pub const ADDR_TURBO_PL1: u16 = 1959; // 0x07A7
    pub const ADDR_TURBO_PL2: u16 = 1960; // 0x07A8
    pub const ADDR_TURBO_PL4: u16 = 1961; // 0x07A9
    pub const ADDR_MODE_INDEX: u16 = 1963; // 0x07AB
    pub const ADDR_BATTERY_LIMIT_UP: u16 = 1977; // 0x07B9
    pub const ADDR_PLATFORM_REAL_ID: u16 = 1987; // 0x07C3
    pub const ADDR_DB_CTRL2: u16 = 1988; // 0x07C4
    pub const ADDR_FAN_ISOLATED: u16 = 1989; // 0x07C5
    pub const ADDR_FAN_TABLE_LATCH: u16 = 1990; // 0x07C6
    pub const ADDR_WATER_COOLER_FLAG: u16 = 1991; // 0x07C7
    pub const ADDR_POWER_STATUS: u16 = 1996; // 0x07CC
    pub const ADDR_BATTERY_LIMIT_DOWN: u16 = 2000; // 0x07D0
    pub const ADDR_DB_FLAG2: u16 = 2004; // 0x07D4
    pub const ADDR_DB_WATTS2: u16 = 2005; // 0x07D5
    pub const ADDR_BALANCE_TCC: u16 = 2008; // 0x07D8
    pub const ADDR_OFFICE_TCC: u16 = 2009; // 0x07D9
    pub const ADDR_TURBO_TCC: u16 = 2010; // 0x07DA

    pub const RAMFAN_START: u16 = 3840; // 0x0F00
    pub const RAMFAN_END: u16 = 3935; // 0x0F5F
    pub const ADDR_RAMFAN_CPU_UPT_BASE: u16 = 3840; // 0x0F00 (16 bytes)
    pub const ADDR_RAMFAN_CPU_DOWNT_BASE: u16 = 3856; // 0x0F10 (16 bytes)
    pub const ADDR_RAMFAN_CPU_DUTY_BASE: u16 = 3872; // 0x0F20 (16 bytes, Step 0 MUST be 0x00)
    pub const ADDR_RAMFAN_GPU_UPT_BASE: u16 = 3888; // 0x0F30 (16 bytes)
    pub const ADDR_RAMFAN_GPU_DOWNT_BASE: u16 = 3904; // 0x0F40 (16 bytes)
    pub const ADDR_RAMFAN_GPU_DUTY_BASE: u16 = 3920; // 0x0F50 (13 bytes, Step 0 MUST be 0x00)
    pub const ADDR_RAMFAN_GPU_MAX_THRESHOLD1: u16 = 3933; // 0x0F5D
    pub const ADDR_RAMFAN_GPU_MAX_THRESHOLD2: u16 = 3934; // 0x0F5E
    pub const ADDR_RAMFAN_TABLE_CTRL: u16 = 3935; // 0x0F5F (NEVER write 0x00!)
}

/// EC register bitmasks.
pub mod mask {
    pub const AP_EXIST_BIT: u8 = 0x01;
    pub const MODE_INDEX_BITS: u8 = 0x1E;
    pub const MODE_TURBO_BIT: u8 = 0x10;
    pub const MODE_LOGO_BRIGHTNESS_BITS: u8 = 0xE0;
    pub const MODE_LOGO_SUPPORT_BIT: u8 = 0x01;
    pub const MODE_LOGO_CONTROL_BITS: u8 = MODE_LOGO_BRIGHTNESS_BITS | MODE_LOGO_SUPPORT_BIT;
    pub const LOGO_EC_CTRL_ALLOWED_MASK: u8 = 0x12; // bit 4 enable + bit 1 standby flag
    pub const LOGO_EC_ENABLE_BIT: u8 = 0x10;
    pub const LOGO_EC_BREATH_COLOR_MASK: u8 = 0x07; // bits [2:0] in 0x07C5
    pub const LOGO_EC_TRIGGER_MASK: u8 = 0xE0; // bits [7:5] in 0x0767
    pub const LOGO_EC_TRIGGER_STATIC_OR_BREATH: u8 = 0x60;
    pub const LOGO_EC_TRIGGER_RAINBOW: u8 = 0xE0;
    pub const FAN_BOOST_CLAMP_BIT: u8 = 0x40;
    pub const FAN_ISOLATED_ENABLE_BIT: u8 = 0x80;
    pub const FAN_TABLE_LATCH_BIT: u8 = 0x04;
    pub const CUSTOM_TCC_ENABLE_BIT: u8 = 0x80;
    pub const DB_CTRL1_ALLOWED_MASK: u8 = 0x07;
    pub const TRIGGER_USB_CHARGE_BIT: u8 = 0x10;
    pub const TRIGGER_SILENT_MODE_BIT: u8 = 0x08;
    pub const TRIGGER_FANBOOST_BIT: u8 = 0x04;
    pub const TRIGGER_WINLOCK_BIT: u8 = 0x01;
    pub const STATUS_FANBOOST_BIT: u8 = 0x04;
    pub const STATUS_WINLOCK_BIT: u8 = 0x01;
    pub const TURBO_SUBMODE_SILENT_BIT: u8 = 0x01;
    pub const CUSTOM_MODE_ENABLE_BIT: u8 = 0x01;
    pub const QKEY_WHITE_AC_RECOVERY_BIT: u8 = 0x80;
    pub const QKEY_WHITE_CAMERA_CUTOFF_BIT: u8 = 0x40;
    pub const AC_RECOVERY_BIT: u8 = 0x08;
    pub const CAMERA_CUTOFF_BIT: u8 = 0x08;
    pub const BATTERY_GATE_ACTIVE_BIT: u8 = 0x04;
    pub const POWER_STATUS_DC_JACK_BIT: u8 = 0x01;
    pub const POWER_STATUS_TYPE_C_MASK: u8 = 0x3E;
    pub const SUPPORT1_FAN_BOOST_BIT: u8 = 0x80;
    pub const SUPPORT1_LIGHTBAR_BIT: u8 = 0x40;
    pub const SUPPORT1_WINLOCK_BIT: u8 = 0x20;
    pub const SUPPORT2_LIQUID_COOLING_BIT: u8 = 0x80;
    pub const SUPPORT2_BATTERY_LIMIT_BIT: u8 = 0x40;
    pub const SUPPORT2_LIGHTBAR_EC_BIT: u8 = 0x10;
    pub const SUPPORT2_RGB_KB_BIT: u8 = 0x04;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcRegisterMeta {
    pub addr: u16,
    pub name: &'static str,
    pub description: &'static str,
}

pub const EC_DICTIONARY: &[EcRegisterMeta] = &[
    EcRegisterMeta {
        addr: ec::ADDR_TURBO_TRIGGER,
        name: "ADDR_TURBO_TRIGGER",
        description: "Mode/Turbo trigger marker",
    },
    EcRegisterMeta {
        addr: ec::ADDR_MAIN_FAN_RPM_B1,
        name: "ADDR_MAIN_FAN_RPM_B1",
        description: "CPU fan RPM high byte",
    },
    EcRegisterMeta {
        addr: ec::ADDR_MAIN_FAN_RPM_B2,
        name: "ADDR_MAIN_FAN_RPM_B2",
        description: "CPU fan RPM low byte",
    },
    EcRegisterMeta {
        addr: ec::ADDR_SECOND_FAN_RPM_B2,
        name: "ADDR_SECOND_FAN_RPM_B2",
        description: "GPU fan RPM low byte",
    },
    EcRegisterMeta {
        addr: ec::ADDR_SECOND_FAN_RPM_B1,
        name: "ADDR_SECOND_FAN_RPM_B1",
        description: "GPU fan RPM high byte",
    },
    EcRegisterMeta {
        addr: ec::ADDR_LIVE_TACH_COUNTER,
        name: "ADDR_LIVE_TACH_COUNTER",
        description: "Live EC tachometer/sensor dynamic byte",
    },
    EcRegisterMeta {
        addr: ec::ADDR_LIVE_TEMP_1,
        name: "ADDR_LIVE_TEMP_1",
        description: "Live EC thermal sensor 1",
    },
    EcRegisterMeta {
        addr: ec::ADDR_LIVE_TEMP_2,
        name: "ADDR_LIVE_TEMP_2",
        description: "Live EC thermal sensor 2",
    },
    EcRegisterMeta {
        addr: ec::ADDR_CUSTOM_MODE,
        name: "ADDR_CUSTOM_MODE",
        description: "Custom mode enable flag (bit 0)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_AC_RECOVERY,
        name: "ADDR_AC_RECOVERY",
        description: "AC recovery (bit 3) / Q-key white LED (bit 7)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_CAMERA_CUTOFF,
        name: "ADDR_CAMERA_CUTOFF",
        description: "Camera cutoff (bit 3) / fan manual (bit 6)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_BALANCE_PL1,
        name: "ADDR_BALANCE_PL1",
        description: "Balance mode factory PL1",
    },
    EcRegisterMeta {
        addr: ec::ADDR_BALANCE_PL2,
        name: "ADDR_BALANCE_PL2",
        description: "Balance mode factory PL2",
    },
    EcRegisterMeta {
        addr: ec::ADDR_BALANCE_PL4,
        name: "ADDR_BALANCE_PL4",
        description: "Balance mode factory PL4",
    },
    EcRegisterMeta {
        addr: ec::ADDR_OFFICE_PL1,
        name: "ADDR_OFFICE_PL1",
        description: "Office mode factory PL1",
    },
    EcRegisterMeta {
        addr: ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE,
        name: "ADDR_TURBO_SUBMODE_OR_OFFICE_PL2",
        description: "Turbo submode bit 0 (also Office PL2 in legacy map)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_OFFICE_PL4,
        name: "ADDR_OFFICE_PL4",
        description: "Office mode factory PL4",
    },
    EcRegisterMeta {
        addr: ec::ADDR_PROJECT_ID,
        name: "ADDR_PROJECT_ID",
        description: "EC project ID",
    },
    EcRegisterMeta {
        addr: ec::ADDR_AP_OEM_BYTE,
        name: "ADDR_AP_OEM_BYTE",
        description: "OEM control byte (bit 0 = APExist)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_BATTERY_GATE_STATUS,
        name: "ADDR_BATTERY_GATE_STATUS",
        description: "Battery protection gate status",
    },
    EcRegisterMeta {
        addr: ec::ADDR_DB_CTRL1,
        name: "ADDR_DB_CTRL1",
        description: "GPU Dynamic Boost / SuperPerf ctrl 1",
    },
    EcRegisterMeta {
        addr: ec::ADDR_TGP_OFFSET,
        name: "ADDR_TGP_OFFSET",
        description: "GPU cTGP offset",
    },
    EcRegisterMeta {
        addr: ec::ADDR_DB_FLAG1,
        name: "ADDR_DB_FLAG1",
        description: "GPU Dynamic Boost flag 1",
    },
    EcRegisterMeta {
        addr: ec::ADDR_DB_WATTS1,
        name: "ADDR_DB_WATTS1",
        description: "GPU Dynamic Boost watts 1",
    },
    EcRegisterMeta {
        addr: ec::ADDR_LIGHTBAR_CONTROL_BYTE,
        name: "ADDR_LIGHTBAR_CONTROL_BYTE",
        description: "Lightbar control",
    },
    EcRegisterMeta {
        addr: ec::ADDR_FN_LOCK,
        name: "ADDR_FN_LOCK",
        description: "Fn lock status",
    },
    EcRegisterMeta {
        addr: ec::ADDR_FAN_BOOST_CLAMP,
        name: "ADDR_FAN_BOOST_CLAMP",
        description: "Fan boost clamp (bit 6) & Q-key mode LED",
    },
    EcRegisterMeta {
        addr: ec::ADDR_MAIN_FAN_L_DUTY_BYTE,
        name: "ADDR_MAIN_FAN_L_DUTY_BYTE",
        description: "CPU fan duty byte",
    },
    EcRegisterMeta {
        addr: ec::ADDR_MAIN_FAN_R_DUTY_BYTE,
        name: "ADDR_MAIN_FAN_R_DUTY_BYTE",
        description: "GPU fan duty byte",
    },
    EcRegisterMeta {
        addr: ec::ADDR_SUPPORT_BYTE1,
        name: "ADDR_SUPPORT_BYTE1",
        description: "Hardware capability flags byte 1",
    },
    EcRegisterMeta {
        addr: ec::ADDR_SUPPORT_BYTE2,
        name: "ADDR_SUPPORT_BYTE2",
        description: "Hardware capability flags byte 2",
    },
    EcRegisterMeta {
        addr: ec::ADDR_TRIGGER_BYTE,
        name: "ADDR_TRIGGER_BYTE",
        description: "EC trigger byte (bit 4 = USB charge)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_STATUS_BYTE,
        name: "ADDR_STATUS_BYTE",
        description: "EC status byte (bit 2 = FanBoost, bit 0 = WinLock)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_LOGO_EC_R,
        name: "ADDR_LOGO_EC_R",
        description: "A-lid EC Shield Logo red channel (0..=50)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_LOGO_EC_G,
        name: "ADDR_LOGO_EC_G",
        description: "A-lid EC Shield Logo green channel (0..=50)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_LOGO_EC_B,
        name: "ADDR_LOGO_EC_B",
        description: "A-lid EC Shield Logo blue channel (0..=50)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_LOGO_EC_CTRL,
        name: "ADDR_LOGO_EC_CTRL",
        description: "A-lid EC Shield Logo control flags (bits 4 & 1)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_CUSTOM_PL1,
        name: "ADDR_CUSTOM_PL1",
        description: "Custom PL1",
    },
    EcRegisterMeta {
        addr: ec::ADDR_CUSTOM_PL2,
        name: "ADDR_CUSTOM_PL2",
        description: "Custom PL2",
    },
    EcRegisterMeta {
        addr: ec::ADDR_CUSTOM_PL4,
        name: "ADDR_CUSTOM_PL4",
        description: "Custom PL4",
    },
    EcRegisterMeta {
        addr: ec::ADDR_CUSTOM_TCC,
        name: "ADDR_CUSTOM_TCC",
        description: "Custom TCC offset",
    },
    EcRegisterMeta {
        addr: ec::ADDR_FAN_RAMP_RATE,
        name: "ADDR_FAN_RAMP_RATE",
        description: "Fan ramp smoothing control",
    },
    EcRegisterMeta {
        addr: ec::ADDR_SUPPORT_BYTE6,
        name: "ADDR_SUPPORT_BYTE6",
        description: "Hardware capability flags byte 6",
    },
    EcRegisterMeta {
        addr: ec::ADDR_FAN_HANDSHAKE,
        name: "ADDR_FAN_HANDSHAKE",
        description: "Fan table handshake",
    },
    EcRegisterMeta {
        addr: ec::ADDR_AP_BIOS_BYTE,
        name: "ADDR_AP_BIOS_BYTE",
        description: "AP BIOS capability byte",
    },
    EcRegisterMeta {
        addr: ec::ADDR_BATTERY_PROTECTION_MODE,
        name: "ADDR_BATTERY_PROTECTION_MODE",
        description: "Battery protection mode",
    },
    EcRegisterMeta {
        addr: ec::ADDR_TURBO_PL1,
        name: "ADDR_TURBO_PL1",
        description: "Turbo mode factory PL1",
    },
    EcRegisterMeta {
        addr: ec::ADDR_TURBO_PL2,
        name: "ADDR_TURBO_PL2",
        description: "Turbo mode factory PL2",
    },
    EcRegisterMeta {
        addr: ec::ADDR_TURBO_PL4,
        name: "ADDR_TURBO_PL4",
        description: "Turbo mode factory PL4",
    },
    EcRegisterMeta {
        addr: ec::ADDR_MODE_INDEX,
        name: "ADDR_MODE_INDEX",
        description: "Performance mode bits [4:1] + Logo [7:5,0]",
    },
    EcRegisterMeta {
        addr: ec::ADDR_BATTERY_LIMIT_UP,
        name: "ADDR_BATTERY_LIMIT_UP",
        description: "Battery charge upper threshold",
    },
    EcRegisterMeta {
        addr: ec::ADDR_PLATFORM_REAL_ID,
        name: "ADDR_PLATFORM_REAL_ID",
        description: "Platform real ID",
    },
    EcRegisterMeta {
        addr: ec::ADDR_DB_CTRL2,
        name: "ADDR_DB_CTRL2",
        description: "GPU Dynamic Boost ctrl 2",
    },
    EcRegisterMeta {
        addr: ec::ADDR_FAN_ISOLATED,
        name: "ADDR_FAN_ISOLATED",
        description: "Fan isolated control enable",
    },
    EcRegisterMeta {
        addr: ec::ADDR_FAN_TABLE_LATCH,
        name: "ADDR_FAN_TABLE_LATCH",
        description: "RamFan1p5 table latch",
    },
    EcRegisterMeta {
        addr: ec::ADDR_WATER_COOLER_FLAG,
        name: "ADDR_WATER_COOLER_FLAG",
        description: "Liquid cooler flag (bit 1)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_POWER_STATUS,
        name: "ADDR_POWER_STATUS",
        description: "Power input status (bit 0 DC, bits [5:1] Type-C)",
    },
    EcRegisterMeta {
        addr: ec::ADDR_BATTERY_LIMIT_DOWN,
        name: "ADDR_BATTERY_LIMIT_DOWN",
        description: "Battery charge lower threshold",
    },
    EcRegisterMeta {
        addr: ec::ADDR_DB_FLAG2,
        name: "ADDR_DB_FLAG2",
        description: "GPU Dynamic Boost flag 2",
    },
    EcRegisterMeta {
        addr: ec::ADDR_DB_WATTS2,
        name: "ADDR_DB_WATTS2",
        description: "GPU Dynamic Boost watts 2",
    },
    EcRegisterMeta {
        addr: ec::ADDR_BALANCE_TCC,
        name: "ADDR_BALANCE_TCC",
        description: "Balance mode factory TCC",
    },
    EcRegisterMeta {
        addr: ec::ADDR_OFFICE_TCC,
        name: "ADDR_OFFICE_TCC",
        description: "Office mode factory TCC",
    },
    EcRegisterMeta {
        addr: ec::ADDR_TURBO_TCC,
        name: "ADDR_TURBO_TCC",
        description: "Turbo mode factory TCC",
    },
];

pub fn lookup_register(addr: u16) -> Option<&'static EcRegisterMeta> {
    EC_DICTIONARY.iter().find(|entry| entry.addr == addr)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteAllowlistEntry {
    pub addr: u16,
    pub allowed_mask: u8,
    pub rationale: &'static str,
}

/// Static compile-time/runtime allowlist of EC addresses and writable bitmasks for MVP.
/// Any address or bit outside this list is strictly rejected by `SafeEcController`.
pub const MVP_WRITE_ALLOWLIST: &[WriteAllowlistEntry] = &[
    WriteAllowlistEntry {
        addr: ec::ADDR_AP_OEM_BYTE,
        allowed_mask: mask::AP_EXIST_BIT,
        rationale: "Bit 0 APExist keep-alive only",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_MODE_INDEX,
        allowed_mask: 0xFF,
        rationale: "Mode bits [4:1] (mode ops) and A-lid EC Shield Logo brightness [7:5] + bit 0 (logo ops); each path masks strictly to its own field",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_FAN_BOOST_CLAMP,
        allowed_mask: 0xF0,
        rationale: "FanBoost clamp bit 6 + Q-key mode indicator high nibble",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_TRIGGER_BYTE,
        allowed_mask: 0xFF,
        rationale: "EC trigger pulses (bits != 4) and persistent USB always-on charge (bit 4)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_TURBO_TRIGGER,
        allowed_mask: 0xFF,
        rationale: "Standard mode/turbo trigger marker",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE,
        allowed_mask: mask::TURBO_SUBMODE_SILENT_BIT,
        rationale:
            "Bit 0 turbo submode select only (verified on APVersion>=25 + IsTurboSubModeSupport)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_AC_RECOVERY,
        allowed_mask: mask::QKEY_WHITE_AC_RECOVERY_BIT | mask::AC_RECOVERY_BIT,
        rationale: "Bit 7 Q-key white LED override and bit 3 AC power recovery toggle; other bits protected",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_CAMERA_CUTOFF,
        allowed_mask: mask::QKEY_WHITE_CAMERA_CUTOFF_BIT,
        rationale: "Bit 6 Q-key white LED override only; preserves bit 3 camera cutoff",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_CUSTOM_MODE,
        allowed_mask: mask::CUSTOM_MODE_ENABLE_BIT,
        rationale: "Bit 0 custom mode flag (cleared during standard mode/reset)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_FAN_ISOLATED,
        allowed_mask: mask::FAN_ISOLATED_ENABLE_BIT | mask::LOGO_EC_BREATH_COLOR_MASK,
        rationale: "Bit 7 isolated fan flag (fan ops) and bits [2:0] A-lid EC Shield Logo breathing palette code (logo ops); bits [6:3] protected",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_LOGO_EC_R,
        allowed_mask: 0xFF,
        rationale: "A-lid EC Shield Logo red channel (0..=50)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_LOGO_EC_G,
        allowed_mask: 0xFF,
        rationale: "A-lid EC Shield Logo green channel (0..=50)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_LOGO_EC_B,
        allowed_mask: 0xFF,
        rationale: "A-lid EC Shield Logo blue channel (0..=50)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_LOGO_EC_CTRL,
        allowed_mask: mask::LOGO_EC_CTRL_ALLOWED_MASK,
        rationale: "A-lid EC Shield Logo control bits 4 & 1 only; other bits protected",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_FAN_TABLE_LATCH,
        allowed_mask: mask::FAN_TABLE_LATCH_BIT,
        rationale: "Bit 2 RamFan1p5 latch commit/release only",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_CUSTOM_PL1,
        allowed_mask: 0xFF,
        rationale: "Custom mode CPU PL1 wattage (15..=210W)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_CUSTOM_PL2,
        allowed_mask: 0xFF,
        rationale: "Custom mode CPU PL2 wattage (PL1..=210W)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_CUSTOM_PL4,
        allowed_mask: 0xFF,
        rationale: "Custom mode CPU PL4 transient ceiling (auto >= PL2+20W)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_CUSTOM_TCC,
        allowed_mask: 0xFF,
        rationale: "Custom mode CPU TCC offset + bit 7 enable (never 0x00)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_FAN_RAMP_RATE,
        allowed_mask: 0xFF,
        rationale: "Custom mode fan ramp smoothing (0x81..=0xFF, never 0x00)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_DB_CTRL1,
        allowed_mask: mask::DB_CTRL1_ALLOWED_MASK,
        rationale: "Wide cTGP / Dynamic Boost / GCU control bits [2:0] only",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_TGP_OFFSET,
        allowed_mask: 0xFF,
        rationale: "Wide cTGP offset above VBIOS floor (0..=50W on RTX 5070 Ti)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_DB_FLAG1,
        allowed_mask: 0xFF,
        rationale: "GPU driver handshake flag (only ever asserted to 0xFF)",
    },
    WriteAllowlistEntry {
        addr: ec::ADDR_DB_WATTS1,
        allowed_mask: 0xFF,
        rationale: "Dynamic Boost target watts (0..=25W)",
    },
];

pub fn allowlist_entry(addr: u16) -> Option<&'static WriteAllowlistEntry> {
    MVP_WRITE_ALLOWLIST.iter().find(|entry| entry.addr == addr)
}

/// Returns the allowed writable bitmask for `addr`, covering both single registers in
/// `MVP_WRITE_ALLOWLIST` and the verified 96-byte `RamFan1p5` table (`0x0F00..=0x0F5F`).
pub fn allowlist_mask(addr: u16) -> Option<u8> {
    if let Some(entry) = allowlist_entry(addr) {
        return Some(entry.allowed_mask);
    }
    if (ec::RAMFAN_START..=ec::RAMFAN_END).contains(&addr) {
        return Some(0xFF);
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedMachineProfile {
    pub id: &'static str,
    pub display_name: &'static str,
    pub manufacturer_prefix: &'static str,
    pub baseboard_prefix: &'static str,
    pub bios_project_id: &'static str,
    pub ec_project_id: u8,
    pub min_ap_version: u8,
}

/// Verified machine profiles admitted for hardware EC writes in MVP.
pub const VERIFIED_MACHINE_PROFILES: &[VerifiedMachineProfile] = &[VerifiedMachineProfile {
    id: "mechrevo-yaoshi-xxaf55",
    display_name: "MECHREVO YAOSHI Series-XxAF55xx (RTX 5070 Ti)",
    manufacturer_prefix: "MECHREVO",
    baseboard_prefix: "YAOSHI Series-XxAF55",
    bios_project_id: "IDY",
    ec_project_id: 26,
    min_ap_version: MIN_50_SERIES_AP_VERSION,
}];
