<div align="center">
  <img src="docs/assets/banner.jpg" alt="RevoLite Banner" width="100%" />

  <h1>RevoLite</h1>
  <p><strong>Lightweight, open-source hardware control center for TongFang RTX 50-series &amp; MECHREVO laptops</strong></p>

  <p>
    <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/release-v0.6.2-0284c7?style=flat-square" alt="Release v0.6.2" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-16a34a?style=flat-square" alt="MIT License" /></a>
    <img src="https://img.shields.io/badge/platform-Windows%2011%20x64-334155?style=flat-square" alt="Windows 11 x64" />
    <img src="https://img.shields.io/badge/stack-Rust%20%2B%20Tauri%20v2%20%2B%20React-0f172a?style=flat-square" alt="Rust + Tauri v2 + React" />
  </p>

  <p>
    <a href="README.md">简体中文</a> · <strong>English</strong> · <a href="CHANGELOG.md">Changelog</a> · <a href="docs/hardware-ground-truth-yaoshi-xxaf55.md">Hardware Baseline</a>
  </p>
</div>

---

RevoLite is a lightweight Windows tray utility built with Rust + Tauri v2 + React, inspired by [G-Helper](https://github.com/seerge/g-helper). It replaces heavyweight OEM control center services with a minimal, safety-guarded interface for performance modes, custom power limits and fan curves, UEFI GPU MUX switching, 3-zone RGB lighting, display refresh rate, and factory ICC color gamut switching.

## Key Features

- **5 Performance Modes + Physical Hotkey**: Office, Balance, Silent Turbo, Extreme Turbo, and Custom, with native WMI physical mode-key listener (`AcpiTest_EventULong 0xB0`).
- **Fan Boost & 4-Slot Custom Tuning**: One-click Fan Boost and default reset, 4 independent custom profiles with CPU PL1/PL2/PL4, native TjMax/TCC clamping, GPU cTGP / Dynamic Boost, and an interactive 5-point CPU/GPU fan curve editor (`RamFan1p5` 16-point interpolation with high-temp floor protection).
- **Guarded UEFI GPU MUX Switch**: Standard Hybrid, Discrete Direct, and iGPU Only via `OemMagicDoor` + `OemMagicVariable` with pre-write NVRAM backup and post-write readback verification.
- **3-Zone RGB Lighting**: Per-key keyboard (`ITE 048D:600B`), front lightbar (`ITE 048D:7001`), and A-lid shield logo (EC Shield / HID), with battery auto-dim and input-inactivity auto-off (`GetLastInputInfo`, zero global hooks).
- **Display & Power Automation**: Internal screen brightness slider (`WmiMonitorBrightness`, Hybrid & dGPU MUX compatible), refresh rate switching (60Hz / native panel max), Windows 11 factory ICC color gamut switching (Native / sRGB / DCI-P3 / AdobeRGB via `mscms.dll` MHC2 + WCS), AC/Battery profile automation (with Type-C PD Turbo cap), and Win-key lock / off-state USB charging / AC power-loss boot toggles.
- **Low Overhead & Safe Write Guards**: Zero background polling when hidden in tray (D3Cold friendly), titlebar Pin toggle (stays open on focus loss for monitoring or screenshots), non-activating click-through bottom OSD (`SetWindowPos SWP_NOACTIVATE`), strict EC register/bitmask allowlist with atomic RMW + readback rollback, and one-click OEM `GCUBridge` takeover/restore (kernel driver `UWACPIDriver` is permanently protected).

## Screenshots

<p align="center">
  <img src="docs/assets/screenshots/main.jpg" alt="RevoLite Main Control Panel" width="380" />
  &nbsp;&nbsp;
  <img src="docs/assets/screenshots/tuning.png" alt="RevoLite Custom Power & Fan Curve Tuning" width="380" />
</p>

## Hardware Support & Verification Scope

Unverified TongFang laptops default to **read-only mode** until admitted via hardware snapshot verification.

| Model | Platform / DMI | BIOS / APVersion | Hardware | Status |
| :--- | :--- | :--- | :--- | :--- |
| **MECHREVO Yaoshi 16 Ultra** | `YAOSHI Series-XxAF55xx` (`BIOS_PROJECT_ID = IDY`) | `N.1.30MRO55` / `APVersion = 25` | RTX 5070 Ti Laptop + `048D:600B` + `048D:7001` + EC Shield | Hardware verified |

To request support for another TongFang RTX 50-series model, run the read-only probe commands as Administrator and attach the outputs to an issue:

```powershell
.\revolite-cli.exe probe --json > probe.json
.\revolite-cli.exe audit --json > audit.json
```

## Download & Installation

Grab the latest release (`v0.6.2`) from [GitHub Releases](https://github.com/Strandingsism/RevoLite/releases):

- **Portable ZIP (Recommended)**: `RevoLite-v0.6.2-win64-portable.zip` (contains standalone `RevoLite.exe` + CLI `revolite-cli.exe`).
- **NSIS Installer**: `RevoLite-v0.6.2-win64-setup.exe`.
- **Checksums**: Verify downloads against `SHA256SUMS.txt`.

### Notes Before Running
- Keep the OEM kernel driver `UWACPIDriver` (`\\.\ACPIDriver`) installed; use the bottom status button in RevoLite to cleanly disable/restore only the OEM user-mode service (`GCUBridge`).
- RevoLite requires **Administrator (UAC)** privileges for EC/NVRAM access and is currently unsigned, so Windows SmartScreen may prompt on first launch.

## Building from Source

### Windows (Native)
```powershell
cd apps\desktop && pnpm install --frozen-lockfile && pnpm test && pnpm build && cd ..\..
cargo test --workspace
cargo build --release -p revolite-cli --target x86_64-pc-windows-msvc
cd apps\desktop && pnpm dlx @tauri-apps/cli@2 build --bundles nsis --target x86_64-pc-windows-msvc
```

### WSL2 Cross-Compile (Portable Archive)
```bash
./scripts/package-release.sh v0.6.2
```

## Disclaimer & License

Directly writing to Embedded Controller (EC) registers and UEFI NVRAM carries inherent hardware risk. Use only on supported/verified hardware at your own risk.

Licensed under the [MIT License](LICENSE). Not affiliated with MECHREVO or TongFang.
