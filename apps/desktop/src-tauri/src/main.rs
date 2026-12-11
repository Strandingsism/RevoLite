#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod tray_icon;

#[cfg(not(windows))]
fn main() {
    eprintln!("RevoLite desktop GUI targets Windows x86_64-pc-windows-msvc.");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    windows_app::run();
}

#[cfg(windows)]
mod windows_app {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use revolite_core::automation::{
        classify_power_source, load_preferences, next_physical_key_target, record_mode_selection,
        record_refresh_rate_selection, resolve_target_for_power_source, save_preferences,
        AppPreferences, AutomationTrigger, ModePreset, PhysicalKeyTarget, PowerAutomationArbiter,
        PowerSourceKind,
    };
    use revolite_core::autostart::{set_autostart as core_set_autostart, AutostartStatus};
    use revolite_core::color_gamut::{apply_color_gamut, ColorGamutId, ColorGamutState};
    use revolite_core::control::{
        apply_ac_recovery, apply_ap_exist, apply_fan_boost, apply_performance_mode, apply_reset,
        apply_usb_charge, apply_win_lock, read_hardware_toggles, HardwareToggleState,
        PerformanceMode, TurboSubmode,
    };
    use revolite_core::custom_profile::{
        apply_custom_profile as core_apply_custom_profile, default_custom_profiles,
        detect_cpu_native_tjmax_c, sanitize_custom_profiles, NamedCustomProfile,
        CUSTOM_PROFILE_SLOT_COUNT,
    };
    use revolite_core::display::{
        apply_display_brightness, apply_refresh_rate, DisplayBrightness, DisplayInfo,
    };
    use revolite_core::lighting::{
        apply_all_lights_off, apply_ec_shield_logo_lighting, apply_keyboard_lighting,
        apply_lightbar_lighting, apply_logo_lighting, resolve_lighting_capabilities,
        restore_saved_lighting, IdleLightingAction, LightingEffect, LightingHardwareCapabilities,
        LightingIdleArbiter, LogoBackendKind, ZoneLightingConfig,
    };
    use revolite_core::mux::{apply_gpu_mux_mode, inspect_gpu_mux_state, GpuMuxMode, GpuMuxState};
    use revolite_core::oem::{inspect_oem_status, resolve_data_dir, OemStatusReport};
    use revolite_core::oem_takeover::{
        execute_oem_restore, execute_oem_takeover, RestoreOptions, TakeoverOptions,
    };
    use revolite_core::platform::{probe_platform, PlatformProbeReport};
    use revolite_core::safety::{SafeEcController, WriteGuardPolicy};
    use revolite_core::spec::{ec, mask};
    use revolite_core::telemetry::{
        collect_system_status, decode_ec_mode, decode_fan_rpm, InferredMode, RawModeRegs,
        SystemStatusReport,
    };
    use revolite_core::traits::{
        AutostartManager, BrightnessManager, ColorGamutManager, CpuTelemetryReader, DisplayManager,
        EcBus, HidLightingTransport, SystemIdentity,
    };
    use revolite_core::tray_state::{
        clamp_window_position, compute_tray_popup_position, TrayPopupState, TrayToggleAction,
    };
    use revolite_core::win32::{
        hide_overlay_window, query_user_idle_ms, request_graceful_reboot, send_system_notification,
        show_overlay_no_activate, wait_for_desktop_shell_ready, AcpiEcBus, HardwareHotkeyEvent,
        Win32AutostartManager, Win32BrightnessManager, Win32ColorGamutManager, Win32CpuTelemetry,
        Win32DisplayManager, Win32GpuTelemetry, Win32HidLightingTransport, Win32IdentityReader,
        Win32NvramReader, Win32OemController, Win32ProcessScanner, Win32ServiceInspector,
        WmiHotkeyWatcher, WmiMulongTransport,
    };
    use serde::Serialize;
    use tauri::image::Image;
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewWindow, WindowEvent};

    use crate::tray_icon::{render_tray_rgba, TrayVisualMode};

    const TRAY_ID: &str = "revolite-tray";
    const STATE_CHANGED_EVENT: &str = "revolite://state-changed";
    const OSD_SHOW_EVENT: &str = "revolite://osd-show";

    #[derive(Clone, Serialize)]
    struct OsdPayload {
        kind: String,
        title: String,
        subtitle: String,
        accent: String,
    }

    #[derive(Serialize)]
    struct PlatformProbeSummary {
        identity: SystemIdentity,
        write_admitted: bool,
        admission_reasons: Vec<String>,
        turbo_submode_supported: bool,
        matched_profile: Option<String>,
        cpu_native_tjmax_c: u8,
    }

    impl From<&PlatformProbeReport> for PlatformProbeSummary {
        fn from(r: &PlatformProbeReport) -> Self {
            Self {
                cpu_native_tjmax_c: detect_cpu_native_tjmax_c(
                    &r.identity.cpu_brand,
                    &r.identity.system_family,
                ),
                identity: r.identity.clone(),
                write_admitted: r.write_admitted,
                admission_reasons: r.admission_reasons.clone(),
                turbo_submode_supported: r.wmi.turbo_submode_supported,
                matched_profile: r.matched_profile.clone(),
            }
        }
    }

    #[derive(Serialize)]
    struct DashboardSnapshot {
        probe: PlatformProbeSummary,
        status: SystemStatusReport,
        oem: OemStatusReport,
        display: Option<DisplayInfo>,
        brightness: Option<DisplayBrightness>,
        color_gamut: Option<ColorGamutState>,
        autostart: AutostartStatus,
        toggles: Option<HardwareToggleState>,
        mux: Option<GpuMuxState>,
        lighting_caps: LightingHardwareCapabilities,
        preferences: AppPreferences,
        power_source: PowerSourceKind,
    }

    #[derive(Serialize)]
    struct ActionFeedback {
        ok: bool,
        message: String,
    }

    #[derive(Default)]
    struct TrayVisualCache {
        last_icon_key: Option<(TrayVisualMode, bool)>,
        last_tooltip: String,
    }

    struct EcVisualState {
        visual: TrayVisualMode,
        fan_boost: bool,
        preset: Option<ModePreset>,
        inferred: InferredMode,
        turbo_submode_bit0: bool,
        tooltip: String,
    }

    #[derive(Default)]
    struct MainWindowPositionState {
        user_position: Option<PhysicalPosition<i32>>,
        last_programmatic_pos: Option<PhysicalPosition<i32>>,
        suppress_moved_until: Option<Instant>,
    }

    struct Backend {
        ec_bus: AcpiEcBus,
        wmi: WmiMulongTransport,
        cpu: Win32CpuTelemetry,
        brightness: Win32BrightnessManager,
        probe_cache: Mutex<Option<PlatformProbeReport>>,
        mux_boot_mode: Mutex<Option<GpuMuxMode>>,
        mux_cache: Mutex<Option<GpuMuxState>>,
        lighting_caps_cache: Mutex<Option<LightingHardwareCapabilities>>,
        color_gamut_cache: Mutex<Option<ColorGamutState>>,
        battery_dimmed_lights: AtomicBool,
        startup_lights_applied: AtomicBool,
        idle_arbiter: Mutex<LightingIdleArbiter>,
        osd_seq: Arc<AtomicU64>,
        tray_state: Mutex<TrayPopupState>,
        window_pos: Mutex<MainWindowPositionState>,
        prefs: Mutex<AppPreferences>,
        tray_visual: Mutex<TrayVisualCache>,
        hotkey_lock: Mutex<Option<Instant>>,
        stop_bg: AtomicBool,
    }

    impl Backend {
        fn new() -> Self {
            let data_dir = resolve_data_dir();
            let prefs = load_preferences(&data_dir);
            Self {
                ec_bus: AcpiEcBus::open_read_write(),
                wmi: WmiMulongTransport::new_read_write(),
                cpu: Win32CpuTelemetry::new(),
                brightness: Win32BrightnessManager::new(),
                probe_cache: Mutex::new(None),
                mux_boot_mode: Mutex::new(None),
                mux_cache: Mutex::new(None),
                lighting_caps_cache: Mutex::new(None),
                color_gamut_cache: Mutex::new(None),
                battery_dimmed_lights: AtomicBool::new(false),
                startup_lights_applied: AtomicBool::new(false),
                idle_arbiter: Mutex::new(LightingIdleArbiter::new()),
                osd_seq: Arc::new(AtomicU64::new(0)),
                tray_state: Mutex::new(TrayPopupState::default()),
                window_pos: Mutex::new(MainWindowPositionState::default()),
                prefs: Mutex::new(prefs),
                tray_visual: Mutex::new(TrayVisualCache::default()),
                hotkey_lock: Mutex::new(None),
                stop_bg: AtomicBool::new(false),
            }
        }

        fn saved_user_position(&self) -> Option<PhysicalPosition<i32>> {
            self.window_pos
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .user_position
        }

        fn set_main_position_programmatic(
            &self,
            window: &WebviewWindow,
            pos: PhysicalPosition<i32>,
        ) {
            {
                let mut st = self.window_pos.lock().unwrap_or_else(|e| e.into_inner());
                st.last_programmatic_pos = Some(pos);
                st.suppress_moved_until = Some(Instant::now() + Duration::from_millis(150));
            }
            let _ = window.set_position(pos);
        }

        fn on_main_window_moved(&self, pos: PhysicalPosition<i32>) {
            // Ignore Win32 minimized/offscreen sentinel coordinates (-32000, -32000).
            if pos.x <= -30000 || pos.y <= -30000 {
                return;
            }
            let mut st = self.window_pos.lock().unwrap_or_else(|e| e.into_inner());
            if st.last_programmatic_pos == Some(pos) {
                return;
            }
            if let Some(until) = st.suppress_moved_until {
                if Instant::now() < until {
                    return;
                }
            }
            st.user_position = Some(pos);
        }

        fn current_color_gamut(&self, force_refresh: bool) -> Option<ColorGamutState> {
            let mut cache = self
                .color_gamut_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !force_refresh {
                if let Some(ref cached) = *cache {
                    return Some(cached.clone());
                }
            }
            let queried = Win32ColorGamutManager.query_color_gamut().ok();
            *cache = queried.clone();
            queried
        }

        fn turn_off_all_lights_guarded(&self) -> bool {
            let caps = self.current_lighting_caps(false);
            let hid_ok = apply_all_lights_off(&Win32HidLightingTransport, &caps).is_ok();
            let ec_logo_ok = if caps.logo_backend == LogoBackendKind::EcShield {
                let probe = self.current_probe(false);
                let oem_ok = inspect_oem_status(&Win32ProcessScanner, &Win32ServiceInspector)
                    .map(|o| !o.write_blocked_by_conflict)
                    .unwrap_or(false);
                if probe.write_admitted && oem_ok {
                    let off_logo = ZoneLightingConfig {
                        effect: LightingEffect::Off,
                        brightness: 0,
                        speed: 2,
                        color_hex: "#000000".to_string(),
                    };
                    self.apply_logo_auto(&caps, &off_logo).is_ok()
                } else {
                    false
                }
            } else {
                false
            };
            hid_ok || ec_logo_ok
        }

        fn ensure_ap_exist_guarded(&self) -> bool {
            if let Ok(raw) = self.ec_bus.read_byte(ec::ADDR_AP_OEM_BYTE) {
                if (raw & mask::AP_EXIST_BIT) != 0 {
                    return true;
                }
            }
            let probe = self.current_probe(false);
            if !probe.write_admitted {
                return false;
            }
            let ctrl = SafeEcController::new(
                &self.ec_bus,
                &self.wmi,
                &Win32ProcessScanner,
                &Win32ServiceInspector,
            );
            apply_ap_exist(&ctrl, &probe, WriteGuardPolicy::default(), false, true).is_ok()
        }

        fn release_ap_exist_guarded(&self) {
            let probe = self.current_probe(false);
            if !probe.write_admitted {
                return;
            }
            let ctrl = SafeEcController::new(
                &self.ec_bus,
                &self.wmi,
                &Win32ProcessScanner,
                &Win32ServiceInspector,
            );
            let _ = apply_ap_exist(&ctrl, &probe, WriteGuardPolicy::default(), false, false);
        }

        fn apply_early_startup_hardware(&self) {
            // EC (\\.\ACPIDriver) and USB HID controllers are ready independently of Explorer/WebView2.
            // Assert APExist and apply saved lighting immediately so lights switch off/restore in ~0.2s
            // instead of waiting behind desktop-shell and tray settle delays.
            let _ = self.ensure_ap_exist_guarded();
            let lighting_prefs = self
                .prefs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .lighting
                .clone();
            let source = self.current_power_source();
            if source == PowerSourceKind::Battery && lighting_prefs.dim_on_battery {
                if self.turn_off_all_lights_guarded() {
                    self.battery_dimmed_lights.store(true, Ordering::SeqCst);
                    self.startup_lights_applied.store(true, Ordering::SeqCst);
                    self.idle_arbiter
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .notify_manual_lighting_change();
                }
            } else if lighting_prefs.user_configured && self.restore_all_lights_guarded(true) {
                self.startup_lights_applied.store(true, Ordering::SeqCst);
                self.idle_arbiter
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .notify_manual_lighting_change();
            }
        }

        fn restore_all_lights_guarded(&self, force_refresh_caps: bool) -> bool {
            let caps = self.current_lighting_caps(force_refresh_caps);
            let lighting_prefs = self
                .prefs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .lighting
                .clone();
            let mut hid_ok =
                restore_saved_lighting(&Win32HidLightingTransport, &caps, &lighting_prefs).is_ok();
            if !hid_ok
                && force_refresh_caps
                && (caps.keyboard_rgb_supported || caps.lightbar_supported)
            {
                // USB HID lighting controllers can briefly NACK right after cold boot or wake.
                thread::sleep(Duration::from_millis(300));
                let refreshed = self.current_lighting_caps(true);
                hid_ok =
                    restore_saved_lighting(&Win32HidLightingTransport, &refreshed, &lighting_prefs)
                        .is_ok();
            }
            let ec_logo_ok = if caps.logo_backend == LogoBackendKind::EcShield {
                let probe = self.current_probe(false);
                let oem_ok = inspect_oem_status(&Win32ProcessScanner, &Win32ServiceInspector)
                    .map(|o| !o.write_blocked_by_conflict)
                    .unwrap_or(false);
                if probe.write_admitted && oem_ok {
                    self.apply_logo_auto(&caps, &lighting_prefs.logo).is_ok()
                } else {
                    false
                }
            } else {
                false
            };
            hid_ok || ec_logo_ok
        }

        fn poll_idle_lighting(&self) {
            let (idle_minutes, lighting_prefs) = {
                let p = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
                (p.lighting.idle_off_minutes, p.lighting.clone())
            };
            let is_dimmed = self
                .idle_arbiter
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_idle_dimmed();
            if idle_minutes == 0 && !is_dimmed {
                return;
            }
            let Some(idle_ms) = query_user_idle_ms() else {
                return;
            };
            let battery_dimmed = self.battery_dimmed_lights.load(Ordering::SeqCst);
            let caps = self.current_lighting_caps(false);
            let has_active = lighting_prefs.any_zone_active(&caps);
            let action = self
                .idle_arbiter
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .evaluate(idle_ms, idle_minutes, battery_dimmed, has_active);
            match action {
                IdleLightingAction::None => {}
                IdleLightingAction::TurnOffForIdle => {
                    let _ = self.turn_off_all_lights_guarded();
                }
                IdleLightingAction::RestoreFromIdle => {
                    let _ = self.restore_all_lights_guarded(false);
                }
            }
        }

        fn suppress_blur_hide(&self, duration: Duration) {
            self.tray_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .suppress_blur_for(Instant::now(), duration);
        }

        fn restore_main_focus_if_visible(&self, app: &AppHandle) {
            let should_focus = self
                .tray_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_visible();
            if !should_focus {
                return;
            }
            if let Some(win) = app.get_webview_window("main") {
                if win.is_visible().unwrap_or(false) && !win.is_focused().unwrap_or(true) {
                    let _ = win.set_focus();
                }
            }
        }

        fn show_osd(
            &self,
            app: &AppHandle,
            kind: &str,
            title: impl Into<String>,
            subtitle: impl Into<String>,
            accent: &str,
        ) {
            let enabled = self
                .prefs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .osd_enabled;
            if !enabled {
                return;
            }
            let Some(osd) = app.get_webview_window("osd") else {
                return;
            };

            self.suppress_blur_hide(Duration::from_millis(600));

            let payload = OsdPayload {
                kind: kind.to_string(),
                title: title.into(),
                subtitle: subtitle.into(),
                accent: accent.to_string(),
            };
            let seq = self.osd_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = app.emit_to("osd", OSD_SHOW_EVENT, &payload);

            // Position horizontally centered near bottom of primary monitor work area.
            let target_pos = if let (Some(mon), Ok(win_size)) = (
                osd.primary_monitor()
                    .ok()
                    .flatten()
                    .or_else(|| osd.current_monitor().ok().flatten()),
                osd.outer_size(),
            ) {
                let area = mon.work_area();
                let bottom_margin = (40.0 * mon.scale_factor()).round() as i32;
                let x = area.position.x + ((area.size.width as i32 - win_size.width as i32) / 2);
                let y = area.position.y + area.size.height as i32
                    - win_size.height as i32
                    - bottom_margin;
                Some((x, y))
            } else {
                None
            };

            let hwnd_raw = osd.hwnd().map(|h| h.0 as isize).unwrap_or(0);
            if hwnd_raw != 0 {
                let (x, y) = target_pos
                    .unwrap_or_else(|| osd.outer_position().map(|p| (p.x, p.y)).unwrap_or((0, 0)));
                let _ = app.run_on_main_thread(move || {
                    show_overlay_no_activate(hwnd_raw, x, y);
                });
            } else {
                if let Some((x, y)) = target_pos {
                    let _ = osd.set_position(PhysicalPosition::new(x, y));
                }
                let _ = osd.show();
            }

            let seq_ref = Arc::clone(&self.osd_seq);
            let app_for_hide = app.clone();
            let osd_handle = osd.clone();
            let _ = thread::Builder::new()
                .name("revolite-osd-hide".to_string())
                .spawn(move || {
                    thread::sleep(Duration::from_millis(1450));
                    if seq_ref.load(Ordering::SeqCst) == seq {
                        if hwnd_raw != 0 {
                            let _ = app_for_hide.run_on_main_thread(move || {
                                hide_overlay_window(hwnd_raw);
                            });
                        } else {
                            let _ = osd_handle.hide();
                        }
                    }
                });
        }

        fn current_mux(&self, probe: &PlatformProbeReport, force_refresh: bool) -> GpuMuxState {
            let mut cache = self.mux_cache.lock().unwrap_or_else(|e| e.into_inner());
            if !force_refresh {
                if let Some(ref cached) = *cache {
                    return cached.clone();
                }
            }
            let boot_override = *self.mux_boot_mode.lock().unwrap_or_else(|e| e.into_inner());
            let state = inspect_gpu_mux_state(&Win32NvramReader, &self.wmi, probe, boot_override);
            if boot_override.is_none() && state.nvram_mode != GpuMuxMode::Unknown {
                *self.mux_boot_mode.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(state.nvram_mode);
            }
            *cache = Some(state.clone());
            state
        }

        fn current_lighting_caps(&self, force_refresh: bool) -> LightingHardwareCapabilities {
            let mut cache = self
                .lighting_caps_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !force_refresh {
                if let Some(ref cached) = *cache {
                    return cached.clone();
                }
            }
            let probe = self.current_probe(false);
            let raw_caps = Win32HidLightingTransport.probe_capabilities();
            let caps = resolve_lighting_capabilities(raw_caps, &probe, &self.ec_bus);
            *cache = Some(caps.clone());
            caps
        }

        fn apply_logo_auto(
            &self,
            caps: &LightingHardwareCapabilities,
            cfg: &ZoneLightingConfig,
        ) -> Result<ZoneLightingConfig, String> {
            match caps.logo_backend {
                LogoBackendKind::EcShield => {
                    let probe = self.current_probe(false);
                    let ctrl = SafeEcController::new(
                        &self.ec_bus,
                        &self.wmi,
                        &Win32ProcessScanner,
                        &Win32ServiceInspector,
                    );
                    let safe = apply_ec_shield_logo_lighting(
                        &ctrl,
                        &probe,
                        WriteGuardPolicy::default(),
                        false,
                        cfg,
                    )
                    .map_err(|e| e.to_string())?;
                    self.tray_state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .mark_ec_write(Instant::now());
                    Ok(safe)
                }
                LogoBackendKind::Usb7001 => {
                    apply_logo_lighting(&Win32HidLightingTransport, cfg).map_err(|e| e.to_string())
                }
                LogoBackendKind::None => Err("当前机型未检测到可控的 A 面徽标".to_string()),
            }
        }

        fn current_probe(&self, force_refresh: bool) -> PlatformProbeReport {
            let mut guard = self.probe_cache.lock().unwrap_or_else(|e| e.into_inner());
            if !force_refresh {
                if let Some(ref cached) = *guard {
                    if cached.write_admitted {
                        return cached.clone();
                    }
                }
            }
            let report = probe_platform(
                &self.ec_bus,
                &self.wmi,
                &Win32NvramReader,
                &Win32IdentityReader,
            );
            *guard = Some(report.clone());
            report
        }

        fn current_power_source(&self) -> PowerSourceKind {
            let ec_pwr = if self.ec_bus.is_available() {
                self.ec_bus.read_byte(ec::ADDR_POWER_STATUS).ok()
            } else {
                None
            };
            let os_ac = self.cpu.sample_os_power().ok().and_then(|p| p.ac_online);
            classify_power_source(ec_pwr, os_ac)
        }

        fn read_ec_visual_state(&self) -> Option<EcVisualState> {
            if !self.ec_bus.is_available() {
                return None;
            }
            let probe = self.current_probe(false);
            let addrs = [
                ec::ADDR_MODE_INDEX,
                ec::ADDR_TRIGGER_BYTE,
                ec::ADDR_STATUS_BYTE,
                ec::ADDR_FAN_BOOST_CLAMP,
                ec::ADDR_TURBO_TRIGGER,
                ec::ADDR_OFFICE_PL2_OR_TURBO_SUBMODE,
                ec::ADDR_CUSTOM_MODE,
                ec::ADDR_AP_OEM_BYTE,
                ec::ADDR_LIVE_TEMP_1,
                ec::ADDR_MAIN_FAN_RPM_B1,
                ec::ADDR_MAIN_FAN_RPM_B2,
            ];
            let vals = self.ec_bus.read_bytes(&addrs).ok()?;
            if vals.len() != addrs.len() {
                return None;
            }
            let ec_mode = decode_ec_mode(RawModeRegs {
                mode_index: vals[0],
                trigger_byte: vals[1],
                status_byte: vals[2],
                fan_boost_clamp: vals[3],
                turbo_trigger: vals[4],
                turbo_submode_byte: vals[5],
                custom_mode: vals[6],
                ap_oem_byte: vals[7],
            });
            let visual = TrayVisualMode::from_ec(
                ec_mode.inferred_mode,
                ec_mode.turbo_submode_bit0,
                probe.wmi.turbo_submode_supported,
            );
            let fan_boost = ec_mode.fan_boost_clamp || ec_mode.fan_boost_status;
            let preset = ModePreset::from_ec_mode(
                ec_mode.inferred_mode,
                ec_mode.turbo_submode_bit0,
                probe.wmi.turbo_submode_supported,
            );

            let cpu_temp = vals[8];
            let fan = decode_fan_rpm(vals[9], vals[10]);
            let mut tip = if visual == TrayVisualMode::Custom {
                let active_name = self
                    .prefs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .active_custom_profile()
                    .name;
                format!("RevoLite — 自定义 ({active_name})")
            } else {
                format!("RevoLite — {}", visual.label_zh())
            };
            if fan_boost {
                tip.push_str(" (强冷)");
            }
            if (20..=115).contains(&cpu_temp) {
                tip.push_str(&format!(" · CPU {cpu_temp}°C"));
            }
            if fan.valid {
                tip.push_str(&format!(" · {} RPM", fan.rpm));
            }
            Some(EcVisualState {
                visual,
                fan_boost,
                preset,
                inferred: ec_mode.inferred_mode,
                turbo_submode_bit0: ec_mode.turbo_submode_bit0,
                tooltip: tip,
            })
        }

        fn sync_tray_visual(&self, app: &AppHandle) {
            let Some(state) = self.read_ec_visual_state() else {
                return;
            };
            let Some(tray) = app.tray_by_id(TRAY_ID) else {
                return;
            };
            let mut cache = self.tray_visual.lock().unwrap_or_else(|e| e.into_inner());
            let key = (state.visual, state.fan_boost);
            if cache.last_icon_key != Some(key) {
                let rgba = render_tray_rgba(state.visual, state.fan_boost);
                let _ = tray.set_icon(Some(Image::new_owned(rgba, 32, 32)));
                cache.last_icon_key = Some(key);
            }
            if cache.last_tooltip != state.tooltip {
                let _ = tray.set_tooltip(Some(&state.tooltip));
                cache.last_tooltip = state.tooltip;
            }
        }

        fn snapshot(&self) -> Result<DashboardSnapshot, String> {
            let probe = self.current_probe(false);
            let status = collect_system_status(&self.ec_bus, &self.cpu, &Win32GpuTelemetry);
            let oem = inspect_oem_status(&Win32ProcessScanner, &Win32ServiceInspector)
                .map_err(|e| e.to_string())?;
            let display = Win32DisplayManager.query_primary_display().ok();
            let brightness = self.brightness.query_brightness().ok();
            let color_gamut = self.current_color_gamut(false);
            let autostart = Win32AutostartManager
                .query_autostart()
                .unwrap_or(AutostartStatus {
                    task_name: revolite_core::autostart::AUTOSTART_TASK_NAME.to_string(),
                    enabled: false,
                    executable_path: None,
                });
            let toggles = read_hardware_toggles(&self.ec_bus, &probe);
            let mux = Some(self.current_mux(&probe, false));
            let lighting_caps = self.current_lighting_caps(false);
            let preferences = self.prefs.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let power_source = classify_power_source(
                status.power.ec_power_status_raw,
                status.power.os_power.ac_online,
            );

            Ok(DashboardSnapshot {
                probe: PlatformProbeSummary::from(&probe),
                status,
                oem,
                display,
                brightness,
                color_gamut,
                autostart,
                toggles,
                mux,
                lighting_caps,
                preferences,
                power_source,
            })
        }

        fn apply_mode(
            &self,
            mode: PerformanceMode,
            submode: Option<TurboSubmode>,
            record_to_prefs: bool,
        ) -> Result<ActionFeedback, String> {
            let probe = self.current_probe(false);
            let ctrl = SafeEcController::new(
                &self.ec_bus,
                &self.wmi,
                &Win32ProcessScanner,
                &Win32ServiceInspector,
            );
            let _rep = apply_performance_mode(
                &ctrl,
                &probe,
                WriteGuardPolicy::default(),
                false,
                mode,
                submode,
            )
            .map_err(|e| e.to_string())?;
            self.tray_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .mark_ec_write(Instant::now());

            if record_to_prefs {
                let source = self.current_power_source();
                let mut prefs = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
                if record_mode_selection(&mut prefs, source, ModePreset { mode, submode }) {
                    let _ = save_preferences(&resolve_data_dir(), &prefs);
                }
            }

            let label = match (mode, submode) {
                (PerformanceMode::Office, _) => "办公模式",
                (PerformanceMode::Balance, _) => "均衡模式",
                (PerformanceMode::Turbo, Some(TurboSubmode::Silent)) => "静音狂暴",
                (PerformanceMode::Turbo, Some(TurboSubmode::Extreme)) => "高能狂暴",
                (PerformanceMode::Turbo, None) => "狂暴模式",
            };
            Ok(ActionFeedback {
                ok: true,
                message: format!("已切换至{label}"),
            })
        }

        fn apply_boost(&self, enable: bool) -> Result<ActionFeedback, String> {
            let probe = self.current_probe(false);
            let ctrl = SafeEcController::new(
                &self.ec_bus,
                &self.wmi,
                &Win32ProcessScanner,
                &Win32ServiceInspector,
            );
            apply_fan_boost(&ctrl, &probe, WriteGuardPolicy::default(), false, enable)
                .map_err(|e| e.to_string())?;
            self.tray_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .mark_ec_write(Instant::now());
            Ok(ActionFeedback {
                ok: true,
                message: if enable {
                    "已开启强冷散热".to_string()
                } else {
                    "已关闭强冷，恢复自动温控".to_string()
                },
            })
        }

        fn apply_custom_slot(
            &self,
            slot: usize,
            incoming_profiles: Option<&[NamedCustomProfile]>,
            record_to_prefs: bool,
        ) -> Result<ActionFeedback, String> {
            let slot_idx = slot.min(CUSTOM_PROFILE_SLOT_COUNT - 1);
            let mut slots = match incoming_profiles {
                Some(raw) => sanitize_custom_profiles(raw),
                None => {
                    let prefs = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
                    sanitize_custom_profiles(&prefs.custom_profiles)
                }
            };
            let target = slots[slot_idx].clone();

            let probe = self.current_probe(false);
            let boost_active = self
                .ec_bus
                .read_byte(ec::ADDR_FAN_BOOST_CLAMP)
                .map(|b| (b & mask::FAN_BOOST_CLAMP_BIT) != 0)
                .unwrap_or(false);
            let ctrl = SafeEcController::new(
                &self.ec_bus,
                &self.wmi,
                &Win32ProcessScanner,
                &Win32ServiceInspector,
            );
            let (safe, _rep) = core_apply_custom_profile(
                &ctrl,
                &probe,
                WriteGuardPolicy::default(),
                false,
                &target.config,
            )
            .map_err(|e| e.to_string())?;
            self.tray_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .mark_ec_write(Instant::now());

            slots[slot_idx].config = safe.clone();

            if record_to_prefs {
                let source = self.current_power_source();
                let mut prefs = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
                prefs.custom_profiles = slots;
                prefs.active_custom_slot = slot_idx;
                if source == PowerSourceKind::AcFull {
                    prefs.custom_active_on_ac = true;
                }
                let _ = save_preferences(&resolve_data_dir(), &prefs);
            }

            let message = if boost_active && safe.custom_fan_curve_enabled {
                format!("已应用「{}」（强冷运行中，暂保持全速风扇）", target.name)
            } else if safe.custom_fan_curve_enabled {
                format!("已切换至自定义模式（{}）", target.name)
            } else {
                format!("已应用「{}」（自动温控风扇）", target.name)
            };
            Ok(ActionFeedback { ok: true, message })
        }

        fn apply_active_custom_slot(
            &self,
            record_to_prefs: bool,
        ) -> Result<ActionFeedback, String> {
            let slot = self
                .prefs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .active_custom_slot;
            self.apply_custom_slot(slot, None, record_to_prefs)
        }

        fn apply_reset_defaults(&self) -> Result<ActionFeedback, String> {
            let probe = self.current_probe(false);
            let ctrl = SafeEcController::new(
                &self.ec_bus,
                &self.wmi,
                &Win32ProcessScanner,
                &Win32ServiceInspector,
            );
            apply_reset(&ctrl, &probe, WriteGuardPolicy::default(), false)
                .map_err(|e| e.to_string())?;
            self.tray_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .mark_ec_write(Instant::now());

            let source = self.current_power_source();
            let mut prefs = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
            if record_mode_selection(
                &mut prefs,
                source,
                ModePreset {
                    mode: PerformanceMode::Balance,
                    submode: None,
                },
            ) {
                let _ = save_preferences(&resolve_data_dir(), &prefs);
            }

            Ok(ActionFeedback {
                ok: true,
                message: "已恢复默认（均衡模式 + 自动风扇）".to_string(),
            })
        }

        fn apply_win_lock_toggle(&self, enable: bool) -> Result<ActionFeedback, String> {
            let probe = self.current_probe(false);
            let ctrl = SafeEcController::new(
                &self.ec_bus,
                &self.wmi,
                &Win32ProcessScanner,
                &Win32ServiceInspector,
            );
            apply_win_lock(&ctrl, &probe, WriteGuardPolicy::default(), false, enable)
                .map_err(|e| e.to_string())?;
            Ok(ActionFeedback {
                ok: true,
                message: if enable {
                    "已锁定 Windows 键".to_string()
                } else {
                    "已解锁 Windows 键".to_string()
                },
            })
        }

        fn apply_usb_charge_toggle(&self, enable: bool) -> Result<ActionFeedback, String> {
            let probe = self.current_probe(false);
            let ctrl = SafeEcController::new(
                &self.ec_bus,
                &self.wmi,
                &Win32ProcessScanner,
                &Win32ServiceInspector,
            );
            apply_usb_charge(&ctrl, &probe, WriteGuardPolicy::default(), false, enable)
                .map_err(|e| e.to_string())?;
            Ok(ActionFeedback {
                ok: true,
                message: if enable {
                    "已开启关机 USB 供电".to_string()
                } else {
                    "已关闭关机 USB 供电".to_string()
                },
            })
        }

        fn apply_ac_recovery_toggle(&self, enable: bool) -> Result<ActionFeedback, String> {
            let probe = self.current_probe(false);
            let ctrl = SafeEcController::new(
                &self.ec_bus,
                &self.wmi,
                &Win32ProcessScanner,
                &Win32ServiceInspector,
            );
            apply_ac_recovery(&ctrl, &probe, WriteGuardPolicy::default(), false, enable)
                .map_err(|e| e.to_string())?;
            Ok(ActionFeedback {
                ok: true,
                message: if enable {
                    "已开启通电自动开机".to_string()
                } else {
                    "已关闭通电自动开机".to_string()
                },
            })
        }

        fn handle_automation_trigger(&self, app: &AppHandle, trigger: AutomationTrigger) {
            let source = match trigger {
                AutomationTrigger::StartupRestore(s)
                | AutomationTrigger::PowerSourceChanged(s)
                | AutomationTrigger::SystemWake(s) => s,
            };
            let prefs = self.prefs.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if !prefs.auto_power_switch && !prefs.lighting.dim_on_battery {
                return;
            }
            let display = Win32DisplayManager.query_primary_display().ok();
            let target = resolve_target_for_power_source(&prefs, source, display.as_ref());

            let probe = self.current_probe(false);
            let oem_ok = inspect_oem_status(&Win32ProcessScanner, &Win32ServiceInspector)
                .map(|o| !o.write_blocked_by_conflict)
                .unwrap_or(false);

            let mut changed_desc = Vec::new();
            let is_boot_or_wake = matches!(
                trigger,
                AutomationTrigger::StartupRestore(_) | AutomationTrigger::SystemWake(_)
            );

            // Assert APExist=1 on cold boot and sleep wake so EC delegates the physical
            // mode key (WMI 0xB0) to RevoLite's full 5-mode cycle instead of autonomously
            // stepping through only its 3 built-in ROM modes.
            if is_boot_or_wake && probe.write_admitted && oem_ok {
                let _ = self.ensure_ap_exist_guarded();
            }

            if prefs.auto_power_switch && probe.write_admitted && oem_ok {
                let visual_state = self.read_ec_visual_state();
                let current_visual = visual_state.as_ref().map(|s| s.visual);
                let current_preset = visual_state.as_ref().and_then(|s| s.preset);

                if source == PowerSourceKind::AcFull && prefs.custom_active_on_ac {
                    let should_apply = current_visual != Some(TrayVisualMode::Custom)
                        || matches!(trigger, AutomationTrigger::SystemWake(_));
                    if should_apply && self.apply_active_custom_slot(false).is_ok() {
                        let active = prefs.active_custom_profile();
                        changed_desc.push(format!("自定义 ({})", active.name));
                    }
                } else {
                    let target_submode = if probe.wmi.turbo_submode_supported {
                        target.mode.submode
                    } else {
                        None
                    };
                    let target_preset = ModePreset {
                        mode: target.mode.mode,
                        submode: target_submode,
                    };
                    if current_preset != Some(target_preset)
                        && self
                            .apply_mode(target_preset.mode, target_preset.submode, false)
                            .is_ok()
                    {
                        let label = match (target_preset.mode, target_preset.submode) {
                            (PerformanceMode::Office, _) => "办公模式",
                            (PerformanceMode::Balance, _) => "均衡模式",
                            (PerformanceMode::Turbo, Some(TurboSubmode::Silent)) => "静音狂暴",
                            (PerformanceMode::Turbo, Some(TurboSubmode::Extreme)) => "高能狂暴",
                            (PerformanceMode::Turbo, None) => "狂暴模式",
                        };
                        changed_desc.push(label.to_string());
                    }
                }
            }

            if prefs.auto_power_switch {
                if let (Some(disp), Some(target_hz)) = (display, target.target_hz) {
                    if disp.current_hz != target_hz
                        && apply_refresh_rate(&Win32DisplayManager, target_hz).is_ok()
                    {
                        changed_desc.push(format!("{target_hz}Hz"));
                    }
                }
            }

            let skip_startup_lights = matches!(trigger, AutomationTrigger::StartupRestore(_))
                && self.startup_lights_applied.load(Ordering::SeqCst);
            if skip_startup_lights {
                // Early startup worker already applied saved/battery lighting cleanly.
            } else if source == PowerSourceKind::Battery && prefs.lighting.dim_on_battery {
                let caps = self.current_lighting_caps(is_boot_or_wake);
                let any_light =
                    caps.keyboard_rgb_supported || caps.lightbar_supported || caps.logo_supported;
                if any_light {
                    let should_dim =
                        !self.battery_dimmed_lights.load(Ordering::SeqCst) || is_boot_or_wake;
                    if should_dim && self.turn_off_all_lights_guarded() {
                        self.battery_dimmed_lights.store(true, Ordering::SeqCst);
                        self.idle_arbiter
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .notify_manual_lighting_change();
                        changed_desc.push("关闭灯光".to_string());
                    }
                }
            } else {
                let was_dimmed = self.battery_dimmed_lights.swap(false, Ordering::SeqCst);
                // Re-apply persisted 3-zone lighting after cold boot or sleep wake
                // (BIOS/ITE firmware resets RGB zones to factory-on across power cycles),
                // as well as when reconnecting AC after battery auto-dim.
                let should_restore =
                    was_dimmed || (prefs.lighting.user_configured && is_boot_or_wake);
                if should_restore {
                    let restored = self.restore_all_lights_guarded(is_boot_or_wake);
                    if restored {
                        self.idle_arbiter
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .notify_manual_lighting_change();
                        if was_dimmed {
                            changed_desc.push("恢复灯光".to_string());
                        }
                    }
                }
            }

            self.sync_tray_visual(app);
            if !changed_desc.is_empty() {
                let _ = app.emit(STATE_CHANGED_EVENT, ());
                if !matches!(trigger, AutomationTrigger::StartupRestore(_)) {
                    let prefix = match source {
                        PowerSourceKind::AcFull => "电源供电",
                        PowerSourceKind::TypeCPd => "Type-C 供电",
                        PowerSourceKind::Battery => "电池供电",
                    };
                    let accent = match source {
                        PowerSourceKind::AcFull => "balance",
                        PowerSourceKind::TypeCPd => "silent_turbo",
                        PowerSourceKind::Battery => "office",
                    };
                    self.show_osd(app, "power", prefix, changed_desc.join(" · "), accent);
                    if prefs.notify_on_background_switch {
                        send_system_notification(
                            "RevoLite 自动切换".to_string(),
                            format!("{prefix}：{}", changed_desc.join(" · ")),
                        );
                    }
                }
            }
        }
    }

    struct AppState {
        backend: Arc<Backend>,
        _hotkey_watcher: WmiHotkeyWatcher,
    }

    fn monitor_for_position(
        window: &WebviewWindow,
        pos: PhysicalPosition<i32>,
        win_w: i32,
    ) -> Option<tauri::Monitor> {
        let probe_x = pos.x + (win_w / 2);
        let probe_y = pos.y + 20;
        if let Ok(monitors) = window.available_monitors() {
            if let Some(found) = monitors.into_iter().find(|m| {
                let a = m.work_area();
                probe_x >= a.position.x
                    && probe_x < a.position.x + a.size.width as i32
                    && probe_y >= a.position.y
                    && probe_y < a.position.y + a.size.height as i32
            }) {
                return Some(found);
            }
        }
        window
            .current_monitor()
            .ok()
            .flatten()
            .or_else(|| window.primary_monitor().ok().flatten())
    }

    fn monitor_max_logical_height(window: &WebviewWindow) -> Option<u32> {
        let mon = window
            .current_monitor()
            .ok()
            .flatten()
            .or_else(|| window.primary_monitor().ok().flatten())?;
        let scale = mon.scale_factor().max(0.5);
        let work_logical_h = (mon.work_area().size.height as f64 / scale).floor() as u32;
        Some(work_logical_h.saturating_sub(24).clamp(480, 920))
    }

    fn position_bottom_right(backend: &Backend, window: &WebviewWindow) {
        let monitor = window
            .current_monitor()
            .ok()
            .flatten()
            .or_else(|| window.primary_monitor().ok().flatten());
        if let (Some(mon), Ok(win_size)) = (monitor, window.outer_size()) {
            let area = mon.work_area();
            let margin = (12.0 * mon.scale_factor()).round() as i32;
            let (x, y) = compute_tray_popup_position(
                area.position.x,
                area.position.y,
                area.size.width as i32,
                area.size.height as i32,
                win_size.width as i32,
                win_size.height as i32,
                margin,
            );
            backend.set_main_position_programmatic(window, PhysicalPosition::new(x, y));
        }
    }

    fn position_main_window(backend: &Backend, window: &WebviewWindow) {
        if let Some(saved) = backend.saved_user_position() {
            if let Ok(win_size) = window.outer_size() {
                if let Some(mon) = monitor_for_position(window, saved, win_size.width as i32) {
                    let area = mon.work_area();
                    let (cx, cy) = clamp_window_position(
                        (saved.x, saved.y),
                        (area.position.x, area.position.y),
                        (area.size.width as i32, area.size.height as i32),
                        (win_size.width as i32, win_size.height as i32),
                    );
                    let target = PhysicalPosition::new(cx, cy);
                    if window.outer_position().ok() != Some(target) {
                        backend.set_main_position_programmatic(window, target);
                    }
                    return;
                }
            }
            return;
        }
        position_bottom_right(backend, window);
    }

    fn show_popup(app: &AppHandle, backend: &Backend) {
        if let Some(win) = app.get_webview_window("main") {
            position_main_window(backend, &win);
            let _ = win.show();
            let _ = win.set_focus();
        }
    }

    fn hide_popup(app: &AppHandle) {
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.hide();
        }
    }

    #[tauri::command]
    async fn get_dashboard(state: State<'_, AppState>) -> Result<DashboardSnapshot, String> {
        let backend = Arc::clone(&state.backend);
        tauri::async_runtime::spawn_blocking(move || backend.snapshot())
            .await
            .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_performance_mode(
        app: AppHandle,
        state: State<'_, AppState>,
        mode: PerformanceMode,
        submode: Option<TurboSubmode>,
    ) -> Result<ActionFeedback, String> {
        let backend = Arc::clone(&state.backend);
        backend.suppress_blur_hide(Duration::from_millis(900));
        tauri::async_runtime::spawn_blocking(move || {
            let res = backend.apply_mode(mode, submode, true)?;
            backend.sync_tray_visual(&app);
            Ok(res)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_fan_boost(
        app: AppHandle,
        state: State<'_, AppState>,
        enable: bool,
    ) -> Result<ActionFeedback, String> {
        let backend = Arc::clone(&state.backend);
        backend.suppress_blur_hide(Duration::from_millis(1200));
        tauri::async_runtime::spawn_blocking(move || {
            let res = backend.apply_boost(enable)?;
            backend.sync_tray_visual(&app);
            if res.ok {
                backend.show_osd(
                    &app,
                    "boost",
                    if enable {
                        "强冷散热：开启"
                    } else {
                        "强冷散热：关闭"
                    },
                    if enable {
                        "双风扇满速降温"
                    } else {
                        "已恢复自动温控"
                    },
                    if enable { "boost" } else { "balance" },
                );
            }
            Ok(res)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn reset_defaults(
        app: AppHandle,
        state: State<'_, AppState>,
    ) -> Result<ActionFeedback, String> {
        let backend = Arc::clone(&state.backend);
        backend.suppress_blur_hide(Duration::from_millis(900));
        tauri::async_runtime::spawn_blocking(move || {
            let res = backend.apply_reset_defaults()?;
            backend.sync_tray_visual(&app);
            Ok(res)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_display_brightness(
        state: State<'_, AppState>,
        level: u8,
    ) -> Result<DisplayBrightness, String> {
        let backend = Arc::clone(&state.backend);
        tauri::async_runtime::spawn_blocking(move || {
            apply_display_brightness(&backend.brightness, level).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_refresh_rate(
        app: AppHandle,
        state: State<'_, AppState>,
        hz: u32,
    ) -> Result<DisplayInfo, String> {
        let backend = Arc::clone(&state.backend);
        backend.suppress_blur_hide(Duration::from_millis(2000));
        tauri::async_runtime::spawn_blocking(move || {
            let updated =
                apply_refresh_rate(&Win32DisplayManager, hz).map_err(|e| e.to_string())?;
            let panel_max = updated.supported_hz.iter().copied().max();
            let source = backend.current_power_source();
            let mut prefs = backend.prefs.lock().unwrap_or_else(|e| e.into_inner());
            if record_refresh_rate_selection(&mut prefs, source, updated.current_hz, panel_max) {
                let _ = save_preferences(&resolve_data_dir(), &prefs);
            }
            drop(prefs);
            backend.suppress_blur_hide(Duration::from_millis(600));
            backend.show_osd(
                &app,
                "display",
                format!("{} Hz", updated.current_hz),
                "屏幕刷新率",
                "balance",
            );
            backend.restore_main_focus_if_visible(&app);
            Ok(updated)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_color_gamut(
        app: AppHandle,
        state: State<'_, AppState>,
        gamut: ColorGamutId,
    ) -> Result<ColorGamutState, String> {
        let backend = Arc::clone(&state.backend);
        backend.suppress_blur_hide(Duration::from_millis(1400));
        tauri::async_runtime::spawn_blocking(move || {
            let updated =
                apply_color_gamut(&Win32ColorGamutManager, gamut).map_err(|e| e.to_string())?;
            *backend
                .color_gamut_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(updated.clone());
            backend.suppress_blur_hide(Duration::from_millis(600));
            backend.show_osd(
                &app,
                "gamut",
                format!("色域：{}", gamut.label_zh()),
                "出厂校色配置",
                "custom",
            );
            backend.restore_main_focus_if_visible(&app);
            Ok(updated)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_win_lock(
        state: State<'_, AppState>,
        enable: bool,
    ) -> Result<ActionFeedback, String> {
        let backend = Arc::clone(&state.backend);
        tauri::async_runtime::spawn_blocking(move || backend.apply_win_lock_toggle(enable))
            .await
            .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_usb_charge(
        state: State<'_, AppState>,
        enable: bool,
    ) -> Result<ActionFeedback, String> {
        let backend = Arc::clone(&state.backend);
        tauri::async_runtime::spawn_blocking(move || backend.apply_usb_charge_toggle(enable))
            .await
            .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_ac_recovery(
        state: State<'_, AppState>,
        enable: bool,
    ) -> Result<ActionFeedback, String> {
        let backend = Arc::clone(&state.backend);
        tauri::async_runtime::spawn_blocking(move || backend.apply_ac_recovery_toggle(enable))
            .await
            .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_preferences(
        state: State<'_, AppState>,
        auto_power_switch: bool,
        notify_on_background_switch: bool,
        dim_lights_on_battery: Option<bool>,
        osd_enabled: Option<bool>,
        idle_off_minutes: Option<u16>,
    ) -> Result<AppPreferences, String> {
        let backend = Arc::clone(&state.backend);
        tauri::async_runtime::spawn_blocking(move || {
            let (updated, should_restore_idle) = {
                let mut prefs = backend.prefs.lock().unwrap_or_else(|e| e.into_inner());
                prefs.auto_power_switch = auto_power_switch;
                prefs.notify_on_background_switch = notify_on_background_switch;
                if let Some(dim) = dim_lights_on_battery {
                    prefs.lighting.dim_on_battery = dim;
                }
                if let Some(osd) = osd_enabled {
                    prefs.osd_enabled = osd;
                }
                if let Some(mins) = idle_off_minutes {
                    prefs.lighting.idle_off_minutes = mins.min(60);
                }
                prefs.normalize();
                save_preferences(&resolve_data_dir(), &prefs).map_err(|e| e.to_string())?;
                let restore = prefs.lighting.idle_off_minutes == 0
                    && backend
                        .idle_arbiter
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_idle_dimmed()
                    && !backend.battery_dimmed_lights.load(Ordering::SeqCst);
                (prefs.clone(), restore)
            };
            if should_restore_idle {
                backend
                    .idle_arbiter
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .notify_manual_lighting_change();
                let _ = backend.restore_all_lights_guarded(false);
            }
            Ok(updated)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_gpu_mux_mode(
        state: State<'_, AppState>,
        mode: GpuMuxMode,
    ) -> Result<ActionFeedback, String> {
        let backend = Arc::clone(&state.backend);
        backend.suppress_blur_hide(Duration::from_millis(1200));
        tauri::async_runtime::spawn_blocking(move || {
            let probe = backend.current_probe(false);
            // Ensure boot_mode is captured prior to writing NVRAM.
            let _ = backend.current_mux(&probe, false);
            let data_dir = resolve_data_dir();
            let rep = apply_gpu_mux_mode(
                &Win32NvramReader,
                &Win32ProcessScanner,
                &Win32ServiceInspector,
                &probe,
                &data_dir,
                WriteGuardPolicy::default(),
                false,
                mode,
            )
            .map_err(|e| e.to_string())?;
            let refreshed = backend.current_mux(&probe, true);
            let message = if !rep.applied {
                format!("当前已是{}", mode.label_zh())
            } else if refreshed.reboot_required {
                format!("已写入{}，重启电脑后生效", mode.label_zh())
            } else {
                format!("已恢复为当前启动模式（{}），无需重启", mode.label_zh())
            };
            Ok(ActionFeedback { ok: true, message })
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn reboot_system() -> Result<ActionFeedback, String> {
        tauri::async_runtime::spawn_blocking(move || {
            request_graceful_reboot().map_err(|e| e.to_string())?;
            Ok(ActionFeedback {
                ok: true,
                message: "正在重启系统…".to_string(),
            })
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_keyboard_lighting(
        state: State<'_, AppState>,
        config: ZoneLightingConfig,
    ) -> Result<AppPreferences, String> {
        let backend = Arc::clone(&state.backend);
        tauri::async_runtime::spawn_blocking(move || {
            let safe = apply_keyboard_lighting(&Win32HidLightingTransport, &config)
                .map_err(|e| e.to_string())?;
            backend.battery_dimmed_lights.store(false, Ordering::SeqCst);
            backend
                .idle_arbiter
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .notify_manual_lighting_change();
            let mut prefs = backend.prefs.lock().unwrap_or_else(|e| e.into_inner());
            prefs.lighting.keyboard = safe;
            prefs.lighting.user_configured = true;
            save_preferences(&resolve_data_dir(), &prefs).map_err(|e| e.to_string())?;
            Ok(prefs.clone())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_lightbar_lighting(
        state: State<'_, AppState>,
        config: ZoneLightingConfig,
    ) -> Result<AppPreferences, String> {
        let backend = Arc::clone(&state.backend);
        tauri::async_runtime::spawn_blocking(move || {
            let safe = apply_lightbar_lighting(&Win32HidLightingTransport, &config)
                .map_err(|e| e.to_string())?;
            backend.battery_dimmed_lights.store(false, Ordering::SeqCst);
            backend
                .idle_arbiter
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .notify_manual_lighting_change();
            let mut prefs = backend.prefs.lock().unwrap_or_else(|e| e.into_inner());
            prefs.lighting.lightbar = safe;
            prefs.lighting.user_configured = true;
            save_preferences(&resolve_data_dir(), &prefs).map_err(|e| e.to_string())?;
            Ok(prefs.clone())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_logo_lighting(
        state: State<'_, AppState>,
        config: ZoneLightingConfig,
    ) -> Result<AppPreferences, String> {
        let backend = Arc::clone(&state.backend);
        tauri::async_runtime::spawn_blocking(move || {
            let caps = backend.current_lighting_caps(false);
            let safe = backend.apply_logo_auto(&caps, &config)?;
            backend.battery_dimmed_lights.store(false, Ordering::SeqCst);
            backend
                .idle_arbiter
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .notify_manual_lighting_change();
            let mut prefs = backend.prefs.lock().unwrap_or_else(|e| e.into_inner());
            prefs.lighting.logo = safe;
            prefs.lighting.user_configured = true;
            save_preferences(&resolve_data_dir(), &prefs).map_err(|e| e.to_string())?;
            Ok(prefs.clone())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn activate_custom_mode(
        app: AppHandle,
        state: State<'_, AppState>,
        slot: Option<usize>,
    ) -> Result<ActionFeedback, String> {
        let backend = Arc::clone(&state.backend);
        backend.suppress_blur_hide(Duration::from_millis(900));
        tauri::async_runtime::spawn_blocking(move || {
            let target_slot = slot.unwrap_or_else(|| {
                backend
                    .prefs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .active_custom_slot
            });
            let feedback = backend.apply_custom_slot(target_slot, None, true)?;
            backend.sync_tray_visual(&app);
            Ok(feedback)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn apply_custom_profile(
        app: AppHandle,
        state: State<'_, AppState>,
        active_slot: usize,
        profiles: Vec<NamedCustomProfile>,
    ) -> Result<ActionFeedback, String> {
        let backend = Arc::clone(&state.backend);
        backend.suppress_blur_hide(Duration::from_millis(900));
        tauri::async_runtime::spawn_blocking(move || {
            let feedback = backend.apply_custom_slot(active_slot, Some(&profiles), true)?;
            backend.sync_tray_visual(&app);
            Ok(feedback)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn reset_custom_profile(
        app: AppHandle,
        state: State<'_, AppState>,
        slot: usize,
    ) -> Result<AppPreferences, String> {
        let backend = Arc::clone(&state.backend);
        tauri::async_runtime::spawn_blocking(move || {
            let slot_idx = slot.min(CUSTOM_PROFILE_SLOT_COUNT - 1);
            let defaults = default_custom_profiles();
            let (updated, active_slot) = {
                let mut prefs = backend.prefs.lock().unwrap_or_else(|e| e.into_inner());
                prefs.normalize();
                prefs.custom_profiles[slot_idx] = defaults[slot_idx].clone();
                save_preferences(&resolve_data_dir(), &prefs).map_err(|e| e.to_string())?;
                (prefs.clone(), prefs.active_custom_slot)
            };

            let in_custom = backend
                .read_ec_visual_state()
                .map(|s| s.visual == TrayVisualMode::Custom)
                .unwrap_or(false);
            if in_custom && active_slot == slot_idx {
                let _ = backend.apply_custom_slot(slot_idx, None, false);
                backend.sync_tray_visual(&app);
            }
            Ok(updated)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn oem_takeover(
        app: AppHandle,
        state: State<'_, AppState>,
        include_legacy_open_revo: bool,
    ) -> Result<ActionFeedback, String> {
        let backend = Arc::clone(&state.backend);
        backend.suppress_blur_hide(Duration::from_millis(2000));
        tauri::async_runtime::spawn_blocking(move || {
            let data_dir = resolve_data_dir();
            let _rep = execute_oem_takeover(
                &data_dir,
                &Win32ProcessScanner,
                &Win32ServiceInspector,
                &Win32OemController,
                TakeoverOptions {
                    dry_run: false,
                    include_legacy_openrevo: include_legacy_open_revo,
                },
            )
            .map_err(|e| e.to_string())?;
            let _ = backend.current_probe(true);
            backend.suppress_blur_hide(Duration::from_millis(500));
            backend.restore_main_focus_if_visible(&app);
            Ok(ActionFeedback {
                ok: true,
                message: "已停用官方控制中心".to_string(),
            })
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn oem_restore(
        app: AppHandle,
        state: State<'_, AppState>,
        force_oem_auto: bool,
    ) -> Result<ActionFeedback, String> {
        let backend = Arc::clone(&state.backend);
        backend.suppress_blur_hide(Duration::from_millis(2000));
        tauri::async_runtime::spawn_blocking(move || {
            let data_dir = resolve_data_dir();
            let _rep = execute_oem_restore(
                &data_dir,
                &Win32ServiceInspector,
                &Win32OemController,
                RestoreOptions {
                    dry_run: false,
                    force_oem_auto,
                },
            )
            .map_err(|e| e.to_string())?;
            let _ = backend.current_probe(true);
            backend.suppress_blur_hide(Duration::from_millis(500));
            backend.restore_main_focus_if_visible(&app);
            Ok(ActionFeedback {
                ok: true,
                message: "已启用官方控制中心".to_string(),
            })
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    async fn set_autostart(enabled: bool) -> Result<AutostartStatus, String> {
        tauri::async_runtime::spawn_blocking(move || {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            core_set_autostart(&Win32AutostartManager, enabled, &exe).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    fn set_window_pinned(state: State<'_, AppState>, window: WebviewWindow, pinned: bool) -> bool {
        state
            .backend
            .tray_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_pinned(pinned);
        // When pinned, drop always-on-top so non-elevated screenshot tools and overlays
        // can draw over RevoLite cleanly while the window remains open on focus loss.
        let _ = window.set_always_on_top(!pinned);
        pinned
    }

    #[tauri::command]
    fn hide_window(state: State<'_, AppState>, window: WebviewWindow) {
        state
            .backend
            .tray_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_explicit_hide(Instant::now());
        let _ = window.hide();
    }

    #[tauri::command]
    fn resize_window(state: State<'_, AppState>, window: WebviewWindow, height: u32) {
        let max_h = monitor_max_logical_height(&window).unwrap_or(860);
        let clamped = height.clamp(280, max_h);
        let _ = window.set_size(tauri::LogicalSize::new(416.0, clamped as f64));
        position_main_window(&state.backend, &window);
    }

    fn append_startup_error(context: &str, detail: &str) {
        use std::io::Write;
        let dir = resolve_data_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("startup_error.log");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let args: Vec<String> = std::env::args().collect();
            let _ = writeln!(f, "[unix={ts}] [{context}] args={args:?} :: {detail}");
        }
    }

    pub fn run() {
        std::panic::set_hook(Box::new(|info| {
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".to_string());
            append_startup_error("panic", &format!("{loc} | {info}"));
        }));

        let start_minimized = std::env::args().any(|a| a == "--minimized");
        let backend = Arc::new(Backend::new());
        let setup_backend = Arc::clone(&backend);

        // Apply APExist and saved lighting immediately on a worker thread so hardware responds
        // in ~0.2s without waiting for Explorer/WebView2 logon settle delays.
        let early_backend = Arc::clone(&backend);
        let _ = thread::Builder::new()
            .name("revolite-early-hw".to_string())
            .spawn(move || {
                early_backend.apply_early_startup_hardware();
            });

        if start_minimized {
            // Task Scheduler LogonTrigger can fire before Explorer/DWM/WebView2 finish
            // initializing at Windows logon. Wait for Shell_TrayWnd and give the desktop
            // session a brief settle window so WebView2 startup does not panic.
            let _ = wait_for_desktop_shell_ready(Duration::from_secs(30));
            thread::sleep(Duration::from_secs(1));
        }

        tauri::Builder::default()
            .invoke_handler(tauri::generate_handler![
                get_dashboard,
                set_performance_mode,
                activate_custom_mode,
                set_fan_boost,
                reset_defaults,
                set_display_brightness,
                set_refresh_rate,
                set_color_gamut,
                set_win_lock,
                set_usb_charge,
                set_ac_recovery,
                set_preferences,
                set_gpu_mux_mode,
                reboot_system,
                set_keyboard_lighting,
                set_lightbar_lighting,
                set_logo_lighting,
                apply_custom_profile,
                reset_custom_profile,
                oem_takeover,
                oem_restore,
                set_autostart,
                set_window_pinned,
                hide_window,
                resize_window,
            ])
            .setup(move |app| {
                let m_office =
                    MenuItem::with_id(app, "mode_office", "办公模式", true, None::<&str>)?;
                let m_balance =
                    MenuItem::with_id(app, "mode_balance", "均衡模式", true, None::<&str>)?;
                let m_turbo_silent =
                    MenuItem::with_id(app, "mode_turbo_silent", "静音狂暴", true, None::<&str>)?;
                let m_turbo_extreme =
                    MenuItem::with_id(app, "mode_turbo_extreme", "高能狂暴", true, None::<&str>)?;
                let m_custom =
                    MenuItem::with_id(app, "mode_custom", "自定义模式", true, None::<&str>)?;
                let sep1 = PredefinedMenuItem::separator(app)?;
                let m_boost_on =
                    MenuItem::with_id(app, "boost_on", "开启强冷", true, None::<&str>)?;
                let m_boost_off =
                    MenuItem::with_id(app, "boost_off", "关闭强冷", true, None::<&str>)?;
                let m_reset = MenuItem::with_id(
                    app,
                    "reset",
                    "一键恢复默认 (均衡+自动)",
                    true,
                    None::<&str>,
                )?;
                let sep2 = PredefinedMenuItem::separator(app)?;
                let m_show = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
                let m_quit = MenuItem::with_id(app, "quit", "退出 RevoLite", true, None::<&str>)?;

                let menu = Menu::with_items(
                    app,
                    &[
                        &m_office,
                        &m_balance,
                        &m_turbo_silent,
                        &m_turbo_extreme,
                        &m_custom,
                        &sep1,
                        &m_boost_on,
                        &m_boost_off,
                        &m_reset,
                        &sep2,
                        &m_show,
                        &m_quit,
                    ],
                )?;

                let menu_backend = Arc::clone(&setup_backend);
                let click_backend = Arc::clone(&setup_backend);
                let initial_rgba = render_tray_rgba(TrayVisualMode::Balance, false);

                let _tray = TrayIconBuilder::with_id(TRAY_ID)
                    .menu(&menu)
                    .icon(Image::new_owned(initial_rgba, 32, 32))
                    .tooltip("RevoLite")
                    .show_menu_on_left_click(false)
                    .on_menu_event(move |app, event| {
                        let id = event.id().as_ref();
                        match id {
                            "show" => {
                                menu_backend
                                    .tray_state
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .on_explicit_show();
                                show_popup(app, &menu_backend);
                            }
                            "quit" => {
                                menu_backend.stop_bg.store(true, Ordering::SeqCst);
                                menu_backend.release_ap_exist_guarded();
                                app.exit(0);
                            }
                            _ => {
                                let b = Arc::clone(&menu_backend);
                                let app_handle = app.clone();
                                let action = id.to_string();
                                tauri::async_runtime::spawn_blocking(move || {
                                    let osd_info: Option<(&str, String, &str, &str)> = match action
                                        .as_str()
                                    {
                                        "mode_office" => b
                                            .apply_mode(PerformanceMode::Office, None, true)
                                            .ok()
                                            .map(|_| {
                                                ("mode", "办公模式".into(), "性能模式", "office")
                                            }),
                                        "mode_balance" => b
                                            .apply_mode(PerformanceMode::Balance, None, true)
                                            .ok()
                                            .map(|_| {
                                                ("mode", "均衡模式".into(), "性能模式", "balance")
                                            }),
                                        "mode_turbo_silent" => b
                                            .apply_mode(
                                                PerformanceMode::Turbo,
                                                Some(TurboSubmode::Silent),
                                                true,
                                            )
                                            .ok()
                                            .map(|_| {
                                                (
                                                    "mode",
                                                    "静音狂暴".into(),
                                                    "性能模式",
                                                    "silent_turbo",
                                                )
                                            }),
                                        "mode_turbo_extreme" => b
                                            .apply_mode(
                                                PerformanceMode::Turbo,
                                                Some(TurboSubmode::Extreme),
                                                true,
                                            )
                                            .ok()
                                            .map(|_| {
                                                ("mode", "高能狂暴".into(), "性能模式", "turbo")
                                            }),
                                        "mode_custom" => {
                                            let name = b
                                                .prefs
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner())
                                                .active_custom_profile()
                                                .name;
                                            b.apply_active_custom_slot(true).ok().map(|_| {
                                                (
                                                    "mode",
                                                    format!("自定义 · {name}"),
                                                    "性能模式",
                                                    "custom",
                                                )
                                            })
                                        }
                                        "boost_on" => b.apply_boost(true).ok().map(|_| {
                                            (
                                                "boost",
                                                "强冷散热：开启".into(),
                                                "双风扇满速降温",
                                                "boost",
                                            )
                                        }),
                                        "boost_off" => b.apply_boost(false).ok().map(|_| {
                                            (
                                                "boost",
                                                "强冷散热：关闭".into(),
                                                "已恢复自动温控",
                                                "balance",
                                            )
                                        }),
                                        "reset" => b.apply_reset_defaults().ok().map(|_| {
                                            ("mode", "均衡模式".into(), "已恢复默认设置", "balance")
                                        }),
                                        _ => None,
                                    };
                                    b.sync_tray_visual(&app_handle);
                                    let _ = app_handle.emit(STATE_CHANGED_EVENT, ());
                                    if let Some((kind, title, subtitle, accent)) = osd_info {
                                        b.show_osd(&app_handle, kind, title, subtitle, accent);
                                    }
                                });
                            }
                        }
                    })
                    .on_tray_icon_event(move |tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            let action = click_backend
                                .tray_state
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .on_tray_left_click(Instant::now());
                            match action {
                                TrayToggleAction::Show => {
                                    show_popup(tray.app_handle(), &click_backend)
                                }
                                TrayToggleAction::Hide => hide_popup(tray.app_handle()),
                                TrayToggleAction::IgnoreDebounced => {}
                            }
                        }
                    })
                    .build(app)?;

                // Sync initial tray icon & tooltip immediately.
                setup_backend.sync_tray_visual(app.handle());

                // WMI AcpiTest_EventULong listener (0xB0 = physical mode switch key).
                // When APExist=1 and RevoLite is the sole controller, EC delegates mode switching
                // to software via 0xB0. Read EC before and 120ms after to avoid double-jumping if
                // firmware switched autonomously; otherwise RevoLite cycles to the next mode itself.
                let hk_backend = Arc::clone(&setup_backend);
                let hk_app = app.handle().clone();
                let hotkey_watcher = WmiHotkeyWatcher::start(move |ev| {
                    if ev == HardwareHotkeyEvent::PhysicalModeKey {
                        let b = Arc::clone(&hk_backend);
                        let a = hk_app.clone();
                        let _ = thread::Builder::new()
                            .name("revolite-hotkey-sync".to_string())
                            .spawn(move || {
                                let mut last_guard =
                                    b.hotkey_lock.lock().unwrap_or_else(|e| e.into_inner());
                                let now = Instant::now();
                                if let Some(prev) = *last_guard {
                                    if now.saturating_duration_since(prev)
                                        < Duration::from_millis(350)
                                    {
                                        return;
                                    }
                                }
                                *last_guard = Some(now);

                                let before = b.read_ec_visual_state();
                                thread::sleep(Duration::from_millis(120));
                                let after = b.read_ec_visual_state();

                                let before_mode = before.as_ref().map(|s| s.visual);
                                let after_mode = after.as_ref().map(|s| s.visual);
                                let after_preset = after.as_ref().and_then(|s| s.preset);

                                let final_label: Option<String> = if before_mode.is_some()
                                    && after_mode.is_some()
                                    && after_mode != before_mode
                                {
                                    // EC stepped autonomously (likely APExist was still 0 right after boot/wake).
                                    // Re-assert APExist=1 so subsequent presses cycle all 5 modes in RevoLite.
                                    let _ = b.ensure_ap_exist_guarded();
                                    if let Some(preset) = after_preset {
                                        let source = b.current_power_source();
                                        let mut prefs =
                                            b.prefs.lock().unwrap_or_else(|e| e.into_inner());
                                        if record_mode_selection(&mut prefs, source, preset) {
                                            let _ = save_preferences(&resolve_data_dir(), &prefs);
                                        }
                                    }
                                    after_mode.map(|v| v.label_zh().to_string())
                                } else {
                                    let probe = b.current_probe(false);
                                    let (inferred, submode_bit0) = after
                                        .as_ref()
                                        .map(|s| (s.inferred, s.turbo_submode_bit0))
                                        .unwrap_or((InferredMode::Unknown, false));
                                    let next = next_physical_key_target(
                                        inferred,
                                        submode_bit0,
                                        probe.wmi.turbo_submode_supported,
                                    );
                                    let applied_ok = match next {
                                        PhysicalKeyTarget::Standard(preset) => {
                                            b.apply_mode(preset.mode, preset.submode, true).is_ok()
                                        }
                                        PhysicalKeyTarget::Custom => {
                                            b.apply_active_custom_slot(true).is_ok()
                                        }
                                    };
                                    if applied_ok {
                                        match next {
                                            PhysicalKeyTarget::Custom => {
                                                let name = b
                                                    .prefs
                                                    .lock()
                                                    .unwrap_or_else(|e| e.into_inner())
                                                    .active_custom_profile()
                                                    .name;
                                                Some(format!("自定义 ({name})"))
                                            }
                                            PhysicalKeyTarget::Standard(_) => b
                                                .read_ec_visual_state()
                                                .map(|s| s.visual.label_zh().to_string()),
                                        }
                                    } else {
                                        None
                                    }
                                };

                                b.sync_tray_visual(&a);
                                let _ = a.emit(STATE_CHANGED_EVENT, ());

                                if let Some(label) = final_label {
                                    let accent = match b
                                        .read_ec_visual_state()
                                        .map(|s| s.visual)
                                        .unwrap_or(TrayVisualMode::Balance)
                                    {
                                        TrayVisualMode::Office => "office",
                                        TrayVisualMode::Balance | TrayVisualMode::Unknown => {
                                            "balance"
                                        }
                                        TrayVisualMode::TurboSilent => "silent_turbo",
                                        TrayVisualMode::TurboExtreme => "turbo",
                                        TrayVisualMode::Custom => "custom",
                                    };
                                    b.show_osd(&a, "mode", label.clone(), "实体按键切换", accent);
                                    let notify = b
                                        .prefs
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .notify_on_background_switch;
                                    if notify {
                                        send_system_notification(
                                            "RevoLite 性能模式".to_string(),
                                            format!("实体键已切换至：{label}"),
                                        );
                                    }
                                }
                            });
                    }
                });

                // Lightweight D3Cold-safe background monitor (power automation + tray visual + idle lighting).
                let bg_backend = Arc::clone(&setup_backend);
                let bg_app = app.handle().clone();
                let _ = thread::Builder::new()
                    .name("revolite-bg-monitor".to_string())
                    .spawn(move || {
                        let mut arbiter = PowerAutomationArbiter::new();
                        // Assert APExist=1 promptly on launch so physical mode button delegates to RevoLite.
                        let _ = bg_backend.ensure_ap_exist_guarded();
                        // Short grace delay on launch so window/tray settle cleanly before startup restore.
                        thread::sleep(Duration::from_millis(800));
                        let mut tick: u64 = 0;
                        while !bg_backend.stop_bg.load(Ordering::SeqCst) {
                            if tick.is_multiple_of(2) {
                                let source = bg_backend.current_power_source();
                                // Always feed arbiter so StartupRestore & SystemWake assert APExist and
                                // restore saved lighting even if AC/Battery auto-mode switching is disabled.
                                if let Some(trigger) = arbiter.poll(Instant::now(), source, true) {
                                    bg_backend.handle_automation_trigger(&bg_app, trigger);
                                } else {
                                    bg_backend.sync_tray_visual(&bg_app);
                                }
                            }
                            bg_backend.poll_idle_lighting();
                            tick = tick.wrapping_add(1);
                            thread::sleep(Duration::from_secs(1));
                        }
                    });

                app.manage(AppState {
                    backend: Arc::clone(&setup_backend),
                    _hotkey_watcher: hotkey_watcher,
                });

                if let Some(osd) = app.get_webview_window("osd") {
                    let _ = osd.set_focusable(false);
                    let _ = osd.set_ignore_cursor_events(true);
                }

                if let Some(win) = app.get_webview_window("main") {
                    let win_backend = Arc::clone(&setup_backend);
                    let win_handle = win.clone();
                    win.on_window_event(move |ev| match ev {
                        WindowEvent::Focused(false) => {
                            let should_hide = win_backend
                                .tray_state
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .on_focus_lost(Instant::now());
                            if should_hide {
                                let _ = win_handle.hide();
                            }
                        }
                        WindowEvent::Moved(pos) => {
                            if win_handle.is_visible().unwrap_or(false) {
                                win_backend.on_main_window_moved(*pos);
                            }
                        }
                        WindowEvent::CloseRequested { api, .. } => {
                            api.prevent_close();
                            win_backend
                                .tray_state
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .on_explicit_hide(Instant::now());
                            let _ = win_handle.hide();
                        }
                        _ => {}
                    });

                    if !start_minimized {
                        setup_backend
                            .tray_state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .on_explicit_show();
                        show_popup(app.handle(), &setup_backend);
                    }
                }

                Ok(())
            })
            .run(tauri::generate_context!())
            .unwrap_or_else(|err| {
                append_startup_error("tauri_run", &err.to_string());
                std::process::exit(1);
            });
    }
}
