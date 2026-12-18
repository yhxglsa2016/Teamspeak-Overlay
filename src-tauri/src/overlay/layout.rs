use crate::config::VoiceOverlayPosition;

pub const BASE_DPI: u32 = 96;
pub const SAFE_FALLBACK_LOGICAL_X: i32 = 24;
pub const SAFE_FALLBACK_LOGICAL_Y: i32 = 24;
pub const DEFAULT_WORK_AREA_LOGICAL_HEIGHT: i32 = 1040;
pub const EDIT_SURFACE_PADDING_LOGICAL: f64 = 8.0;
pub const EDIT_HEADER_WIDTH_LOGICAL: f64 = 200.0;
pub const EDIT_HEADER_HEIGHT_LOGICAL: f64 = 24.0;
pub const EDIT_HEADER_GAP_LOGICAL: f64 = 6.0;
pub const EDIT_HEADER_TOTAL_HEIGHT_LOGICAL: f64 =
    EDIT_HEADER_HEIGHT_LOGICAL + EDIT_HEADER_GAP_LOGICAL;
pub const ABOVE_ACTIVITY_SLOT_HEIGHT_LOGICAL: f64 = 76.0;
pub const EDIT_BUTTON_WIDTH_LOGICAL: f64 = 68.0;
pub const EDIT_BUTTON_HEIGHT_LOGICAL: f64 = 20.0;
pub const EDIT_WINDOW_MIN_LOGICAL_WIDTH: f64 =
    EDIT_HEADER_WIDTH_LOGICAL + EDIT_SURFACE_PADDING_LOGICAL * 2.0;
pub const DEFAULT_VOICE_LOGICAL_WIDTH: f64 = EDIT_WINDOW_MIN_LOGICAL_WIDTH;
pub const DEFAULT_VOICE_LOGICAL_HEIGHT: f64 = 188.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Deterministic edit-mode quick-lock button rectangle relative to the overlay window top-left
/// in unscaled logical DIPs (shared 1:1 with `src/windows/overlays/voice/voiceOverlayLayout.ts`).
pub const EDIT_QUICK_LOCK_BUTTON_LOGICAL_RECT: LogicalRect = LogicalRect {
    x: EDIT_SURFACE_PADDING_LOGICAL + EDIT_HEADER_WIDTH_LOGICAL - EDIT_BUTTON_WIDTH_LOGICAL,
    y: EDIT_SURFACE_PADDING_LOGICAL
        + (EDIT_HEADER_HEIGHT_LOGICAL - EDIT_BUTTON_HEIGHT_LOGICAL) / 2.0,
    width: EDIT_BUTTON_WIDTH_LOGICAL,
    height: EDIT_BUTTON_HEIGHT_LOGICAL,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl MonitorRect {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn contains_rect(self, rect: PhysicalRect) -> bool {
        if rect.width <= 0 || rect.height <= 0 {
            return false;
        }
        let Some(right) = rect.x.checked_add(rect.width) else {
            return false;
        };
        let Some(bottom) = rect.y.checked_add(rect.height) else {
            return false;
        };
        rect.x >= self.left && rect.y >= self.top && right <= self.right && bottom <= self.bottom
    }

    pub fn intersection_area(self, rect: PhysicalRect) -> i64 {
        let Some(rect_right) = rect.x.checked_add(rect.width) else {
            return 0;
        };
        let Some(rect_bottom) = rect.y.checked_add(rect.height) else {
            return 0;
        };
        let left = i64::from(self.left.max(rect.x));
        let top = i64::from(self.top.max(rect.y));
        let right = i64::from(self.right.min(rect_right));
        let bottom = i64::from(self.bottom.min(rect_bottom));
        let width = (right - left).max(0);
        let height = (bottom - top).max(0);
        width.saturating_mul(height)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    pub id: String,
    pub work_area: MonitorRect,
    pub dpi: u32,
    pub is_primary: bool,
}

impl MonitorInfo {
    pub fn effective_dpi(&self) -> u32 {
        if self.dpi == 0 {
            BASE_DPI
        } else {
            self.dpi
        }
    }

    pub fn work_area_logical_height(&self) -> i32 {
        physical_to_logical(self.work_area.height(), self.effective_dpi()).max(1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogicalSize {
    pub width: f64,
    pub height: f64,
}

impl Default for LogicalSize {
    fn default() -> Self {
        Self {
            width: DEFAULT_VOICE_LOGICAL_WIDTH,
            height: DEFAULT_VOICE_LOGICAL_HEIGHT,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPlacement {
    pub physical_rect: PhysicalRect,
    pub monitor_id: Option<String>,
    pub logical_x: i32,
    pub logical_y: i32,
    pub dpi: u32,
    pub work_area_logical_height: i32,
    pub fell_back_to_primary: bool,
}

pub fn normalize_dpi(dpi: u32) -> u32 {
    if dpi == 0 {
        BASE_DPI
    } else {
        dpi
    }
}

pub fn logical_to_physical(logical: f64, dpi: u32) -> i32 {
    let dpi = normalize_dpi(dpi);
    (logical * f64::from(dpi) / f64::from(BASE_DPI)).round() as i32
}

fn normalized_user_scale(user_scale: f64) -> f64 {
    if user_scale.is_finite() && user_scale > 0.0 {
        user_scale
    } else {
        1.0
    }
}

fn normalized_top_offset(top_offset_logical: f64) -> f64 {
    if top_offset_logical.is_finite() && top_offset_logical > 0.0 {
        top_offset_logical
    } else {
        0.0
    }
}

/// 将动态条基础逻辑高度按用户缩放与 DPI 换算为物理像素临时顶部偏移。
pub fn top_offset_physical_px(top_offset_logical: f64, user_scale: f64, dpi: u32) -> i32 {
    logical_to_physical(
        normalized_top_offset(top_offset_logical) * normalized_user_scale(user_scale),
        dpi,
    )
}

pub fn physical_to_logical(physical: i32, dpi: u32) -> i32 {
    let dpi = normalize_dpi(dpi);
    (f64::from(physical) * f64::from(BASE_DPI) / f64::from(dpi)).round() as i32
}

pub fn physical_size_for(base_logical: LogicalSize, user_scale: f64, dpi: u32) -> (i32, i32) {
    let scale = if user_scale.is_finite() && user_scale > 0.0 {
        user_scale
    } else {
        1.0
    };
    let width = logical_to_physical(base_logical.width * scale, dpi).max(1);
    let height = logical_to_physical(base_logical.height * scale, dpi).max(1);
    (width, height)
}

pub fn primary_monitor(monitors: &[MonitorInfo]) -> Option<&MonitorInfo> {
    monitors
        .iter()
        .find(|monitor| monitor.is_primary)
        .or_else(|| monitors.first())
}

pub fn should_overlay_be_visible(user_visible: bool, locked: bool, has_valid_data: bool) -> bool {
    if !user_visible {
        return false;
    }
    if !locked {
        return true;
    }
    has_valid_data
}

pub fn recompute_for_dpi_change(
    physical_x: i32,
    physical_y: i32,
    base_logical: LogicalSize,
    user_scale: f64,
    new_dpi: u32,
) -> PhysicalRect {
    let (width, height) = physical_size_for(base_logical, user_scale, new_dpi);
    PhysicalRect {
        x: physical_x,
        y: physical_y,
        width,
        height,
    }
}

pub fn resolve_placement(
    saved: &VoiceOverlayPosition,
    base_logical: LogicalSize,
    user_scale: f64,
    monitors: &[MonitorInfo],
) -> ResolvedPlacement {
    let Some(primary) = primary_monitor(monitors) else {
        let (width, height) = physical_size_for(base_logical, user_scale, BASE_DPI);
        return ResolvedPlacement {
            physical_rect: PhysicalRect {
                x: SAFE_FALLBACK_LOGICAL_X,
                y: SAFE_FALLBACK_LOGICAL_Y,
                width,
                height,
            },
            monitor_id: None,
            logical_x: SAFE_FALLBACK_LOGICAL_X,
            logical_y: SAFE_FALLBACK_LOGICAL_Y,
            dpi: BASE_DPI,
            work_area_logical_height: DEFAULT_WORK_AREA_LOGICAL_HEIGHT,
            fell_back_to_primary: true,
        };
    };

    if let Some(target_id) = saved.monitor_id.as_deref() {
        if let Some(monitor) = monitors.iter().find(|item| item.id == target_id) {
            let dpi = monitor.effective_dpi();
            let (width, height) = physical_size_for(base_logical, user_scale, dpi);
            let x = monitor
                .work_area
                .left
                .saturating_add(logical_to_physical(f64::from(saved.x), dpi));
            let y = monitor
                .work_area
                .top
                .saturating_add(logical_to_physical(f64::from(saved.y), dpi));
            let rect = PhysicalRect {
                x,
                y,
                width,
                height,
            };
            if monitor.work_area.contains_rect(rect) {
                return ResolvedPlacement {
                    physical_rect: rect,
                    monitor_id: Some(monitor.id.clone()),
                    logical_x: saved.x,
                    logical_y: saved.y,
                    dpi,
                    work_area_logical_height: monitor.work_area_logical_height(),
                    fell_back_to_primary: false,
                };
            }
        }
        return primary_safe_placement(primary, base_logical, user_scale, true);
    }

    // Legacy / unset monitorId: interpret coordinates relative to primary work area,
    // still allowing negative coordinates that land fully inside another monitor.
    let primary_dpi = primary.effective_dpi();
    let (primary_w, primary_h) = physical_size_for(base_logical, user_scale, primary_dpi);
    let candidate_x = primary
        .work_area
        .left
        .saturating_add(logical_to_physical(f64::from(saved.x), primary_dpi));
    let candidate_y = primary
        .work_area
        .top
        .saturating_add(logical_to_physical(f64::from(saved.y), primary_dpi));
    let candidate = PhysicalRect {
        x: candidate_x,
        y: candidate_y,
        width: primary_w,
        height: primary_h,
    };

    if primary.work_area.contains_rect(candidate) {
        return ResolvedPlacement {
            physical_rect: candidate,
            monitor_id: Some(primary.id.clone()),
            logical_x: saved.x,
            logical_y: saved.y,
            dpi: primary_dpi,
            work_area_logical_height: primary.work_area_logical_height(),
            fell_back_to_primary: false,
        };
    }

    if let Some(other) = monitors.iter().find(|monitor| {
        let dpi = monitor.effective_dpi();
        let (width, height) = physical_size_for(base_logical, user_scale, dpi);
        let rect = PhysicalRect {
            x: candidate_x,
            y: candidate_y,
            width,
            height,
        };
        monitor.work_area.contains_rect(rect)
    }) {
        let dpi = other.effective_dpi();
        let (width, height) = physical_size_for(base_logical, user_scale, dpi);
        let rect = PhysicalRect {
            x: candidate_x,
            y: candidate_y,
            width,
            height,
        };
        return ResolvedPlacement {
            physical_rect: rect,
            monitor_id: Some(other.id.clone()),
            logical_x: physical_to_logical(candidate_x - other.work_area.left, dpi),
            logical_y: physical_to_logical(candidate_y - other.work_area.top, dpi),
            dpi,
            work_area_logical_height: other.work_area_logical_height(),
            fell_back_to_primary: false,
        };
    }

    primary_safe_placement(primary, base_logical, user_scale, true)
}

pub fn owner_monitor_for_rect(
    rect: PhysicalRect,
    monitors: &[MonitorInfo],
) -> Option<&MonitorInfo> {
    let probe = PhysicalRect {
        x: rect.x,
        y: rect.y,
        width: rect.width.max(1),
        height: rect.height.max(1),
    };
    monitors
        .iter()
        .filter_map(|monitor| {
            let area = monitor.work_area.intersection_area(probe);
            (area > 0).then_some((monitor, area))
        })
        .max_by_key(|(_, area)| *area)
        .map(|(monitor, _)| monitor)
}

fn try_anchored_placement(
    monitor: &MonitorInfo,
    logical_x: i32,
    logical_y: i32,
    base_logical: LogicalSize,
    user_scale: f64,
    top_offset_logical: f64,
) -> Option<ResolvedPlacement> {
    let dpi = monitor.effective_dpi();
    let (width, height) = physical_size_for(base_logical, user_scale, dpi);
    if monitor.work_area.width() < width || monitor.work_area.height() < height {
        return None;
    }
    let anchor_x = monitor
        .work_area
        .left
        .saturating_add(logical_to_physical(f64::from(logical_x), dpi));
    let anchor_y = monitor
        .work_area
        .top
        .saturating_add(logical_to_physical(f64::from(logical_y), dpi));
    if anchor_x < monitor.work_area.left || anchor_x.saturating_add(width) > monitor.work_area.right
    {
        return None;
    }
    if anchor_y < monitor.work_area.top || anchor_y > monitor.work_area.bottom {
        return None;
    }
    let offset_px = top_offset_physical_px(top_offset_logical, user_scale, dpi);
    let max_y = monitor
        .work_area
        .bottom
        .saturating_sub(height)
        .max(monitor.work_area.top);
    let y = anchor_y
        .saturating_sub(offset_px)
        .clamp(monitor.work_area.top, max_y);
    Some(ResolvedPlacement {
        physical_rect: PhysicalRect {
            x: anchor_x,
            y,
            width,
            height,
        },
        monitor_id: Some(monitor.id.clone()),
        logical_x,
        logical_y,
        dpi,
        work_area_logical_height: monitor.work_area_logical_height(),
        fell_back_to_primary: false,
    })
}

fn primary_safe_anchored_placement(
    primary: &MonitorInfo,
    base_logical: LogicalSize,
    user_scale: f64,
    top_offset_logical: f64,
    fell_back_to_primary: bool,
) -> ResolvedPlacement {
    let mut placed =
        primary_safe_placement(primary, base_logical, user_scale, fell_back_to_primary);
    let offset_px = top_offset_physical_px(top_offset_logical, user_scale, placed.dpi);
    let max_y = primary
        .work_area
        .bottom
        .saturating_sub(placed.physical_rect.height)
        .max(primary.work_area.top);
    placed.physical_rect.y = placed
        .physical_rect
        .y
        .saturating_sub(offset_px)
        .clamp(primary.work_area.top, max_y);
    placed
}

/// 按逻辑锚点坐标与临时顶部偏移解析窗口物理矩形：
/// 成员锚点仍以 `saved.y` 为准，动态条向上展开时仅将 HWND 物理顶部临时上移，
/// 并在当前显示器工作区内钳位保护；`logical_x/logical_y` 始终返回锚点逻辑坐标。
pub fn resolve_anchored_placement(
    saved: &VoiceOverlayPosition,
    base_logical: LogicalSize,
    user_scale: f64,
    top_offset_logical: f64,
    monitors: &[MonitorInfo],
) -> ResolvedPlacement {
    let offset = normalized_top_offset(top_offset_logical);
    let Some(primary) = primary_monitor(monitors) else {
        let (width, height) = physical_size_for(base_logical, user_scale, BASE_DPI);
        let offset_px = top_offset_physical_px(offset, user_scale, BASE_DPI);
        return ResolvedPlacement {
            physical_rect: PhysicalRect {
                x: SAFE_FALLBACK_LOGICAL_X,
                y: SAFE_FALLBACK_LOGICAL_Y.saturating_sub(offset_px).max(0),
                width,
                height,
            },
            monitor_id: None,
            logical_x: SAFE_FALLBACK_LOGICAL_X,
            logical_y: SAFE_FALLBACK_LOGICAL_Y,
            dpi: BASE_DPI,
            work_area_logical_height: DEFAULT_WORK_AREA_LOGICAL_HEIGHT,
            fell_back_to_primary: true,
        };
    };

    if let Some(target_id) = saved.monitor_id.as_deref() {
        if let Some(monitor) = monitors.iter().find(|item| item.id == target_id) {
            if let Some(resolved) =
                try_anchored_placement(monitor, saved.x, saved.y, base_logical, user_scale, offset)
            {
                return resolved;
            }
        }
        return primary_safe_anchored_placement(primary, base_logical, user_scale, offset, true);
    }

    if let Some(resolved) =
        try_anchored_placement(primary, saved.x, saved.y, base_logical, user_scale, offset)
    {
        return resolved;
    }

    let primary_dpi = primary.effective_dpi();
    let candidate_x = primary
        .work_area
        .left
        .saturating_add(logical_to_physical(f64::from(saved.x), primary_dpi));
    let candidate_y = primary
        .work_area
        .top
        .saturating_add(logical_to_physical(f64::from(saved.y), primary_dpi));
    for monitor in monitors {
        if monitor.id == primary.id {
            continue;
        }
        let dpi = monitor.effective_dpi();
        let (width, _) = physical_size_for(base_logical, user_scale, dpi);
        if candidate_x < monitor.work_area.left
            || candidate_x.saturating_add(width) > monitor.work_area.right
            || candidate_y < monitor.work_area.top
            || candidate_y > monitor.work_area.bottom
        {
            continue;
        }
        let logical_x = physical_to_logical(candidate_x - monitor.work_area.left, dpi);
        let logical_y = physical_to_logical(candidate_y - monitor.work_area.top, dpi);
        if let Some(resolved) = try_anchored_placement(
            monitor,
            logical_x,
            logical_y,
            base_logical,
            user_scale,
            offset,
        ) {
            return resolved;
        }
    }

    primary_safe_anchored_placement(primary, base_logical, user_scale, offset, true)
}

pub fn ensure_rect_within_monitors(
    rect: PhysicalRect,
    base_logical: LogicalSize,
    user_scale: f64,
    monitors: &[MonitorInfo],
) -> ResolvedPlacement {
    let Some(primary) = primary_monitor(monitors) else {
        let (width, height) = physical_size_for(base_logical, user_scale, BASE_DPI);
        return ResolvedPlacement {
            physical_rect: PhysicalRect {
                x: SAFE_FALLBACK_LOGICAL_X,
                y: SAFE_FALLBACK_LOGICAL_Y,
                width,
                height,
            },
            monitor_id: None,
            logical_x: SAFE_FALLBACK_LOGICAL_X,
            logical_y: SAFE_FALLBACK_LOGICAL_Y,
            dpi: BASE_DPI,
            work_area_logical_height: DEFAULT_WORK_AREA_LOGICAL_HEIGHT,
            fell_back_to_primary: true,
        };
    };

    // 1. Preserve current coordinates when the full window rect fits within a monitor work area.
    if let Some((monitor, candidate, dpi)) = monitors.iter().find_map(|monitor| {
        let dpi = monitor.effective_dpi();
        let (width, height) = physical_size_for(base_logical, user_scale, dpi);
        let candidate = PhysicalRect {
            x: rect.x,
            y: rect.y,
            width,
            height,
        };
        monitor
            .work_area
            .contains_rect(candidate)
            .then_some((monitor, candidate, dpi))
    }) {
        return ResolvedPlacement {
            physical_rect: candidate,
            monitor_id: Some(monitor.id.clone()),
            logical_x: physical_to_logical(candidate.x - monitor.work_area.left, dpi),
            logical_y: physical_to_logical(candidate.y - monitor.work_area.top, dpi),
            dpi,
            work_area_logical_height: monitor.work_area_logical_height(),
            fell_back_to_primary: false,
        };
    }

    // 2. If the window overflows its current monitor edge (e.g. content height growth, scale-up,
    // or partial offscreen drag), clamp gently back inside that monitor's work area when it fits.
    if let Some(monitor) = owner_monitor_for_rect(rect, monitors) {
        let dpi = monitor.effective_dpi();
        let (width, height) = physical_size_for(base_logical, user_scale, dpi);
        if monitor.work_area.width() >= width && monitor.work_area.height() >= height {
            let max_x = monitor.work_area.right - width;
            let max_y = monitor.work_area.bottom - height;
            let x = rect.x.clamp(monitor.work_area.left, max_x);
            let y = rect.y.clamp(monitor.work_area.top, max_y);
            return ResolvedPlacement {
                physical_rect: PhysicalRect {
                    x,
                    y,
                    width,
                    height,
                },
                monitor_id: Some(monitor.id.clone()),
                logical_x: physical_to_logical(x - monitor.work_area.left, dpi),
                logical_y: physical_to_logical(y - monitor.work_area.top, dpi),
                dpi,
                work_area_logical_height: monitor.work_area_logical_height(),
                fell_back_to_primary: false,
            };
        }
    }

    // 3. Target monitor unavailable (e.g. unplugged) or cannot fit the window: fallback to primary.
    primary_safe_placement(primary, base_logical, user_scale, true)
}

/// 计算编辑态顶部拖拽栏相对 HWND 顶部的逻辑纵向偏移：
/// - 锁定态恒为 0；
/// - 编辑态等于运行态 `top_offset_logical` 扣除拖拽栏自身高度（30px）后的上方透明槽位高度（如 76px 或 0px）。
pub fn edit_header_y_offset_logical(locked: bool, top_offset_logical: f64) -> f64 {
    if locked {
        0.0
    } else {
        (normalized_top_offset(top_offset_logical) - EDIT_HEADER_TOTAL_HEIGHT_LOGICAL).max(0.0)
    }
}

/// 锁定/解锁切换时同步估算窗口尺寸与顶部临时偏移（编辑态含 30px 顶部拖拽条），
/// 使成员列表在 React 回传实测尺寸前即保持屏幕 Y 锚点不跳动。
pub fn transition_layout_for_lock(
    base_logical: LogicalSize,
    top_offset_logical: f64,
    was_locked: bool,
    locked: bool,
) -> Option<(LogicalSize, f64)> {
    let current_offset = normalized_top_offset(top_offset_logical);
    match (was_locked, locked) {
        (true, false) => Some((
            LogicalSize {
                width: base_logical.width.max(EDIT_WINDOW_MIN_LOGICAL_WIDTH),
                height: (base_logical.height + EDIT_HEADER_TOTAL_HEIGHT_LOGICAL).min(900.0),
            },
            (current_offset + EDIT_HEADER_TOTAL_HEIGHT_LOGICAL).min(900.0),
        )),
        (false, true) => Some((
            LogicalSize {
                width: base_logical.width,
                height: (base_logical.height - EDIT_HEADER_TOTAL_HEIGHT_LOGICAL).max(48.0),
            },
            (current_offset - EDIT_HEADER_TOTAL_HEIGHT_LOGICAL).max(0.0),
        )),
        (false, false) => {
            if base_logical.width < EDIT_WINDOW_MIN_LOGICAL_WIDTH
                || current_offset < EDIT_HEADER_TOTAL_HEIGHT_LOGICAL
            {
                Some((
                    LogicalSize {
                        width: base_logical.width.max(EDIT_WINDOW_MIN_LOGICAL_WIDTH),
                        height: base_logical.height,
                    },
                    current_offset.max(EDIT_HEADER_TOTAL_HEIGHT_LOGICAL),
                ))
            } else {
                None
            }
        }
        (true, true) => None,
    }
}

/// 拖拽提交时先按完整窗口矩形做工作区越界保护，再扣除运行态顶部偏移反算成员锚点逻辑 Y，
/// 避免靠近屏幕顶部/底部拖拽松手时出现锚点误钳位或跳变。
pub fn resolve_drag_committed_placement(
    physical_rect: PhysicalRect,
    base_logical: LogicalSize,
    user_scale: f64,
    top_offset_logical: f64,
    monitors: &[MonitorInfo],
) -> ResolvedPlacement {
    let clamped = ensure_rect_within_monitors(physical_rect, base_logical, user_scale, monitors);
    let offset = normalized_top_offset(top_offset_logical);
    if offset <= 0.0 {
        return clamped;
    }

    let offset_px = top_offset_physical_px(offset, user_scale, clamped.dpi);
    let anchor_logical_y = clamped
        .monitor_id
        .as_deref()
        .and_then(|id| monitors.iter().find(|monitor| monitor.id == id))
        .map(|monitor| {
            let anchor_physical_y = clamped
                .physical_rect
                .y
                .saturating_add(offset_px)
                .clamp(monitor.work_area.top, monitor.work_area.bottom);
            physical_to_logical(anchor_physical_y - monitor.work_area.top, clamped.dpi)
        })
        .unwrap_or_else(|| {
            clamped
                .logical_y
                .saturating_add(physical_to_logical(offset_px, clamped.dpi))
        });

    ResolvedPlacement {
        logical_y: anchor_logical_y,
        ..clamped
    }
}

pub fn work_area_logical_height_for(
    monitor_id: Option<&str>,
    rect: PhysicalRect,
    monitors: &[MonitorInfo],
) -> i32 {
    monitor_id
        .and_then(|id| monitors.iter().find(|monitor| monitor.id == id))
        .or_else(|| owner_monitor_for_rect(rect, monitors))
        .or_else(|| primary_monitor(monitors))
        .map_or(
            DEFAULT_WORK_AREA_LOGICAL_HEIGHT,
            MonitorInfo::work_area_logical_height,
        )
}

pub fn primary_safe_placement(
    primary: &MonitorInfo,
    base_logical: LogicalSize,
    user_scale: f64,
    fell_back_to_primary: bool,
) -> ResolvedPlacement {
    let dpi = primary.effective_dpi();
    let (width, height) = physical_size_for(base_logical, user_scale, dpi);
    let offset_x = logical_to_physical(f64::from(SAFE_FALLBACK_LOGICAL_X), dpi);
    let offset_y = logical_to_physical(f64::from(SAFE_FALLBACK_LOGICAL_Y), dpi);
    let max_x = primary
        .work_area
        .right
        .saturating_sub(width)
        .max(primary.work_area.left);
    let max_y = primary
        .work_area
        .bottom
        .saturating_sub(height)
        .max(primary.work_area.top);
    let x = primary
        .work_area
        .left
        .saturating_add(offset_x)
        .clamp(primary.work_area.left, max_x);
    let y = primary
        .work_area
        .top
        .saturating_add(offset_y)
        .clamp(primary.work_area.top, max_y);
    let logical_x = physical_to_logical(x - primary.work_area.left, dpi);
    let logical_y = physical_to_logical(y - primary.work_area.top, dpi);
    ResolvedPlacement {
        physical_rect: PhysicalRect {
            x,
            y,
            width,
            height,
        },
        monitor_id: Some(primary.id.clone()),
        logical_x,
        logical_y,
        dpi,
        work_area_logical_height: primary.work_area_logical_height(),
        fell_back_to_primary,
    }
}

pub fn capture_position(rect: PhysicalRect, monitors: &[MonitorInfo]) -> VoiceOverlayPosition {
    let center_x = rect.x.saturating_add(rect.width / 2);
    let center_y = rect.y.saturating_add(rect.height / 2);

    let owner = monitors
        .iter()
        .find(|monitor| {
            center_x >= monitor.work_area.left
                && center_x < monitor.work_area.right
                && center_y >= monitor.work_area.top
                && center_y < monitor.work_area.bottom
        })
        .or_else(|| {
            monitors
                .iter()
                .max_by_key(|monitor| monitor.work_area.intersection_area(rect))
                .filter(|monitor| monitor.work_area.intersection_area(rect) > 0)
        })
        .or_else(|| primary_monitor(monitors));

    match owner {
        Some(monitor) => {
            let dpi = monitor.effective_dpi();
            VoiceOverlayPosition {
                x: physical_to_logical(rect.x - monitor.work_area.left, dpi),
                y: physical_to_logical(rect.y - monitor.work_area.top, dpi),
                monitor_id: Some(monitor.id.clone()),
            }
        }
        None => VoiceOverlayPosition {
            x: rect.x,
            y: rect.y,
            monitor_id: None,
        },
    }
}

pub fn is_rect_fully_visible(rect: PhysicalRect, monitors: &[MonitorInfo]) -> bool {
    monitors
        .iter()
        .any(|monitor| monitor.work_area.contains_rect(rect))
}
