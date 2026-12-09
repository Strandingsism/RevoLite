# 本机实测硬件真值记录（MECHREVO YAOSHI Series-XxAF55xx）

记录日期：2026-12-09  
采集工具：`revolite-cli.exe`（原内部原型 `revoctl.exe` 阶段 A 纯只读构建，Windows 管理员 PowerShell 执行）  
采集样本：`probe.json`、`status.json`、`oem_status.json`、`baseline.json`（377 字节 EC 快照）、`watch.txt`（30 秒 500ms 间隔实时差量）

---

## 1. 平台标识与准入基线

| 字段 | 实测真值 | 来源 |
| :--- | :--- | :--- |
| Manufacturer / Product | `MECHREVO` / `YAOSHI Series` | `HKLM\HARDWARE\DESCRIPTION\System\BIOS` |
| BaseBoardProduct | `YAOSHI Series-XxAF55xx` | `HKLM\HARDWARE\DESCRIPTION\System\BIOS` |
| BIOSVersion / Family | `N.1.30MRO55` / `ARL` | `HKLM\HARDWARE\DESCRIPTION\System\BIOS` |
| `BIOS_PROJECT_ID` | `IDY` | `HKLM\SOFTWARE\OEM\GamingCenter2\ItemSupport` |
| `APVersionCheck`（注册表） | `25` | `HKLM\SOFTWARE\OEM\GamingCenter2\ItemSupport` |
| `IsTurboSubModeSupport`（注册表） | `1`（`true`） | `HKLM\SOFTWARE\OEM\GamingCenter2\ItemSupport` |
| UEFI NVRAM `OemMagicVariable` | 可读，长度 `180 B`，偏移 `0x43` 实测 `APVersion = 25` | `GetFirmwareEnvironmentVariableW`（需管理员） |
| `\\.\ACPIDriver` | 可用（`UWACPIDriver` 状态 `running / manual`） | Win32 IOCTL `0x9C40A488` |
| EC `ADDR_PROJECT_ID (0x0740 / 1856)` | `26` | ACPI EC 实读 |
| EC `ADDR_PLATFORM_REAL_ID (0x07C3 / 1987)` | `7` | ACPI EC 实读 |
| EC `ADDR_AP_OEM_BYTE (0x0741 / 1857)` | `0x81`（129，Bit 0 `APExist = 1`） | ACPI EC 实读 |
| EC `ADDR_SUPPORT_BYTE1 (0x0765 / 1893)` | `0xE1`（225） | ACPI EC 实读 |
| EC `ADDR_SUPPORT_BYTE2 (0x0766 / 1894)` | `0x90`（144） | ACPI EC 实读 |
| EC `ADDR_AP_BIOS_BYTE (0x07A4 / 1956)` | `0x80`（128） | ACPI EC 实读 |
| WMI `AcpiTest_MULong` | 可用；查询 `0x5_0000_0008` 返回 `0x08`（**非 `0x55`**） | COM MTA `root\WMI` |

### 关键纠正 1：狂暴子模式能力判定
- 旧参考代码将 `AcpiTest_MULong(0x5_0000_0008)` 返回低字节 `0x55` 作为主判据；在本机（`APVersion = 25`）上该查询实际返回 `0x08`。
- 本机狂暴子模式能力由 `IsTurboSubModeSupport = 1` 与 `APVersion >= 25` 确认，且已在第 3 节的实时差量中实证生效。

---

## 2. 遥测与 OEM 共存现状实测

### 2.1 只读遥测（`status.json`）
- **CPU**：24 逻辑核，采样正常（`GetSystemTimes` + `CallNtPowerInformation`）。
- **GPU**：`NVIDIA GeForce RTX 5070 Ti Laptop GPU`，进程内按需 `nvml.dll` 采样正常（`48°C`、`16.9W`、`VRAM 283/12227 MB`、`P0`），零 `nvidia-smi` 子进程。
- **双风扇转速**：
  - CPU 风扇 `0x0464/0x0465` 实读 `[0x0B, 0x1C]` → **`2844 RPM`**（`baseline.json` 中 `[0x0B, 0xE1]` → `3041 RPM`）；
  - GPU 风扇 `0x046C/0x046B` 实读 `[0x05, 0xA5]` → **`1445 RPM`**；
  - **结论**：双风扇均为大端序 `(B1 << 8) | B2`，地址顺序 `(1124, 1125)` 与 `(1132, 1131)` 实证无误。
- **供电**：`ADDR_POWER_STATUS (0x07CC / 1996) = 0x81`（Bit 0 `DC_JACK = 1`），与 OS AC 在线状态一致。

### 2.2 OEM 服务与旧版 `open-revo` 现状（`oem_status.json`）
- `UWACPIDriver`：`running / manual`（受保护内核驱动，严禁停用）。
- `GCUBridge`：`stopped / manual`（已被本机旧版 `open-revo` 提前停用并改为手动）。
- 竞争进程：检测到两个 `open-revo.exe`（PID `14200`、`16736`）。
- 计划任务 `\OpenRevo`：经 Task Scheduler 2.0 COM 读取状态为 `running`（无中文代码页乱码）。
- **PowerShell 管道编码注意**：在中文 Windows PowerShell 中使用 `.\revolite-cli.exe ... | Set-Content -Encoding utf8` 时，PowerShell 会按默认控制台代码页（CP936）错误解码 `revolite-cli.exe` 输出的 UTF-8 中文路径（如 `GCUBridge.exe` 所在中文目录）后再重编码；直接用 `-o <file>` 写盘或先设置 `[Console]::OutputEncoding = [Text.UTF8Encoding]::new()` 无此问题。

---

## 3. EC 切换实测差量真值（`watch.txt`）

起始态（`baseline.json`）：自定义模式（Custom），关键初值如下：
- `0x0706 (1798) ADDR_CUSTOM_MODE = 0x41`（Bit 0 = 1）
- `0x0726 (1830) ADDR_AC_RECOVERY = 0x80`（Bit 7 白灯覆盖 = 1）
- `0x0727 (1831) ADDR_CAMERA_CUTOFF = 0xC8`（Bit 6 白灯覆盖 = 1，Bit 3 保留）
- `0x0735 (1845) ADDR_TURBO_SUBMODE_OR_OFFICE_PL2 = 0x2D`（高 7 位 `0x2C`，Bit 0 = 1）
- `0x0751 (1873) ADDR_FAN_BOOST_CLAMP = 0xB0`
- `0x07AB (1963) ADDR_MODE_INDEX = 0x71`（Logo 亮度 `[7:5] = 0x60`，**Bit 4 = `0x10`**，Bit 0 = `0x01`）
- `0x07C5 (1989) ADDR_FAN_ISOLATED = 0x80`（Bit 7 独立风扇控制 = 1）

按时间顺序实测的 6 次切换差量：

| 时间戳 | 切换动作 | 核心控制寄存器变化 | EC 固件自动响应（无需软件写功耗墙） |
| :--- | :--- | :--- | :--- |
| `+2081 ms` | Custom → **办公 (Office)** | `0x0706: 0x41→0x40`（清 Custom Bit 0）<br>`0x0726: 0x80→0x00`（清 Bit 7）<br>`0x0727: 0xC8→0x88`（清 Bit 6，保 Bit 3）<br>`0x0751: 0xB0→0xA0`（办公基准 `0xA0`）<br>`0x07AB: 0x71→0x61`（清 Bit 4 `0x10`）<br>`0x07C5: 0x80→0x00`（清 Bit 7 退出独立风扇）<br>`0x0767: 0x00→0x08`（静音触发脉冲） | `+2602 ms` EC 自动将 `0x0767` 清回 `0x00`、`0x045B` 清回 `0x00`；EC 自动加载出厂办公功耗表至 `0x0783..0x0786`（`45W / 45W / 145W / TCC=20`）；`0x07E8: 0xB8→0x88`。 |
| `+5760 ms` | 办公 → **均衡 (Balance)** | `0x0751: 0xA0→0x00`（均衡基准 `0x00`）<br>`0x07AB` 保持 `0x61`<br>`0x0767: 0x00→0x20`（触发脉冲） | `+6281 ms` EC 自动将 `0x0767` 清回 `0x00`；EC 自动更新 `0x0783/0x0784` 为 `55W / 65W`、`0x07E8: 0x88→0x08`。 |
| `+11543 ms` | 均衡 → **狂暴·高能 (Turbo Extreme)** | `0x07AB: 0x61→0x71`（**置 Bit 4 `0x10`**）<br>`0x0751: 0x00→0x10`（狂暴基准 `0x10`）<br>`0x0735: 0x2D→0x2C`（**仅清 Bit 0**，高 7 位不变）<br>`0x0767: 0x00→0x20`（触发脉冲） | `+12064 ms` EC 自动将 `0x0767` 清回 `0x00`；EC 自动加载出厂狂暴功耗表至 `0x0783..0x0786`（`210W / 210W / 230W / TCC=7`）；`0x07D5 DB_WATTS2: 0x0F→0x19 (25W)`；`0x07E8: 0x08→0x18`。 |
| `+16804 ms` | 狂暴·高能 → **狂暴·静音 (Turbo Silent)** | `0x0735: 0x2C→0x2D`（**仅置 Bit 0**）<br>`0x0767: 0x00→0x20`（触发脉冲）+ WMI `0x5_0000_0009` | `+17332 ms` EC 自动将 `0x0767` 清回 `0x00`；BIOS/EC 置位 `0x0786` Bit 7（`0x07→0x87`）；**未触碰任何 `RamFan1p5` 字节**。 |
| `+21542 ms` | **强冷开 (Fan Boost ON)** | `0x0751: 0x10→0x50`（**仅置 Bit 6 `0x40`**，保留高 4 位 `0x10`） | `+22066 ms` EC 自动置位 `0x0768 ADDR_STATUS_BYTE` Bit 2（`0x00→0x04`），双风扇占空比 `0x075B/0x075C` 拉升至 `0xC8`（满速）。无需脉冲、无需动风扇表。 |
| `+27326 ms` | **强冷关 (Fan Boost OFF)** | `0x0751: 0x50→0x10`（**仅清 Bit 6 `0x40`**，保留高 4 位 `0x10`） | EC 自动清除 `0x0768` Bit 2（`0x04→0x00`），双风扇占空比立即从 `0xC8` 回落至 `0x58→0x55` 恢复自动控制。 |

### 噪声/动态传感器寄存器识别（用于 `ec watch` 降噪）
- `0x0701 (1793)`、`0x0703 (1795)`：EC 实时温度传感器读数（每秒跳变 `0x28..0x5C`）。
- `0x046D (1133)`、`0x075B (1883)`、`0x075C (1884)`：实时风扇状态/占空比动态读数。

---

## 4. 对阶段 A 修正与阶段 B 设计的直接约束

1. **修正狂暴模式位解码**：`ADDR_MODE_INDEX (0x07AB)` 的狂暴位为 **Bit 4 (`0x10`)**，而非旧机型的 `0x02`；写入与解码均须严格保留 Logo 亮度 `[7:5]` 与 Bit 0。
2. **区分自清脉冲寄存器与状态寄存器**：`ADDR_TRIGGER_BYTE (0x0767)` 为 EC 自清脉冲寄存器，写入后 EC 会自动清回 `0x00`；事务引擎 `SafeEcController` 须对其标记 `verify_readback: false` 且不入回滚栈，其余状态寄存器继续保持严格回读校验与失败回滚。
3. **退出 Custom 模式必须清 `ADDR_FAN_ISOLATED (0x07C5)` Bit 7**：已将 `0x07C5`（仅限 `allowed_mask = 0x80`）加入 MVP 静态写白名单，保证从 Custom 切标准模式或 `reset` 时退出独立风扇锁定。
4. **标准模式不覆写 96B `RamFan1p5`**：`watch.txt` 中 `0x0F00..0x0F5F` 变化来自旧版 `open-revo` 主动写入；EC 固件自身已根据模式位加载出厂功耗表，阶段 B 标准模式切换不碰 `RamFan1p5`，把写面压到最小。
5. **固化 L2 离线回放基线**：将 `baseline.json`（脱敏且无个人隐私）纳入 `crates/core/tests/fixtures/mechrevo_yaoshi_xxaf55_baseline.json`，每次提交离线回归。

---

## 5. 阶段 B L4 真机验收实测记录（`phase_b.log`）

2026-12-09 在管理员 PowerShell 实测通过（全程零报错、零回滚，灯光与风扇同步响应）：

| 步骤 | 命令 | 实际写入数 | 回读与物理状态核验 |
| :--- | :--- | :---: | :--- |
| 0. 冲突拦截 | `mode balance --dry-run`（旧版 `open-revo` 运行中） | 0 | 正确拦截双进程 `open-revo.exe`（PID 14200 / 16736） |
| 1. 预演 | `mode office --dry-run`（退出 `open-revo` 后） | 0 | 8 项计划与实写逐字节一致，`CleanIdle` |
| 2. 办公模式 | `mode office` | 8 | `0x0706: 0x41→0x40`、`0x07C5: 0x80→0x00`、`0x0751→0xA0`、`0x07AB: 0x71→0x61`；脉冲自清 `0x00`；`CPU 2057 / GPU 1837 RPM` |
| 3. 均衡模式 | `mode balance` | 2 | `0x0751: 0xA0→0x00` + 脉冲；**RTX 5070 Ti 进入 D3Cold 休眠且后续 6 次 `status` 均未唤醒** |
| 4. 狂暴高能 | `mode turbo --submode extreme` | 4 + WMI | `0x07AB→0x71`、`0x0751→0x10`、`0x0735: 0x2D→0x2C` + WMI `0x5_0000_000A`；GPU 风扇升至 `2258 RPM` |
| 5. 狂暴静音 | `mode turbo --submode silent` | 2 + WMI | `0x0735: 0x2C→0x2D` + 脉冲 + WMI `0x5_0000_0009` |
| 6. 强冷开 | `fan-boost on` | 1 | 仅改 `0x0751` Bit 6（`0x10→0x50`）；5s 后 `0x0768=0x04`，双风扇拉升至 **`CPU 4889 / GPU 4818 RPM`** |
| 7. 强冷关 | `fan-boost off` | 1 | 仅清 `0x0751` Bit 6（`0x50→0x10`）；5s 后 `0x0768=0x00`，双风扇回落至 **`CPU 1974 / GPU 2002 RPM`** |
| 8. 一键复位 | `reset` | 3 | 回到 `Balance`（`0x07AB=0x61`, `0x0751=0x00`），`CPU 1871 / GPU 1877 RPM` |
| 9–10. 接管恢复 | `oem takeover` → `oem restore` | — | `GCUBridge` `Manual → Disabled → Manual` 无损往返，备份原子建删，`UWACPIDriver` 全程 `Running/Manual` 未受影响 |

---

## 6. v0.3 阶段 A 深度只读体检实测真值（`audit.json`）

2026-12-09 使用 `revoctl.exe audit --watch-events 15` 采集（全程零写入）：

### 6.1 原厂能力清单（`HKLM\SOFTWARE\OEM\GamingCenter2\ItemSupport`，共 49 项）
- **原厂明确支持（`= 1`）**：
  - 性能与散热：`PerformanceReady`、`TurboModeSupport`、`IsTurboSubModeSupport`、`FanBoostBtnSupport`、`FanSettingsSupport`、`RamFan1p5Support`、`CPUPerformanceAndOverClockMenuSupport`、`OcSettingsSupport`、`LiquidCoolingSupport`、`LiquidCoolingAutoModeSupport`、`SystemMonitorSupport`
  - 外设与灯光：`KeyboardSupport`（`KeyboardType = 7`）、`LightbarSupport`、`RGBLightbarSupport`、`AcRecoverySwitchSupport`、`DispalyRefresh = 2`
  - 显卡切换：`DGpuDirectConnectionSupport = 1`
- **原厂未开放 / 不支持（`= 0` 或无对应项）**：
  - **电池限充**：`ItemSupport` 中无电池限充键，`EC SUPPORT_BYTE2 (0x0766) = 0x90` 的 Bit 6 为 `0`，`0x0742 = 0x22`（Bit 2 门控 = `0`），`0x0770 = 0xFF`（未解锁），`0x07B9=60 / 0x07D0=55` 为未生效初值。**桌面主面板默认隐藏电池限充，不贸然写 `0x0770` 绕过门控。**
  - `TypeCSupport = 0`、`LocalDimmingSupport = 0`、`LCDOverdriveSupport = 0`、`NumPadSupport = 0`、`MicNoiseReductionSupport = 0`、`SilentPerformanceModeSwitch = 0`。

### 6.2 实体模式键 WMI 与 EC 联动实测（`AcpiTest_EventULong`）
- WMI 订阅 `SELECT * FROM AcpiTest_EventULong`（`root\WMI`，`ACPI\PNP0C14\1_0`）工作正常，负载属性名为 **`ULong`**。
- 按下实体性能模式切换键发出 **`ULong = 176 (0xB0)`**。
- **关键实测纠正**：当 `APExist = 1` 且无其他后台控制软件接管时，EC 固件会将实体模式键切档权完全委托给用户态软件（`audit.json` 中 200ms 后的切档由当时后台软件响应产生，而非 EC 自行切档）。
- **实现策略**：收到 `ULong = 0xB0` 时做 350ms 防抖，先读一次 EC 模式并在 120ms 后复读；若 EC 未自行变化则由 RevoLite 主动循环切到下一档（`办公 → 均衡 → 静音狂暴 → 高能狂暴 → 自定义 → 办公`），若固件已自行变化则只同步托盘/UI 与记忆，兼顾响应且不连跳。
- 同步捕获到组合键 WMI 事件 `ULong = 168 (0xA8)`（期间 `0x074E`、`0x0768` 未变动）。

### 6.3 NVRAM 与 ITE HID 真值（供 v0.5 复用）
- `OemMagicVariable`（180 字节）：`0x33 = 0x00`、`0x43 (APVersion) = 25`、**`0x62 (MUX) = 0x04`**、`0x6E = 0x01`、`0x6F = 0x00`。
- ITE HID 设备：`HID\VID_048D&PID_600B`（`MI_00`/`MI_01`，逐键 RGB 键盘）与 `HID\VID_048D&PID_7001`（`MI_00`/`MI_01`，前灯带）均在线。
