//! Pure Win32 display factory color gamut switching via Windows 11 MHC2 / WCS (`mscms.dll`).
//!
//! Uses documented Win32 APIs (`QueryDisplayConfig`, `ColorProfileAddDisplayAssociation`,
//! `ColorProfileSetDisplayDefaultAssociation`, `ColorProfileGetDisplayDefault`, and classic
//! `Wcs*` fallbacks) loaded dynamically from `mscms.dll`. Touches zero EC RAM or UEFI NVRAM.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use libloading::Library;
use windows::core::PCWSTR;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LUID};
use windows::Win32::Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW};

use crate::color_gamut::{discover_factory_gamut_profiles, ColorGamutId, ColorGamutState};
use crate::error::{Result, RevoError};
use crate::traits::ColorGamutManager;

const WCS_SCOPE_SYSTEM_WIDE: i32 = 0;
const WCS_SCOPE_CURRENT_USER: i32 = 1;
const CPT_ICC: i32 = 0;
const CPST_NONE: i32 = 4;
const CPST_STANDARD_DISPLAY_COLOR_MODE: i32 = 7;
/// `CLASS_MONITOR` FourCC `'mntr'` (`0x6D6E7472`).
const CLASS_MONITOR: u32 = 0x6D6E_7472;

type FnColorProfileAddDisplayAssociation = unsafe extern "system" fn(
    scope: i32,
    profile_name: *const u16,
    target_adapter_id: LUID,
    source_id: u32,
    set_as_default: i32,
    associate_as_advanced_color: i32,
) -> i32;

type FnColorProfileSetDisplayDefaultAssociation = unsafe extern "system" fn(
    scope: i32,
    profile_name: *const u16,
    profile_type: i32,
    profile_subtype: i32,
    target_adapter_id: LUID,
    source_id: u32,
) -> i32;

type FnColorProfileGetDisplayDefault = unsafe extern "system" fn(
    scope: i32,
    target_adapter_id: LUID,
    source_id: u32,
    profile_type: i32,
    profile_subtype: i32,
    profile_name: *mut *mut u16,
) -> i32;

type FnWcsGetUsePerUserProfiles = unsafe extern "system" fn(
    device_name: *const u16,
    device_class: u32,
    use_per_user: *mut i32,
) -> i32;

type FnWcsAssociateColorProfileWithDevice =
    unsafe extern "system" fn(scope: i32, profile_name: *const u16, device_name: *const u16) -> i32;

type FnWcsSetDefaultColorProfile = unsafe extern "system" fn(
    scope: i32,
    device_name: *const u16,
    profile_type: i32,
    profile_subtype: i32,
    profile_id: u32,
    profile_name: *const u16,
) -> i32;

type FnWcsGetDefaultColorProfile = unsafe extern "system" fn(
    scope: i32,
    device_name: *const u16,
    profile_type: i32,
    profile_subtype: i32,
    profile_id: u32,
    cb_profile_name: u32,
    profile_name: *mut u16,
) -> i32;

type FnWcsSetCalibrationManagementState = unsafe extern "system" fn(enabled: i32) -> i32;

pub struct Win32ColorGamutManager;

struct ActiveTargetDisplay {
    adapter_id: LUID,
    source_id: u32,
    friendly_name: String,
    monitor_device_key: Option<String>,
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn utf16_slice_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 && len < 1024 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(ptr, len);
    String::from_utf16_lossy(slice).trim().to_string()
}

fn system_color_dir() -> PathBuf {
    if let Ok(root) = std::env::var("SystemRoot") {
        return PathBuf::from(root)
            .join("System32")
            .join("spool")
            .join("drivers")
            .join("color");
    }
    PathBuf::from(r"C:\Windows\System32\spool\drivers\color")
}

/// Resolves the internal laptop panel (preferred) or primary active display via `QueryDisplayConfig`.
fn find_target_display() -> Result<ActiveTargetDisplay> {
    let mut path_count = 0u32;
    let mut mode_count = 0u32;
    let sz_err = unsafe {
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
    };
    if sz_err != ERROR_SUCCESS || path_count == 0 {
        return Err(RevoError::HardwareIo(format!(
            "GetDisplayConfigBufferSizes failed (code={}, paths={path_count})",
            sz_err.0
        )));
    }

    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
    let q_err = unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
    };
    if q_err != ERROR_SUCCESS || path_count == 0 {
        return Err(RevoError::HardwareIo(format!(
            "QueryDisplayConfig failed (code={}, paths={path_count})",
            q_err.0
        )));
    }
    paths.truncate(path_count as usize);

    let mut best: Option<(u8, ActiveTargetDisplay)> = None;
    for path in &paths {
        let mut target_name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            ..Default::default()
        };
        let target_ok = unsafe { DisplayConfigGetDeviceInfo(&mut target_name.header) } == 0;

        let mut source_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        let source_ok = unsafe { DisplayConfigGetDeviceInfo(&mut source_name.header) } == 0;

        let is_internal = target_ok
            && matches!(
                target_name.outputTechnology,
                DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
                    | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
                    | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
            );

        let friendly = if target_ok {
            let s = utf16_slice_to_string(&target_name.monitorFriendlyDeviceName);
            if s.is_empty() {
                "Internal Display".to_string()
            } else {
                s
            }
        } else {
            "Primary Display".to_string()
        };

        let monitor_device_key = if source_ok {
            let gdi_name = utf16_slice_to_string(&source_name.viewGdiDeviceName);
            lookup_monitor_device_key(&gdi_name)
        } else {
            None
        };

        let priority = if is_internal { 2u8 } else { 1u8 };
        let candidate = ActiveTargetDisplay {
            adapter_id: path.targetInfo.adapterId,
            source_id: path.sourceInfo.id,
            friendly_name: friendly,
            monitor_device_key,
        };
        if best.as_ref().map(|(p, _)| priority > *p).unwrap_or(true) {
            best = Some((priority, candidate));
        }
    }

    best.map(|(_, d)| d).ok_or_else(|| {
        RevoError::HardwareIo("no active display path returned by QueryDisplayConfig".to_string())
    })
}

fn lookup_monitor_device_key(gdi_adapter_name: &str) -> Option<String> {
    if gdi_adapter_name.is_empty() {
        return None;
    }
    let wide = to_wide_nul(gdi_adapter_name);
    let mut mon = DISPLAY_DEVICEW {
        cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    let ok = unsafe { EnumDisplayDevicesW(PCWSTR(wide.as_ptr()), 0, &mut mon, 0) };
    if !ok.as_bool() {
        return None;
    }
    let key = utf16_slice_to_string(&mon.DeviceKey);
    if !key.is_empty() {
        return Some(key);
    }
    let name = utf16_slice_to_string(&mon.DeviceName);
    if !name.is_empty() {
        Some(name)
    } else {
        None
    }
}

fn resolve_wcs_scope(lib: &Library, target: &ActiveTargetDisplay) -> i32 {
    let Some(dev_key) = target.monitor_device_key.as_deref() else {
        return WCS_SCOPE_SYSTEM_WIDE;
    };
    let Ok(func) =
        (unsafe { lib.get::<FnWcsGetUsePerUserProfiles>(b"WcsGetUsePerUserProfiles\0") })
    else {
        return WCS_SCOPE_SYSTEM_WIDE;
    };
    let wide_dev = to_wide_nul(dev_key);
    let mut use_per_user = 0i32;
    let ok = unsafe { func(wide_dev.as_ptr(), CLASS_MONITOR, &mut use_per_user) };
    if ok != 0 && use_per_user != 0 {
        WCS_SCOPE_CURRENT_USER
    } else {
        WCS_SCOPE_SYSTEM_WIDE
    }
}

fn query_active_profile_name(
    lib: &Library,
    target: &ActiveTargetDisplay,
    scope: i32,
) -> Option<String> {
    // 1. Prefer Windows 11 native ColorProfileGetDisplayDefault (reads MHC2 / SDR default accurately).
    if let Ok(get_default) =
        unsafe { lib.get::<FnColorProfileGetDisplayDefault>(b"ColorProfileGetDisplayDefault\0") }
    {
        let scopes = if scope == WCS_SCOPE_CURRENT_USER {
            [WCS_SCOPE_CURRENT_USER, WCS_SCOPE_SYSTEM_WIDE]
        } else {
            [WCS_SCOPE_SYSTEM_WIDE, WCS_SCOPE_CURRENT_USER]
        };
        for sc in scopes {
            for subtype in [CPST_STANDARD_DISPLAY_COLOR_MODE, CPST_NONE] {
                let mut out_ptr: *mut u16 = std::ptr::null_mut();
                let hr = unsafe {
                    get_default(
                        sc,
                        target.adapter_id,
                        target.source_id,
                        CPT_ICC,
                        subtype,
                        &mut out_ptr,
                    )
                };
                if hr >= 0 && !out_ptr.is_null() {
                    let s = unsafe { wide_ptr_to_string(out_ptr) };
                    unsafe {
                        let _ = windows::Win32::Foundation::LocalFree(HLOCAL(out_ptr as _));
                    }
                    if !s.is_empty() {
                        return Some(s);
                    }
                }
            }
        }
    }

    // 2. Fallback to classic WCS query on monitor DeviceKey.
    if let (Some(dev_key), Ok(wcs_get)) = (target.monitor_device_key.as_deref(), unsafe {
        lib.get::<FnWcsGetDefaultColorProfile>(b"WcsGetDefaultColorProfile\0")
    }) {
        let wide_dev = to_wide_nul(dev_key);
        let mut buf = vec![0u16; 260];
        let ok = unsafe {
            wcs_get(
                scope,
                wide_dev.as_ptr(),
                CPT_ICC,
                CPST_NONE,
                0,
                (buf.len() * 2) as u32,
                buf.as_mut_ptr(),
            )
        };
        if ok != 0 {
            let s = utf16_slice_to_string(&buf);
            if !s.is_empty() {
                return Some(s);
            }
        }
    }

    None
}

impl ColorGamutManager for Win32ColorGamutManager {
    fn query_color_gamut(&self) -> Result<ColorGamutState> {
        let available = discover_factory_gamut_profiles(&system_color_dir());
        if available.is_empty() {
            return Ok(ColorGamutState {
                supported: false,
                display_name: String::new(),
                active: None,
                available,
            });
        }

        let target = find_target_display()?;
        let active = unsafe { Library::new("mscms.dll") }
            .ok()
            .and_then(|lib| {
                let scope = resolve_wcs_scope(&lib, &target);
                query_active_profile_name(&lib, &target, scope)
            })
            .and_then(|name| ColorGamutId::from_filename(&name));

        Ok(ColorGamutState {
            supported: true,
            display_name: target.friendly_name,
            active,
            available,
        })
    }

    fn set_color_gamut(&self, gamut: ColorGamutId) -> Result<()> {
        let available = discover_factory_gamut_profiles(&system_color_dir());
        let option = available
            .iter()
            .find(|opt| opt.id == gamut)
            .ok_or_else(|| {
                RevoError::HardwareIo(format!(
                    "factory color profile for '{}' not found in Windows color directory",
                    gamut.label_zh()
                ))
            })?;

        let target = find_target_display()?;
        let lib = unsafe { Library::new("mscms.dll") }.map_err(|e| {
            RevoError::HardwareIo(format!(
                "failed to load mscms.dll for color gamut switch: {e}"
            ))
        })?;

        let scope = resolve_wcs_scope(&lib, &target);
        let wide_profile = to_wide_nul(&option.file_name);
        let mut applied_via_win11 = false;

        // 1. Primary path: Windows 11 MHC2 / SDR Display Color Profile Association API.
        if let Ok(add_assoc) = unsafe {
            lib.get::<FnColorProfileAddDisplayAssociation>(b"ColorProfileAddDisplayAssociation\0")
        } {
            let hr_add = unsafe {
                add_assoc(
                    scope,
                    wide_profile.as_ptr(),
                    target.adapter_id,
                    target.source_id,
                    1, // setAsDefault = TRUE
                    0, // associateAsAdvancedColor = FALSE (applies SDR + MHC2 matrix/LUT)
                )
            };
            if hr_add >= 0 {
                applied_via_win11 = true;
            }

            if let Ok(set_default) = unsafe {
                lib.get::<FnColorProfileSetDisplayDefaultAssociation>(
                    b"ColorProfileSetDisplayDefaultAssociation\0",
                )
            } {
                let hr_std = unsafe {
                    set_default(
                        scope,
                        wide_profile.as_ptr(),
                        CPT_ICC,
                        CPST_STANDARD_DISPLAY_COLOR_MODE,
                        target.adapter_id,
                        target.source_id,
                    )
                };
                if hr_std >= 0 {
                    applied_via_win11 = true;
                } else {
                    let hr_none = unsafe {
                        set_default(
                            scope,
                            wide_profile.as_ptr(),
                            CPT_ICC,
                            CPST_NONE,
                            target.adapter_id,
                            target.source_id,
                        )
                    };
                    if hr_none >= 0 {
                        applied_via_win11 = true;
                    }
                }
            }
        }

        // 2. Classic WCS fallback (also keeps Control Panel Color Management synchronized).
        let mut applied_via_wcs = false;
        if let Some(dev_key) = target.monitor_device_key.as_deref() {
            let wide_dev = to_wide_nul(dev_key);
            if let Ok(wcs_assoc) = unsafe {
                lib.get::<FnWcsAssociateColorProfileWithDevice>(
                    b"WcsAssociateColorProfileWithDevice\0",
                )
            } {
                let _ = unsafe { wcs_assoc(scope, wide_profile.as_ptr(), wide_dev.as_ptr()) };
            }
            if let Ok(wcs_set) =
                unsafe { lib.get::<FnWcsSetDefaultColorProfile>(b"WcsSetDefaultColorProfile\0") }
            {
                let ok = unsafe {
                    wcs_set(
                        scope,
                        wide_dev.as_ptr(),
                        CPT_ICC,
                        CPST_NONE,
                        0,
                        wide_profile.as_ptr(),
                    )
                };
                if ok != 0 {
                    applied_via_wcs = true;
                }
            }
        }

        if !applied_via_win11 && !applied_via_wcs {
            return Err(RevoError::HardwareIo(format!(
                "failed to associate color profile '{}' on display '{}'",
                option.file_name, target.friendly_name
            )));
        }

        // Ensure Windows Display Calibration loader applies VCGT / LUT state immediately.
        if let Ok(set_calib) = unsafe {
            lib.get::<FnWcsSetCalibrationManagementState>(b"WcsSetCalibrationManagementState\0")
        } {
            let _ = unsafe { set_calib(1) };
        }

        Ok(())
    }
}
