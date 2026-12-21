//! Win32 taskbar enumeration, `SetWindowCompositionAttribute` accent application,
//! and maximized-window detection per monitor.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr;
use std::sync::OnceLock;

use windows_sys::core::PCWSTR;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, TRUE};
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, GWL_EXSTYLE, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

use crate::config::{resolve_dwm_policy, AppearanceMode};

#[repr(C)]
#[derive(Clone, Copy)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32, // 0xAABBGGRR
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttributeData {
    attribute: u32,
    data: *mut c_void,
    size_of_data: usize,
}

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_GRADIENT: u32 = 1;
const ACCENT_ENABLE_TRANSPARENTGRADIENT: u32 = 2;
const ACCENT_ENABLE_BLURBEHIND: u32 = 3;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

type PfnSetWindowCompositionAttribute =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttributeData) -> BOOL;

fn get_swca() -> Option<PfnSetWindowCompositionAttribute> {
    static FN: OnceLock<Option<PfnSetWindowCompositionAttribute>> = OnceLock::new();
    *FN.get_or_init(|| unsafe {
        let user32: Vec<u16> = "user32.dll\0".encode_utf16().collect();
        let hmod = GetModuleHandleW(user32.as_ptr());
        if hmod.is_null() {
            return None;
        }
        let proc = GetProcAddress(hmod, c"SetWindowCompositionAttribute".as_ptr() as *const u8)?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            PfnSetWindowCompositionAttribute,
        >(proc))
    })
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Zero-allocation UTF-16 slice comparison against an ASCII string literal.
fn utf16_eq_ascii(slice: &[u16], ascii: &str) -> bool {
    let bytes = ascii.as_bytes();
    if slice.len() != bytes.len() {
        return false;
    }
    slice.iter().zip(bytes.iter()).all(|(&w, &b)| w == b as u16)
}

/// Reads window class name into a caller-provided stack buffer (zero heap allocation).
fn get_class_name_buf(hwnd: HWND, buf: &mut [u16; 128]) -> usize {
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        0
    } else {
        (len as usize).min(buf.len())
    }
}

/// Returns the PID of the `explorer.exe` process owning the primary taskbar (`Shell_TrayWnd`).
pub fn find_taskbar_explorer_pid() -> Option<u32> {
    static SHELL_TRAY_W: [u16; 14] = [
        b'S' as u16, b'h' as u16, b'e' as u16, b'l' as u16, b'l' as u16, b'_' as u16,
        b'T' as u16, b'r' as u16, b'a' as u16, b'y' as u16, b'W' as u16, b'n' as u16,
        b'd' as u16, 0,
    ];
    let hwnd = unsafe { FindWindowW(SHELL_TRAY_W.as_ptr(), ptr::null()) };
    if hwnd.is_null() {
        return None;
    }
    let mut pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 {
        None
    } else {
        Some(pid)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TaskbarWindow {
    pub hwnd: HWND,
    pub monitor: HMONITOR,
    #[allow(dead_code)]
    pub is_primary: bool,
}

/// Enumerates primary (`Shell_TrayWnd`) and all secondary (`Shell_SecondaryTrayWnd`) taskbars
/// into a caller-provided reusable buffer (zero heap allocation on steady state).
pub fn enumerate_taskbars_into(out: &mut Vec<TaskbarWindow>) {
    out.clear();

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let mut buf = [0u16; 128];
        let len = get_class_name_buf(hwnd, &mut buf);
        let cls = &buf[..len];
        let is_primary = utf16_eq_ascii(cls, "Shell_TrayWnd");
        if is_primary || utf16_eq_ascii(cls, "Shell_SecondaryTrayWnd") {
            let list = &mut *(lparam as *mut Vec<TaskbarWindow>);
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            list.push(TaskbarWindow {
                hwnd,
                monitor,
                is_primary,
            });
        }
        TRUE
    }

    unsafe {
        EnumWindows(Some(enum_cb), out as *mut Vec<TaskbarWindow> as LPARAM);
    }
}

/// Convenience wrapper returning a freshly allocated Vec (used by CLI helpers).
pub fn enumerate_taskbars() -> Vec<TaskbarWindow> {
    let mut list = Vec::with_capacity(4);
    enumerate_taskbars_into(&mut list);
    list
}

/// Applies DWM `SetWindowCompositionAttribute` accent policy using a pre-computed `0xAABBGGRR` color.
pub fn apply_accent_abgr(hwnd: HWND, mode: AppearanceMode, abgr: u32) {
    let Some(swca) = get_swca() else {
        return;
    };

    // Visually verified on Windows 11 26H2 (Build 26300.9711):
    // - Blur (3) and Acrylic (4) MUST use AccentFlags = 0 (AccentFlags = 2 turns Acrylic pitch-black!).
    // - Clear (2) and Opaque (1) use AccentFlags = 2.
    let (accent_state, accent_flags, gradient_color) = match mode {
        AppearanceMode::Normal => (ACCENT_DISABLED, 0, 0),
        AppearanceMode::Clear => (ACCENT_ENABLE_TRANSPARENTGRADIENT, 2, abgr),
        AppearanceMode::Blur => (ACCENT_ENABLE_BLURBEHIND, 0, 0),
        AppearanceMode::Acrylic => (ACCENT_ENABLE_ACRYLICBLURBEHIND, 0, abgr),
        AppearanceMode::Opaque => (ACCENT_ENABLE_GRADIENT, 2, abgr),
    };

    let mut policy = AccentPolicy {
        accent_state,
        accent_flags,
        gradient_color,
        animation_id: 0,
    };
    let mut data = WindowCompositionAttributeData {
        attribute: WCA_ACCENT_POLICY,
        data: (&mut policy as *mut AccentPolicy) as *mut c_void,
        size_of_data: std::mem::size_of::<AccentPolicy>(),
    };

    unsafe {
        swca(hwnd, &mut data);
    }
}

/// Applies DWM `SetWindowCompositionAttribute` accent policy to a single taskbar HWND.
pub fn apply_accent(
    hwnd: HWND,
    mode: AppearanceMode,
    color_hex: &str,
    light_theme: bool,
    blur_strength: u8,
) {
    let (eff_mode, abgr) = resolve_dwm_policy(color_hex, mode, light_theme, blur_strength);
    apply_accent_abgr(hwnd, eff_mode, abgr);
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MonitorWindowState {
    pub has_maximized: bool,
    /// Exact fraction (`0.0..=1.0`) of the monitor's work area covered by the 2D union
    /// of visible top-level windows (handles 2-way split, 3-column, 4-quadrant Snap layouts).
    pub tiled_coverage: f32,
    pub visible_window_count: usize,
}

/// Returns `true` if `hwnd` is a Windows Shell taskbar or flyout window
/// (Start Menu, Search, Quick Settings, Notification Center, Overflow Tray).
/// Zero heap allocations.
pub fn is_shell_flyout_window(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    let mut buf = [0u16; 128];
    let len = get_class_name_buf(hwnd, &mut buf);
    let cls = &buf[..len];
    utf16_eq_ascii(cls, "Windows.UI.Core.CoreWindow")
        || utf16_eq_ascii(cls, "Shell_TrayWnd")
        || utf16_eq_ascii(cls, "Shell_SecondaryTrayWnd")
        || utf16_eq_ascii(cls, "XamlExplorerHostIslandWindow")
        || utf16_eq_ascii(cls, "NotifyIconOverflowWindow")
        || utf16_eq_ascii(cls, "TopLevelWindowForOverflowXamlIsland")
        || utf16_eq_ascii(cls, "Xaml_WindowedPopupClass")
        || utf16_eq_ascii(cls, "Shell_InputSwitchTopLevelWindow")
}

unsafe fn is_relevant_app_window(hwnd: HWND) -> bool {
    if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return false;
    }

    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex_style & WS_EX_TOOLWINDOW) != 0 {
        return false;
    }
    // Skip click-through full-screen overlays (FPS counters, desktop widgets, remote-control HUDs)
    if (ex_style & (WS_EX_LAYERED | WS_EX_TRANSPARENT)) == (WS_EX_LAYERED | WS_EX_TRANSPARENT) {
        return false;
    }

    // Skip cloaked UWP / virtual-desktop hidden windows
    let mut cloaked: u32 = 0;
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED as u32,
        (&mut cloaked as *mut u32) as *mut c_void,
        std::mem::size_of::<u32>() as u32,
    );
    if hr >= 0 && cloaked != 0 {
        return false;
    }

    let mut buf = [0u16; 128];
    let len = get_class_name_buf(hwnd, &mut buf);
    let cls = &buf[..len];
    if utf16_eq_ascii(cls, "Progman")
        || utf16_eq_ascii(cls, "WorkerW")
        || utf16_eq_ascii(cls, "Shell_TrayWnd")
        || utf16_eq_ascii(cls, "Shell_SecondaryTrayWnd")
        || utf16_eq_ascii(cls, "Windows.UI.Core.CoreWindow")
        || utf16_eq_ascii(cls, "Shell_InputSwitchTopLevelWindow")
        || utf16_eq_ascii(cls, "NotifyIconOverflowWindow")
        || utf16_eq_ascii(cls, "TopLevelWindowForOverflowXamlIsland")
        || utf16_eq_ascii(cls, "Xaml_WindowedPopupClass")
        || utf16_eq_ascii(cls, "GlassBarHiddenTrayWnd")
    {
        return false;
    }

    true
}

unsafe fn get_visible_window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rc: RECT = std::mem::zeroed();
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS as u32,
        (&mut rc as *mut RECT) as *mut c_void,
        std::mem::size_of::<RECT>() as u32,
    );
    if hr >= 0 && rc.right > rc.left && rc.bottom > rc.top {
        return Some(rc);
    }
    if GetWindowRect(hwnd, &mut rc) != 0 && rc.right > rc.left && rc.bottom > rc.top {
        return Some(rc);
    }
    None
}

struct ScanScratch {
    rects: Vec<RECT>,
    xs: Vec<i32>,
    ys: Vec<(i32, i32)>,
}

impl ScanScratch {
    fn new() -> Self {
        Self {
            rects: Vec::with_capacity(16),
            xs: Vec::with_capacity(32),
            ys: Vec::with_capacity(16),
        }
    }
}

thread_local! {
    static SCAN_SCRATCH: RefCell<ScanScratch> = RefCell::new(ScanScratch::new());
}

/// Computes exact 2D union area of axis-aligned rectangles via X-sweep + Y-interval merge
/// using reusable scratch vectors (zero heap allocations on steady state).
fn union_area_with_scratch(rects: &[RECT], xs: &mut Vec<i32>, ys: &mut Vec<(i32, i32)>) -> i64 {
    if rects.is_empty() {
        return 0;
    }
    xs.clear();
    for r in rects {
        xs.push(r.left);
        xs.push(r.right);
    }
    xs.sort_unstable();
    xs.dedup();

    let mut total: i64 = 0;

    for pair in xs.windows(2) {
        let (x0, x1) = (pair[0], pair[1]);
        if x1 <= x0 {
            continue;
        }
        ys.clear();
        for r in rects {
            if r.left <= x0 && r.right >= x1 {
                ys.push((r.top, r.bottom));
            }
        }
        if ys.is_empty() {
            continue;
        }
        ys.sort_unstable();
        let mut covered_y: i64 = 0;
        let mut cur_s = ys[0].0;
        let mut cur_e = ys[0].1;
        for &(s, e) in &ys[1..] {
            if s <= cur_e {
                if e > cur_e {
                    cur_e = e;
                }
            } else {
                covered_y += (cur_e - cur_s) as i64;
                cur_s = s;
                cur_e = e;
            }
        }
        covered_y += (cur_e - cur_s) as i64;
        total += (x1 - x0) as i64 * covered_y;
    }

    total
}

#[cfg(test)]
fn union_area(rects: &[RECT]) -> i64 {
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    union_area_with_scratch(rects, &mut xs, &mut ys)
}

/// Inspects a monitor in a single `EnumWindows` pass with zero heap allocations on steady state,
/// detecting both maximized windows and multi-window tiled/split-screen coverage.
pub fn inspect_monitor_windows(target_monitor: HMONITOR, check_tiled: bool) -> MonitorWindowState {
    let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let has_work = unsafe { GetMonitorInfoW(target_monitor, &mut mi) != 0 };
    let work = mi.rcWork;
    let work_area = if has_work && work.right > work.left && work.bottom > work.top {
        (work.right - work.left) as i64 * (work.bottom - work.top) as i64
    } else {
        0
    };

    SCAN_SCRATCH.with(|cell| {
        let mut scratch = cell.borrow_mut();
        scratch.rects.clear();

        struct Ctx<'a> {
            monitor: HMONITOR,
            work: RECT,
            check_tiled: bool,
            has_maximized: bool,
            rects: &'a mut Vec<RECT>,
        }

        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam as *mut Ctx<'_>);
            if !is_relevant_app_window(hwnd) {
                return TRUE;
            }

            if IsZoomed(hwnd) != 0 {
                let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                if mon == ctx.monitor {
                    ctx.has_maximized = true;
                    if !ctx.check_tiled {
                        return 0;
                    }
                }
            }

            if ctx.check_tiled {
                if let Some(rc) = get_visible_window_rect(hwnd) {
                    let left = rc.left.max(ctx.work.left);
                    let top = rc.top.max(ctx.work.top);
                    let right = rc.right.min(ctx.work.right);
                    let bottom = rc.bottom.min(ctx.work.bottom);
                    if (right - left) >= 100 && (bottom - top) >= 100 {
                        ctx.rects.push(RECT {
                            left,
                            top,
                            right,
                            bottom,
                        });
                    }
                }
            }

            TRUE
        }

        let want_tiled = check_tiled && work_area > 0;
        let has_maximized = {
            let mut ctx = Ctx {
                monitor: target_monitor,
                work,
                check_tiled: want_tiled,
                has_maximized: false,
                rects: &mut scratch.rects,
            };
            unsafe {
                EnumWindows(Some(enum_cb), &mut ctx as *mut Ctx<'_> as LPARAM);
            }
            ctx.has_maximized
        };

        let visible_window_count = scratch.rects.len();
        let tiled_coverage = if want_tiled && visible_window_count > 0 {
            let ScanScratch { rects, xs, ys } = &mut *scratch;
            let covered = union_area_with_scratch(rects, xs, ys);
            ((covered as f64) / (work_area as f64)).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };

        MonitorWindowState {
            has_maximized,
            tiled_coverage,
            visible_window_count,
        }
    })
}

/// Helper to create a null-terminated PCWSTR pointer from a Vec<u16>.
#[allow(dead_code)]
pub fn as_pcwstr(v: &[u16]) -> PCWSTR {
    v.as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
        RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        }
    }

    #[test]
    fn union_area_handles_split_and_overlap_accurately() {
        // 1920x1040 work area = 1,996,800
        let work = 1920i64 * 1040;

        // Two side-by-side windows (50% + 50%)
        let two_split = [rect(0, 0, 960, 1040), rect(960, 0, 1920, 1040)];
        assert_eq!(union_area(&two_split), work);

        // Two overlapping windows must not double-count
        let overlap = [rect(0, 0, 1200, 1040), rect(800, 0, 1920, 1040)];
        assert_eq!(union_area(&overlap), work);

        // 4 quadrants filling screen
        let quads = [
            rect(0, 0, 960, 520),
            rect(960, 0, 1920, 520),
            rect(0, 520, 960, 1040),
            rect(960, 520, 1920, 1040),
        ];
        assert_eq!(union_area(&quads), work);

        // Single half-screen window = 50%
        let half = [rect(0, 0, 960, 1040)];
        assert_eq!(union_area(&half), work / 2);

        // 3 columns with 4px snap gaps -> still > 99%
        let three_cols = [
            rect(0, 0, 638, 1040),
            rect(642, 0, 1278, 1040),
            rect(1282, 0, 1920, 1040),
        ];
        let cov = union_area(&three_cols) as f64 / work as f64;
        assert!(cov > 0.99 && cov < 1.0);
    }
}
