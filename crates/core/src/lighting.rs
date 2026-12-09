//! Pure-Rust USB HID lighting protocol builders for TongFang 50-series ITE peripherals:
//! - `VID_048D&PID_600B` (ITE 8291r3 per-key RGB keyboard, UsagePage `0xFF03`, `MI_01`)
//! - `VID_048D&PID_7001` (ITE 7001 front lightbar sub-channel `0x22` & A-lid RGB logo sub-channel `0x23`)
//!
//! All packet layouts, timing delays, brightness/speed lookup tables, and 7001 `0xA2` capability
//! bitmasks were verified directly against TongFang/OpenRevo binary code and OEM registry defaults.
//! Zero EC RAM registers are touched by USB HID lighting control.

use serde::{Deserialize, Serialize};

use crate::error::{Result, RevoError};
use crate::platform::PlatformProbeReport;
use crate::safety::{EcWriteOp, SafeEcController, WriteGuardPolicy};
use crate::spec::{ec, mask};
use crate::traits::{
    EcBus, HidFeatureStep, HidLightingTransport, ProcessScanner, ServiceInspector, WmiTransport,
};

/// ITE 8291r3 (`048D:600B`) 5-step brightness table (0..=4 -> 0..=50).
pub const KB_BRIGHTNESS_TABLE: [u8; 5] = [0x00, 0x08, 0x16, 0x24, 0x32];

/// ITE 7001 (`048D:7001`) 5-step brightness table (0..=4 -> 0..=100).
pub const LIGHTBAR_BRIGHTNESS_TABLE: [u8; 5] = [0x00, 0x19, 0x32, 0x4B, 0x64];

/// Shared ITE 8291r3 (`048D:600B`) 5-step animation speed table (0=slowest 0x0A .. 4=fastest 0x01).
pub const ITE_SPEED_TABLE: [u8; 5] = [0x0A, 0x07, 0x05, 0x03, 0x01];

/// ITE 7001 (`048D:7001` Lightbar4) 5-step animation speed divider table (smaller = higher frequency).
/// Index 2 = `0x03` matches OEM `MEZone_Lighbar4` (`save_speed = 3` / `GetDefaultSLightbarSpeed = 3`);
/// index 3 = `0x02` matches TongFang `HIDLightbar4_logo` step 3; index 4 = `0x01` is hardware max speed.
pub const LIGHTBAR_7001_SPEED_TABLE: [u8; 5] = [0x07, 0x05, 0x03, 0x02, 0x01];

/// 7-color rainbow palette for ITE 8291r3 (`048D:600B`) slots 1..=7.
pub const ITE_KB_RAINBOW_PALETTE: [[u8; 3]; 7] = [
    [0xFF, 0x00, 0x00], // Red
    [0xFF, 0xA5, 0x00], // Orange
    [0xFF, 0xFF, 0x00], // Yellow
    [0x00, 0xFF, 0x00], // Green
    [0x00, 0xFF, 0xFF], // Cyan
    [0x00, 0x00, 0xFF], // Blue
    [0x80, 0x00, 0x80], // Purple
];

/// 7-stop rainbow gradient palette for ITE 7001 (`048D:7001`) slots 1..=7 (from OEM `MEZone_Lighbar4`).
pub const ITE_7001_RAINBOW_PALETTE: [[u8; 3]; 7] = [
    [0xFF, 0x00, 0x00], // Red
    [0xFF, 0x7B, 0x00], // Orange
    [0xFF, 0xB7, 0x00], // Amber
    [0x00, 0xFF, 0x00], // Green
    [0x00, 0xFF, 0xFF], // Cyan
    [0x00, 0x00, 0xFF], // Blue
    [0x8B, 0x00, 0xFF], // Violet
];

/// ITE 7001 `0xA2` capability query bitmasks (model_byte `0..=11`).
pub const ITE_7001_LIGHTBAR_MASK: u16 = 0x0ABA;
pub const ITE_7001_LOGO_MASK: u16 = 0x0F20;

/// Verified 7-color breathing palette for TongFang EC Shield A-lid Logo (`0x07C5 [2:0]`).
pub const EC_SHIELD_BREATH_PALETTE: [(u8, [u8; 3]); 7] = [
    (1, [255, 255, 255]), // White
    (2, [255, 0, 0]),     // Red
    (3, [0, 255, 0]),     // Green
    (4, [0, 0, 255]),     // Blue
    (5, [255, 255, 0]),   // Yellow
    (6, [136, 0, 255]),   // Purple
    (7, [0, 255, 255]),   // Cyan
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LogoBackendKind {
    #[default]
    None,
    /// EC RAM Shield Logo (YAOSHI 16 Ultra / `project_id = 25/26`, `0x0769..0x076B`, `0x07AB [7:5]`, `0x07C5 [2:0]`).
    EcShield,
    /// USB HID ITE `048D:7001` sub-channel `0x23` Letter Logo.
    Usb7001,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LightingEffect {
    Off,
    #[default]
    Static,
    Breathing,
    Wave,
    Rainbow,
}

impl LightingEffect {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::Static => "恒亮",
            Self::Breathing => "呼吸",
            Self::Wave => "波浪",
            Self::Rainbow => "彩虹",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneLightingConfig {
    pub effect: LightingEffect,
    /// 0..=4 (0 = off, 1 = 25%, 2 = 50%, 3 = 75%, 4 = 100%).
    pub brightness: u8,
    /// 0..=4 (0 = slowest, 4 = fastest).
    #[serde(default = "default_speed")]
    pub speed: u8,
    /// Hex color string `#RRGGBB`.
    #[serde(default = "default_white_hex")]
    pub color_hex: String,
}

fn default_speed() -> u8 {
    2
}

fn default_white_hex() -> String {
    "#FFFFFF".to_string()
}

fn default_cyan_hex() -> String {
    "#00D4FF".to_string()
}

impl ZoneLightingConfig {
    pub fn default_keyboard() -> Self {
        Self {
            effect: LightingEffect::Static,
            brightness: 3,
            speed: 2,
            color_hex: default_white_hex(),
        }
    }

    pub fn default_accent() -> Self {
        Self {
            effect: LightingEffect::Static,
            brightness: 3,
            speed: 3,
            color_hex: default_cyan_hex(),
        }
    }

    pub fn is_effectively_off(&self) -> bool {
        self.effect == LightingEffect::Off || self.brightness == 0
    }

    pub fn sanitized(&self) -> Self {
        let (r, g, b) = parse_hex_color(&self.color_hex).unwrap_or((0xFF, 0xFF, 0xFF));
        Self {
            effect: self.effect,
            brightness: self.brightness.min(4),
            speed: self.speed.min(4),
            color_hex: format!("#{r:02X}{g:02X}{b:02X}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightingPreferences {
    #[serde(default = "ZoneLightingConfig::default_keyboard")]
    pub keyboard: ZoneLightingConfig,
    #[serde(default = "ZoneLightingConfig::default_accent")]
    pub lightbar: ZoneLightingConfig,
    #[serde(default = "ZoneLightingConfig::default_accent")]
    pub logo: ZoneLightingConfig,
    #[serde(default = "default_true")]
    pub dim_on_battery: bool,
    /// Idle auto-off timer in minutes (`0` = disabled, clamped to `0..=60`).
    /// Driven by Win32 `GetLastInputInfo` (zero global keyboard/mouse hooks).
    #[serde(default)]
    pub idle_off_minutes: u16,
    /// Set once the user modifies any lighting control inside RevoLite so first-boot never
    /// overwrites existing hardware RGB settings unexpectedly.
    #[serde(default)]
    pub user_configured: bool,
}

fn default_true() -> bool {
    true
}

impl Default for LightingPreferences {
    fn default() -> Self {
        Self {
            keyboard: ZoneLightingConfig::default_keyboard(),
            lightbar: ZoneLightingConfig::default_accent(),
            logo: ZoneLightingConfig::default_accent(),
            dim_on_battery: true,
            idle_off_minutes: 0,
            user_configured: false,
        }
    }
}

impl LightingPreferences {
    pub fn normalize(&mut self) {
        self.keyboard = self.keyboard.sanitized();
        self.lightbar = self.lightbar.sanitized();
        self.logo = self.logo.sanitized();
        self.idle_off_minutes = self.idle_off_minutes.min(60);
    }

    /// Returns `true` if at least one lighting zone is currently configured ON.
    pub fn any_zone_active(&self, caps: &LightingHardwareCapabilities) -> bool {
        (caps.keyboard_rgb_supported && !self.keyboard.is_effectively_off())
            || (caps.lightbar_supported && !self.lightbar.is_effectively_off())
            || (caps.logo_supported && !self.logo.is_effectively_off())
    }
}

/// Action decided by [`LightingIdleArbiter`] for user-inactivity lighting sleep/wake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleLightingAction {
    None,
    TurnOffForIdle,
    RestoreFromIdle,
}

/// Pure state machine for keyboard/lightbar idle auto-off (driven by OS `GetLastInputInfo`).
#[derive(Debug, Default)]
pub struct LightingIdleArbiter {
    idle_dimmed: bool,
}

impl LightingIdleArbiter {
    /// Any input fresher than 2.5s wakes idle-dimmed lighting immediately.
    pub const WAKE_ACTIVITY_THRESHOLD_MS: u64 = 2_500;

    pub fn new() -> Self {
        Self { idle_dimmed: false }
    }

    pub fn is_idle_dimmed(&self) -> bool {
        self.idle_dimmed
    }

    /// Clears idle-dimmed latch when the user explicitly modifies lighting in the UI.
    pub fn notify_manual_lighting_change(&mut self) {
        self.idle_dimmed = false;
    }

    pub fn evaluate(
        &mut self,
        idle_ms: u64,
        idle_off_minutes: u16,
        battery_dimmed: bool,
        has_active_lights: bool,
    ) -> IdleLightingAction {
        if idle_off_minutes == 0 {
            if self.idle_dimmed {
                self.idle_dimmed = false;
                return if battery_dimmed {
                    IdleLightingAction::None
                } else {
                    IdleLightingAction::RestoreFromIdle
                };
            }
            return IdleLightingAction::None;
        }

        if battery_dimmed {
            self.idle_dimmed = false;
            return IdleLightingAction::None;
        }

        let threshold_ms = u64::from(idle_off_minutes.min(60)) * 60_000;
        if !self.idle_dimmed {
            if has_active_lights && idle_ms >= threshold_ms {
                self.idle_dimmed = true;
                return IdleLightingAction::TurnOffForIdle;
            }
        } else if idle_ms < Self::WAKE_ACTIVITY_THRESHOLD_MS {
            self.idle_dimmed = false;
            return IdleLightingAction::RestoreFromIdle;
        }

        IdleLightingAction::None
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightingHardwareCapabilities {
    pub keyboard_rgb_supported: bool,
    pub lightbar_supported: bool,
    pub logo_supported: bool,
    #[serde(default)]
    pub logo_backend: LogoBackendKind,
    pub ite_7001_model_byte: Option<u8>,
}

/// Resolves the concrete A-lid logo hardware channel combining USB `048D:7001` probe
/// with EC project ID (`25/26` = YAOSHI EC Shield Logo) and EC `0x07AB` bit 0 fallback.
pub fn resolve_lighting_capabilities(
    mut caps: LightingHardwareCapabilities,
    probe: &PlatformProbeReport,
    ec_bus: &dyn EcBus,
) -> LightingHardwareCapabilities {
    let ec_shield_by_project = matches!(probe.ec.project_id, Some(25 | 26));
    let ec_shield_by_bit0 = ec_bus.is_available()
        && ec_bus
            .read_byte(ec::ADDR_MODE_INDEX)
            .map(|b| (b & mask::MODE_LOGO_SUPPORT_BIT) != 0)
            .unwrap_or(false);

    if ec_shield_by_project {
        caps.logo_supported = true;
        caps.logo_backend = LogoBackendKind::EcShield;
    } else if caps.logo_supported || caps.logo_backend == LogoBackendKind::Usb7001 {
        caps.logo_supported = true;
        caps.logo_backend = LogoBackendKind::Usb7001;
    } else if ec_shield_by_bit0 {
        caps.logo_supported = true;
        caps.logo_backend = LogoBackendKind::EcShield;
    } else {
        caps.logo_supported = false;
        caps.logo_backend = LogoBackendKind::None;
    }
    caps
}

/// Maps an arbitrary RGB color to the closest EC Shield Logo breathing palette code (`1..=7`)
/// via squared Euclidean RGB distance (verified against TongFang EC Shield protocol).
pub fn nearest_ec_shield_breath_code(r: u8, g: u8, b: u8) -> u8 {
    let mut best_code = 1u8;
    let mut best_dist = u32::MAX;
    for (code, [pr, pg, pb]) in EC_SHIELD_BREATH_PALETTE {
        let dr = i32::from(r) - i32::from(pr);
        let dg = i32::from(g) - i32::from(pg);
        let db = i32::from(b) - i32::from(pb);
        let dist = (dr * dr + dg * dg + db * db) as u32;
        if dist < best_dist {
            best_dist = dist;
            best_code = code;
        }
    }
    best_code
}

/// Builds the exact EC write operations for TongFang EC Shield A-lid Logo (YAOSHI 16 Ultra).
/// Strictly preserves performance mode bits `[4:1]` in `0x07AB`, isolated fan bit 7 in `0x07C5`,
/// and USB charge bit 4 in `0x0767`.
pub fn build_ec_shield_logo_ops(cfg: &ZoneLightingConfig) -> Vec<EcWriteOp> {
    let safe = cfg.sanitized();

    if safe.is_effectively_off() {
        return vec![
            EcWriteOp::new(
                ec::ADDR_MODE_INDEX,
                mask::MODE_LOGO_CONTROL_BITS,
                mask::MODE_LOGO_SUPPORT_BIT,
                "EC Shield Logo OFF: clear brightness [7:5], preserve mode [4:1]",
            ),
            EcWriteOp::pulse(
                ec::ADDR_LOGO_EC_CTRL,
                mask::LOGO_EC_ENABLE_BIT,
                mask::LOGO_EC_ENABLE_BIT,
                "EC Shield Logo OFF: assert ctrl bit 4",
            ),
            EcWriteOp::new(ec::ADDR_LOGO_EC_R, 0xFF, 0x00, "EC Shield Logo R=0"),
            EcWriteOp::new(ec::ADDR_LOGO_EC_G, 0xFF, 0x00, "EC Shield Logo G=0"),
            EcWriteOp::new(ec::ADDR_LOGO_EC_B, 0xFF, 0x00, "EC Shield Logo B=0"),
            EcWriteOp::pulse(
                ec::ADDR_TRIGGER_BYTE,
                mask::LOGO_EC_TRIGGER_MASK,
                mask::LOGO_EC_TRIGGER_STATIC_OR_BREATH,
                "EC Shield Logo OFF commit pulse [7:5]=0x60",
            ),
            EcWriteOp::new(
                ec::ADDR_FAN_ISOLATED,
                mask::LOGO_EC_BREATH_COLOR_MASK,
                0x00,
                "EC Shield Logo OFF: clear breathing palette [2:0], preserve bit 7",
            ),
        ];
    }

    let brightness_bits = match safe.brightness {
        1 => 0x20u8,
        2 => 0x40u8,
        3 => 0x60u8,
        _ => 0x80u8,
    };
    let (r, g, b) = parse_hex_color(&safe.color_hex).unwrap_or((0x00, 0xD4, 0xFF));
    let mut ops = Vec::with_capacity(8);

    // Prepare EC Logo control byte (bit 4 = 1, bit 1 = 0).
    ops.push(EcWriteOp::pulse(
        ec::ADDR_LOGO_EC_CTRL,
        mask::LOGO_EC_CTRL_ALLOWED_MASK,
        mask::LOGO_EC_ENABLE_BIT,
        "EC Shield Logo: enable bit 4 & clear bit 1",
    ));

    match safe.effect {
        LightingEffect::Off => unreachable!(),
        LightingEffect::Static => {
            let r50 = ((u16::from(r) * 50) / 255) as u8;
            let g50 = ((u16::from(g) * 50) / 255) as u8;
            let b50 = ((u16::from(b) * 50) / 255) as u8;
            ops.push(EcWriteOp::new(
                ec::ADDR_FAN_ISOLATED,
                mask::LOGO_EC_BREATH_COLOR_MASK,
                0x00,
                "EC Shield Logo Static: clear breathing palette [2:0]",
            ));
            ops.push(EcWriteOp::new(
                ec::ADDR_LOGO_EC_R,
                0xFF,
                r50,
                "EC Shield Logo Static R (0..=50)",
            ));
            ops.push(EcWriteOp::new(
                ec::ADDR_LOGO_EC_G,
                0xFF,
                g50,
                "EC Shield Logo Static G (0..=50)",
            ));
            ops.push(EcWriteOp::new(
                ec::ADDR_LOGO_EC_B,
                0xFF,
                b50,
                "EC Shield Logo Static B (0..=50)",
            ));
            ops.push(EcWriteOp::pulse(
                ec::ADDR_TRIGGER_BYTE,
                mask::LOGO_EC_TRIGGER_MASK,
                mask::LOGO_EC_TRIGGER_STATIC_OR_BREATH,
                "EC Shield Logo Static commit pulse [7:5]=0x60",
            ));
        }
        LightingEffect::Breathing => {
            let code = nearest_ec_shield_breath_code(r, g, b);
            ops.push(EcWriteOp::new(
                ec::ADDR_FAN_ISOLATED,
                mask::LOGO_EC_BREATH_COLOR_MASK,
                code,
                format!("EC Shield Logo Breathing palette code {code}"),
            ));
            ops.push(EcWriteOp::pulse(
                ec::ADDR_TRIGGER_BYTE,
                mask::LOGO_EC_TRIGGER_MASK,
                mask::LOGO_EC_TRIGGER_STATIC_OR_BREATH,
                "EC Shield Logo Breathing commit pulse [7:5]=0x60",
            ));
        }
        LightingEffect::Rainbow | LightingEffect::Wave => {
            ops.push(EcWriteOp::new(
                ec::ADDR_FAN_ISOLATED,
                mask::LOGO_EC_BREATH_COLOR_MASK,
                0x00,
                "EC Shield Logo Rainbow: clear breathing palette [2:0]",
            ));
            ops.push(EcWriteOp::pulse(
                ec::ADDR_TRIGGER_BYTE,
                mask::LOGO_EC_TRIGGER_MASK,
                mask::LOGO_EC_TRIGGER_RAINBOW,
                "EC Shield Logo Rainbow commit pulse [7:5]=0xE0",
            ));
        }
    }

    // Commit brightness [7:5] + bit 0 support flag while preserving mode bits [4:1].
    ops.push(EcWriteOp::new(
        ec::ADDR_MODE_INDEX,
        mask::MODE_LOGO_CONTROL_BITS,
        brightness_bits | mask::MODE_LOGO_SUPPORT_BIT,
        format!("EC Shield Logo brightness bits 0x{brightness_bits:02X}"),
    ));

    ops
}

/// Applies A-lid EC Shield Logo via guarded `SafeEcController` transaction.
pub fn apply_ec_shield_logo_lighting<E, W, P, S>(
    ctrl: &SafeEcController<'_, E, W, P, S>,
    probe: &PlatformProbeReport,
    policy: WriteGuardPolicy,
    dry_run: bool,
    cfg: &ZoneLightingConfig,
) -> Result<ZoneLightingConfig>
where
    E: EcBus,
    W: WmiTransport,
    P: ProcessScanner,
    S: ServiceInspector,
{
    let safe = cfg.sanitized();
    let ops = build_ec_shield_logo_ops(&safe);
    let _rep = ctrl.execute_transaction(probe, policy, dry_run, &ops, &[])?;
    Ok(safe)
}

/// Decodes ITE 7001 `0xA2` query `model_byte` into `(lightbar_supported, logo_supported)`.
pub fn decode_ite_7001_capabilities(model_byte: Option<u8>) -> (bool, bool) {
    match model_byte {
        Some(m) if m <= 11 => (
            ((ITE_7001_LIGHTBAR_MASK >> m) & 1) != 0,
            ((ITE_7001_LOGO_MASK >> m) & 1) != 0,
        ),
        // If device opened cleanly as 048D:7001 but 0xA2 returned an unexpected value,
        // conservatively expose front lightbar only.
        Some(_) | None => (true, false),
    }
}

pub fn parse_hex_color(hex: &str) -> Option<(u8, u8, u8)> {
    let trimmed = hex.trim().trim_start_matches('#');
    if trimmed.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&trimmed[0..2], 16).ok()?;
    let g = u8::from_str_radix(&trimmed[2..4], 16).ok()?;
    let b = u8::from_str_radix(&trimmed[4..6], 16).ok()?;
    Some((r, g, b))
}

/// Builds the exact 9-byte `HidD_SetFeature` sequence for ITE 8291r3 (`048D:600B`) RGB keyboard.
pub fn build_keyboard_600b_reports(cfg: &ZoneLightingConfig) -> Vec<HidFeatureStep> {
    let safe = cfg.sanitized();
    if safe.is_effectively_off() {
        return vec![HidFeatureStep {
            report: [0x00, 0x08, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            delay_ms: 20,
        }];
    }

    let brightness = KB_BRIGHTNESS_TABLE[safe.brightness as usize];
    let speed = ITE_SPEED_TABLE[safe.speed as usize];
    let (r, g, b) = parse_hex_color(&safe.color_hex).unwrap_or((0xFF, 0xFF, 0xFF));

    let (effect_id, is_rainbow, direction) = match safe.effect {
        LightingEffect::Off => unreachable!(),
        LightingEffect::Static => (0x01u8, false, 0x01u8),
        LightingEffect::Breathing => (0x02u8, false, 0x01u8),
        LightingEffect::Wave => (0x03u8, true, 0x01u8),
        LightingEffect::Rainbow => (0x05u8, true, 0x01u8),
    };

    let mut steps = Vec::with_capacity(if is_rainbow { 10 } else { 4 });

    // 1. Reset active effect cleanly.
    steps.push(HidFeatureStep {
        report: [0x00, 0x08, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        delay_ms: 20,
    });

    // 2. Stage brightness baseline before uploading palette.
    steps.push(HidFeatureStep {
        report: [0x00, 0x08, 0x02, 0x00, 0x00, brightness, 0x00, 0x00, 0x00],
        delay_ms: 15,
    });

    // 3. Program palette registers (0x14 0x00 <slot> R G B).
    let color_idx = if is_rainbow {
        for (idx, [pr, pg, pb]) in ITE_KB_RAINBOW_PALETTE.iter().copied().enumerate() {
            steps.push(HidFeatureStep {
                report: [0x00, 0x14, 0x00, (idx + 1) as u8, pr, pg, pb, 0x00, 0x00],
                delay_ms: 0,
            });
        }
        // Settle 15ms after palette burst before committing effect.
        if let Some(last) = steps.last_mut() {
            last.delay_ms = 15;
        }
        0x08u8
    } else {
        steps.push(HidFeatureStep {
            report: [0x00, 0x14, 0x00, 0x01, r, g, b, 0x00, 0x00],
            delay_ms: 15,
        });
        0x01u8
    };

    // 4. Commit effect packet (0x08 0x02).
    steps.push(HidFeatureStep {
        report: [
            0x00, 0x08, 0x02, effect_id, speed, brightness, color_idx, direction, 0x00,
        ],
        delay_ms: 20,
    });

    steps
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ite7001Channel {
    /// Front coastline lightbar (`0x08 0x22`, palette `0x14 0x02`).
    FrontLightbar,
    /// A-lid RGB letter logo (`0x08 0x23`, palette `0x14 0x03`).
    LidLogo,
}

impl Ite7001Channel {
    fn effect_subcmd(self) -> u8 {
        match self {
            Self::FrontLightbar => 0x22,
            Self::LidLogo => 0x23,
        }
    }

    fn palette_subcmd(self) -> u8 {
        match self {
            Self::FrontLightbar => 0x02,
            Self::LidLogo => 0x03,
        }
    }
}

/// Builds the exact 9-byte `HidD_SetFeature` sequence for ITE 7001 (`048D:7001`) lightbar or logo.
pub fn build_ite_7001_reports(
    channel: Ite7001Channel,
    cfg: &ZoneLightingConfig,
) -> Vec<HidFeatureStep> {
    let safe = cfg.sanitized();
    let eff_sub = channel.effect_subcmd();
    let pal_sub = channel.palette_subcmd();

    if safe.is_effectively_off() {
        return vec![HidFeatureStep {
            report: [0x00, 0x08, eff_sub, 0xFF, 0x01, 0x32, 0x00, 0x00, 0x00],
            delay_ms: 20,
        }];
    }

    let brightness = LIGHTBAR_BRIGHTNESS_TABLE[safe.brightness as usize];
    let speed = LIGHTBAR_7001_SPEED_TABLE[safe.speed as usize];
    let (r, g, b) = parse_hex_color(&safe.color_hex).unwrap_or((0x00, 0xD4, 0xFF));

    // Verified against OEM `DefaultTool.exe` (`HIDLightbar4.RunEffct` + `Set_ITE_Effect_Type_FwMode`)
    // and `RGBKeyboard.reg` (`MEZone_Lighbar4` / `26_LastEffect`):
    // - Static (0x01) & Breathing (0x02): single-color slot 1 + color_idx=0x01, dir=0x00.
    // - Wave (0x03): built-in spectrum wave uses `isCircular=false` -> slot 1 baseline +
    //   `color_idx=0x01, dir=0x00` (sending color_idx=0x08 without palette + slow divider 0x05
    //   caused visibly steppy low-frequency color transitions).
    // - Rainbow / Impact (0x04): `isCircular=true` -> uploads all 7 rainbow palette slots 1..=7
    //   via `0x14 <pal_sub>` before committing `color_idx=0x08, dir=0x00`.
    let (effect_id, upload_rainbow_palette, color_idx, direction) = match safe.effect {
        LightingEffect::Off => unreachable!(),
        LightingEffect::Static => (0x01u8, false, 0x01u8, 0x00u8),
        LightingEffect::Breathing => (0x02u8, false, 0x01u8, 0x00u8),
        LightingEffect::Wave => (0x03u8, false, 0x01u8, 0x00u8),
        LightingEffect::Rainbow => (0x04u8, true, 0x08u8, 0x00u8),
    };

    let mut steps = Vec::with_capacity(if upload_rainbow_palette { 8 } else { 3 });

    if upload_rainbow_palette {
        for (idx, [pr, pg, pb]) in ITE_7001_RAINBOW_PALETTE.iter().copied().enumerate() {
            steps.push(HidFeatureStep {
                report: [0x00, 0x14, pal_sub, (idx + 1) as u8, pr, pg, pb, 0x00, 0x00],
                delay_ms: 2,
            });
        }
        if let Some(last) = steps.last_mut() {
            last.delay_ms = 15;
        }
    } else {
        let (sr, sg, sb) = if safe.effect == LightingEffect::Wave {
            (0xFF, 0x00, 0x00)
        } else {
            (r, g, b)
        };
        steps.push(HidFeatureStep {
            report: [0x00, 0x14, pal_sub, 0x01, sr, sg, sb, 0x00, 0x00],
            delay_ms: 15,
        });
    }

    let commit_report = [
        0x00, 0x08, eff_sub, effect_id, speed, brightness, color_idx, direction, 0x00,
    ];

    if effect_id == 0x01 {
        // ITE 7001 static mode requires a 100ms settle + confirmation resend to latch reliably.
        steps.push(HidFeatureStep {
            report: commit_report,
            delay_ms: 100,
        });
        steps.push(HidFeatureStep {
            report: commit_report,
            delay_ms: 20,
        });
    } else {
        steps.push(HidFeatureStep {
            report: commit_report,
            delay_ms: 20,
        });
    }

    steps
}

pub fn apply_keyboard_lighting(
    transport: &dyn HidLightingTransport,
    cfg: &ZoneLightingConfig,
) -> Result<ZoneLightingConfig> {
    let safe = cfg.sanitized();
    let steps = build_keyboard_600b_reports(&safe);
    transport.send_keyboard_reports(&steps)?;
    Ok(safe)
}

pub fn apply_lightbar_lighting(
    transport: &dyn HidLightingTransport,
    cfg: &ZoneLightingConfig,
) -> Result<ZoneLightingConfig> {
    let safe = cfg.sanitized();
    let steps = build_ite_7001_reports(Ite7001Channel::FrontLightbar, &safe);
    transport.send_lightbar_reports(&steps)?;
    Ok(safe)
}

pub fn apply_logo_lighting(
    transport: &dyn HidLightingTransport,
    cfg: &ZoneLightingConfig,
) -> Result<ZoneLightingConfig> {
    let safe = cfg.sanitized();
    let steps = build_ite_7001_reports(Ite7001Channel::LidLogo, &safe);
    transport.send_lightbar_reports(&steps)?;
    Ok(safe)
}

/// Turns off all detected online lighting zones (used when `dim_on_battery` triggers on unplug).
pub fn apply_all_lights_off(
    transport: &dyn HidLightingTransport,
    caps: &LightingHardwareCapabilities,
) -> Result<()> {
    let off = ZoneLightingConfig {
        effect: LightingEffect::Off,
        brightness: 0,
        speed: 2,
        color_hex: "#000000".to_string(),
    };
    let mut last_err: Option<RevoError> = None;
    if caps.keyboard_rgb_supported {
        if let Err(e) = apply_keyboard_lighting(transport, &off) {
            last_err = Some(e);
        }
    }
    if caps.lightbar_supported {
        if let Err(e) = apply_lightbar_lighting(transport, &off) {
            last_err = Some(e);
        }
    }
    if caps.logo_supported && caps.logo_backend == LogoBackendKind::Usb7001 {
        if let Err(e) = apply_logo_lighting(transport, &off) {
            last_err = Some(e);
        }
    }
    if let Some(e) = last_err {
        Err(e)
    } else {
        Ok(())
    }
}

/// Restores saved lighting zones on AC reconnect or wake.
pub fn restore_saved_lighting(
    transport: &dyn HidLightingTransport,
    caps: &LightingHardwareCapabilities,
    prefs: &LightingPreferences,
) -> Result<()> {
    let mut last_err: Option<RevoError> = None;
    if caps.keyboard_rgb_supported {
        if let Err(e) = apply_keyboard_lighting(transport, &prefs.keyboard) {
            last_err = Some(e);
        }
    }
    if caps.lightbar_supported {
        if let Err(e) = apply_lightbar_lighting(transport, &prefs.lightbar) {
            last_err = Some(e);
        }
    }
    if caps.logo_supported && caps.logo_backend == LogoBackendKind::Usb7001 {
        if let Err(e) = apply_logo_lighting(transport, &prefs.logo) {
            last_err = Some(e);
        }
    }
    if let Some(e) = last_err {
        Err(e)
    } else {
        Ok(())
    }
}
