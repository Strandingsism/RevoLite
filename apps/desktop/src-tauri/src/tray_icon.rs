//! Dynamic mode-colored 32x32 RGBA tray icon generator (pure Rust, zero image crate deps).
//!
//! Renders an anti-aliased Win11 rounded-square badge with a crisp gauge arc and mode needle:
//! - Office: Green (#16A34A), needle left
//! - Balance: Blue (#0078D4), needle upper-left
//! - Turbo Silent: Amber (#D97706), needle upper-right
//! - Turbo Extreme: Red (#DC2626), needle right
//! - Custom: Purple (#7C3AED), needle top
//! - Fan Boost ON: adds a crisp cyan dot at bottom-center

use revolite_core::telemetry::InferredMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayVisualMode {
    Office,
    Balance,
    TurboSilent,
    TurboExtreme,
    Custom,
    Unknown,
}

impl TrayVisualMode {
    pub fn from_ec(
        inferred: InferredMode,
        turbo_submode_bit0: bool,
        supports_submode: bool,
    ) -> Self {
        match inferred {
            InferredMode::Office => Self::Office,
            InferredMode::Balance => Self::Balance,
            InferredMode::Turbo => {
                if supports_submode && turbo_submode_bit0 {
                    Self::TurboSilent
                } else {
                    Self::TurboExtreme
                }
            }
            InferredMode::Custom => Self::Custom,
            InferredMode::Unknown => Self::Unknown,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Office => "办公模式",
            Self::Balance => "均衡模式",
            Self::TurboSilent => "静音狂暴",
            Self::TurboExtreme => "高能狂暴",
            Self::Custom => "自定义模式",
            Self::Unknown => "未知模式",
        }
    }

    fn bg_rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Office => (0x16, 0xA3, 0x4A),
            Self::Balance => (0x00, 0x78, 0xD4),
            Self::TurboSilent => (0xD9, 0x77, 0x06),
            Self::TurboExtreme => (0xDC, 0x26, 0x26),
            Self::Custom => (0x7C, 0x3A, 0xED),
            Self::Unknown => (0x52, 0x52, 0x5B),
        }
    }

    /// Gauge needle angle in radians (0 = right, -PI/2 = top, -PI = left).
    fn needle_angle_rad(self) -> f32 {
        use std::f32::consts::PI;
        match self {
            Self::Office => -PI * 0.82,
            Self::Balance => -PI * 0.58,
            Self::TurboSilent => -PI * 0.34,
            Self::TurboExtreme => -PI * 0.16,
            Self::Custom => -PI * 0.50,
            Self::Unknown => -PI * 0.50,
        }
    }
}

fn sdf_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = px - ax;
    let wy = py - ay;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq > 0.0 {
        ((wx * vx + wy * vy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = px - (ax + t * vx);
    let dy = py - (ay + t * vy);
    (dx * dx + dy * dy).sqrt()
}

fn blend(dst: &mut [u8; 4], src: [u8; 3], alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let inv = 1.0 - a;
    dst[0] = (src[0] as f32 * a + dst[0] as f32 * inv).round() as u8;
    dst[1] = (src[1] as f32 * a + dst[1] as f32 * inv).round() as u8;
    dst[2] = (src[2] as f32 * a + dst[2] as f32 * inv).round() as u8;
    dst[3] = ((a + (dst[3] as f32 / 255.0) * inv) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
}

/// Renders a 32x32 RGBA tray icon buffer for `(mode, fan_boost)`.
pub fn render_tray_rgba(mode: TrayVisualMode, fan_boost: bool) -> Vec<u8> {
    const SIZE: usize = 32;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    let (br, bg, bb) = mode.bg_rgb();

    let cx = 15.5_f32;
    let cy = 15.5_f32;
    let gcy = 17.5_f32; // Gauge pivot slightly below center
    let arc_r = 9.5_f32;

    let angle = mode.needle_angle_rad();
    let nx = cx + angle.cos() * 7.8;
    let ny = gcy + angle.sin() * 7.8;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let px = x as f32;
            let py = y as f32;
            let mut pixel = [0u8; 4];

            // Rounded square badge
            let d_box = sdf_rounded_box(px - cx, py - cy, 14.2, 14.2, 6.2);
            let box_a = (0.7 - d_box).clamp(0.0, 1.0);
            if box_a > 0.0 {
                // Subtle top-to-bottom lighting gradient for crisp Win11 tray look
                let shade = 1.06 - (py / 32.0) * 0.14;
                let r = (br as f32 * shade).clamp(0.0, 255.0) as u8;
                let g = (bg as f32 * shade).clamp(0.0, 255.0) as u8;
                let b = (bb as f32 * shade).clamp(0.0, 255.0) as u8;
                pixel = [r, g, b, (box_a * 255.0).round() as u8];

                // Gauge semicircular arc (top 220 degrees)
                let dx = px - cx;
                let dy = py - gcy;
                let dist = (dx * dx + dy * dy).sqrt();
                let theta = dy.atan2(dx);
                let in_arc = theta <= 0.32 || theta >= std::f32::consts::PI - 0.32;
                if in_arc {
                    let ring_d = (dist - arc_r).abs();
                    let ring_a = (1.55 - ring_d).clamp(0.0, 1.0);
                    blend(&mut pixel, [255, 255, 255], ring_a * 0.92);
                }

                // Needle + center hub
                let seg_d = dist_to_segment(px, py, cx, gcy, nx, ny);
                let needle_a = (1.65 - seg_d).clamp(0.0, 1.0);
                blend(&mut pixel, [255, 255, 255], needle_a);

                let hub_a = (2.6 - dist).clamp(0.0, 1.0);
                blend(&mut pixel, [255, 255, 255], hub_a);

                // Fan Boost accent indicator at bottom center
                if fan_boost {
                    let bdx = px - cx;
                    let bdy = py - 24.8;
                    let bd = (bdx * bdx + bdy * bdy).sqrt();
                    let dot_a = (2.4 - bd).clamp(0.0, 1.0);
                    blend(&mut pixel, [0x7D, 0xD3, 0xFC], dot_a);
                }
            }

            let idx = (y * SIZE + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&pixel);
        }
    }

    rgba
}
