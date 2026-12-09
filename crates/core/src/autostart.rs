//! Isolated Windows Task Scheduler autostart manager for `\RevoLite`.
//!
//! Safety invariants:
//! - Strictly manages ONLY `\RevoLite`; refuses any attempt to modify `\OpenRevo` or arbitrary tasks.
//! - Registers with highest-privilege logon trigger so UAC does not re-prompt on logon.
//! - Disabled by default; only mutated when explicitly toggled by the user.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Result, RevoError, SafetyViolation};
use crate::traits::AutostartManager;

pub const AUTOSTART_TASK_NAME: &str = "RevoLite";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutostartStatus {
    pub task_name: String,
    pub enabled: bool,
    pub executable_path: Option<String>,
}

pub fn validate_autostart_exe(exe_path: &Path) -> Result<()> {
    let name = exe_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if name.is_empty() || !exe_path.is_absolute() {
        return Err(RevoError::Safety(SafetyViolation::InvalidParameter {
            detail: format!(
                "autostart executable path must be an absolute path: {}",
                exe_path.display()
            ),
        }));
    }
    Ok(())
}

pub fn set_autostart(
    mgr: &dyn AutostartManager,
    enabled: bool,
    exe_path: &Path,
) -> Result<AutostartStatus> {
    if enabled {
        validate_autostart_exe(exe_path)?;
        mgr.enable_autostart(exe_path)?;
    } else {
        mgr.disable_autostart()?;
    }
    mgr.query_autostart()
}
