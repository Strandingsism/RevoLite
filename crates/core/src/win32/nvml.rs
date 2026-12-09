//! D3Cold-safe dynamic NVML GPU telemetry reader (zero `nvidia-smi` subprocesses).
//!
//! 1. Checks NVIDIA display adapter PnP power state via `cfgmgr32` (`DEVPKEY_Device_PowerData`)
//!    without touching the PCI bus. If the GPU is in D1-D3 (e.g. D3Cold), returns
//!    `GpuStatus::SleepingD3` without loading `nvml.dll`.
//! 2. When active in D0, opens `nvml.dll` on-demand, samples once, and drops immediately
//!    (`nvmlShutdown`) so no persistent driver handle prevents RTD3 sleep.

use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW,
    CM_Locate_DevNodeW, CM_GETIDLIST_FILTER_PRESENT, CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_Class, DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_FriendlyName,
    DEVPKEY_Device_PowerData, DEVPROPTYPE,
};

use crate::error::Result;
use crate::traits::{GpuSample, GpuStatus, GpuTelemetryReader};

const NVML_SUCCESS: i32 = 0;
const NVML_ERROR_NOT_FOUND: i32 = 6;
const NVML_ERROR_GPU_IS_LOST: i32 = 15;
const NVML_TEMPERATURE_GPU: u32 = 0;
const NVML_CLOCK_GRAPHICS: u32 = 0;
const NVML_CLOCK_MEM: u32 = 2;

/// Matches Win32 `CM_POWER_DATA` header layout:
/// `PD_Size: u32`, `PD_MostRecentPowerState: i32` (`1 = PowerDeviceD0`, `4 = PowerDeviceD3`).
#[repr(C)]
struct CmPowerDataHeader {
    pd_size: u32,
    pd_most_recent_power_state: i32,
}

const POWER_DEVICE_D0: i32 = 1;

#[derive(Debug)]
enum PnpGpuPower {
    AwakeD0,
    Sleeping { adapter_name: Option<String> },
    Unknown,
}

fn read_devnode_string_prop(
    devinst: u32,
    key: &windows::Win32::Devices::Properties::DEVPROPKEY,
) -> Option<String> {
    let mut prop_type = DEVPROPTYPE(0);
    let mut size: u32 = 0;
    unsafe {
        let _ = CM_Get_DevNode_PropertyW(devinst, key, &mut prop_type, None, &mut size, 0);
        if size < 2 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let cr = CM_Get_DevNode_PropertyW(
            devinst,
            key,
            &mut prop_type,
            Some(buf.as_mut_ptr()),
            &mut size,
            0,
        );
        if cr != CR_SUCCESS {
            return None;
        }
        let u16s: Vec<u16> = buf
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .take_while(|&ch| ch != 0)
            .collect();
        let s = String::from_utf16_lossy(&u16s).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

fn check_nvidia_pnp_power_state() -> PnpGpuPower {
    unsafe {
        let mut len: u32 = 0;
        if CM_Get_Device_ID_List_SizeW(&mut len, PCWSTR::null(), CM_GETIDLIST_FILTER_PRESENT)
            != CR_SUCCESS
            || len == 0
        {
            return PnpGpuPower::Unknown;
        }

        let mut list = vec![0u16; len as usize];
        if CM_Get_Device_ID_ListW(PCWSTR::null(), &mut list, CM_GETIDLIST_FILTER_PRESENT)
            != CR_SUCCESS
        {
            return PnpGpuPower::Unknown;
        }

        for slice in list.split(|&c| c == 0) {
            if slice.is_empty() {
                continue;
            }
            let dev_id = String::from_utf16_lossy(slice);
            let upper = dev_id.to_ascii_uppercase();
            if !upper.starts_with(r"PCI\VEN_10DE&") {
                continue;
            }

            let mut wide_id: Vec<u16> = slice.to_vec();
            wide_id.push(0);
            let mut devinst: u32 = 0;
            if CM_Locate_DevNodeW(
                &mut devinst,
                PCWSTR(wide_id.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            ) != CR_SUCCESS
            {
                continue;
            }

            // Restrict to Display adapters (skip NVIDIA HDMI Audio / USB-C controllers).
            let class = read_devnode_string_prop(devinst, &DEVPKEY_Device_Class);
            if !class
                .as_deref()
                .map(|c| c.eq_ignore_ascii_case("Display"))
                .unwrap_or(false)
            {
                continue;
            }

            let mut prop_type = DEVPROPTYPE(0);
            let mut size: u32 = 0;
            let _ = CM_Get_DevNode_PropertyW(
                devinst,
                &DEVPKEY_Device_PowerData,
                &mut prop_type,
                None,
                &mut size,
                0,
            );
            if (size as usize) < std::mem::size_of::<CmPowerDataHeader>() {
                return PnpGpuPower::Unknown;
            }

            let mut buf = vec![0u8; size as usize];
            if CM_Get_DevNode_PropertyW(
                devinst,
                &DEVPKEY_Device_PowerData,
                &mut prop_type,
                Some(buf.as_mut_ptr()),
                &mut size,
                0,
            ) != CR_SUCCESS
            {
                return PnpGpuPower::Unknown;
            }

            let header = std::ptr::read_unaligned(buf.as_ptr() as *const CmPowerDataHeader);
            if header.pd_most_recent_power_state == POWER_DEVICE_D0 {
                return PnpGpuPower::AwakeD0;
            } else if header.pd_most_recent_power_state > POWER_DEVICE_D0 {
                let adapter_name = read_devnode_string_prop(devinst, &DEVPKEY_Device_FriendlyName)
                    .or_else(|| read_devnode_string_prop(devinst, &DEVPKEY_Device_DeviceDesc));
                return PnpGpuPower::Sleeping { adapter_name };
            }
        }

        PnpGpuPower::Unknown
    }
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlUtilization {
    gpu: u32,
    _memory: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlMemory {
    total: u64,
    _free: u64,
    used: u64,
}

type FnInitV2 = unsafe extern "C" fn() -> i32;
type FnShutdown = unsafe extern "C" fn() -> i32;
type FnGetHandleByIndexV2 = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type FnGetTemperature = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type FnGetClockInfo = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type FnGetUtilization = unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> i32;
type FnGetMemoryInfo = unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> i32;
type FnGetPowerUsage = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;
type FnGetName = unsafe extern "C" fn(*mut c_void, *mut i8, u32) -> i32;
type FnGetPerfState = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;

unsafe fn resolve<T: Copy>(
    lib: &libloading::Library,
    name: &[u8],
) -> std::result::Result<T, String> {
    let sym: libloading::Symbol<'_, T> = lib
        .get(name)
        .map_err(|e| format!("missing NVML symbol {}: {e}", String::from_utf8_lossy(name)))?;
    Ok(*sym)
}

struct NvmlSession {
    _lib: libloading::Library,
    shutdown: FnShutdown,
    get_temperature: FnGetTemperature,
    get_clock_info: FnGetClockInfo,
    get_utilization: FnGetUtilization,
    get_memory_info: FnGetMemoryInfo,
    get_power_usage: FnGetPowerUsage,
    get_name: FnGetName,
    get_perf_state: FnGetPerfState,
    device: *mut c_void,
}

impl NvmlSession {
    fn open() -> std::result::Result<Self, String> {
        let lib = unsafe { libloading::Library::new("nvml.dll") }
            .map_err(|e| format!("failed loading nvml.dll: {e}"))?;

        unsafe {
            let init_v2: FnInitV2 = resolve(&lib, b"nvmlInit_v2\0")?;
            let shutdown: FnShutdown = resolve(&lib, b"nvmlShutdown\0")?;
            let get_handle: FnGetHandleByIndexV2 =
                resolve(&lib, b"nvmlDeviceGetHandleByIndex_v2\0")?;
            let get_temperature: FnGetTemperature = resolve(&lib, b"nvmlDeviceGetTemperature\0")?;
            let get_clock_info: FnGetClockInfo = resolve(&lib, b"nvmlDeviceGetClockInfo\0")?;
            let get_utilization: FnGetUtilization =
                resolve(&lib, b"nvmlDeviceGetUtilizationRates\0")?;
            let get_memory_info: FnGetMemoryInfo = resolve(&lib, b"nvmlDeviceGetMemoryInfo\0")?;
            let get_power_usage: FnGetPowerUsage = resolve(&lib, b"nvmlDeviceGetPowerUsage\0")?;
            let get_name: FnGetName = resolve(&lib, b"nvmlDeviceGetName\0")?;
            let get_perf_state: FnGetPerfState = resolve(&lib, b"nvmlDeviceGetPerformanceState\0")?;

            let rc = init_v2();
            if rc != NVML_SUCCESS {
                return Err(format!("nvmlInit_v2 failed (rc={rc})"));
            }

            let mut device: *mut c_void = std::ptr::null_mut();
            let rc = get_handle(0, &mut device);
            if rc != NVML_SUCCESS || device.is_null() {
                let _ = shutdown();
                return Err(format!("nvmlDeviceGetHandleByIndex_v2 failed (rc={rc})"));
            }

            Ok(Self {
                _lib: lib,
                shutdown,
                get_temperature,
                get_clock_info,
                get_utilization,
                get_memory_info,
                get_power_usage,
                get_name,
                get_perf_state,
                device,
            })
        }
    }

    fn sample(&self) -> GpuStatus {
        let mut temp = 0u32;
        let rc = unsafe { (self.get_temperature)(self.device, NVML_TEMPERATURE_GPU, &mut temp) };
        if rc == NVML_ERROR_GPU_IS_LOST || rc == NVML_ERROR_NOT_FOUND {
            return GpuStatus::SleepingD3 { adapter_name: None };
        }
        if rc != NVML_SUCCESS {
            return GpuStatus::Unavailable {
                reason: format!("nvmlDeviceGetTemperature failed (rc={rc})"),
            };
        }

        let mut name_buf = [0i8; 96];
        let name = if unsafe {
            (self.get_name)(self.device, name_buf.as_mut_ptr(), name_buf.len() as u32)
        } == NVML_SUCCESS
        {
            let bytes: Vec<u8> = name_buf
                .iter()
                .take_while(|&&c| c != 0)
                .map(|&c| c as u8)
                .collect();
            String::from_utf8_lossy(&bytes).trim().to_string()
        } else {
            "NVIDIA GPU".to_string()
        };

        let mut core_clock_mhz = 0u32;
        let _ =
            unsafe { (self.get_clock_info)(self.device, NVML_CLOCK_GRAPHICS, &mut core_clock_mhz) };
        let mut mem_clock_mhz = 0u32;
        let _ = unsafe { (self.get_clock_info)(self.device, NVML_CLOCK_MEM, &mut mem_clock_mhz) };

        let mut util = NvmlUtilization::default();
        let _ = unsafe { (self.get_utilization)(self.device, &mut util) };

        let mut mem = NvmlMemory::default();
        let _ = unsafe { (self.get_memory_info)(self.device, &mut mem) };

        let mut mw = 0u32;
        let power_w = if unsafe { (self.get_power_usage)(self.device, &mut mw) } == NVML_SUCCESS {
            mw as f32 / 1000.0
        } else {
            0.0
        };

        let mut pstate = 0u32;
        let _ = unsafe { (self.get_perf_state)(self.device, &mut pstate) };

        GpuStatus::Active {
            sample: GpuSample {
                name,
                temp_c: temp,
                usage_pct: util.gpu,
                core_clock_mhz,
                mem_clock_mhz,
                vram_total_mb: mem.total / (1024 * 1024),
                vram_used_mb: mem.used / (1024 * 1024),
                power_w,
                pstate,
            },
        }
    }
}

impl Drop for NvmlSession {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.shutdown)();
        }
    }
}

pub struct Win32GpuTelemetry;

impl GpuTelemetryReader for Win32GpuTelemetry {
    fn sample_gpu(&self) -> Result<GpuStatus> {
        if let PnpGpuPower::Sleeping { adapter_name } = check_nvidia_pnp_power_state() {
            return Ok(GpuStatus::SleepingD3 { adapter_name });
        }

        match NvmlSession::open() {
            Ok(session) => Ok(session.sample()),
            Err(reason) => Ok(GpuStatus::Unavailable { reason }),
        }
    }
}
