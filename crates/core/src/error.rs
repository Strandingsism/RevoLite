use serde::{Deserialize, Serialize};
use thiserror::Error;

pub type Result<T> = std::result::Result<T, RevoError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
pub enum SafetyViolation {
    #[error("platform is not admitted for hardware writes: {reasons:?}")]
    PlatformNotAdmitted { reasons: Vec<String> },

    #[error("EC write address 0x{addr:04X} ({addr}) is not in the static MVP write allowlist")]
    AddressNotAllowlisted { addr: u16, reg_name: Option<String> },

    #[error("EC write bitmask 0x{requested_mask:02X} on 0x{addr:04X} exceeds allowed mask 0x{allowed_mask:02X}")]
    BitmaskNotAllowed {
        addr: u16,
        requested_mask: u8,
        allowed_mask: u8,
    },

    #[error("competing controller active (processes={processes:?}, services={services:?}); stop them before writing EC")]
    CompetingControllerActive {
        processes: Vec<String>,
        services: Vec<String>,
    },

    #[error("invalid hardware parameter: {detail}")]
    InvalidParameter { detail: String },

    #[error("EC write failed at 0x{addr:04X} ({reason}); prior writes rolled back")]
    WriteFailedRolledBack { addr: u16, reason: String },

    #[error("EC readback mismatch at 0x{addr:04X}: expected 0x{expected:02X}, got 0x{actual:02X} (rolled_back={rolled_back})")]
    ReadbackMismatch {
        addr: u16,
        expected: u8,
        actual: u8,
        rolled_back: bool,
    },

    #[error(
        "CRITICAL: rollback failed at 0x{addr:04X} after '{original_error}': {rollback_error}"
    )]
    RollbackFailed {
        addr: u16,
        original_error: String,
        rollback_error: String,
    },
}

#[derive(Debug, Error)]
pub enum RevoError {
    #[error("safety guard rejected operation: {0}")]
    Safety(#[from] SafetyViolation),

    #[error("hardware channel unavailable: {0}")]
    ChannelUnavailable(String),

    #[error("hardware I/O error: {0}")]
    HardwareIo(String),

    #[error("administrator privilege required: {0}")]
    PrivilegeRequired(String),

    #[error("file I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("platform unsupported: {0}")]
    UnsupportedPlatform(String),
}
