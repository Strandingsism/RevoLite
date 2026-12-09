use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use revolite_core::config::load_json_optional;
use revolite_core::control::{PerformanceMode, TurboSubmode};
use revolite_core::snapshot::{diff_snapshots, EcDiffEntry, EcSnapshot};
use revolite_core::RevoError;

#[derive(Parser)]
#[command(
    name = "revolite-cli",
    version,
    about = "TongFang RTX 50-series hardware diagnostic and guarded control CLI (MVP v0.1)"
)]
struct Cli {
    /// Emit machine-readable JSON output
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliMode {
    Office,
    Balance,
    Turbo,
}

impl From<CliMode> for PerformanceMode {
    fn from(m: CliMode) -> Self {
        match m {
            CliMode::Office => PerformanceMode::Office,
            CliMode::Balance => PerformanceMode::Balance,
            CliMode::Turbo => PerformanceMode::Turbo,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum CliSubmode {
    Silent,
    Extreme,
}

impl From<CliSubmode> for TurboSubmode {
    fn from(s: CliSubmode) -> Self {
        match s {
            CliSubmode::Silent => TurboSubmode::Silent,
            CliSubmode::Extreme => TurboSubmode::Extreme,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum ToggleState {
    On,
    Off,
}

#[derive(Subcommand)]
enum Commands {
    /// Read-only hardware, DMI, UEFI NVRAM, EC, and WMI admission probe
    Probe,
    /// Strictly read-only deep hardware capability audit (ItemSupport registry, EC battery/toggles, NVRAM offsets, ITE HID, optional hotkey watch)
    Audit {
        /// Optional output JSON file path (direct UTF-8 write, avoids PowerShell pipe encoding issues)
        #[arg(long, short = 'o')]
        out: Option<PathBuf>,
        /// Optional duration in seconds to watch live WMI AcpiTest_EventULong & EC hotkey changes (read-only)
        #[arg(long, default_value_t = 0)]
        watch_events: u64,
    },
    /// Read-only D3Cold-safe system telemetry (CPU, GPU, fans, power, inferred EC mode)
    Status,
    /// Switch standard EC performance mode (guarded by dual-lock, allowlist, and rollback)
    Mode {
        /// Target standard performance mode
        mode: CliMode,
        /// Optional 50-series Turbo submode (only valid with `turbo`)
        #[arg(long)]
        submode: Option<CliSubmode>,
        /// Preview exact EC register changes without writing hardware
        #[arg(long)]
        dry_run: bool,
        /// Override competing-controller process/service check (never bypasses platform or allowlist gates)
        #[arg(long)]
        force: bool,
    },
    /// Toggle hardware Fan Boost clamp (0x0751 bit 6 only; preserves mode indicator)
    FanBoost {
        /// Target Fan Boost state
        state: ToggleState,
        /// Preview exact EC register changes without writing hardware
        #[arg(long)]
        dry_run: bool,
        /// Override competing-controller process/service check (never bypasses platform or allowlist gates)
        #[arg(long)]
        force: bool,
    },
    /// Panic-recovery reset: Balance mode + Fan Boost OFF + automatic EC fans
    Reset {
        /// Preview exact EC register changes without writing hardware
        #[arg(long)]
        dry_run: bool,
        /// Override competing-controller process/service check (never bypasses platform or allowlist gates)
        #[arg(long)]
        force: bool,
    },
    /// Inspect, take over, or restore user-mode OEM services (NEVER touches UWACPIDriver)
    Oem {
        #[command(subcommand)]
        action: OemAction,
    },
    /// Read-only EC RAM snapshot, diff, and live change watcher
    Ec {
        #[command(subcommand)]
        action: EcAction,
    },
}

#[derive(Subcommand)]
enum OemAction {
    /// Read-only inspection of UWACPIDriver, GCUBridge, competing processes, and legacy OpenRevo task
    Status,
    /// Explicitly back up and disable user-mode OEM controller services/processes
    Takeover {
        /// Also stop running legacy `open-revo.exe` and disable `\OpenRevo` scheduled task
        #[arg(long)]
        include_legacy_openrevo: bool,
        /// Preview planned service/process/task changes without applying them
        #[arg(long)]
        dry_run: bool,
    },
    /// Explicitly restore OEM services (and legacy task if disabled by revolite) from atomic backup
    Restore {
        /// Force OEM service (`GCUBridge`) to Auto + Running even if backup recorded Stopped/Manual
        #[arg(long)]
        force_oem_auto: bool,
        /// Preview planned restoration actions without applying them
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum EcAction {
    /// Capture a read-only EC register snapshot (optionally saved to JSON)
    Snapshot {
        /// Output JSON path
        #[arg(long, short = 'o')]
        out: Option<PathBuf>,
        /// Optional human label stored inside snapshot metadata (e.g. "balance", "turbo")
        #[arg(long)]
        label: Option<String>,
        /// Also read 96-byte RamFan1p5 table (0x0F00..=0x0F5F)
        #[arg(long)]
        full_ramfan: bool,
    },
    /// Compare two saved EC snapshot JSON files and print bit-level register diffs
    Diff {
        /// Path to baseline ("before") snapshot JSON
        before: PathBuf,
        /// Path to second ("after") snapshot JSON
        after: PathBuf,
    },
    /// Watch EC registers in real time and print any byte/bit changes (strictly read-only)
    Watch {
        /// Polling interval in milliseconds
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
        /// Total watch duration in seconds
        #[arg(long, default_value_t = 15)]
        duration_s: u64,
        /// Also watch 96-byte RamFan1p5 table (0x0F00..=0x0F5F)
        #[arg(long)]
        full_ramfan: bool,
        /// Ignore fan tachometer RPM registers (0x0464..=0x046C) to reduce noise
        #[arg(long, default_value_t = true)]
        ignore_rpm: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), RevoError> {
    match cli.command {
        Commands::Ec {
            action: EcAction::Diff { before, after },
        } => cmd_ec_diff(&before, &after, cli.json),
        other => run_platform_command(other, cli.json),
    }
}

fn cmd_ec_diff(before_path: &Path, after_path: &Path, json: bool) -> Result<(), RevoError> {
    let before: EcSnapshot = load_json_optional(before_path)?.ok_or_else(|| {
        RevoError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("snapshot not found: {}", before_path.display()),
        ))
    })?;
    let after: EcSnapshot = load_json_optional(after_path)?.ok_or_else(|| {
        RevoError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("snapshot not found: {}", after_path.display()),
        ))
    })?;

    let diffs = diff_snapshots(&before, &after);
    if json {
        println!("{}", serde_json::to_string_pretty(&diffs)?);
    } else {
        println!(
            "EC Diff: {} ({}) -> {} ({})",
            before_path.display(),
            before.label.as_deref().unwrap_or("unlabeled"),
            after_path.display(),
            after.label.as_deref().unwrap_or("unlabeled"),
        );
        print_diffs(&diffs);
    }
    Ok(())
}

fn print_diffs(diffs: &[EcDiffEntry]) {
    if diffs.is_empty() {
        println!("  (no register differences)");
        return;
    }
    println!(
        "  {:<8} {:<6} {:<34} {:<15} {:<8} {:<8} {:<8}",
        "Hex", "Dec", "Register", "Before -> After", "XOR", "+Bits", "-Bits"
    );
    for d in diffs {
        println!(
            "  {:<8} {:<6} {:<34} 0x{:02X} -> 0x{:02X}    0x{:02X}     0x{:02X}     0x{:02X}",
            d.hex_addr,
            d.addr,
            d.reg_name.as_deref().unwrap_or("(unknown)"),
            d.before,
            d.after,
            d.xor_mask,
            d.bits_set,
            d.bits_cleared
        );
    }
}

#[cfg(not(windows))]
fn run_platform_command(_cmd: Commands, _json: bool) -> Result<(), RevoError> {
    Err(RevoError::UnsupportedPlatform(
        "hardware probe/status/oem/snapshot/watch commands require Windows (on Linux/WSL, only `revolite-cli ec diff <before> <after>` is supported)".to_string(),
    ))
}

#[cfg(windows)]
fn print_tx_report(title: &str, rep: &revolite_core::safety::TransactionReport) {
    println!(
        "=== {title} ({}, applied_writes={}) ===",
        if rep.dry_run { "DRY-RUN" } else { "APPLIED" },
        rep.applied_writes
    );
    println!(
        "  {:<8} {:<34} {:<6} {:<15} {:<8} Reason",
        "Hex", "Register", "Mask", "Before -> After", "Kind"
    );
    for s in &rep.steps {
        let kind = if s.noop {
            "noop"
        } else if s.verify_readback {
            "verify"
        } else {
            "pulse"
        };
        println!(
            "  {:<8} {:<34} 0x{:02X}   0x{:02X} -> 0x{:02X}    {:<8} {}",
            s.hex_addr,
            s.reg_name.as_deref().unwrap_or("(unknown)"),
            s.mask,
            s.before,
            s.after,
            kind,
            s.reason
        );
    }
    if !rep.wmi_commands.is_empty() {
        print!("  WMI Commands:");
        for cmd in &rep.wmi_commands {
            print!(" 0x{cmd:016X}");
        }
        println!();
    }
}

#[cfg(windows)]
fn print_oem_action_report(rep: &revolite_core::oem_takeover::OemActionReport) {
    println!(
        "=== {} ({}) ===",
        rep.operation,
        if rep.dry_run { "DRY-RUN" } else { "APPLIED" }
    );
    println!(
        "Backup Path : {} (reused={})",
        rep.backup_path, rep.reused_existing_backup
    );
    if rep.actions.is_empty() {
        println!("Actions     : (none needed)");
    } else {
        println!("Actions:");
        for a in &rep.actions {
            println!("  - {a}");
        }
    }
    for n in &rep.notes {
        println!("Note        : {n}");
    }
}

#[cfg(windows)]
fn run_platform_command(cmd: Commands, json: bool) -> Result<(), RevoError> {
    use std::time::{Duration, Instant};

    use revolite_core::audit::{
        collect_ec_capability_audit, now_utc_rfc3339, AuditEventRecord, HardwareAuditReport,
        NvramAuditInfo,
    };
    use revolite_core::config::save_json_atomic;
    use revolite_core::control::{apply_fan_boost, apply_performance_mode, apply_reset};
    use revolite_core::oem::{inspect_oem_status, resolve_data_dir};
    use revolite_core::oem_takeover::{
        execute_oem_restore, execute_oem_takeover, RestoreOptions, TakeoverOptions,
    };
    use revolite_core::platform::probe_platform;
    use revolite_core::safety::{SafeEcController, WriteGuardPolicy};
    use revolite_core::snapshot::{capture_ec_snapshot, SnapshotOptions};
    use revolite_core::spec::ec;
    use revolite_core::telemetry::collect_system_status;
    use revolite_core::traits::{
        CpuTelemetryReader, DisplayManager, GpuStatus, SystemIdentityReader,
    };
    use revolite_core::win32::{
        enumerate_ite_hid_devices, enumerate_item_support_registry, watch_hardware_events_readonly,
        AcpiEcBus, Win32CpuTelemetry, Win32DisplayManager, Win32GpuTelemetry, Win32IdentityReader,
        Win32NvramReader, Win32OemController, Win32ProcessScanner, Win32ServiceInspector,
        WmiMulongTransport,
    };

    match cmd {
        Commands::Probe => {
            let ec_bus = AcpiEcBus::open_read_only();
            let wmi = WmiMulongTransport::new_read_only();
            let nvram = Win32NvramReader;
            let id_reader = Win32IdentityReader;
            let report = probe_platform(&ec_bus, &wmi, &nvram, &id_reader);

            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("=== revolite platform probe (read-only) ===");
                println!(
                    "Machine     : {} / {} (Board: {})",
                    report.identity.manufacturer,
                    report.identity.product_name,
                    report.identity.baseboard_product
                );
                println!(
                    "BIOS        : {} | Family: {} | BIOS_PROJECT_ID: {:?}",
                    report.identity.bios_version,
                    report.identity.system_family,
                    report.identity.bios_project_id
                );
                println!(
                    "UEFI NVRAM  : available={} ap_version={:?} len={:?} err={:?}",
                    report.nvram.available,
                    report.nvram.ap_version,
                    report.nvram.payload_len,
                    report.nvram.error
                );
                println!(
                    "ACPI EC     : available={} project_id={:?} real_id={:?} ap_exist={:?} sup1={:?} sup2={:?}",
                    report.ec.acpi_driver_available,
                    report.ec.project_id,
                    report.ec.platform_real_id,
                    report.ec.ap_exist,
                    report.ec.support_byte1.map(|v| format!("0x{v:02X}")),
                    report.ec.support_byte2.map(|v| format!("0x{v:02X}")),
                );
                println!(
                    "WMI MULong  : available={} turbo_submode_raw={:?} supported={}",
                    report.wmi.mulong_available,
                    report.wmi.turbo_submode_raw.map(|v| format!("0x{v:016X}")),
                    report.wmi.turbo_submode_supported
                );
                println!(
                    "Tier        : {:?} | Profile: {:?} | Write Admitted: {}",
                    report.tier, report.matched_profile, report.write_admitted
                );
                if !report.admission_reasons.is_empty() {
                    println!("Admission Blockers:");
                    for r in &report.admission_reasons {
                        println!("  - {r}");
                    }
                }
            }
            Ok(())
        }
        Commands::Audit { out, watch_events } => {
            let ec_bus = AcpiEcBus::open_read_only();
            let wmi = WmiMulongTransport::new_read_only();
            let nvram = Win32NvramReader;
            let id_reader = Win32IdentityReader;
            let cpu = Win32CpuTelemetry::new();

            let probe = probe_platform(&ec_bus, &wmi, &nvram, &id_reader);
            let item_support_registry = enumerate_item_support_registry();
            let nvram_audit = match Win32NvramReader::read_oem_magic_raw() {
                Ok(raw) => NvramAuditInfo::from_raw_bytes(&raw),
                Err(err) => NvramAuditInfo::unavailable(err.to_string()),
            };
            let ec_capabilities = collect_ec_capability_audit(&ec_bus);
            let hid_devices = enumerate_ite_hid_devices();
            let display = Win32DisplayManager.query_primary_display().ok();
            let os_power = cpu.sample_os_power().unwrap_or_default();

            let event_watch = if watch_events > 0 {
                eprintln!(
                    "Watching WMI AcpiTest_EventULong & EC hotkey registers for {watch_events}s (read-only)..."
                );
                eprintln!(
                    "Press physical performance mode button / Fn+Esc / Fn+Win now to record events."
                );
                Some(watch_hardware_events_readonly(
                    &ec_bus,
                    watch_events,
                    |ev| match ev {
                        AuditEventRecord::WmiEvent {
                            elapsed_ms,
                            properties,
                        } => {
                            eprintln!("  [+{elapsed_ms:>5}ms] WMI Event: {properties:?}");
                        }
                        AuditEventRecord::EcChange {
                            elapsed_ms,
                            hex_addr,
                            reg_name,
                            before,
                            after,
                            ..
                        } => {
                            eprintln!(
                                "  [+{elapsed_ms:>5}ms] EC {hex_addr} ({}) 0x{before:02X} -> 0x{after:02X}",
                                reg_name.as_deref().unwrap_or("unknown")
                            );
                        }
                    },
                ))
            } else {
                None
            };

            let report = HardwareAuditReport {
                schema_version: 1,
                captured_at_utc: now_utc_rfc3339(),
                probe,
                item_support_registry,
                nvram_audit,
                ec_capabilities,
                hid_devices,
                display,
                os_power,
                event_watch,
            };

            if let Some(ref path) = out {
                save_json_atomic(path, &report)?;
            }

            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("=== revolite deep hardware audit (read-only) ===");
                println!(
                    "Machine      : {} / {} (Board: {}, BIOS: {})",
                    report.probe.identity.manufacturer,
                    report.probe.identity.product_name,
                    report.probe.identity.baseboard_product,
                    report.probe.identity.bios_version
                );
                println!(
                    "ItemSupport  : {} registry entries",
                    report.item_support_registry.len()
                );
                for (k, v) in &report.item_support_registry {
                    println!("  - {k} = {v}");
                }
                println!(
                    "NVRAM Magic  : available={} len={:?} 0x33={:?} 0x43(AP)={:?} 0x62(MUX)={:?} 0x6E={:?} 0x6F={:?}",
                    report.nvram_audit.available,
                    report.nvram_audit.payload_len,
                    report.nvram_audit.offset_0x33.map(|v| format!("0x{v:02X}")),
                    report.nvram_audit.offset_0x43_ap_version,
                    report.nvram_audit.offset_0x62_mux.map(|v| format!("0x{v:02X}")),
                    report.nvram_audit.offset_0x6e.map(|v| format!("0x{v:02X}")),
                    report.nvram_audit.offset_0x6f.map(|v| format!("0x{v:02X}")),
                );
                if let Some(ref ec_cap) = report.ec_capabilities {
                    println!(
                        "EC Support   : sup1=0x{:02X} (boost={} lightbar={} winlock={}) | sup2=0x{:02X} (liquid={} bat_bit6={} lb_ec={} rgb_kb={}) | sup6=0x{:02X}",
                        ec_cap.support_byte1,
                        ec_cap.has_fan_boost,
                        ec_cap.has_lightbar,
                        ec_cap.has_win_lock,
                        ec_cap.support_byte2,
                        ec_cap.has_liquid_cooling_bit7,
                        ec_cap.has_battery_limit_bit6,
                        ec_cap.has_lightbar_ec_bit4,
                        ec_cap.has_rgb_kb_bit2,
                        ec_cap.support_byte6,
                    );
                    println!(
                        "EC Battery   : real_id={} gate=0x{:02X} (active={}) override=0x{:02X} mode=0x{:02X} up={} down={}",
                        ec_cap.battery.platform_real_id,
                        ec_cap.battery.battery_gate_status,
                        ec_cap.battery.battery_gate_active,
                        ec_cap.battery.battery_platform_override,
                        ec_cap.battery.battery_protection_mode,
                        ec_cap.battery.battery_limit_up,
                        ec_cap.battery.battery_limit_down,
                    );
                    println!(
                        "EC Toggles   : fn_lock=0x{:02X} usb_chg={} win_lock={} ac_rec={} cam_cut={} logo_lv={} lb_ctrl=0x{:02X} lb_rgb={:?} pwr=0x{:02X} (dc={} typec={})",
                        ec_cap.toggles.fn_lock_raw,
                        ec_cap.toggles.usb_charge_bit4,
                        ec_cap.toggles.win_lock_bit0,
                        ec_cap.toggles.ac_recovery_bit3,
                        ec_cap.toggles.camera_cutoff_bit3,
                        ec_cap.toggles.logo_brightness_3bit,
                        ec_cap.toggles.lightbar_ctrl,
                        ec_cap.toggles.lightbar_rgb,
                        ec_cap.toggles.power_status_raw,
                        ec_cap.toggles.dc_jack_bit0,
                        ec_cap.toggles.type_c_bits,
                    );
                }
                println!("ITE HID Devs : {} found", report.hid_devices.len());
                for d in &report.hid_devices {
                    println!(
                        "  - VID_{} PID_{} | {} | desc={:?}",
                        d.vid, d.pid, d.device_id, d.description
                    );
                }
                if let Some(ref watch) = report.event_watch {
                    println!(
                        "Event Watch  : duration={}s wmi_sub_ok={} events={} err={:?}",
                        watch.duration_s,
                        watch.wmi_event_subscription_ok,
                        watch.events.len(),
                        watch.wmi_event_error
                    );
                }
                if let Some(ref path) = out {
                    println!("Saved JSON   : {}", path.display());
                }
            }
            Ok(())
        }
        Commands::Status => {
            let ec_bus = AcpiEcBus::open_read_only();
            let cpu = Win32CpuTelemetry::new();
            let gpu = Win32GpuTelemetry;
            let report = collect_system_status(&ec_bus, &cpu, &gpu);

            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("=== revolite status (read-only, D3Cold-safe) ===");
                println!(
                    "CPU         : cores={} usage={:.1}% temp={:?}C freq={:?}/{:?} MHz",
                    report.cpu.logical_cores,
                    report.cpu.usage_pct.unwrap_or(0.0),
                    report.cpu.temp_c,
                    report.cpu.current_mhz,
                    report.cpu.max_mhz
                );
                match &report.gpu {
                    GpuStatus::Active { sample } => {
                        println!(
                            "GPU         : {} | {}C | {}% | {:.1}W | {}/{} MHz | VRAM {}/{} MB | P{}",
                            sample.name,
                            sample.temp_c,
                            sample.usage_pct,
                            sample.power_w,
                            sample.core_clock_mhz,
                            sample.mem_clock_mhz,
                            sample.vram_used_mb,
                            sample.vram_total_mb,
                            sample.pstate
                        );
                    }
                    GpuStatus::SleepingD3 {
                        adapter_name: Some(name),
                    } => {
                        println!("GPU         : {name} | Sleeping (D3Cold, not woken)");
                    }
                    GpuStatus::SleepingD3 { adapter_name: None } => {
                        println!("GPU         : Sleeping (D3Cold, not woken)");
                    }
                    GpuStatus::Unavailable { reason } => {
                        println!("GPU         : Unavailable ({reason})");
                    }
                }
                if let (Some(cf), Some(gf)) = (&report.cpu_fan, &report.gpu_fan) {
                    println!(
                        "Fans        : CPU={} RPM (raw=[0x{:02X},0x{:02X}] valid={}) | GPU={} RPM (raw=[0x{:02X},0x{:02X}] valid={})",
                        cf.rpm, cf.raw_bytes[0], cf.raw_bytes[1], cf.valid,
                        gf.rpm, gf.raw_bytes[0], gf.raw_bytes[1], gf.valid,
                    );
                } else {
                    println!("Fans        : unavailable (EC offline)");
                }
                println!(
                    "Power       : OS_AC={:?} Bat={:?}% Charging={:?} | EC_raw={:?} DC_Jack={:?}",
                    report.power.os_power.ac_online,
                    report.power.os_power.battery_percent,
                    report.power.os_power.is_charging,
                    report
                        .power
                        .ec_power_status_raw
                        .map(|v| format!("0x{v:02X}")),
                    report.power.ec_dc_jack_connected,
                );
                if let Some(mode) = &report.ec_mode {
                    println!(
                        "EC Mode     : {:?} | APExist={} FanBoost(clamp={}, status={}) SubmodeBit0={} Custom={}",
                        mode.inferred_mode,
                        mode.ap_exist,
                        mode.fan_boost_clamp,
                        mode.fan_boost_status,
                        mode.turbo_submode_bit0,
                        mode.custom_mode_flag,
                    );
                    println!(
                        "EC Raw      : mode_idx=0x{:02X} trig=0x{:02X} stat=0x{:02X} clamp=0x{:02X} turbo_trig=0x{:02X} sub=0x{:02X} custom=0x{:02X} oem=0x{:02X}",
                        mode.raw_mode_index,
                        mode.raw_trigger_byte,
                        mode.raw_status_byte,
                        mode.raw_fan_boost_clamp,
                        mode.raw_turbo_trigger,
                        mode.raw_turbo_submode_byte,
                        mode.raw_custom_mode,
                        mode.raw_ap_oem_byte,
                    );
                }
                for w in &report.warnings {
                    println!("Warning     : {w}");
                }
            }
            Ok(())
        }
        Commands::Oem {
            action: OemAction::Status,
        } => {
            let procs = Win32ProcessScanner;
            let svcs = Win32ServiceInspector;
            let report = inspect_oem_status(&procs, &svcs)?;

            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("=== revolite oem status (read-only) ===");
                println!("Data Dir    : {}", report.data_dir);
                println!(
                    "Assessment  : {:?} | Write Blocked by Conflict: {}",
                    report.assessment, report.write_blocked_by_conflict
                );
                println!("Protected Kernel Drivers (NEVER stopped):");
                for d in &report.protected_kernel_drivers {
                    println!(
                        "  - {:<14} state={:?} start={:?}",
                        d.name, d.state, d.start_mode
                    );
                }
                println!("OEM User-Mode Services:");
                for s in &report.oem_services {
                    println!(
                        "  - {:<14} state={:?} start={:?}",
                        s.name, s.state, s.start_mode
                    );
                }
                println!(
                    "Legacy Task : {} exists={} state={}",
                    report.legacy_openrevo_task.name,
                    report.legacy_openrevo_task.exists,
                    report.legacy_openrevo_task.state
                );
                println!("Competing Processes:");
                if report.competing_processes.is_empty() {
                    println!("  (none)");
                } else {
                    for p in &report.competing_processes {
                        println!("  - {} (pid={})", p.name, p.pid);
                    }
                }
                for note in &report.notes {
                    println!("Note        : {note}");
                }
            }
            Ok(())
        }
        Commands::Mode {
            mode,
            submode,
            dry_run,
            force,
        } => {
            let ec_bus = if dry_run {
                AcpiEcBus::open_read_only()
            } else {
                AcpiEcBus::open_read_write()
            };
            let wmi = if dry_run {
                WmiMulongTransport::new_read_only()
            } else {
                WmiMulongTransport::new_read_write()
            };
            let nvram = Win32NvramReader;
            let id_reader = Win32IdentityReader;
            let procs = Win32ProcessScanner;
            let svcs = Win32ServiceInspector;

            let probe = probe_platform(&ec_bus, &wmi, &nvram, &id_reader);
            let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);
            let policy = WriteGuardPolicy {
                allow_competing_controllers: force,
                verify_readback: true,
            };
            let perf_mode: PerformanceMode = mode.into();
            let perf_sub: Option<TurboSubmode> = submode.map(Into::into);
            let rep = apply_performance_mode(&ctrl, &probe, policy, dry_run, perf_mode, perf_sub)?;

            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                print_tx_report(&format!("revolite mode {perf_mode:?}"), &rep);
            }
            Ok(())
        }
        Commands::FanBoost {
            state,
            dry_run,
            force,
        } => {
            let ec_bus = if dry_run {
                AcpiEcBus::open_read_only()
            } else {
                AcpiEcBus::open_read_write()
            };
            let wmi = WmiMulongTransport::new_read_only();
            let nvram = Win32NvramReader;
            let id_reader = Win32IdentityReader;
            let procs = Win32ProcessScanner;
            let svcs = Win32ServiceInspector;

            let probe = probe_platform(&ec_bus, &wmi, &nvram, &id_reader);
            let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);
            let policy = WriteGuardPolicy {
                allow_competing_controllers: force,
                verify_readback: true,
            };
            let enable = matches!(state, ToggleState::On);
            let rep = apply_fan_boost(&ctrl, &probe, policy, dry_run, enable)?;

            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                print_tx_report(
                    if enable {
                        "revolite fan-boost on"
                    } else {
                        "revolite fan-boost off"
                    },
                    &rep,
                );
            }
            Ok(())
        }
        Commands::Reset { dry_run, force } => {
            let ec_bus = if dry_run {
                AcpiEcBus::open_read_only()
            } else {
                AcpiEcBus::open_read_write()
            };
            let wmi = WmiMulongTransport::new_read_only();
            let nvram = Win32NvramReader;
            let id_reader = Win32IdentityReader;
            let procs = Win32ProcessScanner;
            let svcs = Win32ServiceInspector;

            let probe = probe_platform(&ec_bus, &wmi, &nvram, &id_reader);
            let ctrl = SafeEcController::new(&ec_bus, &wmi, &procs, &svcs);
            let policy = WriteGuardPolicy {
                allow_competing_controllers: force,
                verify_readback: true,
            };
            let rep = apply_reset(&ctrl, &probe, policy, dry_run)?;

            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                print_tx_report("revolite reset", &rep);
            }
            Ok(())
        }
        Commands::Oem {
            action:
                OemAction::Takeover {
                    include_legacy_openrevo,
                    dry_run,
                },
        } => {
            let data_dir = resolve_data_dir();
            let procs = Win32ProcessScanner;
            let svcs = Win32ServiceInspector;
            let ctrl = Win32OemController;
            let rep = execute_oem_takeover(
                &data_dir,
                &procs,
                &svcs,
                &ctrl,
                TakeoverOptions {
                    dry_run,
                    include_legacy_openrevo,
                },
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                print_oem_action_report(&rep);
            }
            Ok(())
        }
        Commands::Oem {
            action:
                OemAction::Restore {
                    force_oem_auto,
                    dry_run,
                },
        } => {
            let data_dir = resolve_data_dir();
            let svcs = Win32ServiceInspector;
            let ctrl = Win32OemController;
            let rep = execute_oem_restore(
                &data_dir,
                &svcs,
                &ctrl,
                RestoreOptions {
                    dry_run,
                    force_oem_auto,
                },
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                print_oem_action_report(&rep);
            }
            Ok(())
        }
        Commands::Ec {
            action:
                EcAction::Snapshot {
                    out,
                    label,
                    full_ramfan,
                },
        } => {
            let ec_bus = AcpiEcBus::open_read_only();
            let id = Win32IdentityReader.read_identity()?;
            let opts = SnapshotOptions {
                include_ramfan: full_ramfan,
                label,
            };
            let snap = capture_ec_snapshot(&ec_bus, id, &opts)?;

            if let Some(path) = out {
                save_json_atomic(&path, &snap)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&snap)?);
                } else {
                    println!(
                        "Saved EC snapshot ({} registers across {:?}) to {}",
                        snap.registers.len(),
                        snap.regions,
                        path.display()
                    );
                }
            } else if json {
                println!("{}", serde_json::to_string_pretty(&snap)?);
            } else {
                println!(
                    "=== EC Snapshot ({} registers, regions={:?}) ===",
                    snap.registers.len(),
                    snap.regions
                );
                for reg in &snap.known_registers {
                    println!(
                        "  {} ({:<4}) {:<34} = {} ({})",
                        reg.hex_addr, reg.addr, reg.name, reg.hex_value, reg.binary
                    );
                }
            }
            Ok(())
        }
        Commands::Ec {
            action:
                EcAction::Watch {
                    interval_ms,
                    duration_s,
                    full_ramfan,
                    ignore_rpm,
                },
        } => {
            let ec_bus = AcpiEcBus::open_read_only();
            let id = Win32IdentityReader.read_identity()?;
            let opts = SnapshotOptions {
                include_ramfan: full_ramfan,
                label: Some("watch".to_string()),
            };
            let mut prev = capture_ec_snapshot(&ec_bus, id.clone(), &opts)?;
            let start = Instant::now();
            let deadline = Duration::from_secs(duration_s.max(1));
            let sleep_dur = Duration::from_millis(interval_ms.max(100));

            if !json {
                println!(
                    "Watching {} EC registers every {}ms for {}s (read-only; switch modes now)...",
                    prev.registers.len(),
                    sleep_dur.as_millis(),
                    deadline.as_secs()
                );
            }

            let mut events = Vec::new();
            while start.elapsed() < deadline {
                std::thread::sleep(sleep_dur);
                let curr = capture_ec_snapshot(&ec_bus, id.clone(), &opts)?;
                let mut diffs = diff_snapshots(&prev, &curr);
                if ignore_rpm {
                    diffs.retain(|d| {
                        !matches!(
                            d.addr,
                            ec::ADDR_MAIN_FAN_RPM_B1
                                | ec::ADDR_MAIN_FAN_RPM_B2
                                | ec::ADDR_SECOND_FAN_RPM_B1
                                | ec::ADDR_SECOND_FAN_RPM_B2
                                | ec::ADDR_LIVE_TACH_COUNTER
                                | ec::ADDR_LIVE_TEMP_1
                                | ec::ADDR_LIVE_TEMP_2
                        )
                    });
                }
                if !diffs.is_empty() {
                    let elapsed_ms = start.elapsed().as_millis() as u64;
                    if json {
                        events.push(serde_json::json!({
                            "elapsed_ms": elapsed_ms,
                            "diffs": diffs,
                        }));
                    } else {
                        println!("\n[+{elapsed_ms} ms] {} register(s) changed:", diffs.len());
                        print_diffs(&diffs);
                    }
                    prev = curr;
                }
            }

            if json {
                println!("{}", serde_json::to_string_pretty(&events)?);
            } else {
                println!("\nWatch completed.");
            }
            Ok(())
        }
        Commands::Ec {
            action: EcAction::Diff { .. },
        } => unreachable!("handled cross-platform above"),
    }
}
