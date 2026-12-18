use crate::config::VoiceOverlayPosition;

pub const BASE_DPI: u32 = 96;
pub const SAFE_FALLBACK_LOGICAL_X: i32 = 24;
pub const SAFE_FALLBACK_LOGICAL_Y: i32 = 24;
pub const DEFAULT_VOICE_LOGICAL_WIDTH: f64 = 200.0;
pub const DEFAULT_VOICE_LOGICAL_HEIGHT: f64 = 188.0;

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
            fell_back_to_primary: false,
        };
    }

    primary_safe_placement(primary, base_logical, user_scale, true)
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
