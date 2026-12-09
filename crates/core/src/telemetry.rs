//! Read-only D3Cold-friendly telemetry aggregation and TTL cache.

use std::sync::RwLock;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::spec::{ec, mask, FAN_RPM_MAX_VALID, FAN_RPM_NOISE_FLOOR};
use crate::traits::{
    CpuSample, CpuTelemetryReader, EcBus, GpuStatus, GpuTelemetryReader, OsPowerStatus,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanReading {
    pub raw_bytes: [u8; 2],
    pub raw_rpm: u16,
    pub rpm: u16,
    pub valid: bool,
}

/// Decodes TongFang 16-bit fan tachometer `(high_byte, low_byte)` with noise-floor clamping.
pub fn decode_fan_rpm(b1_high: u8, b2_low: u8) -> FanReading {
    let raw_rpm = u16::from_be_bytes([b1_high, b2_low]);
    if raw_rpm == 0xFFFF || raw_rpm > FAN_RPM_MAX_VALID {
        return FanReading {
            raw_bytes: [b1_high, b2_low],
            raw_rpm,
            rpm: 0,
            valid: false,
        };
    }
    let rpm = if raw_rpm < FAN_RPM_NOISE_FLOOR {
        0
    } else {
        raw_rpm
    };
    FanReading {
        raw_bytes: [b1_high, b2_low],
        raw_rpm,
        rpm,
        valid: true,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerTelemetry {
    pub ec_power_status_raw: Option<u8>,
    pub ec_dc_jack_connected: Option<bool>,
    pub ec_type_c_bits: Option<u8>,
    pub os_power: OsPowerStatus,
}

pub fn decode_power_telemetry(ec_raw: Option<u8>, os_power: OsPowerStatus) -> PowerTelemetry {
    PowerTelemetry {
        ec_power_status_raw: ec_raw,
        ec_dc_jack_connected: ec_raw.map(|b| (b & mask::POWER_STATUS_DC_JACK_BIT) != 0),
        ec_type_c_bits: ec_raw.map(|b| (b & mask::POWER_STATUS_TYPE_C_MASK) >> 1),
        os_power,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InferredMode {
    Office,
    Balance,
    Turbo,
    Custom,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcModeSnapshot {
    pub inferred_mode: InferredMode,
    pub ap_exist: bool,
    pub fan_boost_clamp: bool,
    pub fan_boost_status: bool,
    pub custom_mode_flag: bool,
    pub turbo_submode_bit0: bool,
    pub raw_mode_index: u8,
    pub raw_trigger_byte: u8,
    pub raw_status_byte: u8,
    pub raw_fan_boost_clamp: u8,
    pub raw_turbo_trigger: u8,
    pub raw_turbo_submode_byte: u8,
    pub raw_custom_mode: u8,
    pub raw_ap_oem_byte: u8,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RawModeRegs {
    pub ap_oem_byte: u8,
    pub mode_index: u8,
    pub trigger_byte: u8,
    pub status_byte: u8,
    pub fan_boost_clamp: u8,
    pub turbo_trigger: u8,
    pub turbo_submode_byte: u8,
    pub custom_mode: u8,
}

pub fn decode_ec_mode(r: RawModeRegs) -> EcModeSnapshot {
    let custom_mode_flag = (r.custom_mode & mask::CUSTOM_MODE_ENABLE_BIT) != 0;
    let fan_boost_clamp = (r.fan_boost_clamp & mask::FAN_BOOST_CLAMP_BIT) != 0;
    let fan_boost_status = (r.status_byte & mask::STATUS_FANBOOST_BIT) != 0;
    let ap_exist = (r.ap_oem_byte & mask::AP_EXIST_BIT) != 0;
    let turbo_submode_bit0 = (r.turbo_submode_byte & mask::TURBO_SUBMODE_SILENT_BIT) != 0;

    let mode_bits = r.mode_index & mask::MODE_INDEX_BITS;
    let qkey_nibble = r.fan_boost_clamp & !mask::FAN_BOOST_CLAMP_BIT;
    let inferred_mode = if custom_mode_flag {
        InferredMode::Custom
    } else if mode_bits == mask::MODE_TURBO_BIT || qkey_nibble == 0x10 {
        InferredMode::Turbo
    } else if (r.trigger_byte & mask::TRIGGER_SILENT_MODE_BIT) != 0 || qkey_nibble == 0xA0 {
        InferredMode::Office
    } else if mode_bits == 0x00 {
        InferredMode::Balance
    } else {
        InferredMode::Unknown
    };

    EcModeSnapshot {
        inferred_mode,
        ap_exist,
        fan_boost_clamp,
        fan_boost_status,
        custom_mode_flag,
        turbo_submode_bit0,
        raw_mode_index: r.mode_index,
        raw_trigger_byte: r.trigger_byte,
        raw_status_byte: r.status_byte,
        raw_fan_boost_clamp: r.fan_boost_clamp,
        raw_turbo_trigger: r.turbo_trigger,
        raw_turbo_submode_byte: r.turbo_submode_byte,
        raw_custom_mode: r.custom_mode,
        raw_ap_oem_byte: r.ap_oem_byte,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SystemStatusReport {
    pub captured_at_utc: String,
    pub cpu: CpuSample,
    pub gpu: GpuStatus,
    pub power: PowerTelemetry,
    pub cpu_fan: Option<FanReading>,
    pub gpu_fan: Option<FanReading>,
    pub ec_mode: Option<EcModeSnapshot>,
    pub ec_available: bool,
    pub warnings: Vec<String>,
}

/// Accepts plausible laptop CPU temperatures (`20..=115°C`), rejecting sensor noise/sentinels.
pub fn sanitize_cpu_temp(raw_c: u32) -> Option<u32> {
    if (20..=115).contains(&raw_c) {
        Some(raw_c)
    } else {
        None
    }
}

/// Converts Windows PDH Kelvin thermal zone reading (e.g. `331.0`) to sanitized Celsius.
pub fn decode_pdh_kelvin_temp(kelvin: f64) -> Option<u32> {
    if !kelvin.is_finite() || kelvin < 250.0 || kelvin > 420.0 {
        return None;
    }
    let c = (kelvin - 273.15).round();
    if c < 0.0 {
        return None;
    }
    sanitize_cpu_temp(c as u32)
}

pub fn collect_system_status(
    ec_bus: &dyn EcBus,
    cpu_reader: &dyn CpuTelemetryReader,
    gpu_reader: &dyn GpuTelemetryReader,
) -> SystemStatusReport {
    let mut warnings = Vec::new();

    let mut cpu = match cpu_reader.sample_cpu() {
        Ok(c) => c,
        Err(e) => {
            warnings.push(format!("cpu telemetry unavailable: {e}"));
            CpuSample::default()
        }
    };

    let os_power = match cpu_reader.sample_os_power() {
        Ok(p) => p,
        Err(e) => {
            warnings.push(format!("os power status unavailable: {e}"));
            OsPowerStatus::default()
        }
    };

    let gpu = match gpu_reader.sample_gpu() {
        Ok(g) => g,
        Err(e) => GpuStatus::Unavailable {
            reason: e.to_string(),
        },
    };

    let ec_available = ec_bus.is_available();
    let (cpu_fan, gpu_fan, ec_power_raw, ec_mode, ec_temp_c) = if ec_available {
        let addrs = [
            ec::ADDR_MAIN_FAN_RPM_B1,
            ec::ADDR_MAIN_FAN_RPM_B2,
            ec::ADDR_SECOND_FAN_RPM_B1,
            ec::ADDR_SECOND_FAN_RPM_B2,
            ec::ADDR_POWER_STATUS,
            ec::ADDR_AP_OEM_BYTE,
            ec::ADDR_MODE_INDEX,
            ec::ADDR_TRIGGER_BYTE,
            ec::ADDR_STATUS_BYTE,
            ec::ADDR_FAN_BOOST_CLAMP,
            ec::ADDR_TURBO_TRIGGER,
            ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE,
            ec::ADDR_CUSTOM_MODE,
            ec::ADDR_LIVE_TEMP_1,
        ];
        match ec_bus.read_bytes(&addrs) {
            Ok(v) if v.len() == addrs.len() => {
                let cpu_f = decode_fan_rpm(v[0], v[1]);
                let gpu_f = decode_fan_rpm(v[2], v[3]);
                let mode = decode_ec_mode(RawModeRegs {
                    ap_oem_byte: v[5],
                    mode_index: v[6],
                    trigger_byte: v[7],
                    status_byte: v[8],
                    fan_boost_clamp: v[9],
                    turbo_trigger: v[10],
                    turbo_submode_byte: v[11],
                    custom_mode: v[12],
                });
                let ec_t = sanitize_cpu_temp(v[13] as u32);
                (Some(cpu_f), Some(gpu_f), Some(v[4]), Some(mode), ec_t)
            }
            Ok(v) => {
                warnings.push(format!(
                    "unexpected EC batch read length: expected {}, got {}",
                    addrs.len(),
                    v.len()
                ));
                (None, None, None, None, None)
            }
            Err(e) => {
                warnings.push(format!("EC read failed: {e}"));
                (None, None, None, None, None)
            }
        }
    } else {
        warnings.push(r"\\.\ACPIDriver unavailable; EC fan/mode metrics omitted".to_string());
        (None, None, None, None, None)
    };

    if ec_temp_c.is_some() {
        cpu.temp_c = ec_temp_c;
    } else {
        cpu.temp_c = cpu.temp_c.and_then(sanitize_cpu_temp);
    }

    let power = decode_power_telemetry(ec_power_raw, os_power);

    SystemStatusReport {
        captured_at_utc: Utc::now().to_rfc3339(),
        cpu,
        gpu,
        power,
        cpu_fan,
        gpu_fan,
        ec_mode,
        ec_available,
        warnings,
    }
}

/// Thread-safe TTL cache for low-churn hardware reads.
pub struct QueryCache<T: Clone> {
    ttl: Duration,
    inner: RwLock<Option<(T, Instant)>>,
}

impl<T: Clone> QueryCache<T> {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            inner: RwLock::new(None),
        }
    }

    pub fn get_or_refresh<F>(&self, fetch: F) -> T
    where
        F: FnOnce() -> T,
    {
        if let Ok(guard) = self.inner.read() {
            if let Some((ref val, at)) = *guard {
                if at.elapsed() < self.ttl {
                    return val.clone();
                }
            }
        }
        let fresh = fetch();
        if let Ok(mut guard) = self.inner.write() {
            *guard = Some((fresh.clone(), Instant::now()));
        }
        fresh
    }

    pub fn invalidate(&self) {
        if let Ok(mut guard) = self.inner.write() {
            *guard = None;
        }
    }
}
