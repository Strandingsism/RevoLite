//! Pure-Rust state machine for G-Helper-style tray popup lifecycle:
//! - Focus-loss hide debounce (prevents hide-then-immediately-reshow flicker when clicking tray icon)
//! - Hidden-in-tray zero-polling gate (0% polling / zero D3Cold wake when hidden)
//! - Post-write cooldown window (prevents stale poll overwrite immediately after mode/fan-boost write)

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayToggleAction {
    Show,
    Hide,
    IgnoreDebounced,
}

#[derive(Debug, Clone)]
pub struct TrayPopupState {
    visible: bool,
    pinned: bool,
    last_hidden_at: Option<Instant>,
    last_write_at: Option<Instant>,
    blur_suppressed_until: Option<Instant>,
    blur_debounce: Duration,
    write_cooldown: Duration,
}

impl Default for TrayPopupState {
    fn default() -> Self {
        Self::new(Duration::from_millis(250), Duration::from_millis(1200))
    }
}

impl TrayPopupState {
    pub fn new(blur_debounce: Duration, write_cooldown: Duration) -> Self {
        Self {
            visible: false,
            pinned: false,
            last_hidden_at: None,
            last_write_at: None,
            blur_suppressed_until: None,
            blur_debounce,
            write_cooldown,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    pub fn set_pinned(&mut self, pinned: bool) {
        self.pinned = pinned;
    }

    /// Returns true ONLY when the popup is visible AND outside the post-write cooldown window.
    pub fn should_poll(&self, now: Instant) -> bool {
        if !self.visible {
            return false;
        }
        if let Some(w) = self.last_write_at {
            if now.saturating_duration_since(w) < self.write_cooldown {
                return false;
            }
        }
        true
    }

    /// Temporarily suppresses focus-loss auto-hide while an in-window action (such as
    /// display refresh-rate modeset, ICC color gamut switch, or OSD overlay display) runs.
    pub fn suppress_blur_for(&mut self, now: Instant, duration: Duration) {
        let deadline = now + duration;
        self.blur_suppressed_until = Some(match self.blur_suppressed_until {
            Some(prev) => prev.max(deadline),
            None => deadline,
        });
    }

    /// Called when the window loses focus (user clicked outside or clicked the tray icon).
    pub fn on_focus_lost(&mut self, now: Instant) -> bool {
        if !self.visible || self.pinned {
            return false;
        }
        if let Some(until) = self.blur_suppressed_until {
            if now < until {
                return false;
            }
        }
        self.visible = false;
        self.last_hidden_at = Some(now);
        true
    }

    /// Called when user clicks `×` or presses `Esc`.
    pub fn on_explicit_hide(&mut self, now: Instant) {
        self.visible = false;
        self.blur_suppressed_until = None;
        self.last_hidden_at = Some(now);
    }

    /// Called when user explicitly clicks "Show Window" from tray menu (bypasses debounce).
    pub fn on_explicit_show(&mut self) {
        self.visible = true;
    }

    /// Called when user left-clicks the system tray icon.
    /// If the window was just hidden by blur within `blur_debounce`, treat the click as the
    /// dismiss click and keep it hidden rather than bouncing open again.
    pub fn on_tray_left_click(&mut self, now: Instant) -> TrayToggleAction {
        if self.visible {
            self.visible = false;
            self.last_hidden_at = Some(now);
            return TrayToggleAction::Hide;
        }
        if let Some(hidden_at) = self.last_hidden_at {
            if now.saturating_duration_since(hidden_at) < self.blur_debounce {
                self.last_hidden_at = None;
                return TrayToggleAction::IgnoreDebounced;
            }
        }
        self.visible = true;
        TrayToggleAction::Show
    }

    /// Marks an EC write timestamp so telemetry polling pauses briefly while EC settles.
    pub fn mark_ec_write(&mut self, now: Instant) {
        self.last_write_at = Some(now);
    }
}

/// Computes bottom-right taskbar-anchored popup top-left coordinates `(x, y)` inside a monitor's
/// work area (`work_x, work_y, work_w, work_h`), clamped so the popup never overflows off-screen.
pub fn compute_tray_popup_position(
    work_x: i32,
    work_y: i32,
    work_w: i32,
    work_h: i32,
    popup_w: i32,
    popup_h: i32,
    margin: i32,
) -> (i32, i32) {
    let target_x = work_x + work_w - popup_w - margin;
    let target_y = work_y + work_h - popup_h - margin;
    let min_x = work_x + margin.min((work_w - popup_w).max(0));
    let min_y = work_y + margin.min((work_h - popup_h).max(0));
    (target_x.max(min_x), target_y.max(min_y))
}

/// Clamps a user-dragged top-left window position `pos` into a monitor's work area
/// (`work_origin`, `work_size`) for window dimensions `popup_size`, so resizing or display
/// changes never strand the window off-screen while preserving the user's chosen location.
pub fn clamp_window_position(
    pos: (i32, i32),
    work_origin: (i32, i32),
    work_size: (i32, i32),
    popup_size: (i32, i32),
) -> (i32, i32) {
    let max_x = (work_origin.0 + work_size.0 - popup_size.0).max(work_origin.0);
    let max_y = (work_origin.1 + work_size.1 - popup_size.1).max(work_origin.1);
    (
        pos.0.clamp(work_origin.0, max_x),
        pos.1.clamp(work_origin.1, max_y),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_window_position_preserves_in_bounds_and_clamps_overflow() {
        // Inside 2560x1528 work area -> kept untouched.
        assert_eq!(
            clamp_window_position((400, 220), (0, 0), (2560, 1528), (624, 1020)),
            (400, 220)
        );
        // Taller window pushing past bottom edge -> only y pulled up, x preserved.
        assert_eq!(
            clamp_window_position((400, 900), (0, 0), (2560, 1528), (624, 1020)),
            (400, 508)
        );
        // Secondary monitor with negative origin (left of primary).
        assert_eq!(
            clamp_window_position((-1200, 100), (-1920, 0), (1920, 1040), (416, 700)),
            (-1200, 100)
        );
        // Off-screen negative coordinates clamped back to monitor left/top edge.
        assert_eq!(
            clamp_window_position((-100, -50), (0, 0), (1920, 1040), (416, 700)),
            (0, 0)
        );
    }

    #[test]
    fn blur_suppression_keeps_popup_open_during_display_switches_but_allows_explicit_hide() {
        let mut st = TrayPopupState::default();
        let t0 = Instant::now();
        st.on_explicit_show();
        assert!(st.is_visible());

        st.suppress_blur_for(t0, Duration::from_millis(1500));
        // Transient blur from display modeset / color gamut / OSD must not hide popup.
        assert!(!st.on_focus_lost(t0 + Duration::from_millis(200)));
        assert!(st.is_visible());
        assert!(!st.on_focus_lost(t0 + Duration::from_millis(1400)));
        assert!(st.is_visible());

        // After suppression window elapses, clicking outside hides normally.
        assert!(st.on_focus_lost(t0 + Duration::from_millis(1600)));
        assert!(!st.is_visible());

        // Explicit hide (`×` or `Esc`) always hides immediately even inside suppression window.
        st.on_explicit_show();
        st.suppress_blur_for(t0 + Duration::from_millis(2000), Duration::from_secs(5));
        st.on_explicit_hide(t0 + Duration::from_millis(2100));
        assert!(!st.is_visible());

        // Pinned mode keeps popup open on focus loss, while explicit hide still closes it.
        st.on_explicit_show();
        st.set_pinned(true);
        assert!(st.is_pinned());
        assert!(!st.on_focus_lost(t0 + Duration::from_secs(10)));
        assert!(st.is_visible());
        st.on_explicit_hide(t0 + Duration::from_secs(11));
        assert!(!st.is_visible());
        st.on_explicit_show();
        st.set_pinned(false);
        assert!(st.on_focus_lost(t0 + Duration::from_secs(12)));
        assert!(!st.is_visible());
    }
}
