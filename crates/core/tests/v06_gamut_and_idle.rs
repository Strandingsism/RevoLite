//! Offline unit tests for v0.6 factory color gamut switching, lighting idle auto-off arbiter,
//! and backward-compatible preferences persistence (`osd_enabled`, `idle_off_minutes`).

use revolite_core::automation::{load_preferences, save_preferences, AppPreferences};
use revolite_core::color_gamut::{
    apply_color_gamut, discover_factory_gamut_profiles, ColorGamutId,
};
use revolite_core::error::{RevoError, SafetyViolation};
use revolite_core::fakes::FakeColorGamutManager;
use revolite_core::lighting::{
    IdleLightingAction, LightingEffect, LightingHardwareCapabilities, LightingIdleArbiter,
    LightingPreferences,
};

fn make_temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("revolite-v06-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn discovers_only_present_factory_gamut_profiles_in_canonical_order() {
    let dir = make_temp_dir("gamut_discover");
    // Empty directory -> empty list.
    assert!(discover_factory_gamut_profiles(&dir).is_empty());

    // Add OEM factory ICMs plus unrelated Windows profiles.
    for name in [
        "RSWOP.icm",
        "sRGB Color Space Profile.icm",
        "AdobeRGB.icm",
        "sRGB.icm",
        "Default.icm",
        "DCIP3.icm",
    ] {
        std::fs::write(dir.join(name), b"icm").unwrap();
    }

    let found = discover_factory_gamut_profiles(&dir);
    let ids: Vec<ColorGamutId> = found.iter().map(|o| o.id).collect();
    assert_eq!(
        ids,
        vec![
            ColorGamutId::Default,
            ColorGamutId::Srgb,
            ColorGamutId::DciP3,
            ColorGamutId::AdobeRgb,
        ]
    );
    assert_eq!(found[0].label, "原生");
    assert_eq!(found[1].file_name, "sRGB.icm");
    assert_eq!(found[2].label, "DCI-P3");
    assert_eq!(found[3].label, "AdobeRGB");

    // Filename parser handles full Windows paths and mixed case cleanly.
    assert_eq!(
        ColorGamutId::from_filename(r"C:\Windows\System32\spool\drivers\color\dcip3.icm"),
        Some(ColorGamutId::DciP3)
    );
    assert_eq!(ColorGamutId::from_filename("RSWOP.icm"), None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn apply_color_gamut_validates_support_and_switches_cleanly() {
    let mgr = FakeColorGamutManager::yaoshi_factory();
    let updated = apply_color_gamut(&mgr, ColorGamutId::Srgb).unwrap();
    assert_eq!(updated.active, Some(ColorGamutId::Srgb));
    assert_eq!(mgr.applied_log(), vec![ColorGamutId::Srgb]);

    let updated = apply_color_gamut(&mgr, ColorGamutId::DciP3).unwrap();
    assert_eq!(updated.active, Some(ColorGamutId::DciP3));
    assert_eq!(
        mgr.applied_log(),
        vec![ColorGamutId::Srgb, ColorGamutId::DciP3]
    );

    // Unsupported machine cleanly rejects switch without mutating OS state.
    let unsupported = FakeColorGamutManager::unsupported();
    let err = apply_color_gamut(&unsupported, ColorGamutId::Srgb).unwrap_err();
    assert!(matches!(
        err,
        RevoError::Safety(SafetyViolation::InvalidParameter { .. })
    ));
    assert!(unsupported.applied_log().is_empty());
}

#[test]
fn lighting_idle_arbiter_turns_off_on_inactivity_wakes_on_input_and_respects_battery_dim() {
    let mut arbiter = LightingIdleArbiter::new();

    // Disabled (0 min) never triggers.
    assert_eq!(
        arbiter.evaluate(600_000, 0, false, true),
        IdleLightingAction::None
    );

    // Active 5-min timer: below threshold -> None.
    assert_eq!(
        arbiter.evaluate(299_999, 5, false, true),
        IdleLightingAction::None
    );
    // Reaches 5 min -> TurnOffForIdle once, then stays idle without spamming HID.
    assert_eq!(
        arbiter.evaluate(300_000, 5, false, true),
        IdleLightingAction::TurnOffForIdle
    );
    assert!(arbiter.is_idle_dimmed());
    assert_eq!(
        arbiter.evaluate(350_000, 5, false, true),
        IdleLightingAction::None
    );

    // Fresh user input (< 2.5s) wakes lighting immediately.
    assert_eq!(
        arbiter.evaluate(400, 5, false, true),
        IdleLightingAction::RestoreFromIdle
    );
    assert!(!arbiter.is_idle_dimmed());

    // Disabling idle timer while currently idle-dimmed restores lights immediately.
    assert_eq!(
        arbiter.evaluate(300_000, 5, false, true),
        IdleLightingAction::TurnOffForIdle
    );
    assert_eq!(
        arbiter.evaluate(305_000, 0, false, true),
        IdleLightingAction::RestoreFromIdle
    );

    // Battery dim takes precedence and suppresses idle-off/restore churn.
    assert_eq!(
        arbiter.evaluate(300_000, 5, true, true),
        IdleLightingAction::None
    );
    assert!(!arbiter.is_idle_dimmed());

    // Manual UI change clears idle latch cleanly.
    assert_eq!(
        arbiter.evaluate(300_000, 5, false, true),
        IdleLightingAction::TurnOffForIdle
    );
    arbiter.notify_manual_lighting_change();
    assert!(!arbiter.is_idle_dimmed());

    // Zone activity helper respects capabilities + Off state.
    let caps = LightingHardwareCapabilities {
        keyboard_rgb_supported: true,
        lightbar_supported: false,
        logo_supported: false,
        ..Default::default()
    };
    let mut prefs = LightingPreferences::default();
    assert!(prefs.any_zone_active(&caps));
    prefs.keyboard.effect = LightingEffect::Off;
    assert!(!prefs.any_zone_active(&caps));
}

#[test]
fn preferences_default_osd_enabled_and_idle_off_with_backward_compatibility() {
    let dir = make_temp_dir("prefs_v06");

    // Legacy v0.5 JSON without `osd_enabled` or `idle_off_minutes` loads safely.
    let legacy_json = r#"{
        "schema_version": 1,
        "auto_power_switch": true,
        "notify_on_background_switch": false,
        "ac_profile": { "mode": { "mode": "balance", "submode": null }, "refresh_hz": null },
        "battery_profile": { "mode": { "mode": "office", "submode": null }, "refresh_hz": 60 },
        "lighting": { "dim_on_battery": true, "user_configured": true }
    }"#;
    std::fs::write(dir.join("preferences.json"), legacy_json).unwrap();
    let loaded = load_preferences(&dir);
    assert!(loaded.osd_enabled);
    assert_eq!(loaded.lighting.idle_off_minutes, 0);

    // Saving clamps out-of-range idle minutes and persists `osd_enabled`.
    let mut updated = AppPreferences {
        osd_enabled: false,
        ..AppPreferences::default()
    };
    updated.lighting.idle_off_minutes = 999;
    updated.normalize();
    assert_eq!(updated.lighting.idle_off_minutes, 60);
    save_preferences(&dir, &updated).unwrap();

    let reloaded = load_preferences(&dir);
    assert!(!reloaded.osd_enabled);
    assert_eq!(reloaded.lighting.idle_off_minutes, 60);

    let _ = std::fs::remove_dir_all(&dir);
}
