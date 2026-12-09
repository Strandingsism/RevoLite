//! Persistent single-instance `\\.\ACPIDriver` IOCTL transport.
//!
//! Fixes open-revo defects:
//! - Keeps a single long-lived kernel handle instead of CreateFile/CloseHandle per byte.
//! - Serializes all IOCTL calls under one non-reentrant Mutex (zero self-deadlock).
//! - Supports a hard read-only mode (used in Phase A CLI) that refuses `write_byte`.

use std::ffi::c_void;
use std::sync::Mutex;

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;

use crate::error::{Result, RevoError};
use crate::spec::{IOCTL_ECREAD, IOCTL_ECWRITE};
use crate::traits::EcBus;

struct OwnedHandle(HANDLE);

// SAFETY: Win32 device HANDLE is serialized by our Mutex; moving it across threads is sound.
unsafe impl Send for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub struct AcpiEcBus {
    read_only: bool,
    handle: Mutex<Option<OwnedHandle>>,
}

impl AcpiEcBus {
    /// Opens a read-only EC transport. Any `write_byte` call is unconditionally refused.
    pub fn open_read_only() -> Self {
        let h = Self::try_open_handle(true).ok();
        Self {
            read_only: true,
            handle: Mutex::new(h),
        }
    }

    /// Opens a read-write EC transport (writes must still pass through `SafeEcController`).
    pub fn open_read_write() -> Self {
        let h = Self::try_open_handle(false).ok();
        Self {
            read_only: false,
            handle: Mutex::new(h),
        }
    }

    fn try_open_handle(read_only: bool) -> Result<OwnedHandle> {
        let access = FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0;

        let first = unsafe {
            CreateFileW(
                w!(r"\\.\ACPIDriver"),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        };

        match first {
            Ok(h) if !h.is_invalid() => Ok(OwnedHandle(h)),
            Err(_) if read_only => {
                // Retry with read-only access if driver ACL allows non-elevated reads.
                let second = unsafe {
                    CreateFileW(
                        w!(r"\\.\ACPIDriver"),
                        FILE_GENERIC_READ.0,
                        FILE_SHARE_READ | FILE_SHARE_WRITE,
                        None,
                        OPEN_EXISTING,
                        FILE_FLAGS_AND_ATTRIBUTES(0),
                        None,
                    )
                };
                match second {
                    Ok(h) if !h.is_invalid() => Ok(OwnedHandle(h)),
                    Err(e) => {
                        let code = unsafe { GetLastError() };
                        if code == ERROR_ACCESS_DENIED {
                            Err(RevoError::PrivilegeRequired(format!(
                                r"access denied opening \\.\ACPIDriver ({e})"
                            )))
                        } else {
                            Err(RevoError::ChannelUnavailable(format!(
                                r"failed to open \\.\ACPIDriver ({e})"
                            )))
                        }
                    }
                    Ok(_) => Err(RevoError::ChannelUnavailable(
                        r"CreateFileW returned invalid handle for \\.\ACPIDriver".to_string(),
                    )),
                }
            }
            Err(e) => {
                let code = unsafe { GetLastError() };
                if code == ERROR_ACCESS_DENIED {
                    Err(RevoError::PrivilegeRequired(format!(
                        r"access denied opening \\.\ACPIDriver ({e})"
                    )))
                } else {
                    Err(RevoError::ChannelUnavailable(format!(
                        r"failed to open \\.\ACPIDriver ({e})"
                    )))
                }
            }
            Ok(_) => Err(RevoError::ChannelUnavailable(
                r"CreateFileW returned invalid handle for \\.\ACPIDriver".to_string(),
            )),
        }
    }

    fn ensure_handle<'a>(&self, slot: &'a mut Option<OwnedHandle>) -> Result<&'a OwnedHandle> {
        if slot.is_none() {
            *slot = Some(Self::try_open_handle(self.read_only)?);
        }
        slot.as_ref()
            .ok_or_else(|| RevoError::ChannelUnavailable(r"\\.\ACPIDriver unavailable".to_string()))
    }

    fn ioctl_read(handle: HANDLE, addr: u16) -> Result<u8> {
        let in_buf: [u32; 1] = [addr as u32];
        let mut out_buf: u32 = 0;
        let mut returned: u32 = 0;
        let res = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_ECREAD,
                Some(in_buf.as_ptr() as *const c_void),
                4,
                Some(&mut out_buf as *mut u32 as *mut c_void),
                4,
                Some(&mut returned),
                None,
            )
        };
        res.map_err(|e| {
            RevoError::HardwareIo(format!("IOCTL_ECREAD failed at 0x{addr:04X}: {e}"))
        })?;
        Ok((out_buf & 0xFF) as u8)
    }

    fn ioctl_write(handle: HANDLE, addr: u16, value: u8) -> Result<()> {
        let in_buf: [u32; 2] = [addr as u32, value as u32];
        let mut out_buf: u32 = 0;
        let mut returned: u32 = 0;
        let res = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_ECWRITE,
                Some(in_buf.as_ptr() as *const c_void),
                8,
                Some(&mut out_buf as *mut u32 as *mut c_void),
                4,
                Some(&mut returned),
                None,
            )
        };
        res.map_err(|e| {
            RevoError::HardwareIo(format!(
                "IOCTL_ECWRITE failed at 0x{addr:04X} val=0x{value:02X}: {e}"
            ))
        })?;
        Ok(())
    }
}

impl EcBus for AcpiEcBus {
    fn is_available(&self) -> bool {
        let mut guard = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        self.ensure_handle(&mut guard).is_ok()
    }

    fn read_byte(&self, addr: u16) -> Result<u8> {
        let mut guard = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        let h = self.ensure_handle(&mut guard)?.0;
        Self::ioctl_read(h, addr)
    }

    fn read_bytes(&self, addrs: &[u16]) -> Result<Vec<u8>> {
        let mut guard = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        let h = self.ensure_handle(&mut guard)?.0;
        let mut out = Vec::with_capacity(addrs.len());
        for &addr in addrs {
            out.push(Self::ioctl_read(h, addr)?);
        }
        Ok(out)
    }

    fn write_byte(&self, addr: u16, value: u8) -> Result<()> {
        if self.read_only {
            return Err(RevoError::PrivilegeRequired(format!(
                "AcpiEcBus opened read-only; refused write at 0x{addr:04X}"
            )));
        }
        let mut guard = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        let h = self.ensure_handle(&mut guard)?.0;
        Self::ioctl_write(h, addr, value)
    }
}
