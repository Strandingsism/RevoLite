//! Pure Win32 USB HID lighting transport for TongFang 50-series ITE controllers:
//! - `VID_048D&PID_600B` (ITE 8291r3 per-key RGB keyboard, UsagePage `0xFF03`, `MI_01`)
//! - `VID_048D&PID_7001` (ITE 7001 front lightbar & A-lid logo, UsagePage `0xFF02/0xFF03/0xFF12`, Usage `0x0002`)
//!
//! Opens target HID interfaces on-demand with `vid_048d` pre-filtering so handles never go
//! stale across sleep/resume and non-ITE HID peripherals are never opened.

use std::ffi::c_void;
use std::thread;
use std::time::Duration;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetHidGuid,
    HidD_GetPreparsedData, HidD_SetFeature, HidP_GetCaps, HIDD_ATTRIBUTES, HIDP_CAPS,
    HIDP_STATUS_SUCCESS, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};

use crate::error::{Result, RevoError};
use crate::lighting::{
    decode_ite_7001_capabilities, LightingHardwareCapabilities, LogoBackendKind,
};
use crate::spec::{ITE_KB_PID_ALT, ITE_KB_PID_MAX, ITE_KB_PID_MIN, ITE_LIGHTBAR_PID, ITE_VID};
use crate::traits::{HidFeatureStep, HidLightingTransport};

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && self.0 != HANDLE(std::ptr::null_mut()) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetDevice {
    Keyboard600B,
    Lightbar7001,
}

pub struct Win32HidLightingTransport;

impl Win32HidLightingTransport {
    fn enumerate_ite_hid_paths() -> Vec<String> {
        let mut paths = Vec::new();
        unsafe {
            let hid_guid: GUID = HidD_GetHidGuid();
            let Ok(dev_info) = SetupDiGetClassDevsW(
                Some(&hid_guid),
                PCWSTR::null(),
                None,
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            ) else {
                return paths;
            };

            let mut index = 0u32;
            loop {
                let mut if_data = SP_DEVICE_INTERFACE_DATA {
                    cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                    ..Default::default()
                };
                if SetupDiEnumDeviceInterfaces(dev_info, None, &hid_guid, index, &mut if_data)
                    .is_err()
                {
                    break;
                }
                index += 1;

                let mut required = 0u32;
                let _ = SetupDiGetDeviceInterfaceDetailW(
                    dev_info,
                    &if_data,
                    None,
                    0,
                    Some(&mut required),
                    None,
                );
                if required < std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 {
                    continue;
                }

                // Allocate u16-aligned buffer large enough for SP_DEVICE_INTERFACE_DETAIL_DATA_W.
                let mut buf = vec![0u16; (required as usize).div_ceil(2) + 2];
                let detail_ptr = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
                (*detail_ptr).cbSize =
                    std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;

                if SetupDiGetDeviceInterfaceDetailW(
                    dev_info,
                    &if_data,
                    Some(detail_ptr),
                    required,
                    None,
                    None,
                )
                .is_ok()
                {
                    let str_ptr = std::ptr::addr_of!((*detail_ptr).DevicePath) as *const u16;
                    let mut len = 0usize;
                    while *str_ptr.add(len) != 0 {
                        len += 1;
                    }
                    let path = String::from_utf16_lossy(std::slice::from_raw_parts(str_ptr, len));
                    if path.to_ascii_lowercase().contains("vid_048d") {
                        paths.push(path);
                    }
                }
            }

            let _ = SetupDiDestroyDeviceInfoList(dev_info);
        }
        paths
    }

    fn open_best_handle(target: TargetDevice) -> Option<OwnedHandle> {
        let paths = Self::enumerate_ite_hid_paths();
        let mut best: Option<(i32, OwnedHandle)> = None;

        for path in paths {
            let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
            let handle = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            };
            let Ok(raw_handle) = handle else {
                continue;
            };
            if raw_handle == INVALID_HANDLE_VALUE || raw_handle.is_invalid() {
                continue;
            }
            let owned = OwnedHandle(raw_handle);

            let mut attrs = HIDD_ATTRIBUTES {
                Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
                ..Default::default()
            };
            let attrs_ok = unsafe { HidD_GetAttributes(owned.0, &mut attrs) }.as_bool();
            if !attrs_ok || attrs.VendorID != ITE_VID {
                continue;
            }

            let pid = attrs.ProductID;
            let pid_matches = match target {
                TargetDevice::Keyboard600B => {
                    (ITE_KB_PID_MIN..=ITE_KB_PID_MAX).contains(&pid) || pid == ITE_KB_PID_ALT
                }
                TargetDevice::Lightbar7001 => pid == ITE_LIGHTBAR_PID,
            };
            if !pid_matches {
                continue;
            }

            let mut preparsed = PHIDP_PREPARSED_DATA::default();
            if !unsafe { HidD_GetPreparsedData(owned.0, &mut preparsed) }.as_bool() {
                continue;
            }
            let mut caps = HIDP_CAPS::default();
            let caps_status = unsafe { HidP_GetCaps(preparsed, &mut caps) };
            unsafe {
                let _ = HidD_FreePreparsedData(preparsed);
            }
            if caps_status != HIDP_STATUS_SUCCESS {
                continue;
            }

            let lower = path.to_ascii_lowercase();
            let score = match target {
                TargetDevice::Keyboard600B => {
                    // Never open the standard keyboard HID collection.
                    if caps.UsagePage == 0x0001 && caps.Usage == 0x0006 {
                        continue;
                    }
                    let mut s = 1i32;
                    if caps.UsagePage == 0xFF03 {
                        s += 50;
                    } else if matches!(caps.UsagePage, 0xFF02 | 0xFF12 | 0xFF89) {
                        s += 25;
                    }
                    if lower.contains("mi_01") {
                        s += 30;
                    }
                    if caps.FeatureReportByteLength >= 9 {
                        s += 20;
                    }
                    s
                }
                TargetDevice::Lightbar7001 => {
                    if !matches!(caps.UsagePage, 0xFF02 | 0xFF03 | 0xFF12) {
                        continue;
                    }
                    let mut s = 1i32;
                    if caps.Usage == 0x0002 {
                        s += 50;
                    }
                    if caps.FeatureReportByteLength >= 9 {
                        s += 20;
                    }
                    if caps.UsagePage == 0xFF03 {
                        s += 10;
                    }
                    s
                }
            };

            let replace = match &best {
                Some((best_score, _)) => score > *best_score,
                None => true,
            };
            if replace {
                best = Some((score, owned));
            }
        }

        best.map(|(_, h)| h)
    }

    fn query_7001_model_byte(handle: &OwnedHandle) -> Option<u8> {
        let mut req = [0u8; 9];
        req[1] = 0xA2;
        let ok_set =
            unsafe { HidD_SetFeature(handle.0, req.as_ptr() as *const c_void, req.len() as u32) }
                .as_bool();
        if !ok_set {
            return None;
        }
        thread::sleep(Duration::from_millis(20));

        let mut resp = [0u8; 9];
        let ok_get = unsafe {
            HidD_GetFeature(
                handle.0,
                resp.as_mut_ptr() as *mut c_void,
                resp.len() as u32,
            )
        }
        .as_bool();
        if !ok_get {
            return None;
        }
        Some(resp[2])
    }

    fn send_steps(handle: &OwnedHandle, label: &str, steps: &[HidFeatureStep]) -> Result<()> {
        for (idx, step) in steps.iter().enumerate() {
            let ok = unsafe {
                HidD_SetFeature(
                    handle.0,
                    step.report.as_ptr() as *const c_void,
                    step.report.len() as u32,
                )
            }
            .as_bool();
            if !ok {
                return Err(RevoError::HardwareIo(format!(
                    "{label}: HidD_SetFeature failed at step {idx} (cmd=0x{:02X} 0x{:02X})",
                    step.report[1], step.report[2]
                )));
            }
            if step.delay_ms > 0 {
                thread::sleep(Duration::from_millis(step.delay_ms));
            }
        }
        Ok(())
    }
}

impl HidLightingTransport for Win32HidLightingTransport {
    fn probe_capabilities(&self) -> LightingHardwareCapabilities {
        let kb_ok = Self::open_best_handle(TargetDevice::Keyboard600B).is_some();
        let (lightbar_supported, logo_supported, ite_7001_model_byte) =
            if let Some(h7001) = Self::open_best_handle(TargetDevice::Lightbar7001) {
                let model = Self::query_7001_model_byte(&h7001);
                let (lb, logo) = decode_ite_7001_capabilities(model);
                (lb, logo, model)
            } else {
                (false, false, None)
            };

        LightingHardwareCapabilities {
            keyboard_rgb_supported: kb_ok,
            lightbar_supported,
            logo_supported,
            logo_backend: if logo_supported {
                LogoBackendKind::Usb7001
            } else {
                LogoBackendKind::None
            },
            ite_7001_model_byte,
        }
    }

    fn send_keyboard_reports(&self, steps: &[HidFeatureStep]) -> Result<()> {
        let handle = Self::open_best_handle(TargetDevice::Keyboard600B).ok_or_else(|| {
            RevoError::ChannelUnavailable("未检测到 ITE RGB 键盘 (048D:600B)".to_string())
        })?;
        Self::send_steps(&handle, "ITE 600B keyboard", steps)
    }

    fn send_lightbar_reports(&self, steps: &[HidFeatureStep]) -> Result<()> {
        let handle = Self::open_best_handle(TargetDevice::Lightbar7001).ok_or_else(|| {
            RevoError::ChannelUnavailable(
                "未检测到 ITE 7001 灯带/徽标控制器 (048D:7001)".to_string(),
            )
        })?;
        Self::send_steps(&handle, "ITE 7001 lightbar/logo", steps)
    }
}
