pub mod audit;
pub mod automation;
pub mod autostart;
pub mod color_gamut;
pub mod config;
pub mod control;
pub mod custom_profile;
pub mod display;
pub mod error;
pub mod lighting;
pub mod mux;
pub mod oem;
pub mod oem_takeover;
pub mod platform;
pub mod safety;
pub mod snapshot;
pub mod spec;
pub mod telemetry;
pub mod traits;
pub mod tray_state;

#[cfg(any(test, feature = "test-utils"))]
pub mod fakes;

#[cfg(windows)]
pub mod win32;

pub use error::{Result, RevoError, SafetyViolation};
