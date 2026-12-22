use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};

use serde_json::Value;

use crate::config::{AppConfig, ConfigStore, VoiceOverlayPosition};

use super::{
    apply_lock_transition, apply_visibility_if_changed,
    layout::{
        capture_position, edit_surface_top_logical, ensure_rect_within_monitors,
        is_rect_fully_visible, logical_to_physical, physical_size_for, physical_to_logical,
        recompute_for_dpi_change, resolve_anchored_placement, resolve_drag_committed_placement,
        resolve_multi_drag_position, resolve_multi_layout_target, resolve_placement,
        should_overlay_be_visible, top_offset_physical_px, LogicalSize, MonitorInfo, MonitorRect,
        PhysicalRect, ABOVE_ACTIVITY_SLOT_HEIGHT_LOGICAL, EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
        EDIT_WINDOW_MIN_LOGICAL_WIDTH, MIN_MULTI_OVERLAY_SIZE, SAFE_FALLBACK_LOGICAL_X,
        SAFE_FALLBACK_LOGICAL_Y,
    },
    registry::{OverlayId, OverlayRegistry, OVERLAY_LYRICS},
    LockTransitionOps, ManagerState, MultiLayoutGeometry,
};
use crate::window_auth::OVERLAY_VOICE;

static ANCHOR_TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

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
fn registry_supports_lyrics_without_creating_it_by_default() {
    let registry = OverlayRegistry::default();
    assert_eq!(registry.list().len(), 2);

    let voice = registry.get(OverlayId::Voice).expect("voice registered");
    assert_eq!(voice.window_label, OVERLAY_VOICE);
    assert!(voice.implemented);
    assert!(voice.window_created);
    assert!(registry.can_create_window(OverlayId::Voice));

    let lyrics = registry.get(OverlayId::Lyrics).expect("lyrics reserved");
    assert_eq!(lyrics.window_label, OVERLAY_LYRICS);
    assert!(lyrics.implemented);
    assert!(!lyrics.window_created);
    assert!(registry.can_create_window(OverlayId::Lyrics));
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

#[test]
fn expanding_from_five_to_twelve_members_at_screen_bottom_clamps_on_same_monitor() {
    let monitors = dual_mixed_dpi_monitors();
    // 5-member window resting near the bottom of primary 1920x1040 (96 DPI).
    let five_member_rect = PhysicalRect {
        x: 120,
        y: 880,
        width: 180,
        height: 150,
    };
    let twelve_member_size = LogicalSize {
        width: 180.0,
        height: 360.0,
    };

    let resolved =
        ensure_rect_within_monitors(five_member_rect, twelve_member_size, 1.0, &monitors);
    assert!(!resolved.fell_back_to_primary);
    assert_eq!(resolved.monitor_id.as_deref(), Some(r"\\.\DISPLAY1"));
    assert_eq!(resolved.work_area_logical_height, 1040);
    assert_eq!(
        resolved.physical_rect,
        PhysicalRect {
            x: 120,
            y: 680, // 1040 - 360, stays at x=120 instead of jumping to (24, 24)
            width: 180,
            height: 360,
        }
    );
    assert_eq!((resolved.logical_x, resolved.logical_y), (120, 680));
    assert!(is_rect_fully_visible(resolved.physical_rect, &monitors));
}

#[test]
fn scaling_up_to_150_percent_clamps_within_secondary_mixed_dpi_monitor() {
    let monitors = dual_mixed_dpi_monitors();
    // Near bottom-right corner of DISPLAY2: [-2560, 0) x [-200, 1200) @ 144 DPI (150%).
    let current = PhysicalRect {
        x: -320,
        y: 940,
        width: 300,
        height: 240,
    };
    let base = LogicalSize {
        width: 200.0,
        height: 160.0,
    };

    // Scale increases to 1.5 -> physical size becomes 450x360 at 144 DPI.
    let resolved = ensure_rect_within_monitors(current, base, 1.5, &monitors);
    assert!(!resolved.fell_back_to_primary);
    assert_eq!(resolved.monitor_id.as_deref(), Some(r"\\.\DISPLAY2"));
    assert_eq!(resolved.dpi, 144);
    // 1400 physical height / 1.5 = 933 logical height.
    assert_eq!(resolved.work_area_logical_height, 933);
    assert_eq!(
        resolved.physical_rect,
        PhysicalRect {
            x: -450, // 0 - 450
            y: 840,  // 1200 - 360
            width: 450,
            height: 360,
        }
    );
    assert!(is_rect_fully_visible(resolved.physical_rect, &monitors));
}

#[test]
fn partial_offscreen_drag_is_clamped_back_into_full_work_area() {
    let monitors = dual_mixed_dpi_monitors();
    let base = LogicalSize {
        width: 216.0,
        height: 188.0,
    };
    // Dragged half off the right and bottom edges of DISPLAY1 (1920x1040).
    let dragged = PhysicalRect {
        x: 1840,
        y: 960,
        width: 216,
        height: 188,
    };

    let resolved = ensure_rect_within_monitors(dragged, base, 1.0, &monitors);
    assert!(!resolved.fell_back_to_primary);
    assert_eq!(resolved.monitor_id.as_deref(), Some(r"\\.\DISPLAY1"));
    assert_eq!(
        resolved.physical_rect,
        PhysicalRect {
            x: 1704, // 1920 - 216
            y: 852,  // 1040 - 188
            width: 216,
            height: 188,
        }
    );
    assert!(is_rect_fully_visible(resolved.physical_rect, &monitors));
}

#[test]
fn ensure_rect_falls_back_to_primary_safe_position_when_secondary_unplugged() {
    let primary_only = vec![dual_mixed_dpi_monitors().remove(0)];
    let base = LogicalSize {
        width: 216.0,
        height: 188.0,
    };
    // Previously positioned on unplugged negative DISPLAY2.
    let orphaned_rect = PhysicalRect {
        x: -2400,
        y: -100,
        width: 324,
        height: 282,
    };

    let resolved = ensure_rect_within_monitors(orphaned_rect, base, 1.0, &primary_only);
    assert!(resolved.fell_back_to_primary);
    assert_eq!(resolved.monitor_id.as_deref(), Some(r"\\.\DISPLAY1"));
    assert_eq!(
        (resolved.logical_x, resolved.logical_y),
        (SAFE_FALLBACK_LOGICAL_X, SAFE_FALLBACK_LOGICAL_Y)
    );
    assert_eq!(resolved.work_area_logical_height, 1040);
    assert!(is_rect_fully_visible(resolved.physical_rect, &primary_only));
}

#[derive(Default)]
struct FaultInjectingLockOps {
    fail_set_locked: Option<String>,
    fail_protective_hide: Option<String>,
    lock_calls: Vec<bool>,
    visible_calls: Vec<bool>,
    protective_hide_calls: u32,
}

impl LockTransitionOps for FaultInjectingLockOps {
    fn set_native_locked(&mut self, locked: bool) -> Result<(), String> {
        self.lock_calls.push(locked);
        if let Some(error) = &self.fail_set_locked {
            return Err(error.clone());
        }
        Ok(())
    }

    fn set_native_visible(&mut self, visible: bool) -> Result<(), String> {
        self.visible_calls.push(visible);
        Ok(())
    }

    fn protective_hide(&mut self) -> Result<(), String> {
        self.protective_hide_calls += 1;
        if let Some(error) = &self.fail_protective_hide {
            return Err(error.clone());
        }
        Ok(())
    }
}

#[test]
fn unlock_failure_preserves_locked_state_without_protective_hide() {
    let mut initial = ManagerState::new(AppConfig::default().overlays.voice);
    initial.ready = true;
    initial.locked = true;
    initial.actually_visible = false;
    let state = Mutex::new(initial);
    let mut ops = FaultInjectingLockOps {
        fail_set_locked: Some("模拟 SetWindowLongPtrW 失败".into()),
        ..Default::default()
    };

    let err = apply_lock_transition(&state, false, &mut ops).unwrap_err();
    assert!(err.contains("切换解锁编辑失败"));
    assert_eq!(ops.lock_calls, vec![false]);
    assert_eq!(ops.protective_hide_calls, 0);
    assert!(ops.visible_calls.is_empty());

    let guard = state.lock().unwrap();
    assert!(guard.locked);
    assert!(!guard.actually_visible);
}

#[test]
fn lock_failure_never_reports_locked_and_triggers_protective_hide() {
    let mut initial = ManagerState::new(AppConfig::default().overlays.voice);
    initial.ready = true;
    initial.locked = false;
    initial.actually_visible = true;
    let state = Mutex::new(initial);
    let mut ops = FaultInjectingLockOps {
        fail_set_locked: Some("模拟样式复核失败".into()),
        ..Default::default()
    };

    let err = apply_lock_transition(&state, true, &mut ops).unwrap_err();
    assert!(err.contains("保护性隐藏"));
    assert_eq!(ops.lock_calls, vec![true]);
    assert_eq!(ops.protective_hide_calls, 1);
    assert!(ops.visible_calls.is_empty());

    let guard = state.lock().unwrap();
    // Critical safety invariant: never misreport locked=true when click-through failed!
    assert!(!guard.locked);
    assert!(!guard.actually_visible);
}

#[test]
fn lock_and_visibility_transitions_skip_redundant_native_visibility_calls() {
    let mut initial = ManagerState::new(AppConfig::default().overlays.voice);
    initial.ready = true;
    initial.locked = true;
    initial.has_valid_data = true;
    initial.actually_visible = true;
    let state = Mutex::new(initial);
    let mut ops = FaultInjectingLockOps::default();

    // Unlocking while already visible with valid data should NOT redundantly call set_visible(true).
    apply_lock_transition(&state, false, &mut ops).unwrap();
    assert_eq!(ops.lock_calls, vec![false]);
    assert!(ops.visible_calls.is_empty());
    assert!(!state.lock().unwrap().locked);

    // apply_visibility_if_changed skips when visibility is unchanged, and calls once when changed.
    let mut calls = Vec::new();
    let changed_same = apply_visibility_if_changed(&state, true, |v| {
        calls.push(v);
        Ok(())
    })
    .unwrap();
    assert!(!changed_same);
    assert!(calls.is_empty());

    let changed_hide = apply_visibility_if_changed(&state, false, |v| {
        calls.push(v);
        Ok(())
    })
    .unwrap();
    assert!(changed_hide);
    assert_eq!(calls, vec![false]);
    assert!(!state.lock().unwrap().actually_visible);
}

#[test]
fn dynamic_feed_top_offset_shifts_physical_top_but_keeps_member_anchor_stable() {
    let monitors = dual_mixed_dpi_monitors();
    let member_size = LogicalSize {
        width: 180.0,
        height: 188.0,
    };
    let feed_height_logical = 75.0;
    let full_size = LogicalSize {
        width: 180.0,
        height: 188.0 + feed_height_logical,
    };

    for (saved_y, user_scale) in [(700, 1.0), (700, 1.5), (820, 1.0)] {
        let saved = VoiceOverlayPosition {
            x: 120,
            y: saved_y,
            monitor_id: Some(r"\\.\DISPLAY1".into()),
        };
        let anchor = resolve_placement(&saved, member_size, user_scale, &monitors);
        assert_eq!(anchor.logical_y, saved_y);
        let anchor_top = anchor.physical_rect.y;
        let offset_px = top_offset_physical_px(feed_height_logical, user_scale, 96);

        let with_feed = resolve_anchored_placement(
            &saved,
            full_size,
            user_scale,
            feed_height_logical,
            &monitors,
        );
        assert_eq!(with_feed.monitor_id.as_deref(), Some(r"\\.\DISPLAY1"));
        assert_eq!(with_feed.logical_x, 120);
        assert_eq!(with_feed.logical_y, saved_y);
        assert_eq!(with_feed.physical_rect.y, anchor_top - offset_px);
        // 成员列表屏幕 Y = 实际 HWND 顶部 + 临时物理偏移，与无动态条时完全一致。
        assert_eq!(with_feed.physical_rect.y + offset_px, anchor_top);

        let restored = resolve_anchored_placement(&saved, member_size, user_scale, 0.0, &monitors);
        assert_eq!(restored.logical_y, saved_y);
        assert_eq!(restored.physical_rect.y, anchor_top);
    }
}

#[test]
fn dynamic_feed_top_offset_is_clamped_to_work_area_top() {
    let monitors = dual_mixed_dpi_monitors();
    let saved = VoiceOverlayPosition {
        x: 120,
        y: 40,
        monitor_id: Some(r"\\.\DISPLAY1".into()),
    };
    let full_size = LogicalSize {
        width: 180.0,
        height: 263.0,
    };
    let resolved = resolve_anchored_placement(&saved, full_size, 1.0, 75.0, &monitors);
    assert_eq!(resolved.logical_y, 40);
    assert_eq!(resolved.physical_rect.y, 0);
}

#[test]
fn top_offset_is_runtime_only_and_never_changes_persisted_logical_y(
) -> Result<(), Box<dyn std::error::Error>> {
    let sequence = ANCHOR_TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!(
        "teamspeak-overlay-anchor-test-{}-{sequence}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir(&directory)?;
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let store = ConfigStore::open_in(&directory)?;
        let mut config = store.get()?;
        config.overlays.voice.x = 120;
        config.overlays.voice.y = 700;
        config.overlays.voice.monitor_id = Some(r"\\.\DISPLAY1".into());
        store.update(config)?;

        let monitors = dual_mixed_dpi_monitors();
        let member_size = LogicalSize {
            width: 180.0,
            height: 188.0,
        };
        let full_size = LogicalSize {
            width: 180.0,
            height: 263.0,
        };
        let saved = VoiceOverlayPosition {
            x: 120,
            y: 700,
            monitor_id: Some(r"\\.\DISPLAY1".into()),
        };

        let mut state = ManagerState::new(store.get()?.overlays.voice);
        state.base_logical = full_size;
        state.top_offset_logical = 75.0;
        let with_feed = resolve_anchored_placement(&saved, full_size, 1.0, 75.0, &monitors);
        assert!(!state.apply_placement(&with_feed));
        assert_eq!(state.voice_config.x, 120);
        assert_eq!(state.voice_config.y, 700);
        assert_eq!(state.top_offset_logical, 75.0);

        state.base_logical = member_size;
        state.top_offset_logical = 0.0;
        let restored = resolve_anchored_placement(&saved, member_size, 1.0, 0.0, &monitors);
        assert!(!state.apply_placement(&restored));
        assert_eq!(state.voice_config.x, 120);
        assert_eq!(state.voice_config.y, 700);

        store.save_voice_position(VoiceOverlayPosition {
            x: state.voice_config.x,
            y: state.voice_config.y,
            monitor_id: state.voice_config.monitor_id.clone(),
        })?;
        let raw = std::fs::read(directory.join("config.json"))?;
        let persisted: Value = serde_json::from_slice(&raw)?;
        let voice = &persisted["overlays"]["voice"];
        assert_eq!(voice["x"], 120);
        assert_eq!(voice["y"], 700);
        assert!(voice.get("topOffsetLogical").is_none());
        assert!(voice.get("topOffset").is_none());
        assert_eq!(store.get()?.overlays.voice.y, 700);
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&directory);
    result
}

#[test]
fn lock_transition_preserves_size_and_member_anchor_on_mixed_dpi_monitors() {
    let monitors = dual_mixed_dpi_monitors();
    for monitor in &monitors {
        for user_scale in [1.0, 1.25, 1.5] {
            for offset in [
                EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
                ABOVE_ACTIVITY_SLOT_HEIGHT_LOGICAL,
            ] {
                let mut initial = ManagerState::new(AppConfig::default().overlays.voice);
                initial.ready = true;
                initial.actually_visible = true;
                initial.has_valid_data = true;
                let saved = VoiceOverlayPosition {
                    x: 120,
                    y: 260,
                    monitor_id: Some(monitor.id.clone()),
                };
                let size = LogicalSize {
                    width: EDIT_WINDOW_MIN_LOGICAL_WIDTH,
                    height: 154.0 + offset,
                };
                initial.base_logical = size;
                initial.top_offset_logical = offset;
                initial.voice_config.x = saved.x;
                initial.voice_config.y = saved.y;
                initial.voice_config.monitor_id = saved.monitor_id.clone();
                let expected =
                    resolve_anchored_placement(&saved, size, user_scale, offset, &monitors);
                let state = Mutex::new(initial);
                let mut ops = FaultInjectingLockOps::default();

                for locked in [false, true] {
                    apply_lock_transition(&state, locked, &mut ops).unwrap();
                    let current = state.lock().unwrap();
                    assert_eq!(current.locked, locked);
                    assert_eq!(current.base_logical, size);
                    assert_eq!(current.top_offset_logical, offset);
                    let current_anchor = VoiceOverlayPosition {
                        x: current.voice_config.x,
                        y: current.voice_config.y,
                        monitor_id: current.voice_config.monitor_id.clone(),
                    };
                    let actual = resolve_anchored_placement(
                        &current_anchor,
                        current.base_logical,
                        user_scale,
                        current.top_offset_logical,
                        &monitors,
                    );
                    assert_eq!(actual.physical_rect, expected.physical_rect);
                    assert_eq!(
                        actual.physical_rect.y
                            + top_offset_physical_px(offset, user_scale, actual.dpi),
                        monitor.work_area.top + logical_to_physical(f64::from(saved.y), actual.dpi)
                    );
                    assert_eq!(
                        edit_surface_top_logical(current.top_offset_logical),
                        offset - 30.0
                    );
                }
                assert_eq!(ops.lock_calls, [false, true]);
                assert!(ops.visible_calls.is_empty());
            }
        }
    }
}

#[test]
fn drag_commit_in_edit_mode_saves_member_anchor_without_bottom_edge_jump() {
    let monitors = dual_mixed_dpi_monitors();
    // 5 人编辑态总高 210（成员 180 + 顶部拖拽条 30），贴主屏底部 1040 放置：y = 830
    let edit_size = LogicalSize {
        width: EDIT_WINDOW_MIN_LOGICAL_WIDTH,
        height: 210.0,
    };
    let bottom_dragged = PhysicalRect {
        x: 120,
        y: 830,
        width: 216,
        height: 210,
    };
    let committed = resolve_drag_committed_placement(
        bottom_dragged,
        edit_size,
        1.0,
        EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
        &monitors,
    );
    assert_eq!(committed.physical_rect, bottom_dragged);
    assert_eq!(committed.logical_x, 120);
    assert_eq!(committed.logical_y, 860);

    let restored = resolve_anchored_placement(
        &VoiceOverlayPosition {
            x: committed.logical_x,
            y: committed.logical_y,
            monitor_id: committed.monitor_id.clone(),
        },
        edit_size,
        1.0,
        EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
        &monitors,
    );
    assert_eq!(restored.physical_rect, bottom_dragged);

    // 拖出主屏顶边（y = -20）时先钳位窗口至 0，再记录成员锚点 logical_y = 30
    let top_clamped = resolve_drag_committed_placement(
        PhysicalRect {
            x: 120,
            y: -20,
            width: 216,
            height: 210,
        },
        edit_size,
        1.0,
        EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
        &monitors,
    );
    assert_eq!(top_clamped.physical_rect.y, 0);
    assert_eq!(top_clamped.logical_y, 30);
}

#[test]
fn legacy_anchor_and_direction_switch_match_gd_reference_coordinates(
) -> Result<(), Box<dyn std::error::Error>> {
    let mut monitors = dual_mixed_dpi_monitors();
    monitors[1].work_area.top = -900;
    let directory = std::env::temp_dir().join(format!(
        "ts-overlay-gd-migration-{}-{}",
        std::process::id(),
        ANCHOR_TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed),
    ));
    std::fs::create_dir_all(&directory)?;
    let result = (|| {
        for (index, scale, tops, visual_y) in
            [(0, 1.0, [104, 150], 188), (1, 1.25, [-773, -686], -615)]
        {
            let saved = VoiceOverlayPosition {
                x: 120,
                y: 180,
                monitor_id: Some(monitors[index].id.clone()),
            };
            let mut legacy = serde_json::to_value(AppConfig::default())?;
            legacy["schemaVersion"] = 1.into();
            let voice = legacy["overlays"]["voice"].as_object_mut().unwrap();
            voice.remove("multiServer");
            voice.insert("x".into(), saved.x.into());
            voice.insert("y".into(), saved.y.into());
            voice.insert("monitorId".into(), serde_json::to_value(&saved.monitor_id)?);
            voice.insert("scale".into(), scale.into());
            std::fs::write(directory.join("config.json"), serde_json::to_vec(&legacy)?)?;
            let migrated = ConfigStore::open_in(&directory)?.get()?;
            assert_eq!(migrated.schema_version, 2);
            let voice = migrated.overlays.voice;
            assert!(!voice.multi_server.enabled);
            let migrated_position = VoiceOverlayPosition {
                x: voice.x,
                y: voice.y,
                monitor_id: voice.monitor_id,
            };
            assert_eq!(
                (migrated_position.x, migrated_position.y),
                (saved.x, saved.y)
            );
            let target =
                resolve_multi_layout_target(&migrated_position, voice.scale, &monitors).unwrap();
            for (offset, expected_top) in [76.0, 30.0].into_iter().zip(tops) {
                let single = resolve_anchored_placement(
                    &saved,
                    LogicalSize::default(),
                    scale,
                    offset,
                    &monitors,
                );
                let multi = target.place(LogicalSize::default(), offset).unwrap();
                assert_eq!(single.physical_rect, multi);
                assert_eq!(multi.y, expected_top);
                let css_anchor_px = top_offset_physical_px(offset + 8.0, scale, target.monitor.dpi);
                assert_eq!(multi.y + css_anchor_px, visual_y);
            }
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(directory);
    result
}

#[test]
fn multiserver_drag_round_trip_and_dpi_transitions_keep_the_saved_anchor() {
    let mut monitors = dual_mixed_dpi_monitors();
    monitors[1].work_area.top = -900;
    let size = LogicalSize::default();
    for (dpi, up_y, down_y) in [(120, -794, -722), (144, -773, -686), (192, -730, -615)] {
        monitors[1].dpi = dpi;
        let saved = VoiceOverlayPosition {
            x: 120,
            y: 180,
            monitor_id: Some(monitors[1].id.clone()),
        };
        let scale = 1.25;
        let target = resolve_multi_layout_target(&saved, scale, &monitors).unwrap();
        let above = target.place(size, 76.0).unwrap();
        assert_eq!(above.y, up_y);
        assert_eq!(target.place(size, 30.0).unwrap().y, down_y);
        let dx = logical_to_physical(16.0, dpi);
        // A 32-DIP drag maps to whole pixels at every DPI. The 150% GD fixture uses 30 DIPs.
        let dy_logical = if dpi == 144 { 30 } else { 32 };
        let dy = logical_to_physical(f64::from(dy_logical), dpi);
        let dragged = PhysicalRect {
            x: above.x + dx,
            y: above.y + dy,
            ..above
        };
        let committed = resolve_multi_drag_position(dragged, size, scale, 76.0, &monitors).unwrap();
        assert_eq!(committed.monitor_id, saved.monitor_id);
        assert_eq!((committed.x, committed.y), (136, 180 + dy_logical));
        let restored = resolve_multi_layout_target(&committed, scale, &monitors).unwrap();
        assert_eq!(restored.place(size, 76.0), Some(dragged));
        assert_eq!(restored.place(size, 30.0).unwrap().y, down_y + dy);
        if dpi == 144 {
            assert_eq!((dragged.y, down_y + dy), (-728, -641));
        }

        let primary_drop = recompute_for_dpi_change(100, 100, size, scale, 96);
        let primary_position =
            resolve_multi_drag_position(primary_drop, size, scale, 76.0, &monitors).unwrap();
        let primary = resolve_multi_layout_target(&primary_position, scale, &monitors).unwrap();
        assert_eq!(primary.monitor.id, monitors[0].id);
        assert_eq!(primary.place(size, 76.0), Some(primary_drop));

        let edge_drag = PhysicalRect {
            x: above.x,
            y: -902,
            ..above
        };
        let clamped = resolve_multi_drag_position(edge_drag, size, scale, 76.0, &monitors).unwrap();
        let target = resolve_multi_layout_target(&clamped, scale, &monitors).unwrap();
        assert!(target.place(size, 76.0).unwrap().y.abs_diff(-900) <= 1);
    }
}

#[test]
fn oversized_growth_and_work_area_shrink_keep_the_secondary_target_until_minimum_cannot_fit() {
    let mut monitors = dual_mixed_dpi_monitors();
    monitors[1].work_area.bottom = 550;
    let saved = VoiceOverlayPosition {
        x: 120,
        y: 180,
        monitor_id: Some(monitors[1].id.clone()),
    };
    let scale = 1.25;
    let old_size = LogicalSize {
        height: 168.0,
        ..MIN_MULTI_OVERLAY_SIZE
    };
    let target = resolve_multi_layout_target(&saved, scale, &monitors).unwrap();
    let geometry = MultiLayoutGeometry::new(1, &target);
    assert_eq!(geometry.dpi, 144);
    assert_eq!(geometry.work_area_logical_height, 500.0);
    assert_eq!(geometry.anchor_top_logical, 180.0);
    assert_eq!(geometry.anchor_bottom_logical, 320.0);
    let old_bounds = target.place(old_size, 76.0).unwrap();
    // Five groups, global cap of twenty rows, with per-group badges and gaps.
    let growth = LogicalSize {
        height: 876.0,
        ..MIN_MULTI_OVERLAY_SIZE
    };
    assert!(target.place(growth, 76.0).is_none());
    assert_eq!(target.monitor.id, monitors[1].id);
    assert!(!target.fell_back_to_primary);
    // The same geometry fed to the frontend keeps three one-row groups and an overflow summary.
    let converged = LogicalSize {
        height: 330.0,
        ..MIN_MULTI_OVERLAY_SIZE
    };
    let bounds = target.place(converged, 76.0).unwrap();
    assert_eq!(bounds.y, old_bounds.y);
    assert!(monitors[1].work_area.contains_rect(bounds));

    monitors[1].work_area.bottom = 0;
    let shrunk = resolve_multi_layout_target(&saved, scale, &monitors).unwrap();
    assert_eq!(shrunk.monitor.id, monitors[1].id);
    assert!(shrunk.place(old_size, 76.0).is_none());
    assert!(shrunk.place(MIN_MULTI_OVERLAY_SIZE, 30.0).is_some());
    monitors[1].work_area.bottom = -28;
    let fallback = resolve_multi_layout_target(&saved, scale, &monitors).unwrap();
    assert_eq!(fallback.monitor.id, monitors[0].id);
    assert!(fallback.fell_back_to_primary);
    assert!(
        resolve_multi_layout_target(&saved, scale, &monitors[..1])
            .unwrap()
            .fell_back_to_primary
    );
    monitors[0].work_area.bottom = 40;
    assert!(resolve_multi_layout_target(&saved, scale, &monitors).is_none());
}

#[test]
fn one_hundred_multiserver_lock_cycles_keep_window_and_group_coordinates() {
    let mut monitors = dual_mixed_dpi_monitors();
    let size = LogicalSize {
        height: 266.0,
        ..MIN_MULTI_OVERLAY_SIZE
    };
    for dpi in [96, 120, 144, 192] {
        monitors[1].dpi = dpi;
        let mut voice = AppConfig::default().overlays.voice;
        voice.multi_server.enabled = true;
        voice.monitor_id = Some(monitors[1].id.clone());
        voice.x = 120;
        voice.y = 180;
        let saved = VoiceOverlayPosition {
            x: voice.x,
            y: voice.y,
            monitor_id: voice.monitor_id.clone(),
        };
        let target = resolve_multi_layout_target(&saved, voice.scale, &monitors).unwrap();
        for (offset, first_header) in [(76.0, 84.0), (30.0, 38.0)] {
            let mut initial = ManagerState::new(voice.clone());
            initial.ready = true;
            initial.actually_visible = true;
            initial.has_valid_data = true;
            initial.multi_layout_fits = true;
            initial.base_logical = size;
            initial.top_offset_logical = offset;
            let state = Mutex::new(initial);
            let expected = target.place(size, offset).unwrap();
            let mut ops = FaultInjectingLockOps::default();
            for locked in [false, true].into_iter().cycle().take(200) {
                apply_lock_transition(&state, locked, &mut ops).unwrap();
                let state = state.lock().unwrap();
                assert_eq!(state.locked, locked);
                assert_eq!((state.voice_config.x, state.voice_config.y), (120, 180));
                let rect = target
                    .place(state.base_logical, state.top_offset_logical)
                    .unwrap();
                assert_eq!(rect, expected);
                for y in [first_header, first_header + 20.0, first_header + 102.0] {
                    let local = top_offset_physical_px(y, voice.scale, dpi);
                    assert_eq!(rect.y + local, expected.y + local);
                }
            }
            assert_eq!(ops.lock_calls.len(), 200);
            assert!(ops.visible_calls.is_empty());
        }
    }
}

#[test]
fn first_voice_window_is_flush_left_and_centered_only_once() {
    let mut monitors = dual_mixed_dpi_monitors();
    monitors[0].is_primary = false;
    monitors[1].is_primary = true;
    let voice = AppConfig::default().overlays.voice;
    let mut saved = VoiceOverlayPosition {
        x: voice.x,
        y: voice.y,
        monitor_id: voice.monitor_id,
    };
    let place = |position: &VoiceOverlayPosition| {
        super::layout::initial_voice_placement(
            position,
            LogicalSize::default(),
            1.0,
            EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
            &monitors,
        )
    };
    let rect = place(&saved).physical_rect;
    assert_eq!(rect.x, -2560);
    assert!((rect.y * 2 + rect.height - 1000).abs() <= 2);
    saved.monitor_id = Some(monitors[1].id.clone());
    assert_eq!(place(&saved).logical_x, saved.x);
    saved.monitor_id = None;
    saved.y = 310;
    assert_eq!(place(&saved).logical_y, 310);
}
