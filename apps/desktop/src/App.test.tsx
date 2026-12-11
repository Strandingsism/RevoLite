import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { App, selectDisplayRefreshRates } from "./App";
import { updateCurvePoint } from "./FanCurveChart";
import type { RevoApi } from "./api";
import type {
  CustomProfileConfig,
  DashboardSnapshot,
  NamedCustomProfile,
} from "./types";

function makeDefaultCustomProfile(
  overrides: Partial<CustomProfileConfig> = {}
): CustomProfileConfig {
  return {
    cpu_pl1_w: 85,
    cpu_pl2_w: 115,
    cpu_tcc_enabled: true,
    cpu_tcc_target_c: 95,
    gpu_base_tgp_w: 115,
    gpu_db_enabled: true,
    gpu_db_watts: 25,
    custom_fan_curve_enabled: true,
    cpu_fan_curve: [
      { temp_c: 30, duty_pct: 15 },
      { temp_c: 40, duty_pct: 15 },
      { temp_c: 50, duty_pct: 25 },
      { temp_c: 60, duty_pct: 35 },
      { temp_c: 70, duty_pct: 55 },
      { temp_c: 80, duty_pct: 80 },
      { temp_c: 90, duty_pct: 90 },
      { temp_c: 100, duty_pct: 100 },
    ],
    gpu_fan_curve: [
      { temp_c: 30, duty_pct: 15 },
      { temp_c: 40, duty_pct: 15 },
      { temp_c: 50, duty_pct: 25 },
      { temp_c: 60, duty_pct: 35 },
      { temp_c: 70, duty_pct: 55 },
      { temp_c: 80, duty_pct: 80 },
      { temp_c: 90, duty_pct: 90 },
      { temp_c: 100, duty_pct: 100 },
    ],
    ...overrides,
  };
}

function makeDefaultCustomProfiles(): NamedCustomProfile[] {
  return [
    { name: "方案 1", config: makeDefaultCustomProfile() },
    {
      name: "方案 2",
      config: makeDefaultCustomProfile({
        cpu_pl1_w: 55,
        cpu_pl2_w: 80,
        gpu_base_tgp_w: 85,
        gpu_db_watts: 15,
      }),
    },
    {
      name: "方案 3",
      config: makeDefaultCustomProfile({ cpu_pl1_w: 120, cpu_pl2_w: 160 }),
    },
    {
      name: "方案 4",
      config: makeDefaultCustomProfile({ cpu_pl1_w: 150, cpu_pl2_w: 190 }),
    },
  ];
}

function makeSnapshot(
  overrides: Partial<DashboardSnapshot> = {}
): DashboardSnapshot {
  return {
    probe: {
      identity: {
        manufacturer: "MECHREVO",
        product_name: "YAOSHI Series",
        baseboard_product: "YAOSHI Series-XxAF55xx",
        bios_version: "N.1.30MRO55",
        system_family: "ARL",
        bios_project_id: "IDY",
        cpu_brand: "Intel(R) Core(TM) Ultra 9 290HX Plus",
      },
      write_admitted: true,
      admission_reasons: [],
      turbo_submode_supported: true,
      matched_profile: "mechrevo-yaoshi-xxaf55",
      cpu_native_tjmax_c: 105,
    },
    status: {
      captured_at_utc: "2026-12-09T00:00:00Z",
      cpu: {
        usage_pct: 3.2,
        temp_c: 58,
        current_mhz: 2700,
        max_mhz: 2700,
        logical_cores: 24,
      },
      gpu: {
        state: "sleeping_d3",
        adapter_name: "NVIDIA GeForce RTX 5070 Ti Laptop GPU",
      },
      cpu_fan: { raw_bytes: [8, 9], raw_rpm: 2057, rpm: 2057, valid: true },
      gpu_fan: { raw_bytes: [7, 45], raw_rpm: 1837, rpm: 1837, valid: true },
      ec_mode: {
        inferred_mode: "balance",
        ap_exist: true,
        fan_boost_clamp: false,
        fan_boost_status: false,
        custom_mode_flag: false,
        turbo_submode_bit0: true,
      },
      ec_available: true,
      warnings: [],
    },
    oem: {
      data_dir: "C:\\Users\\User\\AppData\\Local\\revolite",
      protected_kernel_drivers: [
        { name: "UWACPIDriver", state: "running", start_mode: "manual" },
      ],
      oem_services: [
        { name: "GCUBridge", state: "stopped", start_mode: "disabled" },
      ],
      competing_processes: [],
      legacy_openrevo_task: { name: "OpenRevo", exists: true, state: "ready" },
      assessment: "taken_over_by_revolite",
      write_blocked_by_conflict: false,
      notes: [],
    },
    display: {
      device_name: "Primary Display",
      width: 2560,
      height: 1600,
      current_hz: 240,
      supported_hz: [60, 75, 100, 120, 240],
    },
    brightness: {
      supported: true,
      level: 72,
    },
    color_gamut: {
      supported: true,
      display_name: "Internal Display",
      active: "default",
      available: [
        { id: "default", label: "原生", file_name: "Default.icm" },
        { id: "srgb", label: "sRGB", file_name: "sRGB.icm" },
        { id: "dci_p3", label: "DCI-P3", file_name: "DCIP3.icm" },
        { id: "adobe_rgb", label: "AdobeRGB", file_name: "AdobeRGB.icm" },
      ],
    },
    autostart: {
      task_name: "RevoLite",
      enabled: false,
      executable_path: null,
    },
    toggles: {
      win_lock: false,
      usb_charge: false,
      ac_recovery: false,
      win_lock_supported: true,
      usb_charge_supported: true,
      ac_recovery_supported: true,
    },
    mux: {
      nvram_mode: "hybrid",
      boot_mode: "hybrid",
      pending_mode: null,
      reboot_required: false,
      nvram_supported: true,
      payload_len: 180,
      raw_0x62: 4,
      is_amd: false,
      acpi_igpu_hotswitch_supported: false,
      acpi_igpu_active: null,
    },
    lighting_caps: {
      keyboard_rgb_supported: true,
      lightbar_supported: true,
      logo_supported: true,
      logo_backend: "ec_shield",
      ite_7001_model_byte: 1,
    },
    preferences: {
      schema_version: 1,
      auto_power_switch: true,
      notify_on_background_switch: false,
      ac_profile: {
        mode: { mode: "balance", submode: null },
        refresh_hz: null,
      },
      battery_profile: {
        mode: { mode: "office", submode: null },
        refresh_hz: 60,
      },
      custom_active_on_ac: false,
      active_custom_slot: 0,
      custom_profiles: makeDefaultCustomProfiles(),
      osd_enabled: true,
      lighting: {
        keyboard: {
          effect: "static",
          brightness: 3,
          speed: 2,
          color_hex: "#FFFFFF",
        },
        lightbar: {
          effect: "static",
          brightness: 3,
          speed: 3,
          color_hex: "#00D4FF",
        },
        logo: {
          effect: "static",
          brightness: 3,
          speed: 3,
          color_hex: "#00D4FF",
        },
        dim_on_battery: true,
        idle_off_minutes: 0,
        user_configured: false,
      },
    },
    power_source: "ac_full",
    ...overrides,
  };
}

function makeMockApi(snap: DashboardSnapshot): RevoApi {
  return {
    getDashboard: vi.fn().mockResolvedValue(snap),
    setPerformanceMode: vi
      .fn()
      .mockResolvedValue({ ok: true, message: "mode applied" }),
    activateCustomMode: vi
      .fn()
      .mockResolvedValue({ ok: true, message: "已切换至自定义模式（方案 1）" }),
    setFanBoost: vi
      .fn()
      .mockResolvedValue({ ok: true, message: "fan boost updated" }),
    resetDefaults: vi.fn().mockResolvedValue({ ok: true, message: "reset ok" }),
    setDisplayBrightness: vi.fn().mockImplementation(async (level: number) => ({
      supported: true,
      level,
    })),
    setRefreshRate: vi.fn().mockResolvedValue({
      ...snap.display!,
      current_hz: 60,
    }),
    setColorGamut: vi.fn().mockImplementation(async (gamut) => ({
      ...(snap.color_gamut ?? {
        supported: true,
        display_name: "Internal Display",
        active: gamut,
        available: [],
      }),
      active: gamut,
    })),
    setWinLock: vi
      .fn()
      .mockResolvedValue({ ok: true, message: "已锁定 Windows 键" }),
    setUsbCharge: vi
      .fn()
      .mockResolvedValue({ ok: true, message: "已开启关机 USB 供电" }),
    setAcRecovery: vi
      .fn()
      .mockResolvedValue({ ok: true, message: "已开启通电自动开机" }),
    setPreferences: vi
      .fn()
      .mockImplementation(
        async (
          autoPowerSwitch,
          notifyOnBackgroundSwitch,
          dimLightsOnBattery,
          osdEnabled,
          idleOffMinutes
        ) => ({
          ...snap.preferences,
          auto_power_switch: autoPowerSwitch,
          notify_on_background_switch: notifyOnBackgroundSwitch,
          osd_enabled: osdEnabled ?? snap.preferences.osd_enabled,
          lighting: {
            ...snap.preferences.lighting,
            dim_on_battery:
              dimLightsOnBattery ?? snap.preferences.lighting.dim_on_battery,
            idle_off_minutes:
              idleOffMinutes ?? snap.preferences.lighting.idle_off_minutes,
          },
        })
      ),
    setGpuMuxMode: vi
      .fn()
      .mockResolvedValue({ ok: true, message: "已写入独显直连，重启电脑后生效" }),
    rebootSystem: vi
      .fn()
      .mockResolvedValue({ ok: true, message: "正在重启系统…" }),
    setKeyboardLighting: vi.fn().mockImplementation(async (cfg) => ({
      ...snap.preferences,
      lighting: {
        ...snap.preferences.lighting,
        keyboard: cfg,
        user_configured: true,
      },
    })),
    setLightbarLighting: vi.fn().mockImplementation(async (cfg) => ({
      ...snap.preferences,
      lighting: {
        ...snap.preferences.lighting,
        lightbar: cfg,
        user_configured: true,
      },
    })),
    setLogoLighting: vi.fn().mockImplementation(async (cfg) => ({
      ...snap.preferences,
      lighting: {
        ...snap.preferences.lighting,
        logo: cfg,
        user_configured: true,
      },
    })),
    applyCustomProfile: vi
      .fn()
      .mockResolvedValue({ ok: true, message: "已切换至自定义模式" }),
    resetCustomProfile: vi.fn().mockResolvedValue({
      ...snap.preferences,
      custom_profiles: makeDefaultCustomProfiles(),
    }),
    oemTakeover: vi
      .fn()
      .mockResolvedValue({ ok: true, message: "已停用官方控制中心" }),
    oemRestore: vi
      .fn()
      .mockResolvedValue({ ok: true, message: "已启用官方控制中心" }),
    setAutostart: vi.fn().mockResolvedValue({
      task_name: "RevoLite",
      enabled: true,
      executable_path: "C:\\RevoLite\\RevoLite.exe",
    }),
    setWindowPinned: vi.fn().mockImplementation(async (p: boolean) => p),
    hideWindow: vi.fn().mockResolvedValue(undefined),
    resizeWindow: vi.fn().mockResolvedValue(undefined),
  };
}

describe("RevoLite G-Helper UI", () => {
  it("renders 5-column mode grid including Custom mode, sleeping GPU status, green official pill, and no OpenRevo mentions", async () => {
    const snap = makeSnapshot();
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    expect(await screen.findByText("RevoLite")).toBeInTheDocument();
    expect(screen.queryByText(/XxAF55xx/)).not.toBeInTheDocument();
    expect(screen.getByTestId("mode-grid")).toHaveClass("card-grid-5");
    expect(screen.getByText(/CPU: 58°C/)).toBeInTheDocument();
    expect(screen.getByText(/独显: 已休眠/)).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "官方控制中心: 已停用" })
    ).toBeInTheDocument();
    expect(screen.queryByText(/OpenRevo/i)).not.toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "高能狂暴" }));
    await waitFor(() => {
      expect(api.setPerformanceMode).toHaveBeenCalledWith("turbo", "extreme");
    });

    fireEvent.click(screen.getByRole("button", { name: "自定义" }));
    await waitFor(() => {
      expect(api.activateCustomMode).toHaveBeenCalledTimes(1);
    });

    fireEvent.click(screen.getByRole("button", { name: "60Hz" }));
    await waitFor(() => {
      expect(api.setRefreshRate).toHaveBeenCalledWith(60);
    });
  });

  it("collapses to 4-column mode grid (including Custom) when turbo submode is unsupported", async () => {
    const base = makeSnapshot();
    const snap = makeSnapshot({
      probe: { ...base.probe, turbo_submode_supported: false },
    });
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    expect(await screen.findByTestId("mode-grid")).toHaveClass("card-grid-4");
    expect(screen.queryByText("静音狂暴")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "狂暴" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "自定义" })).toBeInTheDocument();
  });

  it("auto-prompts when official control center is running and allows one-click disable from modal or pill", async () => {
    const base = makeSnapshot();
    const snap = makeSnapshot({
      oem: {
        ...base.oem,
        oem_services: [
          { name: "GCUBridge", state: "running", start_mode: "auto" },
        ],
        competing_processes: [{ pid: 8888, name: "ControlCenterU.exe" }],
        assessment: "oem_active",
        write_blocked_by_conflict: true,
      },
    });
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    expect(await screen.findByRole("dialog")).toHaveTextContent(
      "检测到官方控制中心正在运行"
    );
    expect(screen.getByRole("button", { name: "办公" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "自定义" })).toBeDisabled();
    expect(screen.getByRole("button", { name: /强冷散热/ })).toBeDisabled();
    expect(screen.getByRole("button", { name: "60Hz" })).toBeEnabled();

    fireEvent.click(screen.getByRole("button", { name: "暂不处理" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    fireEvent.click(
      screen.getByRole("button", { name: "官方控制中心: 运行中" })
    );
    await waitFor(() => {
      expect(api.oemTakeover).toHaveBeenCalledWith(false);
    });
  });

  it("shows a lightweight confirmation modal before re-enabling official control center", async () => {
    const snap = makeSnapshot();
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    fireEvent.click(
      await screen.findByRole("button", { name: "官方控制中心: 已停用" })
    );
    expect(screen.getByRole("dialog")).toHaveTextContent(
      "重新启用官方控制中心？"
    );
    expect(api.oemRestore).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "确认启用" }));
    await waitFor(() => {
      expect(api.oemRestore).toHaveBeenCalledWith(true);
    });
  });

  it("navigates in-place to More settings view, toggles automation & hardware switches, and returns on Escape", async () => {
    const snap = makeSnapshot();
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    fireEvent.click(await screen.findByRole("button", { name: "更多" }));
    expect(screen.getByText("供电与自动化")).toBeInTheDocument();
    expect(screen.getByText(/插电记忆：均衡 · 240Hz/)).toBeInTheDocument();
    expect(screen.getByText("硬件开关")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("switch", { name: "插拔电自动切换" }));
    await waitFor(() => {
      expect(api.setPreferences).toHaveBeenCalledWith(
        false,
        false,
        undefined,
        undefined,
        undefined
      );
    });

    fireEvent.click(screen.getByRole("switch", { name: "离电自动关灯" }));
    await waitFor(() => {
      expect(api.setPreferences).toHaveBeenCalledWith(
        false,
        false,
        false,
        true,
        0
      );
    });

    fireEvent.click(screen.getByRole("switch", { name: "Win 键锁定" }));
    await waitFor(() => {
      expect(api.setWinLock).toHaveBeenCalledWith(true);
    });

    fireEvent.click(screen.getByRole("switch", { name: "关机 USB 供电" }));
    await waitFor(() => {
      expect(api.setUsbCharge).toHaveBeenCalledWith(true);
    });

    fireEvent.click(screen.getByRole("switch", { name: "通电自动开机" }));
    await waitFor(() => {
      expect(api.setAcRecovery).toHaveBeenCalledWith(true);
    });

    // Escape returns from More view to Main view without hiding the window.
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.getByTestId("mode-grid")).toBeInTheDocument();
    expect(api.hideWindow).not.toHaveBeenCalled();

    // Second Escape hides window to tray.
    fireEvent.keyDown(window, { key: "Escape" });
    expect(api.hideWindow).toHaveBeenCalledTimes(1);
  });

  it("locks EC controls with generic banner when another unrelated controller process runs", async () => {
    const base = makeSnapshot();
    const snap = makeSnapshot({
      oem: {
        ...base.oem,
        competing_processes: [{ pid: 14200, name: "open-revo.exe" }],
        assessment: "taken_over_by_legacy_open_revo",
        write_blocked_by_conflict: true,
      },
    });
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "检测到其他控制软件正在运行"
    );
    expect(screen.queryByText(/OpenRevo/i)).not.toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "办公" })).toBeDisabled();
  });

  it("filters refresh-rate buttons to 60Hz and max only", () => {
    expect(selectDisplayRefreshRates([60])).toEqual([60]);
    expect(selectDisplayRefreshRates([60, 120, 165])).toEqual([60, 165]);
    expect(selectDisplayRefreshRates([60, 75, 100, 120, 240])).toEqual([
      60, 240,
    ]);
    expect(selectDisplayRefreshRates([60, 120, 165, 240, 300])).toEqual([
      60, 300,
    ]);
    expect(selectDisplayRefreshRates([48, 120])).toEqual([48, 120]);
  });

  it("opens 4-slot Fan + Power view, preserves per-slot edits and names, applies active slot & resets slot, and returns on Escape", async () => {
    const snap = makeSnapshot();
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    fireEvent.click(await screen.findByRole("button", { name: /风扇 \+ 功率/ }));
    expect(screen.getByRole("tab", { name: "方案 1" })).toHaveAttribute(
      "aria-selected",
      "true"
    );
    expect(screen.getByRole("tab", { name: "方案 4" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: /CPU/ })).toHaveAttribute(
      "aria-selected",
      "true"
    );
    expect(screen.getByText("PL4 自动保护: 140 W")).toBeInTheDocument();

    // Switch to Slot 2, rename it, and drag PL1 above PL2 (PL2 >= PL1 coupling).
    fireEvent.click(screen.getByRole("tab", { name: "方案 2" }));
    fireEvent.change(screen.getByLabelText("方案名称"), {
      target: { value: "静音渲染" },
    });
    const pl1Slider = screen.getByLabelText("持续功耗 (PL1)");
    fireEvent.change(pl1Slider, { target: { value: "130" } });
    expect(screen.getByText("PL4 自动保护: 155 W")).toBeInTheDocument();

    // TCC slider exposes official 105°C TjMax ceiling for Ultra 9 290HX Plus.
    const tccSlider = screen.getByRole("slider", { name: "温度上限 (TCC)" });
    expect(tccSlider).toHaveAttribute("max", "105");
    fireEvent.change(tccSlider, { target: { value: "105" } });
    expect(screen.getByText("105°C")).toBeInTheDocument();
    expect(screen.getByText("CPU 原生上限 (TjMax): 105°C")).toBeInTheDocument();

    // Keyboard adjusting a fan curve node updates duty percentage.
    const node70 = screen.getByRole("slider", { name: "CPU 70°C 风扇转速" });
    fireEvent.keyDown(node70, { key: "ArrowUp" });
    expect(node70).toHaveAttribute("aria-valuenow", "60");

    // Switching to Slot 1 and back to Slot 2 preserves Slot 2 edits.
    fireEvent.click(screen.getByRole("tab", { name: "方案 1" }));
    expect(screen.getByText("PL4 自动保护: 140 W")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "静音渲染" }));
    expect(screen.getByText("PL4 自动保护: 155 W")).toBeInTheDocument();

    // Switch to GPU tab and adjust Base TGP.
    fireEvent.click(screen.getByRole("tab", { name: /GPU/ }));
    expect(screen.getByText("最高总功耗: 100 W")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("基础功耗 (Base TGP)"), {
      target: { value: "95" },
    });
    expect(screen.getByText("最高总功耗: 110 W")).toBeInTheDocument();

    // Toggle custom fan curve off and click Apply -> activates Slot 2 (index 1) and saves all 4 slots.
    fireEvent.click(screen.getByLabelText("启用自定义风扇曲线"));
    fireEvent.click(screen.getByRole("button", { name: "应用" }));
    await waitFor(() => {
      expect(api.applyCustomProfile).toHaveBeenCalledWith(
        1,
        expect.arrayContaining([
          expect.objectContaining({
            name: "静音渲染",
            config: expect.objectContaining({
              cpu_pl1_w: 130,
              cpu_pl2_w: 130,
              gpu_base_tgp_w: 95,
              custom_fan_curve_enabled: false,
            }),
          }),
        ])
      );
    });

    // Click Reset defaults inside Fan + Power -> resets only Slot 2 (index 1).
    fireEvent.click(screen.getByRole("button", { name: "恢复默认" }));
    await waitFor(() => {
      expect(api.resetCustomProfile).toHaveBeenCalledWith(1);
    });

    // Escape returns to main panel without hiding window.
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.getByTestId("mode-grid")).toBeInTheDocument();
    expect(api.hideWindow).not.toHaveBeenCalled();
  });

  it("enforces high-temp safety floor and monotonic non-decreasing curve during drag", () => {
    const base = makeDefaultCustomProfile().cpu_fan_curve;
    // Attempting to drag 100°C node down to 10% clamps to 80% and pulls 90°C node down to 80%.
    const clamped100 = updateCurvePoint(base, 7, 10);
    expect(clamped100[7].duty_pct).toBe(80);
    expect(clamped100[6].duty_pct).toBe(80);

    // Attempting to drag 90°C node down to 20% clamps to 60%.
    const clamped90 = updateCurvePoint(base, 6, 20);
    expect(clamped90[6].duty_pct).toBe(60);
    expect(clamped90[5].duty_pct).toBe(60);

    // Dragging 50°C node up to 85% pushes 60°C and 70°C and 80°C up monotonically.
    const pushed = updateCurvePoint(base, 2, 85);
    expect(pushed.map((p) => p.duty_pct)).toEqual([15, 15, 85, 85, 85, 85, 90, 100]);
  });

  it("requires confirmation modal before switching GPU MUX, prompts for reboot, and allows graceful reboot", async () => {
    const initial = makeSnapshot();
    const afterSwitch = makeSnapshot({
      mux: {
        ...initial.mux!,
        nvram_mode: "discrete",
        boot_mode: "hybrid",
        pending_mode: "discrete",
        reboot_required: true,
        raw_0x62: 2,
      },
    });
    const api = makeMockApi(initial);
    api.getDashboard = vi
      .fn()
      .mockResolvedValueOnce(initial)
      .mockResolvedValue(afterSwitch);

    render(<App api={api} pollIntervalMs={0} />);
    expect(await screen.findByTestId("mux-grid")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /混合模式/ })).toBeDisabled();

    // Clicking Discrete opens confirmation modal (no NVRAM write yet).
    fireEvent.click(screen.getByRole("button", { name: /独显直连/ }));
    expect(screen.getByRole("dialog")).toHaveTextContent("切换至独显直连？");
    expect(api.setGpuMuxMode).not.toHaveBeenCalled();

    // Confirming writes NVRAM and opens reboot prompt modal.
    fireEvent.click(screen.getByRole("button", { name: "确认切换" }));
    await waitFor(() => {
      expect(api.setGpuMuxMode).toHaveBeenCalledWith("discrete");
    });
    expect(await screen.findByRole("dialog")).toHaveTextContent(
      "立即重启以启用独显直连？"
    );

    // Clicking "稍后手动重启" dismisses modal while keeping persistent pending bar.
    fireEvent.click(screen.getByRole("button", { name: "稍后手动重启" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.getByText(/已写入「独显直连」，重启后生效/)).toBeInTheDocument();

    // Clicking inline "立即重启" reopens confirmation and triggers rebootSystem on confirm.
    fireEvent.click(screen.getByRole("button", { name: "立即重启" }));
    expect(screen.getByRole("dialog")).toHaveTextContent(
      "立即重启以启用独显直连？"
    );
    fireEvent.click(
      screen.getAllByRole("button", { name: "立即重启" })[1]
    );
    await waitFor(() => {
      expect(api.rebootSystem).toHaveBeenCalledTimes(1);
    });
  });

  it("renders keyboard, lightbar, and EC Shield A-lid logo controls and uses in-app color picker modal", async () => {
    const snap = makeSnapshot();
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    expect(await screen.findByTestId("lighting-panel")).toBeInTheDocument();
    expect(screen.getByText("A面徽标")).toBeInTheDocument();

    // Keyboard effect -> wave switches 3rd pill to speed control and cycles speed on click.
    fireEvent.change(screen.getByLabelText("键盘灯效"), {
      target: { value: "wave" },
    });
    await waitFor(() => {
      expect(api.setKeyboardLighting).toHaveBeenCalledWith(
        expect.objectContaining({ effect: "wave", brightness: 3 })
      );
    });
    const kbSpeedBtn = screen.getByRole("button", { name: "键盘速度" });
    expect(kbSpeedBtn).toHaveTextContent("速度 中");
    fireEvent.click(kbSpeedBtn);
    await waitFor(() => {
      expect(api.setKeyboardLighting).toHaveBeenCalledWith(
        expect.objectContaining({ effect: "wave", speed: 3 })
      );
    });

    // Clicking lightbar color pill opens in-app color picker modal (no native <input type="color">).
    fireEvent.click(screen.getByRole("button", { name: "前灯带颜色" }));
    expect(screen.getByRole("dialog")).toHaveTextContent("前灯带颜色");
    fireEvent.click(screen.getByRole("button", { name: /预设颜色 正红/ }));
    await waitFor(() => {
      expect(api.setLightbarLighting).toHaveBeenCalledWith(
        expect.objectContaining({ color_hex: "#FF1E1E" })
      );
    });

    // Editing hex input updates lightbar color cleanly.
    fireEvent.change(screen.getByLabelText("十六进制颜色值"), {
      target: { value: "#ff3366" },
    });
    await waitFor(() => {
      expect(api.setLightbarLighting).toHaveBeenCalledWith(
        expect.objectContaining({ color_hex: "#FF3366" })
      );
    });
    fireEvent.click(screen.getByRole("button", { name: "完成" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    // EC Shield A-lid logo omits unsupported "wave" option and cycles brightness 75% -> 100%.
    const logoSelect = screen.getByLabelText("A面徽标灯效");
    expect(logoSelect.textContent).not.toContain("波浪");
    const logoBright = screen.getByRole("button", { name: "A面徽标亮度" });
    expect(logoBright).toHaveTextContent("75%");
    fireEvent.click(logoBright);
    await waitFor(() => {
      expect(api.setLogoLighting).toHaveBeenCalledWith(
        expect.objectContaining({ brightness: 4 })
      );
    });
  });

  it("switches factory color gamut profiles and configures OSD + idle lighting timer in More view", async () => {
    const snap = makeSnapshot();
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    // Main view shows factory color gamut buttons and switches to sRGB cleanly.
    expect(await screen.findByTestId("gamut-row")).toBeInTheDocument();
    const srgbBtn = screen.getByRole("button", { name: "sRGB" });
    fireEvent.click(srgbBtn);
    await waitFor(() => {
      expect(api.setColorGamut).toHaveBeenCalledWith("srgb");
    });

    // Navigate to More settings view -> toggle OSD and set idle auto-off to 5 minutes.
    fireEvent.click(screen.getByRole("button", { name: "更多" }));
    fireEvent.click(screen.getByRole("switch", { name: "切档浮窗提示" }));
    await waitFor(() => {
      expect(api.setPreferences).toHaveBeenCalledWith(
        true,
        false,
        true,
        false,
        0
      );
    });

    fireEvent.change(screen.getByLabelText("灯光闲置熄灭"), {
      target: { value: "5" },
    });
    await waitFor(() => {
      expect(api.setPreferences).toHaveBeenCalledWith(
        true,
        false,
        true,
        false,
        5
      );
    });
  });

  it("hides color gamut row cleanly when display has no factory ICC profiles", async () => {
    const snap = makeSnapshot({
      color_gamut: {
        supported: false,
        display_name: "",
        active: null,
        available: [],
      },
    });
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    expect(await screen.findByText("RevoLite")).toBeInTheDocument();
    expect(screen.queryByTestId("gamut-row")).not.toBeInTheDocument();
  });

  it("renders screen brightness slider above refresh rate and adjusts brightness cleanly", async () => {
    const snap = makeSnapshot();
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    const brightnessRow = await screen.findByTestId("brightness-row");
    const refreshSection = screen.getByLabelText("屏幕刷新率");
    // Brightness row appears before the Refresh Rate section in DOM order.
    expect(
      brightnessRow.compareDocumentPosition(refreshSection) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();

    const slider = screen.getByRole("slider", { name: "屏幕亮度" });
    expect(slider).toHaveValue("72");
    expect(brightnessRow).toHaveTextContent("72%");

    fireEvent.change(slider, { target: { value: "45" } });
    expect(brightnessRow).toHaveTextContent("45%");
    await waitFor(() => {
      expect(api.setDisplayBrightness).toHaveBeenCalledWith(45);
    });
  });

  it("hides brightness row cleanly when display does not expose backlight control", async () => {
    const snap = makeSnapshot({
      brightness: { supported: false, level: 0 },
    });
    const api = makeMockApi(snap);
    render(<App api={api} pollIntervalMs={0} />);

    expect(await screen.findByText("RevoLite")).toBeInTheDocument();
    expect(screen.queryByTestId("brightness-row")).not.toBeInTheDocument();
  });

  it("marks titlebar as deep Tauri drag region and deduplicates identical resizeWindow calls", async () => {
    const snap = makeSnapshot();
    const api = makeMockApi(snap);
    const scrollHeightSpy = vi
      .spyOn(HTMLElement.prototype, "scrollHeight", "get")
      .mockReturnValue(640);
    try {
      const { container } = render(<App api={api} pollIntervalMs={0} />);
      expect(await screen.findByText("RevoLite")).toBeInTheDocument();

      const header = container.querySelector("header.titlebar");
      expect(header).toHaveAttribute("data-tauri-drag-region", "deep");
      const closeBtn = screen.getByRole("button", { name: "隐藏到托盘" });
      expect(closeBtn).not.toHaveAttribute("data-tauri-drag-region");

      expect(api.resizeWindow).toHaveBeenCalledTimes(1);
      expect(api.resizeWindow).toHaveBeenCalledWith(640);

      // Re-rendering with refreshed telemetry of the same height must not call resizeWindow again.
      fireEvent.click(screen.getByRole("button", { name: "均衡" }));
      await waitFor(() => {
        expect(api.setPerformanceMode).toHaveBeenCalled();
      });
      expect(api.resizeWindow).toHaveBeenCalledTimes(1);
      // Pin toggle keeps window open on blur for screenshots/monitoring.
      const pinBtn = screen.getByRole("button", { name: "固定窗口" });
      expect(pinBtn).toHaveAttribute("aria-pressed", "false");
      fireEvent.click(pinBtn);
      expect(api.setWindowPinned).toHaveBeenCalledWith(true);
      expect(screen.getByRole("button", { name: "取消固定窗口" })).toHaveAttribute(
        "aria-pressed",
        "true"
      );
    } finally {
      scrollHeightSpy.mockRestore();
    }
  });
});
