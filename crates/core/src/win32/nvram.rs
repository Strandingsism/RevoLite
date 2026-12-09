//! Guarded UEFI NVRAM reader/writer for TongFang 50-series `OemMagicVariable`
//! and graceful Win32 system reboot helper.
//!
//! Writes MUST only be initiated via `crate::mux::apply_gpu_mux_mode`, which enforces
//! machine admission, conflict checks, atomic backup, `OemMagicDoor` unlock, single-byte
//! offset `0x62` RMW, and post-write readback verification.

use std::ffi::c_void;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_NOT_ALL_ASSIGNED,
    ERROR_PRIVILEGE_NOT_HELD, HANDLE, LUID,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Shutdown::{
    InitiateSystemShutdownExW, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_HARDWARE,
    SHTDN_REASON_MINOR_RECONFIG,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::WindowsProgramming::{
    GetFirmwareEnvironmentVariableW, SetFirmwareEnvironmentVariableW,
};

use crate::error::{Result, RevoError};
use crate::spec::{OEM_MAGIC_AP_VERSION_OFFSET, OEM_MAGIC_MUX_OFFSET, OEM_MAGIC_VAR_NAME};
use crate::traits::{NvramOemMagic, NvramReader, NvramStore};

pub struct Win32NvramReader;

impl Win32NvramReader {
    fn enable_privilege(privilege_name: PCWSTR, label: &str) -> Result<()> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )
            .map_err(|e| RevoError::PrivilegeRequired(format!("OpenProcessToken failed: {e}")))?;

            let result = (|| {
                let mut luid = LUID::default();
                LookupPrivilegeValueW(None, privilege_name, &mut luid).map_err(|e| {
                    RevoError::PrivilegeRequired(format!(
                        "LookupPrivilegeValueW({label}) failed: {e}"
                    ))
                })?;

                let tp = TOKEN_PRIVILEGES {
                    PrivilegeCount: 1,
                    Privileges: [LUID_AND_ATTRIBUTES {
                        Luid: luid,
                        Attributes: SE_PRIVILEGE_ENABLED,
                    }],
                };

                AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None).map_err(|e| {
                    RevoError::PrivilegeRequired(format!("AdjustTokenPrivileges failed: {e}"))
                })?;

                let last_err = GetLastError();
                if last_err == ERROR_NOT_ALL_ASSIGNED {
                    return Err(RevoError::PrivilegeRequired(format!(
                        "{label} not held (run as Administrator)"
                    )));
                }
                Ok(())
            })();

            let _ = CloseHandle(token);
            result
        }
    }

    fn enable_system_environment_privilege() -> Result<()> {
        Self::enable_privilege(
            w!("SeSystemEnvironmentPrivilege"),
            "SeSystemEnvironmentPrivilege",
        )
    }

    /// Strictly read-only raw `OemMagicVariable` dump for deep hardware audits and MUX reads.
    pub fn read_oem_magic_raw() -> Result<Vec<u8>> {
        Self::enable_system_environment_privilege()?;

        let mut buf = [0u8; 512];
        let bytes_read = unsafe {
            GetFirmwareEnvironmentVariableW(
                w!("OemMagicVariable"),
                w!("{9F33F85C-13CA-4FD1-9C4A-96217722C593}"),
                Some(buf.as_mut_ptr() as *mut c_void),
                buf.len() as u32,
            )
        } as usize;

        if bytes_read == 0 {
            let code = unsafe { GetLastError() };
            if code == ERROR_PRIVILEGE_NOT_HELD || code == ERROR_ACCESS_DENIED {
                return Err(RevoError::PrivilegeRequired(format!(
                    "GetFirmwareEnvironmentVariableW denied (win32 error {})",
                    code.0
                )));
            }
            return Err(RevoError::HardwareIo(format!(
                "GetFirmwareEnvironmentVariableW(OemMagicVariable) failed (win32 error {})",
                code.0
            )));
        }

        Ok(buf[..bytes_read].to_vec())
    }
}

impl NvramReader for Win32NvramReader {
    fn read_oem_magic(&self) -> Result<NvramOemMagic> {
        let raw = Self::read_oem_magic_raw()?;
        let bytes_read = raw.len();

        if bytes_read <= OEM_MAGIC_AP_VERSION_OFFSET {
            return Err(RevoError::HardwareIo(format!(
                "OemMagicVariable payload too short ({bytes_read} bytes, need > 0x{:02X})",
                OEM_MAGIC_AP_VERSION_OFFSET
            )));
        }

        Ok(NvramOemMagic {
            variable_name: OEM_MAGIC_VAR_NAME.to_string(),
            payload_len: bytes_read,
            ap_version: raw[OEM_MAGIC_AP_VERSION_OFFSET],
        })
    }
}

impl NvramStore for Win32NvramReader {
    fn read_oem_magic_raw(&self) -> Result<Vec<u8>> {
        Self::read_oem_magic_raw()
    }

    fn write_oem_magic_door(&self) -> Result<()> {
        Self::enable_system_environment_privilege()?;
        let door: [u8; 1] = [0x01];
        unsafe {
            SetFirmwareEnvironmentVariableW(
                w!("OemMagicDoor"),
                w!("{9F33F85C-13CA-4FD1-9C4A-96217722C593}"),
                Some(door.as_ptr() as *const c_void),
                door.len() as u32,
            )
        }
        .map_err(|e| {
            RevoError::HardwareIo(format!(
                "SetFirmwareEnvironmentVariableW(OemMagicDoor) failed: {e}"
            ))
        })
    }

    fn write_oem_magic_raw(&self, payload: &[u8]) -> Result<()> {
        if payload.len() <= OEM_MAGIC_MUX_OFFSET || payload.len() > 512 {
            return Err(RevoError::HardwareIo(format!(
                "refused invalid OemMagicVariable write length {}",
                payload.len()
            )));
        }
        Self::enable_system_environment_privilege()?;
        unsafe {
            SetFirmwareEnvironmentVariableW(
                w!("OemMagicVariable"),
                w!("{9F33F85C-13CA-4FD1-9C4A-96217722C593}"),
                Some(payload.as_ptr() as *const c_void),
                payload.len() as u32,
            )
        }
        .map_err(|e| {
            RevoError::HardwareIo(format!(
                "SetFirmwareEnvironmentVariableW(OemMagicVariable) failed: {e}"
            ))
        })
    }
}

/// Requests a graceful Windows reboot (does NOT force-close applications with unsaved work).
/// Only call in direct response to an explicit user confirmation button.
pub fn request_graceful_reboot() -> Result<()> {
    Win32NvramReader::enable_privilege(w!("SeShutdownPrivilege"), "SeShutdownPrivilege")?;
    unsafe {
        InitiateSystemShutdownExW(
            PCWSTR::null(),
            PCWSTR::null(),
            0,
            false,
            true,
            SHTDN_REASON_MAJOR_HARDWARE | SHTDN_REASON_MINOR_RECONFIG | SHTDN_REASON_FLAG_PLANNED,
        )
    }
    .map_err(|e| RevoError::HardwareIo(format!("InitiateSystemShutdownExW failed: {e}")))
}
