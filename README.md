<div align="center">
  <img src="docs/assets/banner.jpg" alt="RevoLite Banner" width="100%" />

  <h1>RevoLite</h1>
  <p><strong>轻量、开源的同方 RTX 50 系 / 机械革命笔记本硬件控制中心</strong></p>

  <p>
    <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/release-v0.6.2-0284c7?style=flat-square" alt="Release v0.6.2" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-16a34a?style=flat-square" alt="MIT License" /></a>
    <img src="https://img.shields.io/badge/platform-Windows%2011%20x64-334155?style=flat-square" alt="Windows 11 x64" />
    <img src="https://img.shields.io/badge/stack-Rust%20%2B%20Tauri%20v2%20%2B%20React-0f172a?style=flat-square" alt="Rust + Tauri v2 + React" />
  </p>

  <p>
    <strong>简体中文</strong> · <a href="README.en.md">English</a> · <a href="CHANGELOG.md">更新日志</a> · <a href="docs/hardware-ground-truth-yaoshi-xxaf55.md">硬件实测基线</a>
  </p>
</div>

---

RevoLite 是一款基于 Rust + Tauri v2 编写的轻量级托盘硬件控制工具，设计参考 [G-Helper](https://github.com/seerge/g-helper) 的克制交互，用于替代资源占用偏高、常驻组件繁杂的官方控制中心，覆盖性能档位、功耗墙与风扇曲线、显卡直连（MUX）、三区 RGB 灯控、屏幕刷新率与出厂色域切换等日常高频功能。

## 核心特性

| 模块 | 功能说明 |
| :--- | :--- |
| **性能与热键** | 5 档切换（办公 / 均衡 / 静音狂暴 / 高能狂暴 / 自定义），原生监听机身物理切档热键（`AcpiTest_EventULong 0xB0`） |
| **功耗与风扇调校** | 一键强冷散热与恢复默认；4 套独立自定义方案，支持 CPU PL1/PL2/PL4、原生 TjMax/TCC 温控上限、GPU cTGP / Dynamic Boost、5 点交互式风扇曲线（`RamFan1p5` 16 点插值 + 高温安全底线） |
| **显卡输出模式 (MUX)** | 混合输出 / 独显直连 / 集显模式，通过 UEFI `OemMagicDoor` + `OemMagicVariable` 写入，自带写前备份与回读校验 |
| **三区 RGB 灯控** | 逐键 RGB 键盘（`ITE 048D:600B`）、前灯带（`ITE 048D:7001`，对齐官方波浪/彩虹帧率表）、A 面徽标（EC Shield / HID），支持离电关灯与键鼠闲置自动熄灭（`GetLastInputInfo`，无全局键盘钩子） |
| **屏幕与自动化** | 内屏亮度调节（`WmiMonitorBrightness`，混合/独显直连均可用）、刷新率切换（60Hz / 面板原生最高）、Windows 11 出厂 ICC 色域切换（原生 / sRGB / DCI-P3 / AdobeRGB，`mscms.dll` MHC2 + WCS）、插拔电自动切换（Type-C PD 自动限档防过载） |
| **交互与低开销** | Windows 11 原生无边框托盘弹窗（支持自由拖动、深浅主题、标题栏「固定窗口」便于监控与截图）、穿透式无抢焦底部 OSD 浮窗；收起到托盘后停止遥测轮询，避免唤醒 D3Cold 独显 |
| **安全与可逆接管** | EC 写入严格走寄存器/位掩码白名单 + 原子 RMW + 回读校验 + 失败自动回滚；检测到官方控制中心（`GCUBridge`）运行时自动锁定写入，并支持界面一键停用与原子恢复（内核驱动 `UWACPIDriver` 始终受保护） |

## 界面预览

<p align="center">
  <img src="docs/assets/screenshots/main.jpg" alt="RevoLite 主控制面板" width="380" />
  &nbsp;&nbsp;
  <img src="docs/assets/screenshots/tuning.png" alt="RevoLite 4 方案功耗与风扇曲线调校" width="380" />
</p>

## 机型支持与验证边界

硬件写入安全优先于覆盖面。**未经过平台白名单准入验证的机型默认进入只读状态**（可查看遥测与只读探测结果，拒绝写入 EC/NVRAM）。

| 机型 | 主板 / 平台标识 | BIOS / APVersion | GPU / 灯光硬件 | 验证状态 |
| :--- | :--- | :--- | :--- | :--- |
| **机械革命 耀世 16 Ultra** | `YAOSHI Series-XxAF55xx` (`BIOS_PROJECT_ID = IDY`) | `N.1.30MRO55` / `APVersion = 25` | RTX 5070 Ti Laptop + `048D:600B` + `048D:7001` + EC Shield | 已实机完整验收 |

### 如何反馈新机型适配
如果你使用其他同方 RTX 50 系笔记本（机械革命 / XMG / Eluktronics 等），请以管理员身份运行便携包中的命令行工具采集只读快照（**不写入任何硬件寄存器**），附在 Issue 中：

```powershell
.\revolite-cli.exe probe --json > probe.json
.\revolite-cli.exe audit --json > audit.json
```

## 下载与安装

前往 [GitHub Releases](https://github.com/Strandingsism/RevoLite/releases) 页面下载 `v0.6.2`：

- **绿色便携包（推荐）**：`RevoLite-v0.6.2-win64-portable.zip` — 包含单文件桌面程序 `RevoLite.exe` 与 CLI 工具 `revolite-cli.exe`，解压即用，零安装残留。
- **安装向导版（NSIS）**：`RevoLite-v0.6.2-win64-setup.exe` — 标准 Windows 安装程序，支持开始菜单快捷方式与控制面板卸载。
- **校验文件**：`SHA256SUMS.txt` — 下载后可用 PowerShell 校验：
  ```powershell
  Get-FileHash .\RevoLite-v0.6.2-win64-portable.zip -Algorithm SHA256
  ```

### 使用前注意事项
1. **依赖官方底层 ACPI 驱动**：RevoLite 依赖同方原厂内核驱动 `UWACPIDriver`（`\\.\ACPIDriver`）。**请勿卸载官方控制中心的底层内核驱动**；只需点击 RevoLite 底部的「官方控制中心」按钮一键停用用户态服务 `GCUBridge` 即可安全接管，随时可一键恢复。
2. **管理员权限 (UAC) 与 SmartScreen**：访问 EC IOCTL 与 UEFI NVRAM 需要管理员权限；开源发布包目前未购买商业代码签名证书，首次运行可能弹出 Windows SmartScreen 提示，核对 `SHA256SUMS.txt` 后点击「仍要运行」即可。
3. **系统要求**：Windows 11 x64（内置 WebView2 运行时；出厂色域切换依赖 Windows 11 `mscms.dll` MHC2 接口）。
4. **配置文件路径**：`%LOCALAPPDATA%\revolite\`（包含用户偏好 `preferences.json`、OEM 接管备份 `oem_takeover_backup.json` 与 MUX 写前备份）。

## 命令行工具 (`revolite-cli.exe`)

便携包附带 `revolite-cli.exe`，适合脚本调用与硬件排查：

```powershell
# 只读查看平台准入状态、实时遥测与 OEM 冲突检测
.\revolite-cli.exe probe
.\revolite-cli.exe status
.\revolite-cli.exe oem status

# 先 dry-run 演练，再接管或恢复官方控制中心
.\revolite-cli.exe oem takeover --dry-run
.\revolite-cli.exe oem takeover
.\revolite-cli.exe oem restore

# 切换性能模式 / 强冷 / 恢复默认
.\revolite-cli.exe mode balance
.\revolite-cli.exe mode turbo --submode silent
.\revolite-cli.exe fan-boost on
.\revolite-cli.exe reset

# 采集 EC 只读快照并做差量对比（跨平台支持 diff）
.\revolite-cli.exe ec snapshot --out before.json
.\revolite-cli.exe ec diff before.json after.json
```

## 从源码构建

### 环境要求
- Rust stable（`rust-version = 1.96`）
- Node.js 22+ 与 pnpm 10+

### Windows 原生构建
```powershell
# 1. 构建前端并运行前端单测
cd apps\desktop
pnpm install --frozen-lockfile
pnpm test
pnpm build
cd ..\..

# 2. 运行 Rust 核心单测并构建 CLI
cargo test --workspace
cargo build --release -p revolite-cli --target x86_64-pc-windows-msvc

# 3. 构建桌面端 EXE 与 NSIS 安装包
cd apps\desktop
pnpm dlx @tauri-apps/cli@2 build --bundles nsis --target x86_64-pc-windows-msvc
```

### WSL2 Linux 交叉编译 Windows 便携包
仓库内置基于 `cargo-xwin` 的 WSL2 交叉编译与打包脚本：

```bash
# 仅构建桌面端 RevoLite.exe
./scripts/build-desktop.sh --release

# 一键构建 GUI + CLI 并输出便携包与 SHA256SUMS.txt 到 dist/release/
./scripts/package-release.sh v0.6.2
```

## 架构概览

```text
├── crates/
│   ├── core/          # 硬件协议抽象、安全状态机、EC/WMI/NVRAM/HID/显示/色域 Win32 实现与单测
│   └── cli/           # revolite 命令行工具（只读诊断、快照对比、硬件控制与 OEM 接管）
├── apps/
│   └── desktop/       # Tauri v2 + React + TypeScript 桌面托盘主面板与穿透式 OSD 浮窗
├── docs/              # 硬件实测真值记录与视觉资源
├── scripts/           # WSL2 交叉编译与 Release 打包脚本
└── .github/workflows/ # CI 校验与 Tag 自动构建 Portable + NSIS Release
```

## 免责声明与开源协议

- **风险提示**：本工具直接读写笔记本嵌入式控制器（EC）、WMI 接口与 UEFI NVRAM。尽管内置了寄存器白名单、范围校验、写前备份与回读回滚保护，固件差异仍可能带来不可预期行为；请仅在已确认兼容的硬件上使用，并自行承担使用风险。
- 本项目基于 [MIT License](LICENSE) 开源；与机械革命（MECHREVO）、同方（TongFang）无官方隶属关系。
