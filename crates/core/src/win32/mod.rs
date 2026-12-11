pub mod acpi_ec;
pub mod audit;
pub mod autostart;
pub mod brightness;
pub mod color_gamut;
pub mod cpu;
pub mod display;
pub mod dmi;
pub mod hid_lighting;
pub mod hotkey;
pub mod idle;
pub mod notify;
pub mod nvml;
pub mod nvram;
pub mod oem_control;
pub mod oem_probe;
pub mod overlay;
pub mod wmi_mulong;

pub use acpi_ec::AcpiEcBus;
pub use audit::{
    enumerate_ite_hid_devices, enumerate_item_support_registry, watch_hardware_events_readonly,
};
pub use autostart::Win32AutostartManager;
pub use brightness::Win32BrightnessManager;
pub use color_gamut::Win32ColorGamutManager;
pub use cpu::Win32CpuTelemetry;
pub use display::Win32DisplayManager;
pub use dmi::Win32IdentityReader;
pub use hid_lighting::Win32HidLightingTransport;
pub use hotkey::{HardwareHotkeyEvent, WmiHotkeyWatcher};
pub use idle::query_user_idle_ms;
pub use notify::send_system_notification;
pub use nvml::Win32GpuTelemetry;
pub use nvram::{request_graceful_reboot, Win32NvramReader};
pub use oem_control::Win32OemController;
pub use oem_probe::{Win32ProcessScanner, Win32ServiceInspector};
pub use overlay::{hide_overlay_window, show_overlay_no_activate, wait_for_desktop_shell_ready};
pub use wmi_mulong::WmiMulongTransport;
