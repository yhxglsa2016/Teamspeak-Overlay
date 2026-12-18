use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};

use serde_json::Value;

use crate::config::{AppConfig, ConfigStore, VoiceOverlayPosition};

use super::{
    apply_lock_transition, apply_visibility_if_changed,
    layout::{
        capture_position, edit_header_y_offset_logical, ensure_rect_within_monitors,
        is_rect_fully_visible, logical_to_physical, physical_size_for, physical_to_logical,
        recompute_for_dpi_change, resolve_anchored_placement, resolve_drag_committed_placement,
        resolve_placement, should_overlay_be_visible, top_offset_physical_px,
        transition_layout_for_lock, LogicalSize, MonitorInfo, MonitorRect, PhysicalRect,
        ABOVE_ACTIVITY_SLOT_HEIGHT_LOGICAL, EDIT_HEADER_TOTAL_HEIGHT_LOGICAL,
        EDIT_WINDOW_MIN_LOGICAL_WIDTH, SAFE_FALLBACK_LOGICAL_X, SAFE_FALLBACK_LOGICAL_Y,
    },
    registry::{OverlayId, OverlayRegistry, OVERLAY_LYRICS},
    LockTransitionOps, ManagerState,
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
    prepare_unlocked_calls: u32,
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

    fn prepare_unlocked_layout(&mut self) -> Result<(), String> {
        self.prepare_unlocked_calls += 1;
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
    assert_eq!(ops.prepare_unlocked_calls, 1);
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
fn lock_unlock_transition_preserves_member_anchor_y_with_and_without_activity_feed() {
    let monitors = dual_mixed_dpi_monitors();
    let saved = VoiceOverlayPosition {
        x: 120,
        y: 260,
        monitor_id: Some(r"\\.\DISPLAY1".into()),
    };
    let locked_size = LogicalSize {
        width: 164.0,
        height: 154.0,
    };
    let feed_offset = 75.0;

    for user_scale in [1.0, 1.25, 1.5] {
        let locked_base = resolve_placement(&saved, locked_size, user_scale, &monitors);
        let anchor_top = locked_base.physical_rect.y;

        // 锁定 -> 解锁编辑：宽度扩至 216，高度与 top_offset 同步加 30px，成员屏幕 Y 不动
        let (unlocked_size, unlocked_offset) =
            transition_layout_for_lock(locked_size, 0.0, true, false).unwrap();
        assert_eq!(unlocked_size.width, EDIT_WINDOW_MIN_LOGICAL_WIDTH);
        assert_eq!(
            unlocked_size.height,
            locked_size.height + EDIT_HEADER_TOTAL_HEIGHT_LOGICAL
        );
        assert_eq!(unlocked_offset, EDIT_HEADER_TOTAL_HEIGHT_LOGICAL);

        let unlocked = resolve_anchored_placement(
            &saved,
            unlocked_size,
            user_scale,
            unlocked_offset,
            &monitors,
        );
        let unlocked_offset_px = top_offset_physical_px(unlocked_offset, user_scale, 96);
        assert_eq!(unlocked.physical_rect.y + unlocked_offset_px, anchor_top);

        // 编辑态叠加 3 条向上展开动态条：offset = 30 + 75 = 105，成员屏幕 Y 仍不动
        let unlocked_with_feed_size = LogicalSize {
            width: unlocked_size.width,
            height: unlocked_size.height + feed_offset,
        };
        let unlocked_with_feed_offset = unlocked_offset + feed_offset;
        let unlocked_with_feed = resolve_anchored_placement(
            &saved,
            unlocked_with_feed_size,
            user_scale,
            unlocked_with_feed_offset,
            &monitors,
        );
        let combined_offset_px = top_offset_physical_px(unlocked_with_feed_offset, user_scale, 96);
        assert_eq!(
            unlocked_with_feed.physical_rect.y + combined_offset_px,
            anchor_top
        );

        // 带动态条直接点击「锁定穿透」：扣除 30px 编辑栏，保留 75px 动态条偏移，成员屏幕 Y 零跳变
        let (relocked_size, relocked_offset) = transition_layout_for_lock(
            unlocked_with_feed_size,
            unlocked_with_feed_offset,
            false,
            true,
        )
        .unwrap();
        assert_eq!(relocked_size.height, locked_size.height + feed_offset);
        assert_eq!(relocked_offset, feed_offset);

        let relocked = resolve_anchored_placement(
            &saved,
            relocked_size,
            user_scale,
            relocked_offset,
            &monitors,
        );
        let relocked_offset_px = top_offset_physical_px(relocked_offset, user_scale, 96);
        assert_eq!(relocked.physical_rect.y + relocked_offset_px, anchor_top);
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

    // 锁定后窗口高度降为 180、top_offset 归零，窗口顶部正好位于 860，成员列表零位移
    let locked_after_drag = resolve_anchored_placement(
        &VoiceOverlayPosition {
            x: committed.logical_x,
            y: committed.logical_y,
            monitor_id: committed.monitor_id.clone(),
        },
        LogicalSize {
            width: 164.0,
            height: 180.0,
        },
        1.0,
        0.0,
        &monitors,
    );
    assert_eq!(locked_after_drag.physical_rect.y, 860);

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

    // 编辑态顶部拖拽栏偏移：锁定态恒为 0，编辑态扣除 30px 拖拽栏后精确等于上方透明槽位高度
    assert_eq!(
        edit_header_y_offset_logical(true, ABOVE_ACTIVITY_SLOT_HEIGHT_LOGICAL),
        0.0
    );
    assert_eq!(
        edit_header_y_offset_logical(false, EDIT_HEADER_TOTAL_HEIGHT_LOGICAL),
        0.0
    );
    assert_eq!(
        edit_header_y_offset_logical(
            false,
            ABOVE_ACTIVITY_SLOT_HEIGHT_LOGICAL + EDIT_HEADER_TOTAL_HEIGHT_LOGICAL
        ),
        ABOVE_ACTIVITY_SLOT_HEIGHT_LOGICAL
    );
}
