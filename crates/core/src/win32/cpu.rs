//! Driverless Win32 CPU usage, frequency, optional PDH thermal zone, and OS power telemetry.

use std::ffi::c_void;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Power::{
    CallNtPowerInformation, GetSystemPowerStatus, ProcessorInformation, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::Win32::System::Threading::GetSystemTimes;

use crate::error::Result;
use crate::telemetry::decode_pdh_kelvin_temp;
use crate::traits::{CpuSample, CpuTelemetryReader, OsPowerStatus};

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct ProcessorPowerInformation {
    number: u32,
    max_mhz: u32,
    current_mhz: u32,
    mhz_limit: u32,
    max_idle_state: u32,
    current_idle_state: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct PdhFmtCounterValue {
    c_status: u32,
    double_value: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PdhFmtCounterValueItem {
    _sz_name: *const u16,
    fmt_value: PdhFmtCounterValue,
}

const PDH_FMT_DOUBLE: u32 = 0x0000_0200;

type FnPdhOpenQueryW = unsafe extern "system" fn(*const u16, usize, *mut isize) -> i32;
type FnPdhCloseQuery = unsafe extern "system" fn(isize) -> i32;
type FnPdhAddEnglishCounterW =
    unsafe extern "system" fn(isize, *const u16, usize, *mut isize) -> i32;
type FnPdhCollectQueryData = unsafe extern "system" fn(isize) -> i32;
type FnPdhGetFormattedCounterArrayW =
    unsafe extern "system" fn(isize, u32, *mut u32, *mut u32, *mut u8) -> i32;

fn sample_pdh_thermal_temp_c() -> Option<u32> {
    let lib = unsafe { libloading::Library::new("pdh.dll").ok()? };
    unsafe {
        let open_q: libloading::Symbol<'_, FnPdhOpenQueryW> = lib.get(b"PdhOpenQueryW\0").ok()?;
        let close_q: libloading::Symbol<'_, FnPdhCloseQuery> = lib.get(b"PdhCloseQuery\0").ok()?;
        let add_c: libloading::Symbol<'_, FnPdhAddEnglishCounterW> =
            lib.get(b"PdhAddEnglishCounterW\0").ok()?;
        let collect: libloading::Symbol<'_, FnPdhCollectQueryData> =
            lib.get(b"PdhCollectQueryData\0").ok()?;
        let get_arr: libloading::Symbol<'_, FnPdhGetFormattedCounterArrayW> =
            lib.get(b"PdhGetFormattedCounterArrayW\0").ok()?;

        let mut query: isize = 0;
        if open_q(std::ptr::null(), 0, &mut query) != 0 {
            return None;
        }

        let path: Vec<u16> = r"\Thermal Zone Information(*)\Temperature"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut counter: isize = 0;
        let result = if add_c(query, path.as_ptr(), 0, &mut counter) == 0 && collect(query) == 0 {
            let mut buf_size: u32 = 0;
            let mut item_count: u32 = 0;
            let _ = get_arr(
                counter,
                PDH_FMT_DOUBLE,
                &mut buf_size,
                &mut item_count,
                std::ptr::null_mut(),
            );
            if buf_size > 0 && item_count > 0 {
                let mut buf = vec![0u8; buf_size as usize];
                if get_arr(
                    counter,
                    PDH_FMT_DOUBLE,
                    &mut buf_size,
                    &mut item_count,
                    buf.as_mut_ptr(),
                ) == 0
                {
                    let items = std::slice::from_raw_parts(
                        buf.as_ptr() as *const PdhFmtCounterValueItem,
                        item_count as usize,
                    );
                    items
                        .iter()
                        .filter(|it| it.fmt_value.c_status == 0)
                        .filter_map(|it| decode_pdh_kelvin_temp(it.fmt_value.double_value))
                        .max()
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let _ = close_q(query);
        result
    }
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn read_system_times() -> Option<(u64, u64, u64)> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()? };
    Some((ft_to_u64(idle), ft_to_u64(kernel), ft_to_u64(user)))
}

#[derive(Default)]
pub struct Win32CpuTelemetry {
    prev_times: Mutex<Option<(u64, u64, u64)>>,
}

impl Win32CpuTelemetry {
    pub fn new() -> Self {
        Self::default()
    }

    fn compute_usage_pct(&self) -> Option<f32> {
        let mut guard = self.prev_times.lock().unwrap_or_else(|e| e.into_inner());
        let (i1, k1, u1) = match *guard {
            Some(prev) => prev,
            None => {
                let first = read_system_times()?;
                thread::sleep(Duration::from_millis(120));
                first
            }
        };
        let (i2, k2, u2) = read_system_times()?;
        *guard = Some((i2, k2, u2));

        let di = i2.saturating_sub(i1);
        let dk = k2.saturating_sub(k1);
        let du = u2.saturating_sub(u1);
        let total = dk + du;
        if total > 0 {
            Some(
                (((total.saturating_sub(di)) as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
                    as f32,
            )
        } else {
            Some(0.0)
        }
    }
}

impl CpuTelemetryReader for Win32CpuTelemetry {
    fn sample_cpu(&self) -> Result<CpuSample> {
        let mut sys_info = SYSTEM_INFO::default();
        unsafe { GetSystemInfo(&mut sys_info) };
        let logical_cores = sys_info.dwNumberOfProcessors.max(1);

        let usage_pct = self.compute_usage_pct();
        let temp_c = sample_pdh_thermal_temp_c();

        let mut ppi = vec![ProcessorPowerInformation::default(); logical_cores as usize];
        let buf_bytes = (ppi.len() * std::mem::size_of::<ProcessorPowerInformation>()) as u32;
        let status = unsafe {
            CallNtPowerInformation(
                ProcessorInformation,
                None,
                0,
                Some(ppi.as_mut_ptr() as *mut c_void),
                buf_bytes,
            )
        };

        let (current_mhz, max_mhz) = if status.0 == 0 && !ppi.is_empty() {
            let max_cur = ppi.iter().map(|p| p.current_mhz).max();
            let max_base = ppi.iter().map(|p| p.max_mhz).max();
            (max_cur, max_base)
        } else {
            (None, None)
        };

        Ok(CpuSample {
            usage_pct,
            temp_c,
            current_mhz,
            max_mhz,
            logical_cores,
        })
    }

    fn sample_os_power(&self) -> Result<OsPowerStatus> {
        let mut ps = SYSTEM_POWER_STATUS::default();
        unsafe {
            GetSystemPowerStatus(&mut ps).map_err(|e| {
                crate::error::RevoError::HardwareIo(format!("GetSystemPowerStatus failed: {e}"))
            })?;
        }
        let ac_online = match ps.ACLineStatus {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        let battery_percent = if ps.BatteryLifePercent <= 100 {
            Some(ps.BatteryLifePercent)
        } else {
            None
        };
        let is_charging = if ps.BatteryFlag == 255 {
            None
        } else {
            Some((ps.BatteryFlag & 0x08) != 0)
        };

        Ok(OsPowerStatus {
            ac_online,
            battery_percent,
            is_charging,
        })
    }
}
