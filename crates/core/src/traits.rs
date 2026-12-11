use serde::{Deserialize, Serialize};

use crate::error::Result;

/// Low-level TongFang EC RAM transport (implemented by Win32 `\\.\ACPIDriver` or offline `FakeEcBus`).
pub trait EcBus: Send + Sync {
    fn is_available(&self) -> bool;
    fn read_byte(&self, addr: u16) -> Result<u8>;

    fn read_bytes(&self, addrs: &[u16]) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(addrs.len());
        for &addr in addrs {
            out.push(self.read_byte(addr)?);
        }
        Ok(out)
    }

    fn write_byte(&self, addr: u16, value: u8) -> Result<()>;
}

/// Low-level `root\WMI:AcpiTest_MULong` transport.
pub trait WmiTransport: Send + Sync {
    fn is_available(&self) -> bool;
    fn query_raw(&self, cmd: u64) -> Result<u64>;
    fn exec_raw(&self, cmd: u64) -> Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NvramOemMagic {
    pub variable_name: String,
    pub payload_len: usize,
    pub ap_version: u8,
}

/// Strictly READ-ONLY UEFI NVRAM reader.
pub trait NvramReader: Send + Sync {
    fn read_oem_magic(&self) -> Result<NvramOemMagic>;
}

/// Guarded UEFI NVRAM read/write interface for TongFang 50-series `OemMagicVariable`.
/// Callers MUST route all writes through `crate::mux::apply_gpu_mux_mode`, which enforces
/// admission, conflict checks, atomic pre-write backup, `OemMagicDoor` unlock, single-byte
/// `0x62` RMW, and post-write readback verification.
pub trait NvramStore: Send + Sync {
    fn read_oem_magic_raw(&self) -> Result<Vec<u8>>;
    fn write_oem_magic_door(&self) -> Result<()>;
    fn write_oem_magic_raw(&self, payload: &[u8]) -> Result<()>;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemIdentity {
    pub manufacturer: String,
    pub product_name: String,
    pub baseboard_product: String,
    pub bios_version: String,
    pub system_family: String,
    pub bios_project_id: Option<String>,
    #[serde(default)]
    pub cpu_brand: String,
    pub oem_registry_ap_version: Option<u8>,
    pub oem_registry_turbo_submode_support: Option<bool>,
    #[serde(default)]
    pub oem_registry_ac_recovery_support: Option<bool>,
}

pub trait SystemIdentityReader: Send + Sync {
    fn read_identity(&self) -> Result<SystemIdentity>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
}

pub trait ProcessScanner: Send + Sync {
    fn current_pid(&self) -> u32 {
        std::process::id()
    }
    fn running_processes(&self) -> Result<Vec<ProcessInfo>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRunState {
    Running,
    Stopped,
    StartPending,
    StopPending,
    NotInstalled,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStartMode {
    Auto,
    Manual,
    Disabled,
    BootOrSystem,
    NotInstalled,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceStatusInfo {
    pub name: String,
    pub state: ServiceRunState,
    pub start_mode: ServiceStartMode,
    pub binary_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledTaskInfo {
    pub name: String,
    pub exists: bool,
    pub state: String,
}

pub trait ServiceInspector: Send + Sync {
    fn inspect_service(&self, name: &str) -> Result<ServiceStatusInfo>;
    fn inspect_scheduled_task(&self, name: &str) -> Result<ScheduledTaskInfo>;
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CpuSample {
    pub usage_pct: Option<f32>,
    pub temp_c: Option<u32>,
    pub current_mhz: Option<u32>,
    pub max_mhz: Option<u32>,
    pub logical_cores: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsPowerStatus {
    pub ac_online: Option<bool>,
    pub battery_percent: Option<u8>,
    pub is_charging: Option<bool>,
}

pub trait CpuTelemetryReader: Send + Sync {
    fn sample_cpu(&self) -> Result<CpuSample>;
    fn sample_os_power(&self) -> Result<OsPowerStatus>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuSample {
    pub name: String,
    pub temp_c: u32,
    pub usage_pct: u32,
    pub core_clock_mhz: u32,
    pub mem_clock_mhz: u32,
    pub vram_total_mb: u64,
    pub vram_used_mb: u64,
    pub power_w: f32,
    pub pstate: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GpuStatus {
    Active { sample: GpuSample },
    SleepingD3 { adapter_name: Option<String> },
    Unavailable { reason: String },
}

pub trait GpuTelemetryReader: Send + Sync {
    fn sample_gpu(&self) -> Result<GpuStatus>;
}

/// System-level OEM controller actions (implemented by Win32 SCM/Process/TaskScheduler or `FakeOemController`).
/// Implementations MUST enforce `ensure_not_protected_driver` on service mutations.
pub trait OemSystemController: Send + Sync {
    fn stop_service(&self, name: &str) -> Result<()>;
    fn start_service(&self, name: &str) -> Result<()>;
    fn set_service_start_mode(&self, name: &str, mode: ServiceStartMode) -> Result<()>;
    fn terminate_process(&self, pid: u32, expected_name: &str) -> Result<()>;
    fn set_scheduled_task_enabled(&self, name: &str, enabled: bool) -> Result<()>;
}

/// Pure OS display refresh-rate query and switch interface (zero EC/NVRAM contact).
pub trait DisplayManager: Send + Sync {
    fn query_primary_display(&self) -> Result<crate::display::DisplayInfo>;
    fn set_primary_refresh_rate(&self, target_hz: u32) -> Result<()>;
}

/// Pure OS internal panel backlight brightness query/set interface (`root\WMI`).
pub trait BrightnessManager: Send + Sync {
    fn query_brightness(&self) -> Result<crate::display::DisplayBrightness>;
    fn set_brightness(&self, level: u8) -> Result<()>;
}

/// Pure OS display factory color gamut (ICC / Windows 11 MHC2) manager (zero EC/NVRAM contact).
pub trait ColorGamutManager: Send + Sync {
    fn query_color_gamut(&self) -> Result<crate::color_gamut::ColorGamutState>;
    fn set_color_gamut(&self, gamut: crate::color_gamut::ColorGamutId) -> Result<()>;
}

/// Isolated Task Scheduler autostart manager for `\RevoLite`.
pub trait AutostartManager: Send + Sync {
    fn query_autostart(&self) -> Result<crate::autostart::AutostartStatus>;
    fn enable_autostart(&self, exe_path: &std::path::Path) -> Result<()>;
    fn disable_autostart(&self) -> Result<()>;
}

/// Single 9-byte USB HID `HidD_SetFeature` report step with post-send settle delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HidFeatureStep {
    pub report: [u8; 9],
    pub delay_ms: u64,
}

/// Low-level USB HID lighting transport (ITE `048D:600B` keyboard + `048D:7001` lightbar/logo).
pub trait HidLightingTransport: Send + Sync {
    fn probe_capabilities(&self) -> crate::lighting::LightingHardwareCapabilities;
    fn send_keyboard_reports(&self, steps: &[HidFeatureStep]) -> Result<()>;
    fn send_lightbar_reports(&self, steps: &[HidFeatureStep]) -> Result<()>;
}
