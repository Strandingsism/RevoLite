//! Read-only DMI & OEM GamingCenter2 registry identity reader.

use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD,
    REG_SZ, REG_VALUE_TYPE,
};

use crate::error::Result;
use crate::traits::{SystemIdentity, SystemIdentityReader};

pub struct Win32IdentityReader;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_hklm_readonly(subkey: &str) -> Option<HKEY> {
    let wkey = wide(subkey);
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(wkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if status.is_ok() {
        Some(hkey)
    } else {
        None
    }
}

fn query_reg_string(hkey: HKEY, name: &str) -> Option<String> {
    let wname = wide(name);
    let mut val_type = REG_VALUE_TYPE(0);
    let mut len: u32 = 0;

    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(wname.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut len),
        )
    };
    if status.is_err() || len == 0 || val_type != REG_SZ {
        return None;
    }

    let mut buf = vec![0u8; len as usize];
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(wname.as_ptr()),
            None,
            Some(&mut val_type),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
    };
    if status.is_err() {
        return None;
    }

    let u16s: Vec<u16> = buf
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .take_while(|&ch| ch != 0)
        .collect();
    Some(String::from_utf16_lossy(&u16s).trim().to_string())
}

fn query_reg_u32(hkey: HKEY, name: &str) -> Option<u32> {
    let wname = wide(name);
    let mut val_type = REG_VALUE_TYPE(0);
    let mut len: u32 = 0;

    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(wname.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut len),
        )
    };
    if status.is_err() || len == 0 {
        return None;
    }

    if val_type == REG_DWORD && len >= 4 {
        let mut val: u32 = 0;
        let mut out_len = 4u32;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(wname.as_ptr()),
                None,
                Some(&mut val_type),
                Some(&mut val as *mut u32 as *mut u8),
                Some(&mut out_len),
            )
        };
        if status.is_ok() {
            return Some(val);
        }
    } else if val_type == REG_SZ {
        return query_reg_string(hkey, name).and_then(|s| s.parse::<u32>().ok());
    }
    None
}

impl SystemIdentityReader for Win32IdentityReader {
    fn read_identity(&self) -> Result<SystemIdentity> {
        let mut id = SystemIdentity::default();

        if let Some(bios_key) = open_hklm_readonly(r"HARDWARE\DESCRIPTION\System\BIOS") {
            id.manufacturer = query_reg_string(bios_key, "SystemManufacturer").unwrap_or_default();
            id.product_name = query_reg_string(bios_key, "SystemProductName").unwrap_or_default();
            id.baseboard_product =
                query_reg_string(bios_key, "BaseBoardProduct").unwrap_or_default();
            id.bios_version = query_reg_string(bios_key, "BIOSVersion").unwrap_or_default();
            id.system_family = query_reg_string(bios_key, "SystemFamily").unwrap_or_default();
            unsafe {
                let _ = RegCloseKey(bios_key);
            }
        }

        if let Some(cpu_key) = open_hklm_readonly(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
        {
            id.cpu_brand = query_reg_string(cpu_key, "ProcessorNameString").unwrap_or_default();
            unsafe {
                let _ = RegCloseKey(cpu_key);
            }
        }

        if let Some(oem_key) = open_hklm_readonly(r"SOFTWARE\OEM\GamingCenter2\ItemSupport") {
            id.bios_project_id =
                query_reg_string(oem_key, "BIOS_PROJECT_ID").filter(|s| !s.is_empty());
            id.oem_registry_ap_version =
                query_reg_u32(oem_key, "APVersionCheck").and_then(|v| u8::try_from(v).ok());
            id.oem_registry_turbo_submode_support =
                query_reg_u32(oem_key, "IsTurboSubModeSupport").map(|v| v != 0);
            id.oem_registry_ac_recovery_support =
                query_reg_u32(oem_key, "AcRecoverySwitchSupport").map(|v| v != 0);
            unsafe {
                let _ = RegCloseKey(oem_key);
            }
        }

        Ok(id)
    }
}
