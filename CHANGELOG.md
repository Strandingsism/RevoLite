# Changelog

All notable changes to **RevoLite** are documented in this file.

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
