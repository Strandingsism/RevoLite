//! Deterministic in-memory hardware test doubles with fault injection for L1 offline testing.

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::autostart::{AutostartStatus, AUTOSTART_TASK_NAME};
use crate::color_gamut::{ColorGamutId, ColorGamutOption, ColorGamutState};
use crate::display::{DisplayBrightness, DisplayInfo};
use crate::error::{Result, RevoError};
use crate::lighting::{LightingHardwareCapabilities, LogoBackendKind};
use crate::oem_takeover::ensure_not_protected_driver;
use crate::spec::{
    ec, mask, CMD_SUBMODE_SUPPORT, OEM_MAGIC_AP_VERSION_OFFSET, OEM_MAGIC_MUX_OFFSET,
    OEM_MAGIC_VAR_NAME, SUBMODE_SUPPORT_MARKER,
};
use crate::traits::{
    AutostartManager, BrightnessManager, ColorGamutManager, CpuSample, CpuTelemetryReader,
    DisplayManager, EcBus, GpuSample, GpuStatus, GpuTelemetryReader, HidFeatureStep,
    HidLightingTransport, NvramOemMagic, NvramReader, NvramStore, OemSystemController,
    OsPowerStatus, ProcessInfo, ProcessScanner, ScheduledTaskInfo, ServiceInspector,
    ServiceRunState, ServiceStartMode, ServiceStatusInfo, SystemIdentity, SystemIdentityReader,
    WmiTransport,
};

#[derive(Debug, Default)]
struct FakeEcState {
    available: bool,
    regs: BTreeMap<u16, u8>,
    write_log: Vec<(u16, u8)>,
    write_count: usize,
    fail_write_on_call: Option<usize>,
    fail_write_on_addr: Option<u16>,
    fail_read_on_addr: Option<u16>,
    /// Optional readback override: simulates firmware rejecting/reverting a write.
    readback_override: BTreeMap<u16, u8>,
}

pub struct FakeEcBus {
    inner: Mutex<FakeEcState>,
}

impl FakeEcBus {
    pub fn new(available: bool) -> Self {
        Self {
            inner: Mutex::new(FakeEcState {
                available,
                ..Default::default()
            }),
        }
    }

    /// Pre-populates realistic registers matching MECHREVO YAOSHI Series-XxAF55xx baseline.
    pub fn mechrevo_yaoshi_xxaf55() -> Self {
        let bus = Self::new(true);
        bus.set_reg(ec::ADDR_PROJECT_ID, 26);
        bus.set_reg(ec::ADDR_AP_OEM_BYTE, 0x01); // APExist = 1
        bus.set_reg(ec::ADDR_PLATFORM_REAL_ID, 26);
        bus.set_reg(ec::ADDR_SUPPORT_BYTE1, 0xE0); // FanBoost + Lightbar + WinLock
        bus.set_reg(ec::ADDR_SUPPORT_BYTE2, 0x44); // BatteryLimit + RGB KB
        bus.set_reg(ec::ADDR_AP_BIOS_BYTE, 0x80);
        bus.set_reg(ec::ADDR_MODE_INDEX, 0x61); // Logo brightness [7:5]=0x60, mode=Balance(0x00), support bit0=1
        bus.set_reg(ec::ADDR_TRIGGER_BYTE, mask::TRIGGER_USB_CHARGE_BIT); // Bit 4 USB charge ON
        bus.set_reg(ec::ADDR_STATUS_BYTE, 0x00);
        bus.set_reg(ec::ADDR_FAN_BOOST_CLAMP, 0x00); // Balance, FanBoost OFF
        bus.set_reg(ec::ADDR_TURBO_TRIGGER, 0x00);
        bus.set_reg(ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE, 0x5A); // upper bits non-zero, bit 0 = 0
        bus.set_reg(ec::ADDR_AC_RECOVERY, 0x08); // Bit 3 AC recovery ON
        bus.set_reg(ec::ADDR_CAMERA_CUTOFF, 0x08); // Bit 3 camera bit ON
        bus.set_reg(ec::ADDR_CUSTOM_MODE, 0x00);
        bus.set_reg(ec::ADDR_POWER_STATUS, 0x01); // DC jack connected
                                                  // Fans: CPU 2400 RPM (0x0960), GPU 2100 RPM (0x0834)
        bus.set_reg(ec::ADDR_MAIN_FAN_RPM_B1, 0x09);
        bus.set_reg(ec::ADDR_MAIN_FAN_RPM_B2, 0x60);
        bus.set_reg(ec::ADDR_SECOND_FAN_RPM_B1, 0x08);
        bus.set_reg(ec::ADDR_SECOND_FAN_RPM_B2, 0x34);
        bus
    }

    pub fn set_reg(&self, addr: u16, value: u8) {
        self.inner.lock().unwrap().regs.insert(addr, value);
    }

    pub fn get_reg(&self, addr: u16) -> u8 {
        self.inner
            .lock()
            .unwrap()
            .regs
            .get(&addr)
            .copied()
            .unwrap_or(0)
    }

    pub fn write_log(&self) -> Vec<(u16, u8)> {
        self.inner.lock().unwrap().write_log.clone()
    }

    pub fn fail_write_on_call(&self, call_index_zero_based: Option<usize>) {
        self.inner.lock().unwrap().fail_write_on_call = call_index_zero_based;
    }

    pub fn fail_write_on_addr(&self, addr: Option<u16>) {
        self.inner.lock().unwrap().fail_write_on_addr = addr;
    }

    pub fn fail_read_on_addr(&self, addr: Option<u16>) {
        self.inner.lock().unwrap().fail_read_on_addr = addr;
    }

    pub fn set_readback_override(&self, addr: u16, forced_value: u8) {
        self.inner
            .lock()
            .unwrap()
            .readback_override
            .insert(addr, forced_value);
    }
}

impl EcBus for FakeEcBus {
    fn is_available(&self) -> bool {
        self.inner.lock().unwrap().available
    }

    fn read_byte(&self, addr: u16) -> Result<u8> {
        let state = self.inner.lock().unwrap();
        if !state.available {
            return Err(RevoError::ChannelUnavailable("fake EC disabled".into()));
        }
        if state.fail_read_on_addr == Some(addr) {
            return Err(RevoError::HardwareIo(format!(
                "injected read failure at 0x{addr:04X}"
            )));
        }
        if let Some(&forced) = state.readback_override.get(&addr) {
            return Ok(forced);
        }
        Ok(state.regs.get(&addr).copied().unwrap_or(0))
    }

    fn write_byte(&self, addr: u16, value: u8) -> Result<()> {
        let mut state = self.inner.lock().unwrap();
        if !state.available {
            return Err(RevoError::ChannelUnavailable("fake EC disabled".into()));
        }
        let call_idx = state.write_count;
        state.write_count += 1;
        if state.fail_write_on_call == Some(call_idx) {
            return Err(RevoError::HardwareIo(format!(
                "injected write failure on call #{call_idx} (addr 0x{addr:04X})"
            )));
        }
        if state.fail_write_on_addr == Some(addr) {
            return Err(RevoError::HardwareIo(format!(
                "injected write failure at 0x{addr:04X}"
            )));
        }
        state.regs.insert(addr, value);
        state.write_log.push((addr, value));
        Ok(())
    }
}

pub struct FakeWmiTransport {
    available: bool,
    query_map: Mutex<BTreeMap<u64, u64>>,
    exec_log: Mutex<Vec<u64>>,
    fail_exec: Mutex<bool>,
}

impl FakeWmiTransport {
    pub fn mechrevo_50_series() -> Self {
        let mut q = BTreeMap::new();
        q.insert(CMD_SUBMODE_SUPPORT, SUBMODE_SUPPORT_MARKER as u64);
        Self {
            available: true,
            query_map: Mutex::new(q),
            exec_log: Mutex::new(Vec::new()),
            fail_exec: Mutex::new(false),
        }
    }

    pub fn unavailable() -> Self {
        Self {
            available: false,
            query_map: Mutex::new(BTreeMap::new()),
            exec_log: Mutex::new(Vec::new()),
            fail_exec: Mutex::new(false),
        }
    }

    pub fn set_fail_exec(&self, fail: bool) {
        *self.fail_exec.lock().unwrap() = fail;
    }

    pub fn set_query_response(&self, cmd: u64, val: u64) {
        self.query_map.lock().unwrap().insert(cmd, val);
    }

    pub fn exec_log(&self) -> Vec<u64> {
        self.exec_log.lock().unwrap().clone()
    }
}

impl WmiTransport for FakeWmiTransport {
    fn is_available(&self) -> bool {
        self.available
    }

    fn query_raw(&self, cmd: u64) -> Result<u64> {
        if !self.available {
            return Err(RevoError::ChannelUnavailable("fake WMI unavailable".into()));
        }
        self.query_map
            .lock()
            .unwrap()
            .get(&cmd)
            .copied()
            .ok_or_else(|| RevoError::HardwareIo(format!("no fake response for 0x{cmd:016X}")))
    }

    fn exec_raw(&self, cmd: u64) -> Result<()> {
        if !self.available || *self.fail_exec.lock().unwrap() {
            return Err(RevoError::HardwareIo(format!(
                "injected WMI exec failure for 0x{cmd:016X}"
            )));
        }
        self.exec_log.lock().unwrap().push(cmd);
        Ok(())
    }
}

pub struct FakeNvramReader {
    result: std::result::Result<NvramOemMagic, String>,
    privilege_err: bool,
}

impl FakeNvramReader {
    pub fn with_ap_version(ap_version: u8) -> Self {
        Self {
            result: Ok(NvramOemMagic {
                variable_name: OEM_MAGIC_VAR_NAME.to_string(),
                payload_len: 256,
                ap_version,
            }),
            privilege_err: false,
        }
    }

    pub fn privilege_denied() -> Self {
        Self {
            result: Err("SeSystemEnvironmentPrivilege missing".to_string()),
            privilege_err: true,
        }
    }
}

impl NvramReader for FakeNvramReader {
    fn read_oem_magic(&self) -> Result<NvramOemMagic> {
        match &self.result {
            Ok(v) => Ok(v.clone()),
            Err(msg) if self.privilege_err => Err(RevoError::PrivilegeRequired(msg.clone())),
            Err(msg) => Err(RevoError::HardwareIo(msg.clone())),
        }
    }
}

pub struct FakeSystemIdentityReader {
    pub identity: SystemIdentity,
}

impl FakeSystemIdentityReader {
    pub fn mechrevo_yaoshi_xxaf55() -> Self {
        Self {
            identity: SystemIdentity {
                manufacturer: "MECHREVO".to_string(),
                product_name: "YAOSHI Series".to_string(),
                baseboard_product: "YAOSHI Series-XxAF55xx".to_string(),
                bios_version: "N.1.30MRO55".to_string(),
                system_family: "ARL".to_string(),
                bios_project_id: Some("IDY".to_string()),
                cpu_brand: "Intel(R) Core(TM) Ultra 9 290HX Plus".to_string(),
                oem_registry_ap_version: Some(25),
                oem_registry_turbo_submode_support: Some(true),
                oem_registry_ac_recovery_support: Some(true),
            },
        }
    }
}

impl SystemIdentityReader for FakeSystemIdentityReader {
    fn read_identity(&self) -> Result<SystemIdentity> {
        Ok(self.identity.clone())
    }
}

pub struct FakeProcessScanner {
    pub self_pid: u32,
    pub procs: Vec<ProcessInfo>,
}

impl FakeProcessScanner {
    pub fn clean() -> Self {
        Self {
            self_pid: 9999,
            procs: vec![ProcessInfo {
                pid: 9999,
                name: "revolite.exe".to_string(),
            }],
        }
    }
}

impl ProcessScanner for FakeProcessScanner {
    fn current_pid(&self) -> u32 {
        self.self_pid
    }

    fn running_processes(&self) -> Result<Vec<ProcessInfo>> {
        Ok(self.procs.clone())
    }
}

pub struct FakeServiceInspector {
    pub services: BTreeMap<String, ServiceStatusInfo>,
    pub tasks: BTreeMap<String, ScheduledTaskInfo>,
}

impl FakeServiceInspector {
    pub fn clean_mechrevo() -> Self {
        let mut services = BTreeMap::new();
        services.insert(
            "UWACPIDriver".to_string(),
            ServiceStatusInfo {
                name: "UWACPIDriver".to_string(),
                state: ServiceRunState::Running,
                start_mode: ServiceStartMode::Manual,
                binary_path: Some(r"\SystemRoot\System32\drivers\UWACPIDriver.sys".to_string()),
            },
        );
        services.insert(
            "GCUBridge".to_string(),
            ServiceStatusInfo {
                name: "GCUBridge".to_string(),
                state: ServiceRunState::Stopped,
                start_mode: ServiceStartMode::Manual,
                binary_path: Some(r"C:\Program Files\OEM\GCUBridge.exe".to_string()),
            },
        );
        let mut tasks = BTreeMap::new();
        tasks.insert(
            "OpenRevo".to_string(),
            ScheduledTaskInfo {
                name: "OpenRevo".to_string(),
                exists: false,
                state: "not_found".to_string(),
            },
        );
        Self { services, tasks }
    }
}

impl ServiceInspector for FakeServiceInspector {
    fn inspect_service(&self, name: &str) -> Result<ServiceStatusInfo> {
        Ok(self
            .services
            .get(name)
            .cloned()
            .unwrap_or_else(|| ServiceStatusInfo {
                name: name.to_string(),
                state: ServiceRunState::NotInstalled,
                start_mode: ServiceStartMode::NotInstalled,
                binary_path: None,
            }))
    }

    fn inspect_scheduled_task(&self, name: &str) -> Result<ScheduledTaskInfo> {
        Ok(self
            .tasks
            .get(name)
            .cloned()
            .unwrap_or_else(|| ScheduledTaskInfo {
                name: name.to_string(),
                exists: false,
                state: "not_found".to_string(),
            }))
    }
}

pub struct FakeTelemetry {
    pub cpu: CpuSample,
    pub os_power: OsPowerStatus,
    pub gpu: GpuStatus,
}

impl FakeTelemetry {
    pub fn active_5070ti() -> Self {
        Self {
            cpu: CpuSample {
                usage_pct: Some(12.5),
                temp_c: Some(54),
                current_mhz: Some(3400),
                max_mhz: Some(5500),
                logical_cores: 24,
            },
            os_power: OsPowerStatus {
                ac_online: Some(true),
                battery_percent: Some(80),
                is_charging: Some(false),
            },
            gpu: GpuStatus::Active {
                sample: GpuSample {
                    name: "NVIDIA GeForce RTX 5070 Ti Laptop GPU".to_string(),
                    temp_c: 44,
                    usage_pct: 5,
                    core_clock_mhz: 210,
                    mem_clock_mhz: 405,
                    vram_total_mb: 12288,
                    vram_used_mb: 512,
                    power_w: 12.4,
                    pstate: 8,
                },
            },
        }
    }
}

impl CpuTelemetryReader for FakeTelemetry {
    fn sample_cpu(&self) -> Result<CpuSample> {
        Ok(self.cpu.clone())
    }

    fn sample_os_power(&self) -> Result<OsPowerStatus> {
        Ok(self.os_power.clone())
    }
}

impl GpuTelemetryReader for FakeTelemetry {
    fn sample_gpu(&self) -> Result<GpuStatus> {
        Ok(self.gpu.clone())
    }
}

#[derive(Debug, Default)]
struct FakeOemCtrlState {
    actions: Vec<String>,
    fail_on_stop_service: Option<String>,
    fail_on_start_service: Option<String>,
    fail_on_set_mode: Option<String>,
    fail_on_terminate_pid: Option<u32>,
    fail_on_task: Option<String>,
}

pub struct FakeOemController {
    inner: Mutex<FakeOemCtrlState>,
}

impl Default for FakeOemController {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeOemController {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(FakeOemCtrlState::default()),
        }
    }

    pub fn actions(&self) -> Vec<String> {
        self.inner.lock().unwrap().actions.clone()
    }

    pub fn set_fail_stop_service(&self, name: Option<&str>) {
        self.inner.lock().unwrap().fail_on_stop_service = name.map(str::to_string);
    }

    pub fn set_fail_start_service(&self, name: Option<&str>) {
        self.inner.lock().unwrap().fail_on_start_service = name.map(str::to_string);
    }

    pub fn set_fail_set_mode(&self, name: Option<&str>) {
        self.inner.lock().unwrap().fail_on_set_mode = name.map(str::to_string);
    }

    pub fn set_fail_terminate_pid(&self, pid: Option<u32>) {
        self.inner.lock().unwrap().fail_on_terminate_pid = pid;
    }

    pub fn set_fail_task(&self, name: Option<&str>) {
        self.inner.lock().unwrap().fail_on_task = name.map(str::to_string);
    }
}

impl OemSystemController for FakeOemController {
    fn stop_service(&self, name: &str) -> Result<()> {
        ensure_not_protected_driver(name)?;
        let mut s = self.inner.lock().unwrap();
        if s.fail_on_stop_service.as_deref() == Some(name) {
            return Err(RevoError::HardwareIo(format!(
                "injected stop_service failure for {name}"
            )));
        }
        s.actions.push(format!("stop_service:{name}"));
        Ok(())
    }

    fn start_service(&self, name: &str) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        if s.fail_on_start_service.as_deref() == Some(name) {
            return Err(RevoError::HardwareIo(format!(
                "injected start_service failure for {name}"
            )));
        }
        s.actions.push(format!("start_service:{name}"));
        Ok(())
    }

    fn set_service_start_mode(&self, name: &str, mode: ServiceStartMode) -> Result<()> {
        ensure_not_protected_driver(name)?;
        let mut s = self.inner.lock().unwrap();
        if s.fail_on_set_mode.as_deref() == Some(name) {
            return Err(RevoError::HardwareIo(format!(
                "injected set_service_start_mode failure for {name}"
            )));
        }
        s.actions.push(format!("set_start_mode:{name}:{mode:?}"));
        Ok(())
    }

    fn terminate_process(&self, pid: u32, expected_name: &str) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        if s.fail_on_terminate_pid == Some(pid) {
            return Err(RevoError::HardwareIo(format!(
                "injected terminate_process failure for {expected_name} ({pid})"
            )));
        }
        s.actions
            .push(format!("terminate_process:{expected_name}:{pid}"));
        Ok(())
    }

    fn set_scheduled_task_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        if s.fail_on_task.as_deref() == Some(name) {
            return Err(RevoError::HardwareIo(format!(
                "injected set_scheduled_task_enabled failure for {name}"
            )));
        }
        s.actions.push(format!("set_task:{name}:{enabled}"));
        Ok(())
    }
}

pub struct FakeDisplayManager {
    info: Mutex<DisplayInfo>,
    set_log: Mutex<Vec<u32>>,
}

impl FakeDisplayManager {
    pub fn yaoshi_240hz() -> Self {
        Self {
            info: Mutex::new(DisplayInfo {
                device_name: r"\\.\DISPLAY1".to_string(),
                width: 2560,
                height: 1600,
                current_hz: 240,
                supported_hz: vec![60, 240],
            }),
            set_log: Mutex::new(Vec::new()),
        }
    }

    pub fn set_log(&self) -> Vec<u32> {
        self.set_log.lock().unwrap().clone()
    }
}

impl DisplayManager for FakeDisplayManager {
    fn query_primary_display(&self) -> Result<DisplayInfo> {
        Ok(self.info.lock().unwrap().clone())
    }

    fn set_primary_refresh_rate(&self, target_hz: u32) -> Result<()> {
        let mut info = self.info.lock().unwrap();
        info.current_hz = target_hz;
        self.set_log.lock().unwrap().push(target_hz);
        Ok(())
    }
}

pub struct FakeBrightnessManager {
    state: Mutex<DisplayBrightness>,
    log: Mutex<Vec<u8>>,
}

impl FakeBrightnessManager {
    pub fn supported(initial_level: u8) -> Self {
        Self {
            state: Mutex::new(DisplayBrightness {
                supported: true,
                level: initial_level.min(100),
            }),
            log: Mutex::new(Vec::new()),
        }
    }

    pub fn set_log(&self) -> Vec<u8> {
        self.log.lock().unwrap().clone()
    }
}

impl BrightnessManager for FakeBrightnessManager {
    fn query_brightness(&self) -> Result<DisplayBrightness> {
        Ok(self.state.lock().unwrap().clone())
    }

    fn set_brightness(&self, level: u8) -> Result<()> {
        let clamped = level.min(100);
        self.state.lock().unwrap().level = clamped;
        self.log.lock().unwrap().push(clamped);
        Ok(())
    }
}

pub struct FakeAutostartManager {
    status: Mutex<AutostartStatus>,
}

impl Default for FakeAutostartManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeAutostartManager {
    pub fn new() -> Self {
        Self {
            status: Mutex::new(AutostartStatus {
                task_name: AUTOSTART_TASK_NAME.to_string(),
                enabled: false,
                executable_path: None,
            }),
        }
    }
}

impl AutostartManager for FakeAutostartManager {
    fn query_autostart(&self) -> Result<AutostartStatus> {
        Ok(self.status.lock().unwrap().clone())
    }

    fn enable_autostart(&self, exe_path: &std::path::Path) -> Result<()> {
        let mut s = self.status.lock().unwrap();
        s.enabled = true;
        s.executable_path = Some(exe_path.display().to_string());
        Ok(())
    }

    fn disable_autostart(&self) -> Result<()> {
        let mut s = self.status.lock().unwrap();
        s.enabled = false;
        s.executable_path = None;
        Ok(())
    }
}

#[derive(Debug)]
struct FakeNvramStoreState {
    payload: Vec<u8>,
    ops: Vec<String>,
    fail_door: bool,
    fail_write: bool,
    readback_override_0x62: Option<u8>,
}

pub struct FakeNvramStore {
    inner: Mutex<FakeNvramStoreState>,
}

impl FakeNvramStore {
    /// Creates a realistic 180-byte TongFang 50-series `OemMagicVariable` matching YAOSHI 16 Ultra
    /// (`APVersion = 25` at `0x43`, `MUX = 0x04` Hybrid at `0x62`, distinct marker bytes elsewhere).
    pub fn mechrevo_yaoshi_hybrid() -> Self {
        let mut payload = vec![0u8; 180];
        for (i, slot) in payload.iter_mut().enumerate() {
            *slot = (i as u8).wrapping_mul(3).wrapping_add(1);
        }
        payload[OEM_MAGIC_AP_VERSION_OFFSET] = 25;
        payload[OEM_MAGIC_MUX_OFFSET] = 0x04;
        Self {
            inner: Mutex::new(FakeNvramStoreState {
                payload,
                ops: Vec::new(),
                fail_door: false,
                fail_write: false,
                readback_override_0x62: None,
            }),
        }
    }

    pub fn with_payload(payload: Vec<u8>) -> Self {
        Self {
            inner: Mutex::new(FakeNvramStoreState {
                payload,
                ops: Vec::new(),
                fail_door: false,
                fail_write: false,
                readback_override_0x62: None,
            }),
        }
    }

    pub fn payload(&self) -> Vec<u8> {
        self.inner.lock().unwrap().payload.clone()
    }

    pub fn ops(&self) -> Vec<String> {
        self.inner.lock().unwrap().ops.clone()
    }

    pub fn set_readback_override_0x62(&self, v: Option<u8>) {
        self.inner.lock().unwrap().readback_override_0x62 = v;
    }

    pub fn set_fail_door(&self, fail: bool) {
        self.inner.lock().unwrap().fail_door = fail;
    }

    pub fn set_fail_write(&self, fail: bool) {
        self.inner.lock().unwrap().fail_write = fail;
    }
}

impl NvramStore for FakeNvramStore {
    fn read_oem_magic_raw(&self) -> Result<Vec<u8>> {
        let mut s = self.inner.lock().unwrap();
        s.ops.push("read_oem_magic_raw".to_string());
        let mut out = s.payload.clone();
        if let Some(ov) = s.readback_override_0x62 {
            if out.len() > OEM_MAGIC_MUX_OFFSET {
                out[OEM_MAGIC_MUX_OFFSET] = ov;
            }
        }
        Ok(out)
    }

    fn write_oem_magic_door(&self) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        if s.fail_door {
            return Err(RevoError::HardwareIo("injected door write error".into()));
        }
        s.ops.push("write_oem_magic_door".to_string());
        Ok(())
    }

    fn write_oem_magic_raw(&self, payload: &[u8]) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        if s.fail_write {
            return Err(RevoError::HardwareIo("injected nvram write error".into()));
        }
        s.ops
            .push(format!("write_oem_magic_raw:len={}", payload.len()));
        s.payload = payload.to_vec();
        Ok(())
    }
}

#[derive(Debug, Default)]
struct FakeHidState {
    caps: LightingHardwareCapabilities,
    keyboard_log: Vec<HidFeatureStep>,
    lightbar_log: Vec<HidFeatureStep>,
    fail_keyboard: bool,
    fail_lightbar: bool,
}

pub struct FakeHidLightingTransport {
    inner: Mutex<FakeHidState>,
}

impl FakeHidLightingTransport {
    pub fn yaoshi_full() -> Self {
        Self {
            inner: Mutex::new(FakeHidState {
                caps: LightingHardwareCapabilities {
                    keyboard_rgb_supported: true,
                    lightbar_supported: true,
                    logo_supported: true,
                    logo_backend: LogoBackendKind::Usb7001,
                    ite_7001_model_byte: Some(5),
                },
                ..Default::default()
            }),
        }
    }

    pub fn keyboard_log(&self) -> Vec<HidFeatureStep> {
        self.inner.lock().unwrap().keyboard_log.clone()
    }

    pub fn lightbar_log(&self) -> Vec<HidFeatureStep> {
        self.inner.lock().unwrap().lightbar_log.clone()
    }

    pub fn clear_logs(&self) {
        let mut s = self.inner.lock().unwrap();
        s.keyboard_log.clear();
        s.lightbar_log.clear();
    }
}

impl HidLightingTransport for FakeHidLightingTransport {
    fn probe_capabilities(&self) -> LightingHardwareCapabilities {
        self.inner.lock().unwrap().caps.clone()
    }

    fn send_keyboard_reports(&self, steps: &[HidFeatureStep]) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        if s.fail_keyboard {
            return Err(RevoError::HardwareIo(
                "injected keyboard HID failure".into(),
            ));
        }
        s.keyboard_log.extend_from_slice(steps);
        Ok(())
    }

    fn send_lightbar_reports(&self, steps: &[HidFeatureStep]) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        if s.fail_lightbar {
            return Err(RevoError::HardwareIo(
                "injected lightbar HID failure".into(),
            ));
        }
        s.lightbar_log.extend_from_slice(steps);
        Ok(())
    }
}

pub struct FakeColorGamutManager {
    state: Mutex<ColorGamutState>,
    log: Mutex<Vec<ColorGamutId>>,
}

impl FakeColorGamutManager {
    pub fn yaoshi_factory() -> Self {
        Self {
            state: Mutex::new(ColorGamutState {
                supported: true,
                display_name: "Internal Display".to_string(),
                active: Some(ColorGamutId::Default),
                available: ColorGamutId::ALL_ORDERED
                    .into_iter()
                    .map(|id| ColorGamutOption {
                        id,
                        label: id.label_zh().to_string(),
                        file_name: id.canonical_filename().to_string(),
                    })
                    .collect(),
            }),
            log: Mutex::new(Vec::new()),
        }
    }

    pub fn unsupported() -> Self {
        Self {
            state: Mutex::new(ColorGamutState::default()),
            log: Mutex::new(Vec::new()),
        }
    }

    pub fn applied_log(&self) -> Vec<ColorGamutId> {
        self.log.lock().unwrap().clone()
    }
}

impl ColorGamutManager for FakeColorGamutManager {
    fn query_color_gamut(&self) -> Result<ColorGamutState> {
        Ok(self.state.lock().unwrap().clone())
    }

    fn set_color_gamut(&self, gamut: ColorGamutId) -> Result<()> {
        self.log.lock().unwrap().push(gamut);
        self.state.lock().unwrap().active = Some(gamut);
        Ok(())
    }
}
