import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  ActionFeedback,
  AppPreferences,
  AutostartStatus,
  ColorGamutId,
  ColorGamutState,
  DashboardSnapshot,
  DisplayBrightness,
  DisplayInfo,
  GpuMuxMode,
  NamedCustomProfile,
  PerformanceMode,
  TurboSubmode,
  ZoneLightingConfig,
} from "./types";

export interface RevoApi {
  getDashboard: () => Promise<DashboardSnapshot>;
  setPerformanceMode: (
    mode: PerformanceMode,
    submode?: TurboSubmode | null
  ) => Promise<ActionFeedback>;
  activateCustomMode: (slot?: number | null) => Promise<ActionFeedback>;
  setFanBoost: (enable: boolean) => Promise<ActionFeedback>;
  resetDefaults: () => Promise<ActionFeedback>;
  setDisplayBrightness?: (level: number) => Promise<DisplayBrightness>;
  setRefreshRate: (hz: number) => Promise<DisplayInfo>;
  setColorGamut: (gamut: ColorGamutId) => Promise<ColorGamutState>;
  setWinLock: (enable: boolean) => Promise<ActionFeedback>;
  setUsbCharge: (enable: boolean) => Promise<ActionFeedback>;
  setAcRecovery: (enable: boolean) => Promise<ActionFeedback>;
  setPreferences: (
    autoPowerSwitch: boolean,
    notifyOnBackgroundSwitch: boolean,
    dimLightsOnBattery?: boolean,
    osdEnabled?: boolean,
    idleOffMinutes?: number
  ) => Promise<AppPreferences>;
  setGpuMuxMode: (mode: GpuMuxMode) => Promise<ActionFeedback>;
  rebootSystem: () => Promise<ActionFeedback>;
  setKeyboardLighting: (config: ZoneLightingConfig) => Promise<AppPreferences>;
  setLightbarLighting: (config: ZoneLightingConfig) => Promise<AppPreferences>;
  setLogoLighting: (config: ZoneLightingConfig) => Promise<AppPreferences>;
  applyCustomProfile: (
    activeSlot: number,
    profiles: NamedCustomProfile[]
  ) => Promise<ActionFeedback>;
  resetCustomProfile: (slot: number) => Promise<AppPreferences>;
  oemTakeover: (includeLegacyOpenRevo: boolean) => Promise<ActionFeedback>;
  oemRestore: (forceOemAuto: boolean) => Promise<ActionFeedback>;
  setAutostart: (enabled: boolean) => Promise<AutostartStatus>;
  setWindowPinned?: (pinned: boolean) => Promise<boolean>;
  hideWindow: () => Promise<void>;
  resizeWindow: (height: number) => Promise<void>;
  onStateChanged?: (handler: () => void) => Promise<() => void>;
}

export const tauriApi: RevoApi = {
  getDashboard: () => invoke<DashboardSnapshot>("get_dashboard"),
  setPerformanceMode: (mode, submode = null) =>
    invoke<ActionFeedback>("set_performance_mode", { mode, submode }),
  activateCustomMode: (slot = null) =>
    invoke<ActionFeedback>("activate_custom_mode", { slot }),
  setFanBoost: (enable) => invoke<ActionFeedback>("set_fan_boost", { enable }),
  resetDefaults: () => invoke<ActionFeedback>("reset_defaults"),
  setDisplayBrightness: (level) =>
    invoke<DisplayBrightness>("set_display_brightness", { level }),
  setRefreshRate: (hz) => invoke<DisplayInfo>("set_refresh_rate", { hz }),
  setColorGamut: (gamut) =>
    invoke<ColorGamutState>("set_color_gamut", { gamut }),
  setWinLock: (enable) => invoke<ActionFeedback>("set_win_lock", { enable }),
  setUsbCharge: (enable) => invoke<ActionFeedback>("set_usb_charge", { enable }),
  setAcRecovery: (enable) =>
    invoke<ActionFeedback>("set_ac_recovery", { enable }),
  setPreferences: (
    autoPowerSwitch,
    notifyOnBackgroundSwitch,
    dimLightsOnBattery,
    osdEnabled,
    idleOffMinutes
  ) =>
    invoke<AppPreferences>("set_preferences", {
      autoPowerSwitch,
      notifyOnBackgroundSwitch,
      dimLightsOnBattery: dimLightsOnBattery ?? null,
      osdEnabled: osdEnabled ?? null,
      idleOffMinutes: idleOffMinutes ?? null,
    }),
  setGpuMuxMode: (mode) => invoke<ActionFeedback>("set_gpu_mux_mode", { mode }),
  rebootSystem: () => invoke<ActionFeedback>("reboot_system"),
  setKeyboardLighting: (config) =>
    invoke<AppPreferences>("set_keyboard_lighting", { config }),
  setLightbarLighting: (config) =>
    invoke<AppPreferences>("set_lightbar_lighting", { config }),
  setLogoLighting: (config) =>
    invoke<AppPreferences>("set_logo_lighting", { config }),
  applyCustomProfile: (activeSlot, profiles) =>
    invoke<ActionFeedback>("apply_custom_profile", { activeSlot, profiles }),
  resetCustomProfile: (slot) =>
    invoke<AppPreferences>("reset_custom_profile", { slot }),
  oemTakeover: (includeLegacyOpenRevo) =>
    invoke<ActionFeedback>("oem_takeover", { includeLegacyOpenRevo }),
  oemRestore: (forceOemAuto) =>
    invoke<ActionFeedback>("oem_restore", { forceOemAuto }),
  setAutostart: (enabled) => invoke<AutostartStatus>("set_autostart", { enabled }),
  setWindowPinned: (pinned) => invoke<boolean>("set_window_pinned", { pinned }),
  hideWindow: () => invoke<void>("hide_window"),
  resizeWindow: (height) => invoke<void>("resize_window", { height }),
  onStateChanged: (handler) => listen("revolite://state-changed", handler),
};
