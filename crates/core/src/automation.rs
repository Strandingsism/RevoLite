//! Persistent AC/Battery profile memory and pure-Rust power automation arbiter.
//!
//! Design:
//! - Remembers the user's last selected performance mode & refresh rate independently for
//!   full AC (`AcFull`) and battery (`Battery`).
//! - Defaults on first run: Battery -> Office + 60Hz, AC -> Balance + panel max Hz.
//! - On Type-C PD (`TypeCPd`), caps restored mode at `Balance` (never auto-switches to `Turbo`).
//! - Enforces a startup grace window and transition debounce so cable bounce never thrashes EC/display.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::{load_json_optional, save_json_atomic};
use crate::control::{PerformanceMode, TurboSubmode};
use crate::custom_profile::{
    default_custom_profiles, sanitize_custom_profiles, NamedCustomProfile,
    CUSTOM_PROFILE_SLOT_COUNT,
};
use crate::display::DisplayInfo;
use crate::error::Result;
use crate::lighting::LightingPreferences;
use crate::spec::mask;
use crate::telemetry::InferredMode;

pub const PREFERENCES_FILENAME: &str = "preferences.json";
pub const POWER_TRANSITION_DEBOUNCE: Duration = Duration::from_millis(1500);
pub const WAKE_JUMP_THRESHOLD: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerSourceKind {
    AcFull,
    TypeCPd,
    Battery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModePreset {
    pub mode: PerformanceMode,
    pub submode: Option<TurboSubmode>,
}

impl ModePreset {
    pub fn from_ec_mode(
        inferred: InferredMode,
        turbo_submode_bit0: bool,
        supports_submode: bool,
    ) -> Option<Self> {
        match inferred {
            InferredMode::Office => Some(Self {
                mode: PerformanceMode::Office,
                submode: None,
            }),
            InferredMode::Balance => Some(Self {
                mode: PerformanceMode::Balance,
                submode: None,
            }),
            InferredMode::Turbo => Some(Self {
                mode: PerformanceMode::Turbo,
                submode: if supports_submode {
                    Some(if turbo_submode_bit0 {
                        TurboSubmode::Silent
                    } else {
                        TurboSubmode::Extreme
                    })
                } else {
                    None
                },
            }),
            InferredMode::Custom | InferredMode::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerProfileMemory {
    pub mode: ModePreset,
    /// `None` means panel max Hz (typically 240Hz on AC); `Some(60)` for battery default.
    pub refresh_hz: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPreferences {
    pub schema_version: u32,
    pub auto_power_switch: bool,
    pub notify_on_background_switch: bool,
    pub ac_profile: PowerProfileMemory,
    pub battery_profile: PowerProfileMemory,
    /// When `true`, AC full-power auto-restore reapplies the active custom profile slot instead of `ac_profile.mode`.
    #[serde(default)]
    pub custom_active_on_ac: bool,
    /// Active slot index (`0..4`) applied when selecting Custom Mode.
    #[serde(default)]
    pub active_custom_slot: usize,
    /// Four persisted user Custom Power & Fan profile slots (`风扇 + 功率`).
    #[serde(default = "default_custom_profiles")]
    pub custom_profiles: Vec<NamedCustomProfile>,
    /// Show lightweight click-through OSD HUD on mode / fan / display switches.
    #[serde(default = "default_osd_enabled")]
    pub osd_enabled: bool,
    /// Persisted USB HID lighting configuration (keyboard, front lightbar, A-lid logo).
    #[serde(default)]
    pub lighting: LightingPreferences,
}

fn default_osd_enabled() -> bool {
    true
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            schema_version: 1,
            auto_power_switch: true,
            notify_on_background_switch: false,
            ac_profile: PowerProfileMemory {
                mode: ModePreset {
                    mode: PerformanceMode::Balance,
                    submode: None,
                },
                refresh_hz: None,
            },
            battery_profile: PowerProfileMemory {
                mode: ModePreset {
                    mode: PerformanceMode::Office,
                    submode: None,
                },
                refresh_hz: Some(60),
            },
            custom_active_on_ac: false,
            active_custom_slot: 0,
            custom_profiles: default_custom_profiles(),
            osd_enabled: true,
            lighting: LightingPreferences::default(),
        }
    }
}

impl AppPreferences {
    /// Normalizes custom profile slots to exact count `4`, clamps `active_custom_slot`,
    /// and sanitizes lighting preferences.
    pub fn normalize(&mut self) {
        self.custom_profiles = sanitize_custom_profiles(&self.custom_profiles);
        if self.active_custom_slot >= CUSTOM_PROFILE_SLOT_COUNT {
            self.active_custom_slot = 0;
        }
        self.lighting.normalize();
    }

    /// Returns the sanitized active custom profile slot.
    pub fn active_custom_profile(&self) -> NamedCustomProfile {
        let slots = sanitize_custom_profiles(&self.custom_profiles);
        let idx = self.active_custom_slot.min(CUSTOM_PROFILE_SLOT_COUNT - 1);
        slots[idx].clone()
    }
}

pub fn preferences_path(data_dir: &Path) -> PathBuf {
    data_dir.join(PREFERENCES_FILENAME)
}

pub fn load_preferences(data_dir: &Path) -> AppPreferences {
    let mut prefs = match load_json_optional::<AppPreferences>(&preferences_path(data_dir)) {
        Ok(Some(prefs)) => prefs,
        _ => AppPreferences::default(),
    };
    prefs.normalize();
    prefs
}

pub fn save_preferences(data_dir: &Path, prefs: &AppPreferences) -> Result<()> {
    save_json_atomic(&preferences_path(data_dir), prefs)
}

/// Classifies active power source from EC `0x07CC` and Win32 `GetSystemPowerStatus`.
pub fn classify_power_source(
    ec_power_status_raw: Option<u8>,
    os_ac_online: Option<bool>,
) -> PowerSourceKind {
    if let Some(raw) = ec_power_status_raw {
        let dc_jack = (raw & mask::POWER_STATUS_DC_JACK_BIT) != 0;
        let type_c = (raw & mask::POWER_STATUS_TYPE_C_MASK) != 0;
        if dc_jack {
            return PowerSourceKind::AcFull;
        }
        if type_c {
            return PowerSourceKind::TypeCPd;
        }
        // Neither DC jack nor Type-C present in EC.
        if os_ac_online == Some(false) {
            return PowerSourceKind::Battery;
        }
        // If OS still claims AC online while EC says no DC/Type-C, trust OS AC as TypeCPd safely.
        if os_ac_online == Some(true) {
            return PowerSourceKind::TypeCPd;
        }
        return PowerSourceKind::Battery;
    }

    match os_ac_online {
        Some(false) => PowerSourceKind::Battery,
        Some(true) | None => PowerSourceKind::AcFull,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPowerTarget {
    pub power_source: PowerSourceKind,
    pub mode: ModePreset,
    pub target_hz: Option<u32>,
}

/// Resolves the concrete mode and supported display refresh rate to apply for `source`.
pub fn resolve_target_for_power_source(
    prefs: &AppPreferences,
    source: PowerSourceKind,
    display: Option<&DisplayInfo>,
) -> ResolvedPowerTarget {
    let raw_profile = match source {
        PowerSourceKind::AcFull | PowerSourceKind::TypeCPd => &prefs.ac_profile,
        PowerSourceKind::Battery => &prefs.battery_profile,
    };

    // Safety cap: Type-C PD charging never auto-restores Turbo (prevents PD charger brownout).
    let mode =
        if source == PowerSourceKind::TypeCPd && raw_profile.mode.mode == PerformanceMode::Turbo {
            ModePreset {
                mode: PerformanceMode::Balance,
                submode: None,
            }
        } else {
            raw_profile.mode
        };

    let target_hz = display.and_then(|d| {
        if d.supported_hz.is_empty() {
            return None;
        }
        let max_hz = *d.supported_hz.iter().max()?;
        let low_hz = if d.supported_hz.contains(&60) {
            60
        } else {
            *d.supported_hz.iter().min()?
        };
        match raw_profile.refresh_hz {
            Some(hz) if d.supported_hz.contains(&hz) => Some(hz),
            Some(_) => Some(low_hz),
            None => Some(max_hz),
        }
    });

    ResolvedPowerTarget {
        power_source: source,
        mode,
        target_hz,
    }
}

/// Records an explicit mode selection into the corresponding power source slot.
/// Returns `true` if preferences changed and should be saved.
pub fn record_mode_selection(
    prefs: &mut AppPreferences,
    source: PowerSourceKind,
    preset: ModePreset,
) -> bool {
    match source {
        PowerSourceKind::AcFull => {
            let mut changed = false;
            if prefs.custom_active_on_ac {
                prefs.custom_active_on_ac = false;
                changed = true;
            }
            if prefs.ac_profile.mode != preset {
                prefs.ac_profile.mode = preset;
                changed = true;
            }
            return changed;
        }
        PowerSourceKind::Battery => {
            if prefs.battery_profile.mode != preset {
                prefs.battery_profile.mode = preset;
                return true;
            }
        }
        PowerSourceKind::TypeCPd => {
            // Do not overwrite full-AC Turbo preference when temporarily on Type-C PD.
        }
    }
    false
}

/// Records an explicit refresh rate selection into the corresponding power source slot.
pub fn record_refresh_rate_selection(
    prefs: &mut AppPreferences,
    source: PowerSourceKind,
    hz: u32,
    panel_max_hz: Option<u32>,
) -> bool {
    let stored = match panel_max_hz {
        Some(max) if hz == max && source == PowerSourceKind::AcFull => None,
        _ => Some(hz),
    };
    match source {
        PowerSourceKind::AcFull => {
            if prefs.ac_profile.refresh_hz != stored {
                prefs.ac_profile.refresh_hz = stored;
                return true;
            }
        }
        PowerSourceKind::Battery => {
            if prefs.battery_profile.refresh_hz != stored {
                prefs.battery_profile.refresh_hz = stored;
                return true;
            }
        }
        PowerSourceKind::TypeCPd => {}
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysicalKeyTarget {
    Standard(ModePreset),
    Custom,
}

/// Computes the next performance mode when the user presses the physical mode button.
/// Cycles left-to-right across all modes including Custom Mode:
/// - With Turbo submode: Office -> Balance -> Turbo(Silent) -> Turbo(Extreme) -> Custom -> Office
/// - Without Turbo submode: Office -> Balance -> Turbo -> Custom -> Office
/// - From Unknown: Balance
pub fn next_physical_key_target(
    current_mode: InferredMode,
    turbo_submode_bit0: bool,
    supports_turbo_submode: bool,
) -> PhysicalKeyTarget {
    match (current_mode, turbo_submode_bit0, supports_turbo_submode) {
        (InferredMode::Office, _, _) => PhysicalKeyTarget::Standard(ModePreset {
            mode: PerformanceMode::Balance,
            submode: None,
        }),
        (InferredMode::Balance, _, true) => PhysicalKeyTarget::Standard(ModePreset {
            mode: PerformanceMode::Turbo,
            submode: Some(TurboSubmode::Silent),
        }),
        (InferredMode::Balance, _, false) => PhysicalKeyTarget::Standard(ModePreset {
            mode: PerformanceMode::Turbo,
            submode: None,
        }),
        (InferredMode::Turbo, true, true) => PhysicalKeyTarget::Standard(ModePreset {
            mode: PerformanceMode::Turbo,
            submode: Some(TurboSubmode::Extreme),
        }),
        (InferredMode::Turbo, _, _) => PhysicalKeyTarget::Custom,
        (InferredMode::Custom, _, _) => PhysicalKeyTarget::Standard(ModePreset {
            mode: PerformanceMode::Office,
            submode: None,
        }),
        (InferredMode::Unknown, _, _) => PhysicalKeyTarget::Standard(ModePreset {
            mode: PerformanceMode::Balance,
            submode: None,
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomationTrigger {
    StartupRestore(PowerSourceKind),
    PowerSourceChanged(PowerSourceKind),
    SystemWake(PowerSourceKind),
}

/// Pure-Rust state machine governing boot restore, AC/battery transition debounce, and sleep-wake reapply.
#[derive(Debug)]
pub struct PowerAutomationArbiter {
    last_source: Option<PowerSourceKind>,
    pending_source: Option<(PowerSourceKind, Instant)>,
    startup_restored: bool,
    last_tick_at: Option<Instant>,
}

impl Default for PowerAutomationArbiter {
    fn default() -> Self {
        Self::new()
    }
}

impl PowerAutomationArbiter {
    pub fn new() -> Self {
        Self {
            last_source: None,
            pending_source: None,
            startup_restored: false,
            last_tick_at: None,
        }
    }

    pub fn poll(
        &mut self,
        now: Instant,
        current_source: PowerSourceKind,
        auto_enabled: bool,
    ) -> Option<AutomationTrigger> {
        let woke_from_sleep = self
            .last_tick_at
            .map(|prev| now.saturating_duration_since(prev) >= WAKE_JUMP_THRESHOLD)
            .unwrap_or(false);
        self.last_tick_at = Some(now);

        if !self.startup_restored {
            self.startup_restored = true;
            self.last_source = Some(current_source);
            self.pending_source = None;
            return if auto_enabled {
                Some(AutomationTrigger::StartupRestore(current_source))
            } else {
                None
            };
        }

        if woke_from_sleep {
            self.last_source = Some(current_source);
            self.pending_source = None;
            return if auto_enabled {
                Some(AutomationTrigger::SystemWake(current_source))
            } else {
                None
            };
        }

        if self.last_source == Some(current_source) {
            self.pending_source = None;
            return None;
        }

        if !auto_enabled {
            self.last_source = Some(current_source);
            self.pending_source = None;
            return None;
        }

        match self.pending_source {
            Some((pending, since)) if pending == current_source => {
                if now.saturating_duration_since(since) >= POWER_TRANSITION_DEBOUNCE {
                    self.last_source = Some(current_source);
                    self.pending_source = None;
                    Some(AutomationTrigger::PowerSourceChanged(current_source))
                } else {
                    None
                }
            }
            _ => {
                self.pending_source = Some((current_source, now));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_display() -> DisplayInfo {
        DisplayInfo {
            device_name: "Primary".into(),
            width: 2560,
            height: 1600,
            current_hz: 240,
            supported_hz: vec![60, 75, 100, 120, 240],
        }
    }

    #[test]
    fn classifies_dc_jack_typec_pd_and_battery_cleanly() {
        assert_eq!(
            classify_power_source(Some(0x81), Some(true)),
            PowerSourceKind::AcFull
        );
        assert_eq!(
            classify_power_source(Some(0x04), Some(true)),
            PowerSourceKind::TypeCPd
        );
        assert_eq!(
            classify_power_source(Some(0x00), Some(false)),
            PowerSourceKind::Battery
        );
        assert_eq!(
            classify_power_source(None, Some(false)),
            PowerSourceKind::Battery
        );
    }

    #[test]
    fn defaults_and_pd_turbo_safety_cap_work_as_specified() {
        let mut prefs = AppPreferences::default();
        let disp = sample_display();

        let ac_t = resolve_target_for_power_source(&prefs, PowerSourceKind::AcFull, Some(&disp));
        assert_eq!(ac_t.mode.mode, PerformanceMode::Balance);
        assert_eq!(ac_t.target_hz, Some(240));

        let bat_t = resolve_target_for_power_source(&prefs, PowerSourceKind::Battery, Some(&disp));
        assert_eq!(bat_t.mode.mode, PerformanceMode::Office);
        assert_eq!(bat_t.target_hz, Some(60));

        // User chooses Turbo Extreme on AC -> AC remembers Turbo, Type-C PD safely caps to Balance.
        assert!(record_mode_selection(
            &mut prefs,
            PowerSourceKind::AcFull,
            ModePreset {
                mode: PerformanceMode::Turbo,
                submode: Some(TurboSubmode::Extreme),
            }
        ));
        let ac_t2 = resolve_target_for_power_source(&prefs, PowerSourceKind::AcFull, Some(&disp));
        assert_eq!(ac_t2.mode.mode, PerformanceMode::Turbo);
        assert_eq!(ac_t2.mode.submode, Some(TurboSubmode::Extreme));

        let pd_t = resolve_target_for_power_source(&prefs, PowerSourceKind::TypeCPd, Some(&disp));
        assert_eq!(pd_t.mode.mode, PerformanceMode::Balance);
        assert_eq!(pd_t.mode.submode, None);
    }

    #[test]
    fn arbiter_handles_startup_debounce_bounce_and_sleep_wake() {
        let mut arbiter = PowerAutomationArbiter::new();
        let t0 = Instant::now();

        // Startup restore fires once.
        assert_eq!(
            arbiter.poll(t0, PowerSourceKind::AcFull, true),
            Some(AutomationTrigger::StartupRestore(PowerSourceKind::AcFull))
        );
        assert_eq!(
            arbiter.poll(t0 + Duration::from_secs(2), PowerSourceKind::AcFull, true),
            None
        );

        // Brief unplug bounce (< 1.5s) does NOT trigger switch.
        assert_eq!(
            arbiter.poll(t0 + Duration::from_secs(4), PowerSourceKind::Battery, true),
            None
        );
        assert_eq!(
            arbiter.poll(t0 + Duration::from_secs(5), PowerSourceKind::AcFull, true),
            None
        );

        // Sustained unplug >= 1.5s triggers PowerSourceChanged.
        assert_eq!(
            arbiter.poll(t0 + Duration::from_secs(7), PowerSourceKind::Battery, true),
            None
        );
        assert_eq!(
            arbiter.poll(t0 + Duration::from_secs(9), PowerSourceKind::Battery, true),
            Some(AutomationTrigger::PowerSourceChanged(
                PowerSourceKind::Battery
            ))
        );

        // Large time jump (>= 12s) triggers SystemWake.
        assert_eq!(
            arbiter.poll(t0 + Duration::from_secs(30), PowerSourceKind::AcFull, true),
            Some(AutomationTrigger::SystemWake(PowerSourceKind::AcFull))
        );
    }

    #[test]
    fn physical_mode_key_cycles_cleanly_across_all_modes_including_custom() {
        let office = PhysicalKeyTarget::Standard(ModePreset {
            mode: PerformanceMode::Office,
            submode: None,
        });
        let balance = PhysicalKeyTarget::Standard(ModePreset {
            mode: PerformanceMode::Balance,
            submode: None,
        });
        let t_silent = PhysicalKeyTarget::Standard(ModePreset {
            mode: PerformanceMode::Turbo,
            submode: Some(TurboSubmode::Silent),
        });
        let t_extreme = PhysicalKeyTarget::Standard(ModePreset {
            mode: PerformanceMode::Turbo,
            submode: Some(TurboSubmode::Extreme),
        });
        let t_plain = PhysicalKeyTarget::Standard(ModePreset {
            mode: PerformanceMode::Turbo,
            submode: None,
        });

        assert_eq!(
            next_physical_key_target(InferredMode::Office, false, true),
            balance
        );
        assert_eq!(
            next_physical_key_target(InferredMode::Balance, false, true),
            t_silent
        );
        assert_eq!(
            next_physical_key_target(InferredMode::Turbo, true, true),
            t_extreme
        );
        assert_eq!(
            next_physical_key_target(InferredMode::Turbo, false, true),
            PhysicalKeyTarget::Custom
        );
        assert_eq!(
            next_physical_key_target(InferredMode::Custom, false, true),
            office
        );
        assert_eq!(
            next_physical_key_target(InferredMode::Unknown, false, true),
            balance
        );

        assert_eq!(
            next_physical_key_target(InferredMode::Balance, false, false),
            t_plain
        );
        assert_eq!(
            next_physical_key_target(InferredMode::Turbo, false, false),
            PhysicalKeyTarget::Custom
        );
        assert_eq!(
            next_physical_key_target(InferredMode::Custom, false, false),
            office
        );
    }
}
