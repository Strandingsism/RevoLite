//! Read-only EC RAM snapshot, annotation, and bit-level diff engine.

use std::collections::BTreeMap;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::spec::{ec, lookup_register};
use crate::traits::{EcBus, SystemIdentity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcRange {
    pub name: &'static str,
    pub start: u16,
    pub end_inclusive: u16,
}

/// Core control & status bank (0x0700..=0x07FF, 256 bytes) — covers mode, PL, GPU DB, battery, fan flags.
pub const RANGE_CORE_CONTROL: EcRange = EcRange {
    name: "core_control_0x0700",
    start: 0x0700,
    end_inclusive: 0x07FF,
};

/// Fan tachometer & turbo trigger bank (0x0458..=0x0470, 25 bytes).
pub const RANGE_FAN_TELEMETRY: EcRange = EcRange {
    name: "fan_telemetry_0x0458",
    start: 0x0458,
    end_inclusive: 0x0470,
};

/// Optional 16-point RamFan1p5 table (0x0F00..=0x0F5F, 96 bytes).
pub const RANGE_RAMFAN_1P5: EcRange = EcRange {
    name: "ramfan1p5_0x0F00",
    start: ec::RAMFAN_START,
    end_inclusive: ec::RAMFAN_END,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotOptions {
    pub include_ramfan: bool,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnotatedRegister {
    pub addr: u16,
    pub hex_addr: String,
    pub name: String,
    pub value: u8,
    pub hex_value: String,
    pub binary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcSnapshot {
    pub schema_version: u32,
    pub captured_at_utc: String,
    pub label: Option<String>,
    pub identity: SystemIdentity,
    pub regions: Vec<String>,
    pub registers: BTreeMap<u16, u8>,
    pub known_registers: Vec<AnnotatedRegister>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcDiffEntry {
    pub addr: u16,
    pub hex_addr: String,
    pub reg_name: Option<String>,
    pub description: Option<String>,
    pub before: u8,
    pub after: u8,
    pub xor_mask: u8,
    pub bits_set: u8,
    pub bits_cleared: u8,
}

pub fn build_address_list(include_ramfan: bool) -> (Vec<String>, Vec<u16>) {
    let mut regions = vec![
        RANGE_FAN_TELEMETRY.name.to_string(),
        RANGE_CORE_CONTROL.name.to_string(),
    ];
    let mut addrs = Vec::with_capacity(if include_ramfan { 384 } else { 288 });

    for addr in RANGE_FAN_TELEMETRY.start..=RANGE_FAN_TELEMETRY.end_inclusive {
        addrs.push(addr);
    }
    for addr in RANGE_CORE_CONTROL.start..=RANGE_CORE_CONTROL.end_inclusive {
        addrs.push(addr);
    }
    if include_ramfan {
        regions.push(RANGE_RAMFAN_1P5.name.to_string());
        for addr in RANGE_RAMFAN_1P5.start..=RANGE_RAMFAN_1P5.end_inclusive {
            addrs.push(addr);
        }
    }

    addrs.sort_unstable();
    addrs.dedup();
    (regions, addrs)
}

pub fn capture_ec_snapshot(
    ec_bus: &dyn EcBus,
    identity: SystemIdentity,
    opts: &SnapshotOptions,
) -> Result<EcSnapshot> {
    let (regions, addrs) = build_address_list(opts.include_ramfan);
    let values = ec_bus.read_bytes(&addrs)?;

    let mut registers = BTreeMap::new();
    for (addr, val) in addrs.into_iter().zip(values) {
        registers.insert(addr, val);
    }

    let mut known_registers = Vec::new();
    for (&addr, &val) in &registers {
        if let Some(meta) = lookup_register(addr) {
            known_registers.push(AnnotatedRegister {
                addr,
                hex_addr: format!("0x{addr:04X}"),
                name: meta.name.to_string(),
                value: val,
                hex_value: format!("0x{val:02X}"),
                binary: format!("0b{val:08b}"),
            });
        }
    }

    Ok(EcSnapshot {
        schema_version: 1,
        captured_at_utc: Utc::now().to_rfc3339(),
        label: opts.label.clone(),
        identity,
        regions,
        registers,
        known_registers,
    })
}

pub fn diff_snapshots(before: &EcSnapshot, after: &EcSnapshot) -> Vec<EcDiffEntry> {
    let mut diffs = Vec::new();
    for (&addr, &old_val) in &before.registers {
        if let Some(&new_val) = after.registers.get(&addr) {
            if old_val != new_val {
                let meta = lookup_register(addr);
                diffs.push(EcDiffEntry {
                    addr,
                    hex_addr: format!("0x{addr:04X}"),
                    reg_name: meta.map(|m| m.name.to_string()),
                    description: meta.map(|m| m.description.to_string()),
                    before: old_val,
                    after: new_val,
                    xor_mask: old_val ^ new_val,
                    bits_set: new_val & !old_val,
                    bits_cleared: old_val & !new_val,
                });
            }
        }
    }
    diffs
}
