//! Safety-guarded transactional EC controller.
//!
//! Enforces:
//! 1. Verified 50-series machine admission gate before any write.
//! 2. Competing-controller detection (processes + OEM services) before any write.
//! 3. Static EC address + bitmask allowlist validation before touching hardware.
//! 4. Single non-reentrant transaction lock (zero self-deadlock).
//! 5. Atomic RMW computation, optional `--dry-run`, post-write readback verification,
//!    and automatic reverse-order rollback on write/WMI/readback failure.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::error::{Result, RevoError, SafetyViolation};
use crate::platform::PlatformProbeReport;
use crate::spec::{
    allowlist_mask, ec, lookup_register, COMPETING_PROCESS_NAMES, COMPETING_SERVICE_NAMES,
};
use crate::traits::{EcBus, ProcessScanner, ServiceInspector, ServiceRunState, WmiTransport};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcWriteOp {
    pub addr: u16,
    /// Bits within the byte to modify (`new = (old & !mask) | (value_bits & mask)`).
    pub mask: u8,
    /// Target bits (only bits inside `mask` are applied).
    pub value_bits: u8,
    /// If `false`, this register is a self-clearing EC pulse (e.g. `ADDR_TRIGGER_BYTE 0x0767`)
    /// that firmware clears back to 0 automatically; skip post-write readback and rollback stack.
    pub verify_readback: bool,
    pub reason: String,
}

impl EcWriteOp {
    pub fn new(addr: u16, mask: u8, value_bits: u8, reason: impl Into<String>) -> Self {
        Self {
            addr,
            mask,
            value_bits,
            verify_readback: true,
            reason: reason.into(),
        }
    }

    /// Constructs a write to a self-clearing EC pulse register (skips readback verification).
    pub fn pulse(addr: u16, mask: u8, value_bits: u8, reason: impl Into<String>) -> Self {
        Self {
            addr,
            mask,
            value_bits,
            verify_readback: false,
            reason: reason.into(),
        }
    }

    pub fn compute_next(&self, current: u8) -> u8 {
        (current & !self.mask) | (self.value_bits & self.mask)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedEcWrite {
    pub addr: u16,
    pub hex_addr: String,
    pub reg_name: Option<String>,
    pub mask: u8,
    pub before: u8,
    pub after: u8,
    pub noop: bool,
    pub verify_readback: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransactionReport {
    pub dry_run: bool,
    pub applied_writes: usize,
    pub steps: Vec<PlannedEcWrite>,
    pub wmi_commands: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteGuardPolicy {
    pub allow_competing_controllers: bool,
    pub verify_readback: bool,
}

impl Default for WriteGuardPolicy {
    fn default() -> Self {
        Self {
            allow_competing_controllers: false,
            verify_readback: true,
        }
    }
}

/// Validates a single EC write op against the static address/bitmask allowlist and
/// inviolable hardware safety redlines.
pub fn validate_write_op(op: &EcWriteOp) -> std::result::Result<(), SafetyViolation> {
    if op.mask == 0 {
        return Err(SafetyViolation::InvalidParameter {
            detail: format!("zero bitmask on 0x{:04X}", op.addr),
        });
    }
    let Some(allowed_mask) = allowlist_mask(op.addr) else {
        return Err(SafetyViolation::AddressNotAllowlisted {
            addr: op.addr,
            reg_name: lookup_register(op.addr).map(|m| m.name.to_string()),
        });
    };
    if (op.mask & !allowed_mask) != 0 {
        return Err(SafetyViolation::BitmaskNotAllowed {
            addr: op.addr,
            requested_mask: op.mask,
            allowed_mask,
        });
    }

    // Inviolable hardware redlines enforced at the transaction boundary:
    let masked_val = op.value_bits & op.mask;
    if op.addr == ec::ADDR_RAMFAN_TABLE_CTRL && masked_val == 0x00 {
        return Err(SafetyViolation::InvalidParameter {
            detail: "refused to write 0x00 to ADDR_RAMFAN_TABLE_CTRL (0x0F5F): triggers EC watchdog 5000+ RPM lockup".to_string(),
        });
    }
    if (op.addr == ec::ADDR_RAMFAN_CPU_DUTY_BASE || op.addr == ec::ADDR_RAMFAN_GPU_DUTY_BASE)
        && masked_val != 0x00
    {
        return Err(SafetyViolation::InvalidParameter {
            detail: format!(
                "refused non-zero standby Step 0 duty 0x{masked_val:02X} on 0x{:04X}: locks EC fan FSM",
                op.addr
            ),
        });
    }
    if op.addr == ec::ADDR_CUSTOM_TCC && op.mask == 0xFF && masked_val == 0x00 {
        return Err(SafetyViolation::InvalidParameter {
            detail: "refused to write 0x00 to ADDR_CUSTOM_TCC (0x0786): risks BD PROCHOT 0.8GHz throttle".to_string(),
        });
    }
    if op.addr == ec::ADDR_DB_FLAG1 && op.mask == 0xFF && masked_val != 0xFF {
        return Err(SafetyViolation::InvalidParameter {
            detail: format!(
                "refused to write 0x{masked_val:02X} to ADDR_DB_FLAG1 (0x0745): handshake flag must remain 0xFF"
            ),
        });
    }
    if matches!(
        op.addr,
        ec::ADDR_LOGO_EC_R | ec::ADDR_LOGO_EC_G | ec::ADDR_LOGO_EC_B
    ) && masked_val > 50
    {
        return Err(SafetyViolation::InvalidParameter {
            detail: format!(
                "refused EC Shield Logo channel value {masked_val} (> 50) on 0x{:04X}",
                op.addr
            ),
        });
    }
    Ok(())
}

/// Detects competing EC controller processes or services currently active.
pub fn find_competing_controllers(
    processes: &dyn ProcessScanner,
    services: &dyn ServiceInspector,
) -> Result<(Vec<String>, Vec<String>)> {
    let self_pid = processes.current_pid();
    let mut active_procs = Vec::new();
    for proc in processes.running_processes()? {
        if proc.pid == self_pid {
            continue;
        }
        let lower = proc.name.to_ascii_lowercase();
        if COMPETING_PROCESS_NAMES.iter().any(|&p| p == lower) {
            active_procs.push(format!("{} (pid={})", proc.name, proc.pid));
        }
    }
    active_procs.sort();

    let mut active_svcs = Vec::new();
    for &svc_name in COMPETING_SERVICE_NAMES {
        let info = services.inspect_service(svc_name)?;
        if matches!(
            info.state,
            ServiceRunState::Running | ServiceRunState::StartPending
        ) {
            active_svcs.push(svc_name.to_string());
        }
    }
    active_svcs.sort();

    Ok((active_procs, active_svcs))
}

pub struct SafeEcController<'a, E, W, P, S>
where
    E: EcBus,
    W: WmiTransport,
    P: ProcessScanner,
    S: ServiceInspector,
{
    ec: &'a E,
    wmi: &'a W,
    processes: &'a P,
    services: &'a S,
    /// Single transaction mutex: never re-acquired internally, eliminating self-deadlock.
    tx_lock: Mutex<()>,
}

impl<'a, E, W, P, S> SafeEcController<'a, E, W, P, S>
where
    E: EcBus,
    W: WmiTransport,
    P: ProcessScanner,
    S: ServiceInspector,
{
    pub fn new(ec: &'a E, wmi: &'a W, processes: &'a P, services: &'a S) -> Self {
        Self {
            ec,
            wmi,
            processes,
            services,
            tx_lock: Mutex::new(()),
        }
    }

    pub fn read_ec_byte(&self, addr: u16) -> Result<u8> {
        self.ec.read_byte(addr)
    }

    pub fn execute_transaction(
        &self,
        probe: &PlatformProbeReport,
        policy: WriteGuardPolicy,
        dry_run: bool,
        ops: &[EcWriteOp],
        wmi_commands: &[u64],
    ) -> Result<TransactionReport> {
        let _guard = self.tx_lock.lock().unwrap_or_else(|e| e.into_inner());

        // 1. Platform admission check (always enforced, even for dry-run so user sees real gate).
        if !probe.write_admitted {
            return Err(RevoError::Safety(SafetyViolation::PlatformNotAdmitted {
                reasons: probe.admission_reasons.clone(),
            }));
        }

        // 2. Validate ALL write ops against the static allowlist BEFORE any hardware I/O.
        for op in ops {
            validate_write_op(op)?;
        }

        // 3. Competing controller check (enforced unless explicitly overridden).
        if !policy.allow_competing_controllers {
            let (procs, svcs) = find_competing_controllers(self.processes, self.services)?;
            if !procs.is_empty() || !svcs.is_empty() {
                return Err(RevoError::Safety(
                    SafetyViolation::CompetingControllerActive {
                        processes: procs,
                        services: svcs,
                    },
                ));
            }
        }

        // 4. Snapshot pre-write state for every op (accounting for multiple ops on same addr).
        let mut simulated = std::collections::BTreeMap::<u16, u8>::new();
        let mut planned = Vec::with_capacity(ops.len());
        for op in ops {
            let before = match simulated.get(&op.addr).copied() {
                Some(v) => v,
                None => self.ec.read_byte(op.addr)?,
            };
            let after = op.compute_next(before);
            simulated.insert(op.addr, after);
            planned.push(PlannedEcWrite {
                addr: op.addr,
                hex_addr: format!("0x{:04X}", op.addr),
                reg_name: lookup_register(op.addr).map(|m| m.name.to_string()),
                mask: op.mask,
                before,
                after,
                noop: before == after,
                verify_readback: op.verify_readback,
                reason: op.reason.clone(),
            });
        }

        if dry_run {
            return Ok(TransactionReport {
                dry_run: true,
                applied_writes: 0,
                steps: planned,
                wmi_commands: wmi_commands.to_vec(),
            });
        }

        // 5. Execute writes with reverse-order rollback tracking (stateful ops only).
        let mut applied_writes = 0usize;
        let mut rollback_stack: Vec<(u16, u8)> = Vec::new();
        for step in &planned {
            if step.noop {
                continue;
            }
            if let Err(err) = self.ec.write_byte(step.addr, step.after) {
                self.rollback_or_err(&rollback_stack, step.addr, &err.to_string())?;
                return Err(RevoError::Safety(SafetyViolation::WriteFailedRolledBack {
                    addr: step.addr,
                    reason: err.to_string(),
                }));
            }
            applied_writes += 1;
            if step.verify_readback {
                rollback_stack.push((step.addr, step.before));
            }
        }

        // 6. Execute trailing WMI commands; roll back stateful EC writes if any WMI call fails.
        for &cmd in wmi_commands {
            if let Err(err) = self.wmi.exec_raw(cmd) {
                let reason = format!("WMI command 0x{cmd:016X} failed: {err}");
                let anchor_addr = rollback_stack.last().map(|(a, _)| *a).unwrap_or(0);
                self.rollback_or_err(&rollback_stack, anchor_addr, &reason)?;
                return Err(RevoError::Safety(SafetyViolation::WriteFailedRolledBack {
                    addr: anchor_addr,
                    reason,
                }));
            }
        }

        // 7. Post-write readback verification (stateful touched registers only; skips self-clearing pulses).
        if policy.verify_readback {
            let mut final_checks: std::collections::BTreeMap<u16, (u8, u8)> =
                std::collections::BTreeMap::new();
            for step in &planned {
                if !step.noop && step.verify_readback {
                    final_checks
                        .entry(step.addr)
                        .and_modify(|(m, expected)| {
                            *m |= step.mask;
                            *expected = step.after;
                        })
                        .or_insert((step.mask, step.after));
                }
            }
            for (addr, (mask, expected)) in final_checks {
                let actual = match self.ec.read_byte(addr) {
                    Ok(v) => v,
                    Err(err) => {
                        let reason = format!("readback failed: {err}");
                        self.rollback_or_err(&rollback_stack, addr, &reason)?;
                        return Err(RevoError::Safety(SafetyViolation::WriteFailedRolledBack {
                            addr,
                            reason,
                        }));
                    }
                };
                if (actual & mask) != (expected & mask) {
                    let rb_ok = self.rollback_best_effort(&rollback_stack);
                    return Err(RevoError::Safety(SafetyViolation::ReadbackMismatch {
                        addr,
                        expected,
                        actual,
                        rolled_back: rb_ok,
                    }));
                }
            }
        }

        Ok(TransactionReport {
            dry_run: false,
            applied_writes,
            steps: planned,
            wmi_commands: wmi_commands.to_vec(),
        })
    }

    fn rollback_or_err(
        &self,
        applied: &[(u16, u8)],
        failed_addr: u16,
        original_error: &str,
    ) -> Result<()> {
        for &(addr, prev) in applied.iter().rev() {
            if let Err(rb_err) = self.ec.write_byte(addr, prev) {
                return Err(RevoError::Safety(SafetyViolation::RollbackFailed {
                    addr: failed_addr,
                    original_error: original_error.to_string(),
                    rollback_error: format!(
                        "failed restoring 0x{addr:04X} to 0x{prev:02X}: {rb_err}"
                    ),
                }));
            }
        }
        Ok(())
    }

    fn rollback_best_effort(&self, applied: &[(u16, u8)]) -> bool {
        let mut all_ok = true;
        for &(addr, prev) in applied.iter().rev() {
            if self.ec.write_byte(addr, prev).is_err() {
                all_ok = false;
            }
        }
        all_ok
    }
}
