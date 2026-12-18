use std::{mem, ptr};

use windows_sys::{
    core::BOOL,
    Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::MONITORINFOF_PRIMARY,
        },
    },
};

use crate::overlay::layout::{MonitorInfo, MonitorRect, BASE_DPI};

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    // SAFETY: `monitors` lives for the full synchronous duration of `EnumDisplayMonitors`.
    let ok = unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect_monitor),
            (&mut monitors as *mut Vec<MonitorInfo>) as LPARAM,
        )
    };
    if ok == 0 {
        tracing::warn!("枚举系统显示器失败，将回退空列表安全位置");
    }
    monitors
}

unsafe extern "system" fn collect_monitor(
    hmonitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> BOOL {
    if data == 0 {
        return 0;
    }
    let monitors = unsafe { &mut *(data as *mut Vec<MonitorInfo>) };
    let mut info: MONITORINFOEXW = unsafe { mem::zeroed() };
    info.monitorInfo.cbSize = mem::size_of::<MONITORINFOEXW>() as u32;

    if unsafe { GetMonitorInfoW(hmonitor, (&mut info.monitorInfo) as *mut _) } != 0 {
        let len = info
            .szDevice
            .iter()
            .position(|&ch| ch == 0)
            .unwrap_or(info.szDevice.len());
        let id = String::from_utf16_lossy(&info.szDevice[..len]);

        let mut dpi_x: u32 = BASE_DPI;
        let mut dpi_y: u32 = BASE_DPI;
        let hr = unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
        let dpi = if hr == 0 && dpi_x > 0 {
            dpi_x
        } else {
            BASE_DPI
        };

        let rc = info.monitorInfo.rcWork;
        monitors.push(MonitorInfo {
            id,
            work_area: MonitorRect {
                left: rc.left,
                top: rc.top,
                right: rc.right,
                bottom: rc.bottom,
            },
            dpi,
            is_primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
        });
    }
    1
}
