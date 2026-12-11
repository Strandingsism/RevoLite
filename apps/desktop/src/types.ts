export type PerformanceMode = "office" | "balance" | "turbo";
export type TurboSubmode = "silent" | "extreme";
export type InferredMode = "office" | "balance" | "turbo" | "custom" | "unknown";

export interface SystemIdentity {
  manufacturer: string;
  product_name: string;
  baseboard_product: string;
  bios_version: string;
  system_family: string;
  bios_project_id: string | null;
  cpu_brand?: string;
}

export interface PlatformProbeSummary {
  identity: SystemIdentity;
  write_admitted: boolean;
  admission_reasons: string[];
  turbo_submode_supported: boolean;
  matched_profile: string | null;
  cpu_native_tjmax_c: number;
}

export interface CpuSample {
  usage_pct: number | null;
  temp_c: number | null;
  current_mhz: number | null;
  max_mhz: number | null;
  logical_cores: number;
}

export interface GpuSample {
  name: string;
  temp_c: number;
  usage_pct: number;
  core_clock_mhz: number;
  mem_clock_mhz: number;
  vram_total_mb: number;
  vram_used_mb: number;
  power_w: number;
  pstate: number;
}

export type GpuStatus =
  | { state: "active"; sample: GpuSample }
  | { state: "sleeping_d3"; adapter_name: string | null }
  | { state: "unavailable"; reason: string };

export interface FanReading {
  raw_bytes: [number, number];
  raw_rpm: number;
  rpm: number;
  valid: boolean;
}

export interface EcModeSnapshot {
  inferred_mode: InferredMode;
  ap_exist: boolean;
  fan_boost_clamp: boolean;
  fan_boost_status: boolean;
  custom_mode_flag: boolean;
  turbo_submode_bit0: boolean;
}

export interface SystemStatusReport {
  captured_at_utc: string;
  cpu: CpuSample;
  gpu: GpuStatus;
  cpu_fan: FanReading | null;
  gpu_fan: FanReading | null;
  ec_mode: EcModeSnapshot | null;
  ec_available: boolean;
  warnings: string[];
}

export type OemStateAssessment =
  | "oem_active"
  | "taken_over_by_legacy_open_revo"
  | "taken_over_by_revolite"
  | "mixed_conflict"
  | "clean_idle";

export interface ServiceStatusInfo {
  name: string;
  state: string;
  start_mode: string;
}

export interface ProcessInfo {
  pid: number;
  name: string;
}

export interface OemStatusReport {
  data_dir: string;
  protected_kernel_drivers: ServiceStatusInfo[];
  oem_services: ServiceStatusInfo[];
  competing_processes: ProcessInfo[];
  legacy_openrevo_task: { name: string; exists: boolean; state: string };
  assessment: OemStateAssessment;
  write_blocked_by_conflict: boolean;
  notes: string[];
}

export interface DisplayInfo {
  device_name: string;
  width: number;
  height: number;
  current_hz: number;
  supported_hz: number[];
}

export interface DisplayBrightness {
  supported: boolean;
  level: number;
}

export type ColorGamutId = "default" | "srgb" | "dci_p3" | "adobe_rgb";

export interface ColorGamutOption {
  id: ColorGamutId;
  label: string;
  file_name: string;
}

export interface ColorGamutState {
  supported: boolean;
  display_name: string;
  active: ColorGamutId | null;
  available: ColorGamutOption[];
}

export interface OsdPayload {
  kind: string;
  title: string;
  subtitle: string;
  accent: string;
}

export interface AutostartStatus {
  task_name: string;
  enabled: boolean;
  executable_path: string | null;
}

export type PowerSourceKind = "ac_full" | "type_c_pd" | "battery";

export interface ModePreset {
  mode: PerformanceMode;
  submode: TurboSubmode | null;
}

export interface PowerProfileMemory {
  mode: ModePreset;
  refresh_hz: number | null;
}

export interface FanCurvePoint {
  temp_c: number;
  duty_pct: number;
}

export interface CustomProfileConfig {
  cpu_pl1_w: number;
  cpu_pl2_w: number;
  cpu_tcc_enabled: boolean;
  cpu_tcc_target_c: number;
  gpu_base_tgp_w: number;
  gpu_db_enabled: boolean;
  gpu_db_watts: number;
  custom_fan_curve_enabled: boolean;
  cpu_fan_curve: FanCurvePoint[];
  gpu_fan_curve: FanCurvePoint[];
}

export interface NamedCustomProfile {
  name: string;
  config: CustomProfileConfig;
}

export type GpuMuxMode = "hybrid" | "discrete" | "integrated" | "unknown";

export interface GpuMuxState {
  nvram_mode: GpuMuxMode;
  boot_mode: GpuMuxMode;
  pending_mode: GpuMuxMode | null;
  reboot_required: boolean;
  nvram_supported: boolean;
  payload_len: number;
  raw_0x62: number | null;
  is_amd: boolean;
  acpi_igpu_hotswitch_supported: boolean;
  acpi_igpu_active: boolean | null;
}

export type LightingEffect = "off" | "static" | "breathing" | "wave" | "rainbow";

export interface ZoneLightingConfig {
  effect: LightingEffect;
  brightness: number;
  speed: number;
  color_hex: string;
}

export interface LightingPreferences {
  keyboard: ZoneLightingConfig;
  lightbar: ZoneLightingConfig;
  logo: ZoneLightingConfig;
  dim_on_battery: boolean;
  idle_off_minutes: number;
  user_configured: boolean;
}

export type LogoBackendKind = "none" | "ec_shield" | "usb7001";

export interface LightingHardwareCapabilities {
  keyboard_rgb_supported: boolean;
  lightbar_supported: boolean;
  logo_supported: boolean;
  logo_backend?: LogoBackendKind;
  ite_7001_model_byte: number | null;
}

export interface AppPreferences {
  schema_version: number;
  auto_power_switch: boolean;
  notify_on_background_switch: boolean;
  ac_profile: PowerProfileMemory;
  battery_profile: PowerProfileMemory;
  custom_active_on_ac: boolean;
  active_custom_slot: number;
  custom_profiles: NamedCustomProfile[];
  osd_enabled: boolean;
  lighting: LightingPreferences;
}

export interface HardwareToggleState {
  win_lock: boolean;
  usb_charge: boolean;
  ac_recovery: boolean;
  win_lock_supported: boolean;
  usb_charge_supported: boolean;
  ac_recovery_supported: boolean;
}

export interface DashboardSnapshot {
  probe: PlatformProbeSummary;
  status: SystemStatusReport;
  oem: OemStatusReport;
  display: DisplayInfo | null;
  brightness?: DisplayBrightness | null;
  color_gamut: ColorGamutState | null;
  autostart: AutostartStatus;
  toggles: HardwareToggleState | null;
  mux: GpuMuxState | null;
  lighting_caps: LightingHardwareCapabilities;
  preferences: AppPreferences;
  power_source: PowerSourceKind;
}

export interface ActionFeedback {
  ok: boolean;
  message: string;
}
