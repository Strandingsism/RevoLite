//! Pure Win32 display refresh-rate domain logic (zero EC/NVRAM contact).

use serde::{Deserialize, Serialize};

use crate::error::{Result, RevoError, SafetyViolation};
use crate::traits::{BrightnessManager, DisplayManager};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayInfo {
    pub device_name: String,
    pub width: u32,
    pub height: u32,
    pub current_hz: u32,
    /// Sorted, deduplicated refresh rates supported at the current resolution.
    pub supported_hz: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayBrightness {
    pub supported: bool,
    /// Current internal panel backlight percentage (`0..=100`).
    pub level: u8,
}

/// Clamps and applies internal display backlight percentage (`0..=100`).
pub fn apply_display_brightness(
    mgr: &dyn BrightnessManager,
    level: u8,
) -> Result<DisplayBrightness> {
    let clamped = level.min(100);
    mgr.set_brightness(clamped)?;
    Ok(DisplayBrightness {
        supported: true,
        level: clamped,
    })
}

/// Validates and applies a new refresh rate on the primary display at its current resolution.
/// Strictly refuses any refresh rate not reported as supported by the OS display driver.
pub fn apply_refresh_rate(display: &dyn DisplayManager, target_hz: u32) -> Result<DisplayInfo> {
    let info = display.query_primary_display()?;
    if !info.supported_hz.contains(&target_hz) {
        return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: format!(
                "refresh rate {target_hz}Hz is not supported at {}x{} (supported: {:?})",
                info.width, info.height, info.supported_hz
            ),
        }));
    }
    if info.current_hz == target_hz {
        return Ok(info);
    }
    display.set_primary_refresh_rate(target_hz)?;
    display.query_primary_display()
}
