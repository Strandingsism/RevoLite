//! Pure Win32 primary-display refresh rate query and switch (zero EC/NVRAM contact).

use std::collections::BTreeSet;

use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplaySettingsW, CDS_TEST, CDS_UPDATEREGISTRY, DEVMODEW,
    DISP_CHANGE_SUCCESSFUL, DM_DISPLAYFREQUENCY, ENUM_CURRENT_SETTINGS,
};

use crate::display::DisplayInfo;
use crate::error::{Result, RevoError};
use crate::traits::DisplayManager;

pub struct Win32DisplayManager;

fn query_current_mode() -> Result<DEVMODEW> {
    let mut dm = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let ok = unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut dm) };
    if !ok.as_bool() {
        return Err(RevoError::HardwareIo(
            "EnumDisplaySettingsW(ENUM_CURRENT_SETTINGS) failed".to_string(),
        ));
    }
    Ok(dm)
}

impl DisplayManager for Win32DisplayManager {
    fn query_primary_display(&self) -> Result<DisplayInfo> {
        let current = query_current_mode()?;
        let width = current.dmPelsWidth;
        let height = current.dmPelsHeight;
        let bpp = current.dmBitsPerPel;
        let current_hz = current.dmDisplayFrequency;

        let mut rates = BTreeSet::new();
        if current_hz > 0 {
            rates.insert(current_hz);
        }

        let mut mode_idx: u32 = 0;
        loop {
            let mut dm = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            let ok = unsafe {
                EnumDisplaySettingsW(
                    PCWSTR::null(),
                    windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_MODE(mode_idx),
                    &mut dm,
                )
            };
            if !ok.as_bool() {
                break;
            }
            if dm.dmPelsWidth == width
                && dm.dmPelsHeight == height
                && (bpp == 0 || dm.dmBitsPerPel == bpp)
                && dm.dmDisplayFrequency >= 30
            {
                rates.insert(dm.dmDisplayFrequency);
            }
            mode_idx = mode_idx.saturating_add(1);
            if mode_idx > 4096 {
                break;
            }
        }

        Ok(DisplayInfo {
            device_name: "Primary Display".to_string(),
            width,
            height,
            current_hz,
            supported_hz: rates.into_iter().collect(),
        })
    }

    fn set_primary_refresh_rate(&self, target_hz: u32) -> Result<()> {
        let mut dm = query_current_mode()?;
        dm.dmDisplayFrequency = target_hz;
        dm.dmFields = DM_DISPLAYFREQUENCY;

        // Preflight test with CDS_TEST before committing to registry/display.
        let test_res =
            unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), Some(&dm), None, CDS_TEST, None) };
        if test_res != DISP_CHANGE_SUCCESSFUL {
            return Err(RevoError::HardwareIo(format!(
                "ChangeDisplaySettingsExW(CDS_TEST, {target_hz}Hz) rejected (code={})",
                test_res.0
            )));
        }

        let apply_res = unsafe {
            ChangeDisplaySettingsExW(PCWSTR::null(), Some(&dm), None, CDS_UPDATEREGISTRY, None)
        };
        if apply_res != DISP_CHANGE_SUCCESSFUL {
            return Err(RevoError::HardwareIo(format!(
                "ChangeDisplaySettingsExW({target_hz}Hz) failed (code={})",
                apply_res.0
            )));
        }

        Ok(())
    }
}
