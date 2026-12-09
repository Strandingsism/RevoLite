//! Display factory color gamut (ICC / Windows 11 MHC2) domain logic.
//!
//! Strictly OS-level (`mscms.dll` / `QueryDisplayConfig`): touches zero EC RAM registers
//! and zero UEFI NVRAM variables. Dynamically discovers OEM factory `.icm` profiles present
//! in `C:\Windows\System32\spool\drivers\color` so unsupported laptops cleanly hide the control.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Result, RevoError, SafetyViolation};
use crate::traits::ColorGamutManager;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorGamutId {
    /// Native panel calibration (`Default.icm`).
    Default,
    /// Factory calibrated sRGB (`sRGB.icm`, Windows 11 MHC2).
    Srgb,
    /// Factory calibrated DCI-P3 (`DCIP3.icm`, Windows 11 MHC2).
    DciP3,
    /// Factory calibrated Adobe RGB (`AdobeRGB.icm`, Windows 11 MHC2).
    AdobeRgb,
}

impl ColorGamutId {
    pub const ALL_ORDERED: [Self; 4] = [Self::Default, Self::Srgb, Self::DciP3, Self::AdobeRgb];

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Default => "原生",
            Self::Srgb => "sRGB",
            Self::DciP3 => "DCI-P3",
            Self::AdobeRgb => "AdobeRGB",
        }
    }

    pub fn canonical_filename(self) -> &'static str {
        match self {
            Self::Default => "Default.icm",
            Self::Srgb => "sRGB.icm",
            Self::DciP3 => "DCIP3.icm",
            Self::AdobeRgb => "AdobeRGB.icm",
        }
    }

    /// Maps an ICC/ICM filename or full path (case-insensitive) to a known OEM factory gamut ID.
    pub fn from_filename(path_or_name: &str) -> Option<Self> {
        let base = path_or_name
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(path_or_name)
            .trim()
            .to_ascii_lowercase();
        match base.as_str() {
            "default.icm" | "default.icc" => Some(Self::Default),
            "srgb.icm" | "srgb.icc" => Some(Self::Srgb),
            "dcip3.icm" | "dcip3.icc" | "displayp3.icm" | "displayp3.icc" => Some(Self::DciP3),
            "adobergb.icm" | "adobergb.icc" | "adobergb1998.icc" => Some(Self::AdobeRgb),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorGamutOption {
    pub id: ColorGamutId,
    pub label: String,
    pub file_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorGamutState {
    pub supported: bool,
    pub display_name: String,
    pub active: Option<ColorGamutId>,
    pub available: Vec<ColorGamutOption>,
}

/// Scans `color_dir` (typically `C:\Windows\System32\spool\drivers\color`) for OEM factory
/// `.icm` profiles and returns them in canonical display order (`原生 / sRGB / DCI-P3 / AdobeRGB`).
pub fn discover_factory_gamut_profiles(color_dir: &Path) -> Vec<ColorGamutOption> {
    let entries = match std::fs::read_dir(color_dir) {
        Ok(rd) => rd,
        Err(_) => return Vec::new(),
    };

    let mut found: [Option<String>; 4] = [None, None, None, None];
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(fname) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if let Some(id) = ColorGamutId::from_filename(&fname) {
            let slot = match id {
                ColorGamutId::Default => 0,
                ColorGamutId::Srgb => 1,
                ColorGamutId::DciP3 => 2,
                ColorGamutId::AdobeRgb => 3,
            };
            // Prefer exact canonical filename if multiple aliases exist.
            let is_exact = fname.eq_ignore_ascii_case(id.canonical_filename());
            if found[slot].is_none() || is_exact {
                found[slot] = Some(fname);
            }
        }
    }

    let mut out = Vec::new();
    for (idx, id) in ColorGamutId::ALL_ORDERED.into_iter().enumerate() {
        if let Some(file_name) = found[idx].take() {
            out.push(ColorGamutOption {
                id,
                label: id.label_zh().to_string(),
                file_name,
            });
        }
    }
    out
}

/// Validates `target` against the host's discovered factory profiles and applies it via `mgr`.
pub fn apply_color_gamut(
    mgr: &dyn ColorGamutManager,
    target: ColorGamutId,
) -> Result<ColorGamutState> {
    let state = mgr.query_color_gamut()?;
    if !state.supported || !state.available.iter().any(|opt| opt.id == target) {
        return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: format!(
                "color gamut '{}' is not available on this display",
                target.label_zh()
            ),
        }));
    }
    mgr.set_color_gamut(target)?;
    let mut updated = mgr.query_color_gamut()?;
    if updated.active.is_none() {
        updated.active = Some(target);
    }
    Ok(updated)
}
