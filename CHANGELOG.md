# Changelog

All notable changes to **RevoLite** are documented in this file.

## [0.6.2] - 2026-12-11

### Fixed
- **Smoother Custom Fan Curve Control**: Aligned the EC fan ramp rate register (`0x0787`) to the verified factory smoothing baseline (`0x85`, 500ms per 0.5% step instead of overly aggressive `0x81`) and widened `RamFan1p5` step-down hysteresis (`DownT`: `10°C` at `≤65°C`, `8°C` at `70–85°C`, `5°C` at `≥90°C`), eliminating audible fan hunting during brief CPU temperature bursts without adding extra UI clutter.

## [0.6.1] - 2026-12-11

### Added
- **Internal Display Brightness Slider**: Added a compact `0–100%` screen brightness control directly above the Refresh Rate section via a persistent `root\WMI` COM MTA worker (`WmiMonitorBrightness` / `WmiMonitorBrightnessMethods::WmiSetBrightness`), working across both Hybrid and Discrete GPU MUX modes and staying synchronized with Windows brightness keys.

### Fixed
- **Cold-Boot Autostart Reliability**: Wait for Windows Explorer's `Shell_TrayWnd` before initializing WebView2/tray on `--minimized` Task Scheduler logon autostart, and write panic/startup errors to `%LOCALAPPDATA%\revolite\startup_error.log`.
- **Fast Startup & Wake Lighting Restoration**: Decoupled saved 3-zone RGB lighting restoration from `dim_on_battery` and run early hardware restoration on a dedicated worker thread right at process launch (independent of WebView2/tray settle delays), restoring saved off/static/effect states within ~0.2s after boot or wake.
- **Physical Mode Key Full 5-Mode Cycling After Boot**: Assert EC `APExist` (`0x0741` Bit 0) on startup, sleep wake, and hotkey events (clearing it cleanly on explicit app quit), and added automatic WMI stream reconnect in `WmiHotkeyWatcher` so the physical mode key reliably cycles all 5 modes (`Office -> Balance -> Silent Turbo -> Extreme Turbo -> Custom`) instead of falling back to EC's 3 ROM modes.

## [0.6.0] - 2026-12-09

Initial public open-source release (renamed from internal prototype `RevoCtl` to **RevoLite**).

### Hardware Control & Safety
- **Guarded EC / WMI / UEFI NVRAM Transport**: Persistent `\\.\ACPIDriver` handle, strict register & bitmask allowlist, read-modify-write (RMW) preserving neighbor bits, readback verification, automatic rollback on mismatch, and hard-enforced write lock whenever OEM `GCUBridge` / `ControlCenter` or competing controllers are active.
- **OEM Takeover & Restore**: Atomic backup of OEM service states (`%LOCALAPPDATA%\revolite\oem_takeover_backup.json`) with one-click disable/re-enable inside the GUI and CLI; kernel driver `UWACPIDriver` is permanently protected from stop/disable.
- **5-Mode Performance Control**: Office (`办公`), Balance (`均衡`), Silent Turbo (`静音狂暴`), Extreme Turbo (`高能狂暴`), and Custom (`自定义`), plus physical mode-switch hotkey (`AcpiTest_EventULong 0xB0`) cycling without double-jumping.
- **Fan Boost & 4-Slot Custom Power / Fan Tuning**:
  - One-click Fan Boost (`强冷散热`) and Reset to Default (`恢复默认`).
  - 4 independent custom profiles (`自定义方案 1–4`) with CPU PL1/PL2/PL4 power sliders, official CPU native TjMax detection (105°C TCC offset clamping), GPU cTGP / Dynamic Boost / thermal limit controls, and interactive 5-point CPU/GPU fan curve editor (`RamFan1p5` 16-point interpolation + high-temp safety floor).
- **Guarded UEFI GPU MUX Switching**: Standard Hybrid (`混合输出`), Discrete Direct (`独显直连`), and iGPU Only (`集显模式`) via `OemMagicDoor` + `OemMagicVariable` with pre-write NVRAM backup and post-write readback verification.
- **3-Zone RGB Lighting Control**:
  - Per-key RGB keyboard (`ITE 048D:600B`)
  - Front lightbar (`ITE 048D:7001`, OEM-aligned speed table for smooth Wave/Rainbow animations)
  - A-lid shield logo (EC Shield & HID fallback)
  - Supports battery auto-dim and idle inactivity auto-off (`GetLastInputInfo`, zero global hooks).
- **Display & Hardware Toggles**:
  - Refresh rate switching (`60Hz` / panel native max) and Windows 11 factory ICC color gamut switching (`原生 / sRGB / DCI-P3 / AdobeRGB` via `mscms.dll` MHC2 + WCS).
  - AC / Battery automatic profile & refresh-rate switching with PD Type-C Turbo safety cap.
  - Win-key lock, off-state USB charging, and AC power-loss auto-boot toggles.

### Desktop UI & Packaging
- **G-Helper-Inspired Tray Popup (Tauri v2 + React)**: Compact frameless Windows 11 native DWM surface, light/dark theme, draggable titlebar with persistent session position, titlebar Pin toggle (keeps window open on focus loss for live monitoring or screenshots), zero-polling when hidden in tray (D3Cold friendly), and click-through non-activating bottom OSD overlay (`SetWindowPos SWP_NOACTIVATE`).
- **Release Distribution**: Standalone Windows x64 portable archive (`RevoLite-v0.6.0-win64-portable.zip` + `SHA256SUMS.txt`) and automated GitHub Actions NSIS installer workflow.

### Verified Hardware Scope
- Hardware-verified on **MECHREVO 耀世 16 Ultra** (`YAOSHI Series-XxAF55xx`, `BIOS N.1.30MRO55`, `BIOS_PROJECT_ID = IDY`, `APVersion = 25`, Core Ultra 9 290HX Plus + RTX 5070 Ti Laptop GPU, Windows 11).
- Unverified TongFang models default to read-only inspection until admitted via hardware snapshot audit.
