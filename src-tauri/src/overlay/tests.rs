use crate::config::VoiceOverlayPosition;

use super::{
    layout::{
        capture_position, is_rect_fully_visible, logical_to_physical, physical_size_for,
        physical_to_logical, recompute_for_dpi_change, resolve_placement,
        should_overlay_be_visible, LogicalSize, MonitorInfo, MonitorRect, PhysicalRect,
        SAFE_FALLBACK_LOGICAL_X, SAFE_FALLBACK_LOGICAL_Y,
    },
    registry::{OverlayId, OverlayRegistry, OVERLAY_LYRICS},
};
use crate::window_auth::OVERLAY_VOICE;

fn dual_mixed_dpi_monitors() -> Vec<MonitorInfo> {
    vec![
        MonitorInfo {
            id: r"\\.\DISPLAY1".into(),
            work_area: MonitorRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
            dpi: 96,
            is_primary: true,
        },
        MonitorInfo {
            id: r"\\.\DISPLAY2".into(),
            work_area: MonitorRect {
                left: -2560,
                top: -200,
                right: 0,
                bottom: 1200,
            },
            dpi: 144, // 150%
            is_primary: false,
        },
    ]
}

#[test]
fn registry_creates_only_voice_and_reserves_lyrics_without_window() {
    let registry = OverlayRegistry::default();
    assert_eq!(registry.list().len(), 2);

    let voice = registry.get(OverlayId::Voice).expect("voice registered");
    assert_eq!(voice.window_label, OVERLAY_VOICE);
    assert!(voice.implemented);
    assert!(voice.window_created);
    assert!(registry.can_create_window(OverlayId::Voice));

    let lyrics = registry.get(OverlayId::Lyrics).expect("lyrics reserved");
    assert_eq!(lyrics.window_label, OVERLAY_LYRICS);
    assert!(!lyrics.implemented);
    assert!(!lyrics.window_created);
    assert!(!registry.can_create_window(OverlayId::Lyrics));
}

#[test]
fn negative_monitor_coordinates_and_mixed_dpi_round_trip_cleanly() {
    let monitors = dual_mixed_dpi_monitors();
    let base = LogicalSize {
        width: 200.0,
        height: 160.0,
    };
    // 150% DPI monitor at left negative coordinates: (40, 60) logical -> (60, 90) physical offset
    let saved = VoiceOverlayPosition {
        x: 40,
        y: 60,
        monitor_id: Some(r"\\.\DISPLAY2".into()),
    };

    let resolved = resolve_placement(&saved, base, 1.0, &monitors);
    assert!(!resolved.fell_back_to_primary);
    assert_eq!(resolved.monitor_id.as_deref(), Some(r"\\.\DISPLAY2"));
    assert_eq!(resolved.dpi, 144);
    assert_eq!(
        resolved.physical_rect,
        PhysicalRect {
            x: -2500,
            y: -110,
            width: 300,
            height: 240,
        }
    );

    // Capturing back from physical coordinates yields the exact saved logical coordinates.
    let captured = capture_position(resolved.physical_rect, &monitors);
    assert_eq!(captured.monitor_id.as_deref(), Some(r"\\.\DISPLAY2"));
    assert_eq!((captured.x, captured.y), (40, 60));
}

#[test]
fn partial_offscreen_rect_triggers_primary_safe_fallback() {
    let monitors = dual_mixed_dpi_monitors();
    let base = LogicalSize {
        width: 200.0,
        height: 160.0,
    };
    // Top-left (1800, 100) is inside primary 1920x1040, but right edge 2000 exceeds 1920.
    let overflowing = VoiceOverlayPosition {
        x: 1800,
        y: 100,
        monitor_id: Some(r"\\.\DISPLAY1".into()),
    };

    let resolved = resolve_placement(&overflowing, base, 1.0, &monitors);
    assert!(resolved.fell_back_to_primary);
    assert_eq!(resolved.monitor_id.as_deref(), Some(r"\\.\DISPLAY1"));
    assert_eq!(
        (resolved.logical_x, resolved.logical_y),
        (SAFE_FALLBACK_LOGICAL_X, SAFE_FALLBACK_LOGICAL_Y)
    );
    assert!(is_rect_fully_visible(resolved.physical_rect, &monitors));
}

#[test]
fn unplugged_secondary_monitor_falls_back_to_primary_safe_position() {
    let primary_only = vec![dual_mixed_dpi_monitors().remove(0)];
    let base = LogicalSize {
        width: 200.0,
        height: 160.0,
    };
    let saved_on_removed = VoiceOverlayPosition {
        x: 120,
        y: 80,
        monitor_id: Some(r"\\.\DISPLAY2".into()),
    };

    let resolved = resolve_placement(&saved_on_removed, base, 1.25, &primary_only);
    assert!(resolved.fell_back_to_primary);
    assert_eq!(resolved.monitor_id.as_deref(), Some(r"\\.\DISPLAY1"));
    assert_eq!(
        resolved.physical_rect,
        PhysicalRect {
            x: 24,
            y: 24,
            width: 250,
            height: 200,
        }
    );
}

#[test]
fn dpi_change_recomputes_physical_size_without_cumulative_drift() {
    let base = LogicalSize {
        width: 200.0,
        height: 180.0,
    };
    let user_scale = 1.25;

    for (dpi, expected_w, expected_h) in [
        (96, 250, 225),
        (120, 313, 281),
        (144, 375, 338),
        (192, 500, 450),
    ] {
        let rect = recompute_for_dpi_change(-400, 50, base, user_scale, dpi);
        assert_eq!((rect.x, rect.y), (-400, 50));
        assert_eq!((rect.width, rect.height), (expected_w, expected_h));
    }

    assert_eq!(physical_size_for(base, 1.0, 96), (200, 180));
    assert_eq!(logical_to_physical(100.0, 144), 150);
    assert_eq!(physical_to_logical(150, 144), 100);
}

#[test]
fn legacy_negative_position_without_monitor_id_resolves_into_left_monitor() {
    let monitors = dual_mixed_dpi_monitors();
    let base = LogicalSize {
        width: 200.0,
        height: 160.0,
    };
    let legacy = VoiceOverlayPosition {
        x: -1000,
        y: 100,
        monitor_id: None,
    };

    let resolved = resolve_placement(&legacy, base, 1.0, &monitors);
    assert!(!resolved.fell_back_to_primary);
    assert_eq!(resolved.monitor_id.as_deref(), Some(r"\\.\DISPLAY2"));
    assert_eq!(resolved.dpi, 144);
    assert!(is_rect_fully_visible(resolved.physical_rect, &monitors));
}

#[test]
fn visibility_policy_hides_when_locked_without_data_and_shows_in_edit_mode() {
    // Locked without data -> auto-hide
    assert!(!should_overlay_be_visible(true, true, false));
    // Locked with valid data -> visible
    assert!(should_overlay_be_visible(true, true, true));
    // Unlocked edit mode without data -> visible (with static placeholders)
    assert!(should_overlay_be_visible(true, false, false));
    // User explicitly hid overlay -> always hidden
    assert!(!should_overlay_be_visible(false, false, true));
    assert!(!should_overlay_be_visible(false, true, true));
}
