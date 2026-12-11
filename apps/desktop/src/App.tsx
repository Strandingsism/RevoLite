import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { tauriApi, type RevoApi } from "./api";
import { ColorPickerModal } from "./ColorPickerModal";
import { FanCurveChart } from "./FanCurveChart";
import {
  BackIcon,
  BalanceIcon,
  ChevronRightIcon,
  CloseIcon,
  DiscreteGpuIcon,
  FanIcon,
  GaugeIcon,
  GpuIcon,
  HybridGpuIcon,
  KeyboardLightIcon,
  LeafIcon,
  MonitorIcon,
  PinIcon,
  ResetIcon,
  RocketIcon,
  SettingsIcon,
  SlidersIcon,
  SunIcon,
  SunMoonIcon,
  WindBoltIcon,
} from "./icons";
import type {
  ColorGamutId,
  CustomProfileConfig,
  DashboardSnapshot,
  GpuMuxMode,
  GpuMuxState,
  LightingEffect,
  ModePreset,
  NamedCustomProfile,
  PerformanceMode,
  PowerSourceKind,
  TurboSubmode,
  ZoneLightingConfig,
} from "./types";

interface AppProps {
  api?: RevoApi;
  pollIntervalMs?: number;
}

type ThemeMode = "light" | "dark";
type ActiveView = "main" | "more" | "tuning";
type TuningTab = "cpu" | "gpu";

const CURVE_TEMPS = [30, 40, 50, 60, 70, 80, 90, 100];

function makeCurve(duties: number[]) {
  return CURVE_TEMPS.map((temp_c, i) => ({
    temp_c,
    duty_pct: duties[i] ?? 100,
  }));
}

const DEFAULT_CUSTOM_PROFILES: NamedCustomProfile[] = [
  {
    name: "方案 1",
    config: {
      cpu_pl1_w: 85,
      cpu_pl2_w: 115,
      cpu_tcc_enabled: true,
      cpu_tcc_target_c: 95,
      gpu_base_tgp_w: 115,
      gpu_db_enabled: true,
      gpu_db_watts: 25,
      custom_fan_curve_enabled: true,
      cpu_fan_curve: makeCurve([15, 15, 25, 35, 55, 80, 90, 100]),
      gpu_fan_curve: makeCurve([15, 15, 25, 35, 55, 80, 90, 100]),
    },
  },
  {
    name: "方案 2",
    config: {
      cpu_pl1_w: 55,
      cpu_pl2_w: 80,
      cpu_tcc_enabled: true,
      cpu_tcc_target_c: 85,
      gpu_base_tgp_w: 85,
      gpu_db_enabled: true,
      gpu_db_watts: 15,
      custom_fan_curve_enabled: true,
      cpu_fan_curve: makeCurve([10, 12, 18, 28, 42, 62, 75, 90]),
      gpu_fan_curve: makeCurve([10, 12, 18, 28, 42, 62, 75, 90]),
    },
  },
  {
    name: "方案 3",
    config: {
      cpu_pl1_w: 120,
      cpu_pl2_w: 160,
      cpu_tcc_enabled: true,
      cpu_tcc_target_c: 95,
      gpu_base_tgp_w: 115,
      gpu_db_enabled: true,
      gpu_db_watts: 25,
      custom_fan_curve_enabled: true,
      cpu_fan_curve: makeCurve([20, 25, 35, 50, 70, 88, 95, 100]),
      gpu_fan_curve: makeCurve([20, 25, 35, 50, 70, 88, 95, 100]),
    },
  },
  {
    name: "方案 4",
    config: {
      cpu_pl1_w: 150,
      cpu_pl2_w: 190,
      cpu_tcc_enabled: true,
      cpu_tcc_target_c: 98,
      gpu_base_tgp_w: 115,
      gpu_db_enabled: true,
      gpu_db_watts: 25,
      custom_fan_curve_enabled: true,
      cpu_fan_curve: makeCurve([25, 30, 45, 60, 80, 95, 100, 100]),
      gpu_fan_curve: makeCurve([25, 30, 45, 60, 80, 95, 100, 100]),
    },
  },
];

function cloneCustomProfile(src: CustomProfileConfig): CustomProfileConfig {
  return {
    ...src,
    cpu_fan_curve: src.cpu_fan_curve.map((p) => ({ ...p })),
    gpu_fan_curve: src.gpu_fan_curve.map((p) => ({ ...p })),
  };
}

function cloneNamedProfiles(src?: NamedCustomProfile[]): NamedCustomProfile[] {
  return DEFAULT_CUSTOM_PROFILES.map((fallback, idx) => {
    const entry = src?.[idx];
    if (!entry) {
      return {
        name: fallback.name,
        config: cloneCustomProfile(fallback.config),
      };
    }
    return {
      name: entry.name || fallback.name,
      config: cloneCustomProfile(entry.config),
    };
  });
}

function initialTheme(): ThemeMode {
  try {
    const saved = window.localStorage.getItem("revolite-theme");
    if (saved === "light" || saved === "dark") {
      return saved;
    }
    if (
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-color-scheme: dark)").matches
    ) {
      return "dark";
    }
  } catch {
    // Ignore storage errors in sandboxed/test contexts.
  }
  return "light";
}

function modeDisplayLabel(snap: DashboardSnapshot | null): string {
  const ec = snap?.status.ec_mode;
  if (!ec) return "读取中";
  switch (ec.inferred_mode) {
    case "office":
      return "办公模式";
    case "balance":
      return "均衡模式";
    case "turbo":
      if (snap.probe.turbo_submode_supported) {
        return ec.turbo_submode_bit0 ? "静音狂暴" : "高能狂暴";
      }
      return "狂暴模式";
    case "custom": {
      const slotIdx = snap.preferences.active_custom_slot ?? 0;
      const slotName =
        snap.preferences.custom_profiles?.[slotIdx]?.name ?? `方案 ${slotIdx + 1}`;
      return `自定义 · ${slotName}`;
    }
    default:
      return "未知";
  }
}

function shortPresetLabel(preset: ModePreset): string {
  switch (preset.mode) {
    case "office":
      return "办公";
    case "balance":
      return "均衡";
    case "turbo":
      if (preset.submode === "silent") return "静音狂暴";
      if (preset.submode === "extreme") return "高能狂暴";
      return "狂暴";
  }
}

function powerSourceLabel(source: PowerSourceKind | undefined): string {
  switch (source) {
    case "ac_full":
      return "当前: 电源供电";
    case "type_c_pd":
      return "当前: Type-C 供电";
    case "battery":
      return "当前: 电池供电";
    default:
      return "";
  }
}

function formatCpuMeta(snap: DashboardSnapshot | null): string {
  if (!snap) return "CPU: --";
  const { cpu, cpu_fan } = snap.status;
  const cpuPart =
    cpu.temp_c !== null
      ? `CPU: ${cpu.temp_c}°C`
      : cpu.usage_pct !== null
        ? `CPU: ${Math.round(cpu.usage_pct)}%`
        : "CPU: --";
  const fanPart = cpu_fan?.valid ? `风扇: ${cpu_fan.rpm} RPM` : "风扇: --";
  return `${cpuPart}  ${fanPart}`;
}

function formatGpuMeta(snap: DashboardSnapshot | null): string {
  if (!snap) return "GPU: --";
  const { gpu, gpu_fan } = snap.status;
  let gpuPart = "GPU: --";
  if (gpu.state === "active") {
    gpuPart = `GPU: ${gpu.sample.temp_c}°C ${Math.round(gpu.sample.power_w)}W`;
  } else if (gpu.state === "sleeping_d3") {
    gpuPart = "独显: 已休眠";
  }
  const fanPart = gpu_fan?.valid ? `风扇: ${gpu_fan.rpm} RPM` : "风扇: --";
  return `${gpuPart}  ${fanPart}`;
}

export function selectDisplayRefreshRates(supportedHz: number[]): number[] {
  const uniqueSorted = Array.from(
    new Set(supportedHz.filter((hz) => Number.isFinite(hz) && hz > 0))
  ).sort((a, b) => a - b);
  if (uniqueSorted.length === 0) return [];

  const maxHz = uniqueSorted[uniqueSorted.length - 1];
  const lowHz = uniqueSorted.includes(60) ? 60 : uniqueSorted[0];
  return lowHz < maxHz ? [lowHz, maxHz] : [maxHz];
}

function muxModeLabel(mode: GpuMuxMode | null | undefined): string {
  switch (mode) {
    case "hybrid":
      return "混合模式";
    case "discrete":
      return "独显直连";
    case "integrated":
      return "集显模式";
    default:
      return "未知";
  }
}

function brightnessLabel(cfg: ZoneLightingConfig): string {
  if (cfg.effect === "off" || cfg.brightness <= 0) return "关";
  const pct = [0, 25, 50, 75, 100][Math.min(Math.max(cfg.brightness, 0), 4)];
  return `${pct}%`;
}

function isRainbowEffect(effect: LightingEffect): boolean {
  return effect === "wave" || effect === "rainbow";
}

function speedLabel(speed: number): string {
  const labels = ["极慢", "慢", "中", "快", "极快"];
  const idx = Math.min(Math.max(Math.round(speed), 0), 4);
  return `速度 ${labels[idx]}`;
}

function isOfficialRunning(snap: DashboardSnapshot | null): boolean {
  if (!snap) return false;
  const svcRunning = snap.oem.oem_services.some(
    (s) => s.state === "running" || s.state === "start_pending"
  );
  const procRunning = snap.oem.competing_processes.some(
    (p) => !p.name.toLowerCase().includes("open-revo")
  );
  return svcRunning || procRunning;
}

export function App({ api = tauriApi, pollIntervalMs = 1500 }: AppProps) {
  const shellRef = useRef<HTMLDivElement | null>(null);
  const [snap, setSnap] = useState<DashboardSnapshot | null>(null);
  const [busy, setBusy] = useState(false);
  const [toast, setToast] = useState<{ text: string; error: boolean } | null>(
    null
  );
  const [theme, setTheme] = useState<ThemeMode>(initialTheme);
  const [pinned, setPinned] = useState(false);
  const [view, setView] = useState<ActiveView>("main");
  const [tuningTab, setTuningTab] = useState<TuningTab>("cpu");
  const [selectedSlot, setSelectedSlot] = useState<number>(0);
  const [draftProfiles, setDraftProfiles] = useState<NamedCustomProfile[]>(() =>
    cloneNamedProfiles()
  );
  const [dismissedOfficialPrompt, setDismissedOfficialPrompt] = useState(false);
  const [enableConfirmOpen, setEnableConfirmOpen] = useState(false);
  const [pendingMuxTarget, setPendingMuxTarget] = useState<GpuMuxMode | null>(
    null
  );
  const [rebootPromptOpen, setRebootPromptOpen] = useState(false);
  const [colorPickerZone, setColorPickerZone] = useState<
    "keyboard" | "lightbar" | "logo" | null
  >(null);
  const [brightnessDraft, setBrightnessDraft] = useState<number | null>(null);
  const brightnessPendingRef = useRef<number | null>(null);
  const brightnessInFlightRef = useRef(false);
  const brightnessTimerRef = useRef<number | null>(null);
  const brightnessSettleRef = useRef<number | null>(null);
  const lightingSeqRef = useRef<Record<string, number>>({});

  const officialActive = isOfficialRunning(snap);
  const officialInstalled = Boolean(
    !snap ||
      officialActive ||
      snap.oem.oem_services.length === 0 ||
      snap.oem.oem_services.some((s) => s.state !== "not_installed")
  );
  const showTakeoverModal =
    officialActive && !dismissedOfficialPrompt && !enableConfirmOpen;

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      window.localStorage.setItem("revolite-theme", theme);
    } catch {
      // ignore
    }
  }, [theme]);

  useEffect(() => {
    if (!officialActive) {
      setDismissedOfficialPrompt(false);
    }
  }, [officialActive]);

  const lastHeightRef = useRef<number>(0);

  useLayoutEffect(() => {
    const el = shellRef.current;
    if (!el) return;
    const cs = window.getComputedStyle(el);
    const borderV =
      (parseFloat(cs.borderTopWidth) || 0) +
      (parseFloat(cs.borderBottomWidth) || 0);
    const measured = Math.max(
      el.scrollHeight + borderV,
      el.getBoundingClientRect().height
    );
    const h = Math.ceil(measured);
    if (h > 200 && h !== lastHeightRef.current) {
      lastHeightRef.current = h;
      void api.resizeWindow(h).catch(() => {});
    }
  }, [api, snap, toast, view, tuningTab, selectedSlot]);

  const refresh = useCallback(async () => {
    try {
      const next = await api.getDashboard();
      setSnap(next);
    } catch (err) {
      setToast({ text: `读取设备状态失败: ${String(err)}`, error: true });
    }
  }, [api]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (colorPickerZone) {
        setColorPickerZone(null);
      } else if (rebootPromptOpen) {
        setRebootPromptOpen(false);
      } else if (pendingMuxTarget) {
        setPendingMuxTarget(null);
      } else if (enableConfirmOpen) {
        setEnableConfirmOpen(false);
      } else if (showTakeoverModal) {
        setDismissedOfficialPrompt(true);
      } else if (view !== "main") {
        setView("main");
      } else {
        void api.hideWindow();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [
    api,
    colorPickerZone,
    enableConfirmOpen,
    pendingMuxTarget,
    rebootPromptOpen,
    showTakeoverModal,
    view,
  ]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    if (api.onStateChanged) {
      void api
        .onStateChanged(() => {
          void refresh();
        })
        .then((fn) => {
          unlisten = fn;
        })
        .catch(() => {});
    }
    return () => {
      if (unlisten) unlisten();
    };
  }, [api, refresh]);

  useEffect(() => {
    void refresh();
    if (pollIntervalMs <= 0) return;

    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") {
        void refresh();
      }
    }, pollIntervalMs);

    const onVis = () => {
      if (document.visibilityState === "visible") {
        void refresh();
      }
    };

    document.addEventListener("visibilitychange", onVis);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [pollIntervalMs, refresh]);

  const runAction = async (
    work: () => Promise<{ ok: boolean; message: string }>
  ) => {
    setBusy(true);
    try {
      const res = await work();
      setToast({ text: res.message, error: !res.ok });
      await refresh();
    } catch (err) {
      setToast({ text: String(err), error: true });
    } finally {
      setBusy(false);
    }
  };

  const handleMode = (
    mode: PerformanceMode,
    submode: TurboSubmode | null = null
  ) => {
    void runAction(() => api.setPerformanceMode(mode, submode));
  };

  const handleActivateCustom = () => {
    void runAction(() => api.activateCustomMode());
  };

  const handleFanBoost = () => {
    const currentlyOn = snap?.status.ec_mode?.fan_boost_clamp ?? false;
    void runAction(() => api.setFanBoost(!currentlyOn));
  };

  const handleReset = () => {
    void runAction(() => api.resetDefaults());
  };

  const handleRefreshRate = async (hz: number) => {
    setBusy(true);
    try {
      const updated = await api.setRefreshRate(hz);
      setSnap((prev) => (prev ? { ...prev, display: updated } : prev));
      setToast({
        text: `屏幕刷新率已切换为 ${updated.current_hz}Hz`,
        error: false,
      });
    } catch (err) {
      setToast({ text: `切换刷新率失败: ${String(err)}`, error: true });
    } finally {
      setBusy(false);
    }
  };

  const handleColorGamut = async (gamut: ColorGamutId, label: string) => {
    setBusy(true);
    try {
      const updated = await api.setColorGamut(gamut);
      setSnap((prev) => (prev ? { ...prev, color_gamut: updated } : prev));
      setToast({
        text: `屏幕色域已切换为 ${label}`,
        error: false,
      });
    } catch (err) {
      setToast({ text: `切换色域失败: ${String(err)}`, error: true });
    } finally {
      setBusy(false);
    }
  };

  const handleAutostart = async () => {
    const next = !(snap?.autostart.enabled ?? false);
    setBusy(true);
    try {
      const updated = await api.setAutostart(next);
      setSnap((prev) => (prev ? { ...prev, autostart: updated } : prev));
      setToast({
        text: updated.enabled ? "已开启开机自启" : "已关闭开机自启",
        error: false,
      });
    } catch (err) {
      setToast({ text: `设置开机自启失败: ${String(err)}`, error: true });
    } finally {
      setBusy(false);
    }
  };

  const handlePreferences = async (
    autoPowerSwitch: boolean,
    notifyOnBackgroundSwitch: boolean,
    feedbackText: string,
    dimLightsOnBattery?: boolean,
    osdEnabled?: boolean,
    idleOffMinutes?: number
  ) => {
    setBusy(true);
    try {
      const updated = await api.setPreferences(
        autoPowerSwitch,
        notifyOnBackgroundSwitch,
        dimLightsOnBattery,
        osdEnabled,
        idleOffMinutes
      );
      setSnap((prev) => (prev ? { ...prev, preferences: updated } : prev));
      setToast({ text: feedbackText, error: false });
    } catch (err) {
      setToast({ text: `保存设置失败: ${String(err)}`, error: true });
    } finally {
      setBusy(false);
    }
  };

  const sendBrightnessNow = useCallback(
    async (level: number) => {
      if (!api.setDisplayBrightness) return;
      if (brightnessInFlightRef.current) {
        brightnessPendingRef.current = level;
        return;
      }
      brightnessInFlightRef.current = true;
      let target: number | null = level;
      try {
        while (target !== null) {
          const cur = target;
          brightnessPendingRef.current = null;
          const updated = await api.setDisplayBrightness(cur);
          setSnap((prev) =>
            prev ? { ...prev, brightness: updated } : prev
          );
          target = brightnessPendingRef.current;
        }
      } catch (err) {
        setToast({ text: `调节屏幕亮度失败: ${String(err)}`, error: true });
      } finally {
        brightnessInFlightRef.current = false;
      }
    },
    [api]
  );

  const handleBrightnessChange = (rawVal: number) => {
    const val = Math.min(100, Math.max(0, Math.round(rawVal)));
    setBrightnessDraft(val);
    if (brightnessSettleRef.current !== null) {
      window.clearTimeout(brightnessSettleRef.current);
      brightnessSettleRef.current = null;
    }
    if (brightnessTimerRef.current === null) {
      void sendBrightnessNow(val);
      brightnessTimerRef.current = window.setTimeout(() => {
        brightnessTimerRef.current = null;
        if (brightnessPendingRef.current !== null) {
          const next = brightnessPendingRef.current;
          brightnessPendingRef.current = null;
          void sendBrightnessNow(next);
        }
      }, 45);
    } else {
      brightnessPendingRef.current = val;
    }
  };

  const flushBrightness = () => {
    if (brightnessTimerRef.current !== null) {
      window.clearTimeout(brightnessTimerRef.current);
      brightnessTimerRef.current = null;
    }
    if (brightnessPendingRef.current !== null) {
      const next = brightnessPendingRef.current;
      brightnessPendingRef.current = null;
      void sendBrightnessNow(next);
    }
    if (brightnessSettleRef.current !== null) {
      window.clearTimeout(brightnessSettleRef.current);
    }
    brightnessSettleRef.current = window.setTimeout(() => {
      brightnessSettleRef.current = null;
      setBrightnessDraft(null);
    }, 450);
  };

  useEffect(() => {
    return () => {
      if (brightnessTimerRef.current !== null) {
        window.clearTimeout(brightnessTimerRef.current);
      }
      if (brightnessSettleRef.current !== null) {
        window.clearTimeout(brightnessSettleRef.current);
      }
    };
  }, []);

  const handleConfirmMuxSwitch = async () => {
    if (!pendingMuxTarget) return;
    const target = pendingMuxTarget;
    setPendingMuxTarget(null);
    setBusy(true);
    try {
      const res = await api.setGpuMuxMode(target);
      setToast({ text: res.message, error: !res.ok });
      const refreshed = await api.getDashboard();
      setSnap(refreshed);
      if (res.ok && refreshed.mux?.reboot_required) {
        setRebootPromptOpen(true);
      }
    } catch (err) {
      setToast({ text: `切换显卡模式失败: ${String(err)}`, error: true });
    } finally {
      setBusy(false);
    }
  };

  const handleConfirmReboot = async () => {
    setRebootPromptOpen(false);
    setBusy(true);
    try {
      const res = await api.rebootSystem();
      setToast({ text: res.message, error: !res.ok });
    } catch (err) {
      setToast({ text: `请求重启失败: ${String(err)}`, error: true });
    } finally {
      setBusy(false);
    }
  };

  const applyZoneLighting = async (
    zone: "keyboard" | "lightbar" | "logo",
    nextCfg: ZoneLightingConfig
  ) => {
    const seq = (lightingSeqRef.current[zone] ?? 0) + 1;
    lightingSeqRef.current[zone] = seq;

    // Optimistically reflect selection in UI for snappy color/dropdown response.
    setSnap((prev) =>
      prev
        ? {
            ...prev,
            preferences: {
              ...prev.preferences,
              lighting: {
                ...prev.preferences.lighting,
                [zone]: nextCfg,
              },
            },
          }
        : prev
    );

    try {
      const updatedPrefs =
        zone === "keyboard"
          ? await api.setKeyboardLighting(nextCfg)
          : zone === "lightbar"
            ? await api.setLightbarLighting(nextCfg)
            : await api.setLogoLighting(nextCfg);
      if (lightingSeqRef.current[zone] === seq) {
        setSnap((prev) =>
          prev ? { ...prev, preferences: updatedPrefs } : prev
        );
      }
    } catch (err) {
      if (lightingSeqRef.current[zone] === seq) {
        setToast({ text: `设置灯光失败: ${String(err)}`, error: true });
        void refresh();
      }
    }
  };

  const handleOpenTuning = () => {
    const slots = cloneNamedProfiles(snap?.preferences.custom_profiles);
    const activeIdx = Math.min(
      Math.max(snap?.preferences.active_custom_slot ?? 0, 0),
      slots.length - 1
    );
    setDraftProfiles(slots);
    setSelectedSlot(activeIdx);
    setView("tuning");
  };

  const updateSelectedConfig = (
    updater: (prev: CustomProfileConfig) => CustomProfileConfig
  ) => {
    setDraftProfiles((prev) =>
      prev.map((slot, idx) =>
        idx === selectedSlot
          ? { ...slot, config: updater(slot.config) }
          : slot
      )
    );
  };

  const updateSelectedName = (name: string) => {
    setDraftProfiles((prev) =>
      prev.map((slot, idx) => (idx === selectedSlot ? { ...slot, name } : slot))
    );
  };

  const handleApplyCustom = async () => {
    setBusy(true);
    try {
      const res = await api.applyCustomProfile(selectedSlot, draftProfiles);
      setToast({ text: res.message, error: !res.ok });
      await refresh();
    } catch (err) {
      setToast({ text: `应用自定义设置失败: ${String(err)}`, error: true });
    } finally {
      setBusy(false);
    }
  };

  const handleResetCustom = async () => {
    setBusy(true);
    try {
      const updatedPrefs = await api.resetCustomProfile(selectedSlot);
      const resetSlot = cloneNamedProfiles(updatedPrefs.custom_profiles)[
        selectedSlot
      ];
      setDraftProfiles((prev) =>
        prev.map((item, idx) => (idx === selectedSlot ? resetSlot : item))
      );
      setSnap((prev) => (prev ? { ...prev, preferences: updatedPrefs } : prev));
      setToast({
        text: `已将「${resetSlot.name}」恢复为默认参数`,
        error: false,
      });
      await refresh();
    } catch (err) {
      setToast({ text: `恢复默认参数失败: ${String(err)}`, error: true });
    } finally {
      setBusy(false);
    }
  };

  const handleDisableOfficial = () => {
    setEnableConfirmOpen(false);
    void runAction(() => api.oemTakeover(false));
  };

  const handleEnableOfficial = () => {
    setEnableConfirmOpen(false);
    setDismissedOfficialPrompt(true);
    void runAction(() => api.oemRestore(true));
  };

  const handleOfficialPillClick = () => {
    if (busy || !snap || !officialInstalled) return;
    if (officialActive) {
      handleDisableOfficial();
    } else {
      setEnableConfirmOpen(true);
    }
  };

  const ecMode = snap?.status.ec_mode;
  const writeLocked =
    busy ||
    !snap ||
    !snap.probe.write_admitted ||
    snap.oem.write_blocked_by_conflict;

  const isOffice = ecMode?.inferred_mode === "office";
  const isBalance = ecMode?.inferred_mode === "balance";
  const isTurbo = ecMode?.inferred_mode === "turbo";
  const isCustom = ecMode?.inferred_mode === "custom";
  const supportsSubmode = snap?.probe.turbo_submode_supported ?? false;
  const isSilentTurbo = isTurbo && supportsSubmode && ecMode?.turbo_submode_bit0;
  const isExtremeTurbo =
    isTurbo && (!supportsSubmode || !ecMode?.turbo_submode_bit0);
  const fanBoostOn = Boolean(
    ecMode?.fan_boost_clamp || ecMode?.fan_boost_status
  );

  const cpuTjMax = snap?.probe.cpu_native_tjmax_c ?? 105;

  const otherConflictActive = Boolean(
    snap?.oem.write_blocked_by_conflict && !officialActive
  );

  const serviceDotClass = officialActive ? "warn" : "ok";
  const servicePillText = officialActive
    ? "官方控制中心: 运行中"
    : officialInstalled
      ? "官方控制中心: 已停用"
      : "官方控制中心: 未安装";

  const bannerMessage = snap
    ? officialActive
      ? "官方控制中心正在运行，已暂时锁定切换"
      : otherConflictActive
        ? "检测到其他控制软件正在运行，请先退出后再切换"
        : !snap.probe.write_admitted
          ? "当前为只读模式：请以管理员身份运行或确认机型支持"
          : null
    : null;

  const visibleRefreshRates = snap?.display
    ? selectDisplayRefreshRates(snap.display.supported_hz)
    : [];

  const maxHz =
    snap?.display && snap.display.supported_hz.length > 0
      ? Math.max(...snap.display.supported_hz)
      : null;

  const savedProfiles = cloneNamedProfiles(snap?.preferences.custom_profiles);
  const activeCustomIdx = Math.min(
    Math.max(snap?.preferences.active_custom_slot ?? 0, 0),
    savedProfiles.length - 1
  );
  const activeCustomSlot = savedProfiles[activeCustomIdx];
  const currentDraftSlot = draftProfiles[selectedSlot] ?? draftProfiles[0];
  const draftProfile = currentDraftSlot.config;

  const acSummary = snap
    ? `${
        snap.preferences.custom_active_on_ac
          ? `自定义(${activeCustomSlot.name})`
          : shortPresetLabel(snap.preferences.ac_profile.mode)
      } · ${snap.preferences.ac_profile.refresh_hz ?? (maxHz ?? "最高")}Hz`
    : "均衡 · 最高Hz";
  const batSummary = snap
    ? `${shortPresetLabel(snap.preferences.battery_profile.mode)} · ${
        snap.preferences.battery_profile.refresh_hz ?? 60
      }Hz`
    : "办公 · 60Hz";

  const toggles = snap?.toggles;
  const anyHardwareToggleSupported = Boolean(
    toggles &&
      (toggles.win_lock_supported ||
        toggles.usb_charge_supported ||
        toggles.ac_recovery_supported)
  );

  const mux: GpuMuxState | null = snap?.mux ?? null;
  const showMuxSection = Boolean(mux?.nvram_supported);
  const lightingCaps = snap?.lighting_caps;
  const lightingZones: Array<{
    key: "keyboard" | "lightbar" | "logo";
    label: string;
    config: ZoneLightingConfig;
    isEcShieldLogo: boolean;
  }> = [];
  if (snap && lightingCaps?.keyboard_rgb_supported) {
    lightingZones.push({
      key: "keyboard",
      label: "键盘",
      config: snap.preferences.lighting.keyboard,
      isEcShieldLogo: false,
    });
  }
  if (snap && lightingCaps?.lightbar_supported) {
    lightingZones.push({
      key: "lightbar",
      label: "前灯带",
      config: snap.preferences.lighting.lightbar,
      isEcShieldLogo: false,
    });
  }
  if (snap && lightingCaps?.logo_supported) {
    lightingZones.push({
      key: "logo",
      label: "A面徽标",
      config: snap.preferences.lighting.logo,
      isEcShieldLogo: lightingCaps.logo_backend === "ec_shield",
    });
  }
  const anyLightingSupported = lightingZones.length > 0;
  const activeColorZone = colorPickerZone
    ? lightingZones.find((z) => z.key === colorPickerZone) ?? null
    : null;

  return (
    <div className="app-shell" ref={shellRef}>
      <header className="titlebar" data-tauri-drag-region="deep">
        {view !== "main" ? (
          <button
            type="button"
            className="back-btn"
            onClick={() => setView("main")}
          >
            <BackIcon />
            {view === "tuning" ? "风扇 + 功率" : "更多设置"}
          </button>
        ) : (
          <span className="titlebar-text">RevoLite</span>
        )}
        <div className="titlebar-actions">
          <button
            type="button"
            className={`pin-btn ${pinned ? "active" : ""}`}
            aria-label={pinned ? "取消固定窗口" : "固定窗口"}
            aria-pressed={pinned}
            title={
              pinned
                ? "已固定：失焦不自动隐藏（点击恢复自动隐藏）"
                : "固定窗口：失焦不自动隐藏（便于截图或实时监控）"
            }
            onClick={() => {
              const next = !pinned;
              setPinned(next);
              void api.setWindowPinned?.(next).catch(() => {});
            }}
          >
            <PinIcon />
          </button>
          <button
            type="button"
            className="close-btn"
            aria-label="隐藏到托盘"
            title="隐藏到托盘 (Esc)"
            onClick={() => void api.hideWindow()}
          >
            <CloseIcon />
          </button>
        </div>
      </header>

      <main className="content">
        {bannerMessage && (
          <div className="banner" role="alert">
            <span>{bannerMessage}</span>
            {officialActive && (
              <button
                type="button"
                className="banner-link"
                disabled={busy}
                onClick={handleDisableOfficial}
              >
                立即停用
              </button>
            )}
          </div>
        )}

        {view === "main" ? (
          <>
            {/* Row 1: Performance Modes */}
            <section className="section" aria-label="性能模式">
              <div className="section-header">
                <span className="section-title">
                  <GaugeIcon />
                  性能模式: {modeDisplayLabel(snap)}
                </span>
                <span className="section-meta">{formatCpuMeta(snap)}</span>
              </div>

              <div
                className={supportsSubmode ? "card-grid-5" : "card-grid-4"}
                data-testid="mode-grid"
              >
                <button
                  type="button"
                  className={`mode-card ${isOffice ? "active-office" : ""}`}
                  disabled={writeLocked}
                  aria-pressed={isOffice}
                  onClick={() => handleMode("office")}
                >
                  <LeafIcon />
                  <span className="mode-card-label">办公</span>
                </button>

                <button
                  type="button"
                  className={`mode-card ${isBalance ? "active-balance" : ""}`}
                  disabled={writeLocked}
                  aria-pressed={isBalance}
                  onClick={() => handleMode("balance")}
                >
                  <BalanceIcon />
                  <span className="mode-card-label">均衡</span>
                </button>

                {supportsSubmode ? (
                  <>
                    <button
                      type="button"
                      className={`mode-card ${isSilentTurbo ? "active-silent-turbo" : ""}`}
                      disabled={writeLocked}
                      aria-pressed={isSilentTurbo}
                      onClick={() => handleMode("turbo", "silent")}
                    >
                      <WindBoltIcon />
                      <span className="mode-card-label">静音狂暴</span>
                    </button>
                    <button
                      type="button"
                      className={`mode-card ${isExtremeTurbo ? "active-turbo" : ""}`}
                      disabled={writeLocked}
                      aria-pressed={isExtremeTurbo}
                      onClick={() => handleMode("turbo", "extreme")}
                    >
                      <RocketIcon />
                      <span className="mode-card-label">高能狂暴</span>
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    className={`mode-card ${isExtremeTurbo ? "active-turbo" : ""}`}
                    disabled={writeLocked}
                    aria-pressed={isExtremeTurbo}
                    onClick={() => handleMode("turbo")}
                  >
                    <RocketIcon />
                    <span className="mode-card-label">狂暴</span>
                  </button>
                )}

                <button
                  type="button"
                  className={`mode-card ${isCustom ? "active-custom" : ""}`}
                  disabled={writeLocked}
                  aria-pressed={isCustom}
                  onClick={handleActivateCustom}
                >
                  <SlidersIcon width={18} height={18} />
                  <span className="mode-card-label">自定义</span>
                </button>
              </div>

              <button
                type="button"
                className="custom-entry-btn"
                onClick={handleOpenTuning}
              >
                <span className="custom-entry-left">
                  <SlidersIcon />
                  风扇 + 功率
                </span>
                <span className="custom-entry-right">
                  {activeCustomSlot.name} · {activeCustomSlot.config.cpu_pl1_w}/
                  {activeCustomSlot.config.cpu_pl2_w}W · GPU{" "}
                  {activeCustomSlot.config.gpu_base_tgp_w +
                    (activeCustomSlot.config.gpu_db_enabled
                      ? activeCustomSlot.config.gpu_db_watts
                      : 0)}
                  W
                  <ChevronRightIcon />
                </span>
              </button>
            </section>

            {/* Row 2: GPU Mode Switch (UEFI NVRAM MUX, G-Helper style) */}
            {showMuxSection && mux && (
              <section className="section" aria-label="显卡模式">
                <div className="section-header">
                  <span className="section-title">
                    <GpuIcon />
                    显卡模式: {muxModeLabel(mux.boot_mode)}
                    {mux.reboot_required && (
                      <span className="pending-badge">待重启</span>
                    )}
                  </span>
                  <span className="section-meta">{formatGpuMeta(snap)}</span>
                </div>

                <div className="card-grid-2" data-testid="mux-grid">
                  <button
                    type="button"
                    className={`mode-card compact-card ${
                      mux.nvram_mode === "hybrid" ? "active-balance" : ""
                    }`}
                    disabled={writeLocked || mux.nvram_mode === "hybrid"}
                    aria-pressed={mux.nvram_mode === "hybrid"}
                    onClick={() => setPendingMuxTarget("hybrid")}
                  >
                    <HybridGpuIcon width={16} height={16} />
                    <span className="mode-card-label">混合模式</span>
                    <span className="mode-card-sub">核显 + 独显</span>
                  </button>

                  <button
                    type="button"
                    className={`mode-card compact-card ${
                      mux.nvram_mode === "discrete" ? "active-turbo" : ""
                    }`}
                    disabled={writeLocked || mux.nvram_mode === "discrete"}
                    aria-pressed={mux.nvram_mode === "discrete"}
                    onClick={() => setPendingMuxTarget("discrete")}
                  >
                    <DiscreteGpuIcon width={16} height={16} />
                    <span className="mode-card-label">独显直连</span>
                    <span className="mode-card-sub">高性能直出</span>
                  </button>
                </div>

                {mux.reboot_required && mux.pending_mode && (
                  <div className="pending-bar">
                    <span>
                      已写入「{muxModeLabel(mux.pending_mode)}」，重启后生效
                    </span>
                    <button
                      type="button"
                      className="banner-link"
                      disabled={busy}
                      onClick={() => setRebootPromptOpen(true)}
                    >
                      立即重启
                    </button>
                  </div>
                )}
              </section>
            )}

            {/* Row 3: Cooling & Reset */}
            <section className="section" aria-label="散热与独显">
              <div className="section-header">
                <span className="section-title">
                  <FanIcon width={15} height={15} />
                  散热控制: {fanBoostOn ? "强冷满速" : "自动温控"}
                </span>
                <span className="section-meta">
                  {showMuxSection ? "快速操作" : formatGpuMeta(snap)}
                </span>
              </div>

              <div className="card-grid-2">
                <button
                  type="button"
                  className={`inline-card ${fanBoostOn ? "active-boost" : ""}`}
                  disabled={writeLocked}
                  aria-pressed={fanBoostOn}
                  onClick={handleFanBoost}
                >
                  <FanIcon width={15} height={15} />
                  <span>{fanBoostOn ? "强冷已开启" : "强冷散热"}</span>
                </button>

                <button
                  type="button"
                  className="inline-card muted"
                  disabled={writeLocked}
                  onClick={handleReset}
                >
                  <ResetIcon width={15} height={15} />
                  <span>一键恢复默认</span>
                </button>
              </div>
            </section>

            {/* Row 4a: Internal Display Brightness (right above Refresh Rate) */}
            {snap?.brightness?.supported && (
              <section className="section" aria-label="屏幕亮度">
                <div className="brightness-row" data-testid="brightness-row">
                  <span className="section-title brightness-title">
                    <SunIcon />
                    屏幕亮度
                  </span>
                  <input
                    type="range"
                    className="slider-input brightness-slider"
                    aria-label="屏幕亮度"
                    min={0}
                    max={100}
                    step={1}
                    value={brightnessDraft ?? snap.brightness.level}
                    onChange={(e) =>
                      handleBrightnessChange(Number(e.target.value))
                    }
                    onPointerUp={flushBrightness}
                    onKeyUp={flushBrightness}
                  />
                  <span className="section-meta brightness-value">
                    {brightnessDraft ?? snap.brightness.level}%
                  </span>
                </div>
              </section>
            )}

            {/* Row 4: Pure Win32 Display Refresh Rate */}
            <section className="section" aria-label="屏幕刷新率">
              <div className="section-header">
                <span className="section-title">
                  <MonitorIcon />
                  屏幕刷新率:{" "}
                  {snap?.display ? `${snap.display.current_hz}Hz` : "未检测到"}
                </span>
                <span className="section-meta">
                  {snap?.display
                    ? `${snap.display.width}×${snap.display.height}`
                    : ""}
                </span>
              </div>

              {visibleRefreshRates.length > 0 && (
                <div className="hz-row">
                  {visibleRefreshRates.map((hz) => {
                    const active = snap?.display?.current_hz === hz;
                    return (
                      <button
                        key={hz}
                        type="button"
                        className={`hz-btn ${active ? "active" : ""}`}
                        disabled={busy}
                        aria-pressed={active}
                        onClick={() => void handleRefreshRate(hz)}
                      >
                        {hz}Hz
                      </button>
                    );
                  })}
                </div>
              )}

              {snap?.color_gamut?.supported &&
                snap.color_gamut.available.length > 0 && (
                  <div className="gamut-row" data-testid="gamut-row">
                    <span className="gamut-label">色域</span>
                    <div className="gamut-strip" role="group" aria-label="屏幕色域">
                      {snap.color_gamut.available.map((opt) => {
                        const active = snap.color_gamut?.active === opt.id;
                        return (
                          <button
                            key={opt.id}
                            type="button"
                            className={`gamut-btn ${active ? "active" : ""}`}
                            disabled={busy}
                            aria-pressed={active}
                            onClick={() =>
                              void handleColorGamut(opt.id, opt.label)
                            }
                          >
                            {opt.label}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}
            </section>

            {/* Row 5: Keyboard & Chassis Lighting (G-Helper compact strip) */}
            {anyLightingSupported && (
              <section className="section" aria-label="键盘与灯效">
                <div className="section-header">
                  <span className="section-title">
                    <KeyboardLightIcon />
                    键盘与灯效
                  </span>
                  <span className="section-meta">
                    {[
                      snap?.preferences.lighting.dim_on_battery
                        ? "离电关灯"
                        : null,
                      (snap?.preferences.lighting.idle_off_minutes ?? 0) > 0
                        ? `${snap?.preferences.lighting.idle_off_minutes}分闲置熄灯`
                        : null,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </span>
                </div>

                <div className="light-stack" data-testid="lighting-panel">
                  {lightingZones.map(({ key, label, config, isEcShieldLogo }) => {
                    const isOff =
                      config.effect === "off" || config.brightness <= 0;
                    const showSpeedControl =
                      !isOff && !isEcShieldLogo && isRainbowEffect(config.effect);
                    const colorDisabled =
                      isOff || isRainbowEffect(config.effect);
                    const zoneLocked = isEcShieldLogo ? writeLocked : busy;
                    const selectValue =
                      isEcShieldLogo && config.effect === "wave"
                        ? "rainbow"
                        : config.effect;
                    return (
                      <div className="light-row" key={key}>
                        <span className="light-zone-label">{label}</span>

                        <select
                          className="light-select"
                          aria-label={`${label}灯效`}
                          disabled={zoneLocked}
                          value={selectValue}
                          onChange={(e) => {
                            const nextEffect = e.target.value as LightingEffect;
                            const nextBrightness =
                              nextEffect === "off"
                                ? config.brightness
                                : Math.max(config.brightness, 3);
                            void applyZoneLighting(key, {
                              ...config,
                              effect: nextEffect,
                              brightness: nextBrightness,
                            });
                          }}
                        >
                          <option value="off">关闭</option>
                          <option value="static">恒亮 (静态)</option>
                          <option value="breathing">呼吸</option>
                          {!isEcShieldLogo && <option value="wave">波浪</option>}
                          <option value="rainbow">彩虹</option>
                        </select>

                        {showSpeedControl ? (
                          <button
                            type="button"
                            className="color-pill"
                            aria-label={`${label}速度`}
                            disabled={zoneLocked}
                            title="点击循环切换动效速度 (极慢 / 慢 / 中 / 快 / 极快)"
                            onClick={() => {
                              const nextSpeed = (config.speed + 1) % 5;
                              void applyZoneLighting(key, {
                                ...config,
                                speed: nextSpeed,
                              });
                            }}
                          >
                            <span>{speedLabel(config.speed)}</span>
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="color-pill"
                            aria-label={`${label}颜色`}
                            disabled={zoneLocked || colorDisabled}
                            title={
                              colorDisabled
                                ? "当前灯效使用内置七彩或已关闭"
                                : `选择${label}颜色`
                            }
                            onClick={() => setColorPickerZone(key)}
                          >
                            <span>颜色</span>
                            <span
                              className="color-swatch"
                              style={{ backgroundColor: config.color_hex }}
                            />
                          </button>
                        )}

                        <button
                          type="button"
                          className={`light-bright-btn ${
                            isOff ? "off" : ""
                          }`}
                          aria-label={`${label}亮度`}
                          title="点击循环切换亮度 (25% / 50% / 75% / 100%)"
                          disabled={zoneLocked}
                          onClick={() => {
                            if (isOff) {
                              void applyZoneLighting(key, {
                                ...config,
                                effect:
                                  config.effect === "off"
                                    ? "static"
                                    : config.effect,
                                brightness: 3,
                              });
                            } else {
                              const nextLevel =
                                config.brightness >= 4
                                  ? 1
                                  : config.brightness + 1;
                              void applyZoneLighting(key, {
                                ...config,
                                brightness: nextLevel,
                              });
                            }
                          }}
                        >
                          {brightnessLabel(config)}
                        </button>
                      </div>
                    );
                  })}
                </div>
              </section>
            )}
          </>
        ) : view === "tuning" ? (
          <>
            <div
              className="slot-strip"
              role="tablist"
              aria-label="自定义方案槽位"
            >
              {draftProfiles.map((slot, idx) => {
                const isSelected = selectedSlot === idx;
                const isLive = isCustom && activeCustomIdx === idx;
                return (
                  <button
                    key={idx}
                    type="button"
                    role="tab"
                    aria-selected={isSelected}
                    className={`slot-btn ${isSelected ? "active" : ""}`}
                    onClick={() => setSelectedSlot(idx)}
                  >
                    {isLive && (
                      <span
                        className="slot-live-dot"
                        title="当前已应用到硬件"
                      />
                    )}
                    <span className="slot-btn-name">
                      {slot.name.trim() || `方案 ${idx + 1}`}
                    </span>
                  </button>
                );
              })}
            </div>

            <div className="tuning-toolbar">
              <input
                type="text"
                aria-label="方案名称"
                className="slot-name-input"
                maxLength={12}
                placeholder={`方案 ${selectedSlot + 1}`}
                value={currentDraftSlot.name}
                onChange={(e) => updateSelectedName(e.target.value)}
              />

              <div
                className="tab-strip"
                role="tablist"
                aria-label="风扇与功率通道"
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={tuningTab === "cpu"}
                  className={`tab-btn ${tuningTab === "cpu" ? "active" : ""}`}
                  onClick={() => setTuningTab("cpu")}
                >
                  CPU
                  {snap?.status.cpu.temp_c !== null &&
                    snap?.status.cpu.temp_c !== undefined && (
                      <span className="tab-meta">
                        {snap.status.cpu.temp_c}°C
                      </span>
                    )}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={tuningTab === "gpu"}
                  className={`tab-btn ${tuningTab === "gpu" ? "active" : ""}`}
                  onClick={() => setTuningTab("gpu")}
                >
                  GPU
                  <span className="tab-meta">
                    {snap?.status.gpu.state === "active"
                      ? `${snap.status.gpu.sample.temp_c}°C`
                      : snap?.status.gpu.state === "sleeping_d3"
                        ? "休眠"
                        : "--"}
                  </span>
                </button>
              </div>
            </div>

            {tuningTab === "cpu" ? (
              <>
                <div className="settings-card">
                  <div className="slider-row">
                    <div className="slider-head">
                      <label htmlFor="slider-cpu-pl1" className="slider-label-group">
                        持续功耗 (PL1)
                      </label>
                      <span className="slider-value">{draftProfile.cpu_pl1_w} W</span>
                    </div>
                    <input
                      id="slider-cpu-pl1"
                      type="range"
                      min={15}
                      max={210}
                      step={1}
                      value={draftProfile.cpu_pl1_w}
                      className="slider-input"
                      onChange={(e) => {
                        const val = Number(e.target.value);
                        updateSelectedConfig((prev) => ({
                          ...prev,
                          cpu_pl1_w: val,
                          cpu_pl2_w: Math.max(prev.cpu_pl2_w, val),
                        }));
                      }}
                    />
                  </div>

                  <div className="slider-row">
                    <div className="slider-head">
                      <label htmlFor="slider-cpu-pl2" className="slider-label-group">
                        短时睿频 (PL2)
                      </label>
                      <span className="slider-value">{draftProfile.cpu_pl2_w} W</span>
                    </div>
                    <input
                      id="slider-cpu-pl2"
                      type="range"
                      min={15}
                      max={210}
                      step={1}
                      value={draftProfile.cpu_pl2_w}
                      className="slider-input"
                      onChange={(e) => {
                        const val = Number(e.target.value);
                        updateSelectedConfig((prev) => ({
                          ...prev,
                          cpu_pl2_w: val,
                          cpu_pl1_w: Math.min(prev.cpu_pl1_w, val),
                        }));
                      }}
                    />
                    <div className="slider-sub">
                      <span>满足 PL2 ≥ PL1</span>
                      <span>
                        PL4 自动保护: {Math.min(draftProfile.cpu_pl2_w + 25, 250)} W
                      </span>
                    </div>
                  </div>

                  <div className="slider-row">
                    <div className="slider-head">
                      <label className="check-label">
                        <input
                          type="checkbox"
                          checked={draftProfile.cpu_tcc_enabled}
                          onChange={(e) =>
                            updateSelectedConfig((prev) => ({
                              ...prev,
                              cpu_tcc_enabled: e.target.checked,
                            }))
                          }
                        />
                        温度上限 (TCC)
                      </label>
                      <span
                        className={`slider-value ${draftProfile.cpu_tcc_enabled ? "" : "muted"}`}
                      >
                        {draftProfile.cpu_tcc_enabled
                          ? `${draftProfile.cpu_tcc_target_c}°C`
                          : "原厂默认"}
                      </span>
                    </div>
                    <input
                      id="slider-cpu-tcc"
                      aria-label="温度上限 (TCC)"
                      type="range"
                      min={75}
                      max={cpuTjMax}
                      step={1}
                      disabled={!draftProfile.cpu_tcc_enabled}
                      value={Math.min(draftProfile.cpu_tcc_target_c, cpuTjMax)}
                      className="slider-input"
                      onChange={(e) =>
                        updateSelectedConfig((prev) => ({
                          ...prev,
                          cpu_tcc_target_c: Number(e.target.value),
                        }))
                      }
                    />
                    <div className="slider-sub">
                      <span>范围 75–{cpuTjMax}°C</span>
                      <span>CPU 原生上限 (TjMax): {cpuTjMax}°C</span>
                    </div>
                  </div>
                </div>

                <FanCurveChart
                  channelLabel="CPU"
                  accentColor="var(--accent-balance)"
                  points={draftProfile.cpu_fan_curve}
                  disabled={!draftProfile.custom_fan_curve_enabled}
                  liveTempC={snap?.status.cpu.temp_c ?? null}
                  liveRpm={snap?.status.cpu_fan?.valid ? snap.status.cpu_fan.rpm : null}
                  onChange={(nextCurve) =>
                    updateSelectedConfig((prev) => ({
                      ...prev,
                      cpu_fan_curve: nextCurve,
                    }))
                  }
                />
              </>
            ) : (
              <>
                <div className="settings-card">
                  <div className="slider-row">
                    <div className="slider-head">
                      <label htmlFor="slider-gpu-base" className="slider-label-group">
                        基础功耗 (Base TGP)
                      </label>
                      <span className="slider-value">
                        {draftProfile.gpu_base_tgp_w} W
                      </span>
                    </div>
                    <input
                      id="slider-gpu-base"
                      type="range"
                      min={65}
                      max={115}
                      step={1}
                      value={draftProfile.gpu_base_tgp_w}
                      className="slider-input gpu"
                      onChange={(e) =>
                        updateSelectedConfig((prev) => ({
                          ...prev,
                          gpu_base_tgp_w: Number(e.target.value),
                        }))
                      }
                    />
                  </div>

                  <div className="slider-row">
                    <div className="slider-head">
                      <label className="check-label">
                        <input
                          type="checkbox"
                          checked={draftProfile.gpu_db_enabled}
                          onChange={(e) =>
                            updateSelectedConfig((prev) => ({
                              ...prev,
                              gpu_db_enabled: e.target.checked,
                            }))
                          }
                        />
                        动态加速 (Dynamic Boost)
                      </label>
                      <span
                        className={`slider-value ${draftProfile.gpu_db_enabled ? "" : "muted"}`}
                      >
                        {draftProfile.gpu_db_enabled
                          ? `+${draftProfile.gpu_db_watts} W`
                          : "关闭"}
                      </span>
                    </div>
                    <input
                      id="slider-gpu-db"
                      aria-label="动态加速 (Dynamic Boost)"
                      type="range"
                      min={5}
                      max={25}
                      step={1}
                      disabled={!draftProfile.gpu_db_enabled}
                      value={draftProfile.gpu_db_watts}
                      className="slider-input gpu"
                      onChange={(e) =>
                        updateSelectedConfig((prev) => ({
                          ...prev,
                          gpu_db_watts: Number(e.target.value),
                        }))
                      }
                    />
                    <div className="slider-sub">
                      <span>RTX 5070 Ti Wide cTGP</span>
                      <span>
                        最高总功耗:{" "}
                        {draftProfile.gpu_base_tgp_w +
                          (draftProfile.gpu_db_enabled ? draftProfile.gpu_db_watts : 0)}{" "}
                        W
                      </span>
                    </div>
                  </div>
                </div>

                <FanCurveChart
                  channelLabel="GPU"
                  accentColor="var(--accent-office)"
                  points={draftProfile.gpu_fan_curve}
                  disabled={!draftProfile.custom_fan_curve_enabled}
                  liveTempC={
                    snap?.status.gpu.state === "active"
                      ? snap.status.gpu.sample.temp_c
                      : null
                  }
                  liveRpm={snap?.status.gpu_fan?.valid ? snap.status.gpu_fan.rpm : null}
                  onChange={(nextCurve) =>
                    updateSelectedConfig((prev) => ({
                      ...prev,
                      gpu_fan_curve: nextCurve,
                    }))
                  }
                />
              </>
            )}

            {fanBoostOn && draftProfile.custom_fan_curve_enabled && (
              <div className="tuning-note">
                强冷散热开启中：应用后仅生效功耗上限，关闭强冷后恢复自定义曲线。
              </div>
            )}

            <div className="tuning-actions">
              <label className="check-label">
                <input
                  type="checkbox"
                  checked={draftProfile.custom_fan_curve_enabled}
                  onChange={(e) =>
                    updateSelectedConfig((prev) => ({
                      ...prev,
                      custom_fan_curve_enabled: e.target.checked,
                    }))
                  }
                />
                启用自定义风扇曲线
              </label>

              <div className="tuning-btns">
                <button
                  type="button"
                  className="action-btn"
                  disabled={busy || !snap}
                  title="将当前方案恢复为默认参数"
                  onClick={() => void handleResetCustom()}
                >
                  恢复默认
                </button>
                <button
                  type="button"
                  className="action-btn custom-apply"
                  disabled={writeLocked}
                  onClick={() => void handleApplyCustom()}
                >
                  应用
                </button>
              </div>
            </div>
          </>
        ) : (
          <>
            {/* Secondary View: Power Automation */}
            <section className="section" aria-label="供电与自动化">
              <div className="section-header">
                <span className="section-title">供电与自动化</span>
                <span className="section-meta">
                  {powerSourceLabel(snap?.power_source)}
                </span>
              </div>

              <div className="settings-card">
                <div className="setting-row">
                  <div className="setting-info">
                    <span className="setting-title">插拔电自动切换</span>
                    <span className="setting-desc">
                      插电记忆：{acSummary} ／ 离电记忆：{batSummary}
                    </span>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-label="插拔电自动切换"
                    aria-checked={snap?.preferences.auto_power_switch ?? true}
                    className={`switch-btn ${
                      snap?.preferences.auto_power_switch ? "on" : ""
                    }`}
                    disabled={busy || !snap}
                    onClick={() => {
                      if (!snap) return;
                      const next = !snap.preferences.auto_power_switch;
                      void handlePreferences(
                        next,
                        snap.preferences.notify_on_background_switch,
                        next ? "已开启插拔电自动切换" : "已关闭插拔电自动切换"
                      );
                    }}
                  />
                </div>

                <div className="setting-row">
                  <div className="setting-info">
                    <span className="setting-title">后台切档系统通知</span>
                    <span className="setting-desc">
                      默认静默，仅通过托盘图标变色提示当前模式
                    </span>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-label="后台切档系统通知"
                    aria-checked={
                      snap?.preferences.notify_on_background_switch ?? false
                    }
                    className={`switch-btn ${
                      snap?.preferences.notify_on_background_switch ? "on" : ""
                    }`}
                    disabled={busy || !snap}
                    onClick={() => {
                      if (!snap) return;
                      const next =
                        !snap.preferences.notify_on_background_switch;
                      void handlePreferences(
                        snap.preferences.auto_power_switch,
                        next,
                        next ? "已开启后台切档通知" : "已切换为后台静默"
                      );
                    }}
                  />
                </div>

                <div className="setting-row">
                  <div className="setting-info">
                    <span className="setting-title">切档浮窗提示</span>
                    <span className="setting-desc">
                      实体按键、供电切档与屏幕切换时显示底部轻浮窗，不抢占焦点
                    </span>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-label="切档浮窗提示"
                    aria-checked={snap?.preferences.osd_enabled ?? true}
                    className={`switch-btn ${
                      (snap?.preferences.osd_enabled ?? true) ? "on" : ""
                    }`}
                    disabled={busy || !snap}
                    onClick={() => {
                      if (!snap) return;
                      const next = !(snap.preferences.osd_enabled ?? true);
                      void handlePreferences(
                        snap.preferences.auto_power_switch,
                        snap.preferences.notify_on_background_switch,
                        next ? "已开启切档浮窗提示" : "已关闭切档浮窗提示",
                        snap.preferences.lighting.dim_on_battery,
                        next,
                        snap.preferences.lighting.idle_off_minutes
                      );
                    }}
                  />
                </div>

                <div className="setting-row">
                  <div className="setting-info">
                    <span className="setting-title">离电自动关灯</span>
                    <span className="setting-desc">
                      切换至电池供电时关闭键盘与灯带以延长续航，插电自动恢复
                    </span>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-label="离电自动关灯"
                    aria-checked={
                      snap?.preferences.lighting.dim_on_battery ?? true
                    }
                    className={`switch-btn ${
                      snap?.preferences.lighting.dim_on_battery ? "on" : ""
                    }`}
                    disabled={busy || !snap}
                    onClick={() => {
                      if (!snap) return;
                      const next = !snap.preferences.lighting.dim_on_battery;
                      void handlePreferences(
                        snap.preferences.auto_power_switch,
                        snap.preferences.notify_on_background_switch,
                        next ? "已开启离电自动关灯" : "已关闭离电自动关灯",
                        next,
                        snap.preferences.osd_enabled,
                        snap.preferences.lighting.idle_off_minutes
                      );
                    }}
                  />
                </div>

                <div className="setting-row">
                  <div className="setting-info">
                    <span className="setting-title">灯光闲置自动熄灭</span>
                    <span className="setting-desc">
                      无键鼠操作达到时长后自动熄灯，移动鼠标或按键立即恢复
                    </span>
                  </div>
                  <select
                    className="setting-select"
                    aria-label="灯光闲置熄灭"
                    disabled={busy || !snap}
                    value={snap?.preferences.lighting.idle_off_minutes ?? 0}
                    onChange={(e) => {
                      if (!snap) return;
                      const mins = Number(e.target.value);
                      void handlePreferences(
                        snap.preferences.auto_power_switch,
                        snap.preferences.notify_on_background_switch,
                        mins > 0
                          ? `已开启 ${mins} 分钟无操作自动熄灯`
                          : "已关闭灯光闲置自动熄灭",
                        snap.preferences.lighting.dim_on_battery,
                        snap.preferences.osd_enabled,
                        mins
                      );
                    }}
                  >
                    <option value={0}>关闭</option>
                    <option value={1}>1 分钟</option>
                    <option value={3}>3 分钟</option>
                    <option value={5}>5 分钟</option>
                    <option value={10}>10 分钟</option>
                    <option value={15}>15 分钟</option>
                  </select>
                </div>
              </div>
            </section>

            {/* Secondary View: Hardware Toggles */}
            {anyHardwareToggleSupported && toggles && (
              <section className="section" aria-label="硬件开关">
                <div className="section-header">
                  <span className="section-title">硬件开关</span>
                </div>

                <div className="settings-card">
                  {toggles.win_lock_supported && (
                    <div className="setting-row">
                      <div className="setting-info">
                        <span className="setting-title">Win 键锁定</span>
                        <span className="setting-desc">
                          防止游戏时误触 Windows 键切出桌面
                        </span>
                      </div>
                      <button
                        type="button"
                        role="switch"
                        aria-label="Win 键锁定"
                        aria-checked={toggles.win_lock}
                        className={`switch-btn ${toggles.win_lock ? "on" : ""}`}
                        disabled={writeLocked}
                        onClick={() =>
                          void runAction(() =>
                            api.setWinLock(!toggles.win_lock)
                          )
                        }
                      />
                    </div>
                  )}

                  {toggles.usb_charge_supported && (
                    <div className="setting-row">
                      <div className="setting-info">
                        <span className="setting-title">关机 USB 供电</span>
                        <span className="setting-desc">
                          关机或休眠时允许 USB 接口继续对外充电
                        </span>
                      </div>
                      <button
                        type="button"
                        role="switch"
                        aria-label="关机 USB 供电"
                        aria-checked={toggles.usb_charge}
                        className={`switch-btn ${toggles.usb_charge ? "on" : ""}`}
                        disabled={writeLocked}
                        onClick={() =>
                          void runAction(() =>
                            api.setUsbCharge(!toggles.usb_charge)
                          )
                        }
                      />
                    </div>
                  )}

                  {toggles.ac_recovery_supported && (
                    <div className="setting-row">
                      <div className="setting-info">
                        <span className="setting-title">通电自动开机</span>
                        <span className="setting-desc">
                          插上电源适配器后自动启动电脑
                        </span>
                      </div>
                      <button
                        type="button"
                        role="switch"
                        aria-label="通电自动开机"
                        aria-checked={toggles.ac_recovery}
                        className={`switch-btn ${toggles.ac_recovery ? "on" : ""}`}
                        disabled={writeLocked}
                        onClick={() =>
                          void runAction(() =>
                            api.setAcRecovery(!toggles.ac_recovery)
                          )
                        }
                      />
                    </div>
                  )}
                </div>
              </section>
            )}
          </>
        )}
      </main>

      {toast && (
        <div
          className={`toast ${toast.error ? "error" : ""}`}
          role="status"
          aria-live="polite"
        >
          {toast.text}
        </div>
      )}

      <footer className="footer">
        <div className="footer-left">
          <button
            type="button"
            className="pill-btn"
            disabled={busy || !snap || !officialInstalled}
            title={
              officialActive
                ? "点击停用官方控制中心并由 RevoLite 接管"
                : officialInstalled
                  ? "点击可重新启用官方控制中心"
                  : "未检测到官方控制中心"
            }
            onClick={handleOfficialPillClick}
          >
            <span className={`status-dot ${serviceDotClass}`} />
            {servicePillText}
          </button>
        </div>

        <div className="footer-right">
          <button
            type="button"
            className={`pill-btn ${view === "more" ? "active" : ""}`}
            aria-pressed={view === "more"}
            onClick={() => setView((v) => (v === "more" ? "main" : "more"))}
          >
            <SettingsIcon />
            更多
          </button>

          <button
            type="button"
            className={`pill-btn ${snap?.autostart.enabled ? "active" : ""}`}
            disabled={busy || !snap}
            aria-pressed={snap?.autostart.enabled ?? false}
            onClick={() => void handleAutostart()}
          >
            开机自启: {snap?.autostart.enabled ? "开" : "关"}
          </button>

          <button
            type="button"
            className="icon-btn"
            aria-label="切换浅色或深色主题"
            title="切换浅色 / 深色主题"
            onClick={() =>
              setTheme((prev) => (prev === "light" ? "dark" : "light"))
            }
          >
            <SunMoonIcon />
          </button>
        </div>
      </footer>

      {showTakeoverModal && (
        <div
          className="modal-backdrop"
          role="dialog"
          aria-modal="true"
          aria-labelledby="takeover-modal-title"
        >
          <div className="modal-card">
            <div id="takeover-modal-title" className="modal-title">
              检测到官方控制中心正在运行
            </div>
            <p className="modal-desc">
              继续调节性能模式与风扇前，需要先停用机械革命官方控制中心，避免两边冲突。
            </p>
            <div className="modal-actions">
              <button
                type="button"
                className="action-btn"
                disabled={busy}
                onClick={() => setDismissedOfficialPrompt(true)}
              >
                暂不处理
              </button>
              <button
                type="button"
                className="action-btn primary"
                disabled={busy}
                onClick={handleDisableOfficial}
              >
                停用并接管
              </button>
            </div>
          </div>
        </div>
      )}

      {enableConfirmOpen && !officialActive && (
        <div
          className="modal-backdrop"
          role="dialog"
          aria-modal="true"
          aria-labelledby="enable-modal-title"
        >
          <div className="modal-card">
            <div id="enable-modal-title" className="modal-title">
              重新启用官方控制中心？
            </div>
            <p className="modal-desc">
              启用后官方控制中心将恢复运行，RevoLite 会暂时锁定性能与风扇切换。
            </p>
            <div className="modal-actions">
              <button
                type="button"
                className="action-btn"
                disabled={busy}
                onClick={() => setEnableConfirmOpen(false)}
              >
                取消
              </button>
              <button
                type="button"
                className="action-btn warn"
                disabled={busy}
                onClick={handleEnableOfficial}
              >
                确认启用
              </button>
            </div>
          </div>
        </div>
      )}

      {pendingMuxTarget && (
        <div
          className="modal-backdrop"
          role="dialog"
          aria-modal="true"
          aria-labelledby="mux-confirm-title"
        >
          <div className="modal-card">
            <div id="mux-confirm-title" className="modal-title">
              切换至{muxModeLabel(pendingMuxTarget)}？
            </div>
            <p className="modal-desc">
              此操作将修改主板显卡输出模式（写入前自动备份原配置），重启电脑后生效。
            </p>
            <div className="modal-actions">
              <button
                type="button"
                className="action-btn"
                disabled={busy}
                onClick={() => setPendingMuxTarget(null)}
              >
                取消
              </button>
              <button
                type="button"
                className="action-btn primary"
                disabled={busy}
                onClick={() => void handleConfirmMuxSwitch()}
              >
                确认切换
              </button>
            </div>
          </div>
        </div>
      )}

      {rebootPromptOpen && mux?.pending_mode && (
        <div
          className="modal-backdrop"
          role="dialog"
          aria-modal="true"
          aria-labelledby="mux-reboot-title"
        >
          <div className="modal-card">
            <div id="mux-reboot-title" className="modal-title">
              立即重启以启用{muxModeLabel(mux.pending_mode)}？
            </div>
            <p className="modal-desc">
              显卡模式已安全写入主板配置，需要重启电脑后生效。重启过程会正常提示保存未保存的文档。
            </p>
            <div className="modal-actions">
              <button
                type="button"
                className="action-btn"
                disabled={busy}
                onClick={() => setRebootPromptOpen(false)}
              >
                稍后手动重启
              </button>
              <button
                type="button"
                className="action-btn primary"
                disabled={busy}
                onClick={() => void handleConfirmReboot()}
              >
                立即重启
              </button>
            </div>
          </div>
        </div>
      )}

      {activeColorZone && (
        <ColorPickerModal
          title={`${activeColorZone.label}颜色`}
          initialHex={activeColorZone.config.color_hex}
          hint={
            activeColorZone.isEcShieldLogo &&
            activeColorZone.config.effect === "breathing"
              ? "呼吸模式将自动匹配硬件 7 色板（白/红/绿/蓝/黄/紫/青）"
              : undefined
          }
          onApplyColor={(hex) => {
            void applyZoneLighting(activeColorZone.key, {
              ...activeColorZone.config,
              color_hex: hex,
            });
          }}
          onClose={() => setColorPickerZone(null)}
        />
      )}
    </div>
  );
}
