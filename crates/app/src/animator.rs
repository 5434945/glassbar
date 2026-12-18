//! VSync-aligned (`DwmFlush`), interruptible Apple-style DWM taskbar animator.
//!
//! - Sleeps completely on a `Condvar` when idle (0.00% CPU, zero background timers).
//! - Automatically matches monitor refresh rate (60 / 120 / 144 / 240Hz) via `DwmFlush()`.
//! - Supports mid-flight retargeting from the exact currently rendered frame.
//! - Supports `defer_normal` so on Windows 11, transitioning into `Normal` holds the
//!   existing DWM backdrop while `glassbar_tap.dll` fades `BackgroundFill` `0 -> 1`,
//!   then releases DWM cleanly at `t = 1.0` with zero flash.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use glassbar_common::apple_ease_out;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::DwmFlush;

use crate::config::AppearanceMode;
use crate::dwm::apply_accent_abgr;

#[derive(Debug, Clone, Copy)]
pub struct DwmTarget {
    pub hwnd: usize,
    pub mode: AppearanceMode,
    pub abgr: u32,
    pub duration_ms: u16,
    /// If true and `mode == Normal`, keep the current DWM backdrop during `duration_ms`
    /// while XAML `BackgroundFill` fades in, then apply `Normal` at `t = 1.0`.
    pub defer_normal: bool,
    pub light_theme: bool,
}

#[derive(Debug, Clone, Copy)]
struct TrackState {
    hwnd: usize,
    // Currently rendered DWM accent on screen
    cur_mode: AppearanceMode,
    cur_abgr: u32,
    // Active animation endpoints
    start_mode: AppearanceMode,
    start_abgr: u32,
    target_mode: AppearanceMode,
    target_abgr: u32,
    start_time: Instant,
    duration_ms: u16,
    defer_normal: bool,
    light_theme: bool,
    active: bool,
}

struct Shared {
    tracks: Vec<TrackState>,
    shutdown: bool,
}

pub struct DwmAnimator {
    inner: Arc<(Mutex<Shared>, Condvar)>,
}

impl DwmAnimator {
    pub fn spawn() -> Self {
        let inner = Arc::new((
            Mutex::new(Shared {
                tracks: Vec::with_capacity(4),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let worker_inner = inner.clone();
        std::thread::spawn(move || animator_loop(worker_inner));
        Self { inner }
    }

    /// Updates targets for all taskbars. If `duration_ms == 0` (or `force_immediate`),
    /// applies synchronously right away; otherwise smoothly animates on VSync.
    pub fn set_targets(&self, targets: &[DwmTarget], force_immediate: bool) {
        let now = Instant::now();
        let (lock, cv) = &*self.inner;
        let mut wake = false;
        let mut immediate_calls: Vec<(usize, AppearanceMode, u32)> = Vec::new();

        if let Ok(mut st) = lock.lock() {
            // Remove stale HWNDs (e.g. disconnected monitor or restarted Explorer)
            st.tracks
                .retain(|tr| targets.iter().any(|t| t.hwnd == tr.hwnd));

            for &t in targets {
                let dur = if force_immediate { 0 } else { t.duration_ms };
                if let Some(tr) = st.tracks.iter_mut().find(|tr| tr.hwnd == t.hwnd) {
                    let already_at_target =
                        !tr.active && tr.cur_mode == t.mode && tr.cur_abgr == t.abgr;
                    if already_at_target && !force_immediate {
                        continue;
                    }
                    // If already animating toward the exact same destination, keep smooth momentum
                    // (prevents 5s watchdog ticks from cutting short an in-flight transition).
                    if tr.active
                        && !force_immediate
                        && tr.target_mode == t.mode
                        && tr.target_abgr == t.abgr
                    {
                        continue;
                    }

                    if dur == 0 {
                        tr.cur_mode = t.mode;
                        tr.cur_abgr = t.abgr;
                        tr.target_mode = t.mode;
                        tr.target_abgr = t.abgr;
                        tr.active = false;
                        tr.defer_normal = false;
                        immediate_calls.push((t.hwnd, t.mode, t.abgr));
                    } else if t.defer_normal && t.mode == AppearanceMode::Normal {
                        // Hold current DWM backdrop while XAML BackgroundFill fades 0 -> 1,
                        // then release to Normal at t = 1.0.
                        tr.start_mode = tr.cur_mode;
                        tr.start_abgr = tr.cur_abgr;
                        tr.target_mode = AppearanceMode::Normal;
                        tr.target_abgr = 0;
                        tr.start_time = now;
                        tr.duration_ms = dur;
                        tr.defer_normal = true;
                        tr.light_theme = t.light_theme;
                        tr.active = true;
                        wake = true;
                    } else {
                        // Smoothly interpolate from current rendered frame to new target
                        tr.start_mode = tr.cur_mode;
                        tr.start_abgr = tr.cur_abgr;
                        tr.target_mode = t.mode;
                        tr.target_abgr = t.abgr;
                        tr.start_time = now;
                        tr.duration_ms = dur;
                        tr.defer_normal = false;
                        tr.light_theme = t.light_theme;
                        tr.active = true;
                        wake = true;
                    }
                } else {
                    // First time seeing this taskbar HWND: apply immediately (no startup fade-from-unknown)
                    st.tracks.push(TrackState {
                        hwnd: t.hwnd,
                        cur_mode: t.mode,
                        cur_abgr: t.abgr,
                        start_mode: t.mode,
                        start_abgr: t.abgr,
                        target_mode: t.mode,
                        target_abgr: t.abgr,
                        start_time: now,
                        duration_ms: 0,
                        defer_normal: false,
                        light_theme: t.light_theme,
                        active: false,
                    });
                    immediate_calls.push((t.hwnd, t.mode, t.abgr));
                }
            }
        }

        for (hwnd, mode, abgr) in immediate_calls {
            apply_accent_abgr(hwnd as HWND, mode, abgr);
        }

        if wake {
            cv.notify_all();
        }
    }

    /// Immediately re-applies the current frame's DWM accent for all tracked taskbars
    /// (called when Explorer/taskbar gains focus so clicking the taskbar never turns black,
    /// without restarting any in-flight animation).
    pub fn reassert_now(&self) {
        let (lock, _) = &*self.inner;
        let snapshot: Vec<(usize, AppearanceMode, u32)> = lock
            .lock()
            .map(|st| {
                st.tracks
                    .iter()
                    .map(|tr| (tr.hwnd, tr.cur_mode, tr.cur_abgr))
                    .collect()
            })
            .unwrap_or_default();
        for (hwnd, mode, abgr) in snapshot {
            apply_accent_abgr(hwnd as HWND, mode, abgr);
        }
    }

    /// Clears tracked HWND cache (e.g. on Explorer restart).
    pub fn clear_cache(&self) {
        let (lock, _) = &*self.inner;
        if let Ok(mut st) = lock.lock() {
            st.tracks.clear();
        }
    }

    pub fn shutdown(&self) {
        let (lock, cv) = &*self.inner;
        if let Ok(mut st) = lock.lock() {
            st.shutdown = true;
            st.tracks.clear();
        }
        cv.notify_all();
    }
}

fn animator_loop(inner: Arc<(Mutex<Shared>, Condvar)>) {
    let (lock, cv) = &*inner;
    let mut frame_calls: Vec<(usize, AppearanceMode, u32)> = Vec::with_capacity(4);

    loop {
        // Sleep completely when no animation is active (0.00% CPU)
        {
            let mut st = match lock.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            while !st.shutdown && !st.tracks.iter().any(|t| t.active) {
                st = match cv.wait(st) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if st.shutdown {
                return;
            }
        }

        // Wait for exact DWM VSync (60/120/144/240Hz natively)
        let hr = unsafe { DwmFlush() };
        if hr < 0 {
            std::thread::sleep(Duration::from_millis(8));
        }

        let now = Instant::now();
        frame_calls.clear();

        {
            let mut st = match lock.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            if st.shutdown {
                return;
            }

            for tr in &mut st.tracks {
                if !tr.active {
                    continue;
                }
                let elapsed_ms = now.saturating_duration_since(tr.start_time).as_secs_f64() * 1000.0;
                let dur = (tr.duration_ms.max(1)) as f64;
                let t = (elapsed_ms / dur).clamp(0.0, 1.0);
                let is_final = t >= 1.0;

                if tr.defer_normal {
                    if is_final {
                        tr.active = false;
                        tr.defer_normal = false;
                        if tr.cur_mode != tr.target_mode || tr.cur_abgr != tr.target_abgr {
                            tr.cur_mode = tr.target_mode;
                            tr.cur_abgr = tr.target_abgr;
                            frame_calls.push((tr.hwnd, tr.cur_mode, tr.cur_abgr));
                        }
                    }
                    continue;
                }

                let eased = apple_ease_out(t);
                let (next_mode, next_abgr) = interpolate_dwm(
                    tr.start_mode,
                    tr.start_abgr,
                    tr.target_mode,
                    tr.target_abgr,
                    eased,
                    tr.light_theme,
                );

                if next_mode != tr.cur_mode || next_abgr != tr.cur_abgr {
                    tr.cur_mode = next_mode;
                    tr.cur_abgr = next_abgr;
                    frame_calls.push((tr.hwnd, next_mode, next_abgr));
                }

                if is_final {
                    tr.active = false;
                }
            }
        }

        for &(hwnd, mode, abgr) in &frame_calls {
            apply_accent_abgr(hwnd as HWND, mode, abgr);
        }
    }
}

#[inline]
fn unpack_abgr(c: u32) -> (u8, u8, u8, u8) {
    (
        ((c >> 24) & 0xFF) as u8, // a
        (c & 0xFF) as u8,         // r
        ((c >> 8) & 0xFF) as u8,  // g
        ((c >> 16) & 0xFF) as u8, // b
    )
}

#[inline]
fn pack_abgr(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

#[inline]
fn lerp_u8(a: u8, b: u8, t: f64) -> u8 {
    let v = (a as f64) + ((b as f64) - (a as f64)) * t;
    v.round().clamp(0.0, 255.0) as u8
}

#[inline]
fn theme_tint_rgb(light_theme: bool) -> (u8, u8, u8) {
    if light_theme {
        (0xF3, 0xF3, 0xF3)
    } else {
        (0x20, 0x20, 0x24)
    }
}

/// Computes a flicker-free, never-black intermediate `(AppearanceMode, 0xAABBGGRR)`
/// between any two DWM states for Apple-style frosted-glass transitions.
pub fn interpolate_dwm(
    s_mode: AppearanceMode,
    s_abgr: u32,
    t_mode: AppearanceMode,
    t_abgr: u32,
    eased: f64,
    light_theme: bool,
) -> (AppearanceMode, u32) {
    if eased >= 0.999 || (s_mode == t_mode && s_abgr == t_abgr) {
        return (t_mode, t_abgr);
    }

    let (sa, sr, sg, sb) = unpack_abgr(s_abgr);
    let (ta, tr, tg, tb) = unpack_abgr(t_abgr);
    let (dr, dg, db) = theme_tint_rgb(light_theme);

    match (s_mode, t_mode) {
        // Frosted-to-frosted (including Blur 21..100% and Acrylic): pure continuous alpha/RGB lerp
        (AppearanceMode::Acrylic, AppearanceMode::Acrylic) => {
            let a = lerp_u8(sa.max(1), ta.max(1), eased).max(1);
            let r = lerp_u8(sr, tr, eased);
            let g = lerp_u8(sg, tg, eased);
            let b = lerp_u8(sb, tb, eased);
            (AppearanceMode::Acrylic, pack_abgr(a, r, g, b))
        }

        // Clear <-> Opaque: smooth TransparentGradient alpha fade (0x00 <-> 0xFF)
        (AppearanceMode::Clear, AppearanceMode::Opaque) => {
            let a = lerp_u8(sa, 0xFF, eased);
            (AppearanceMode::Clear, pack_abgr(a, tr, tg, tb))
        }
        (AppearanceMode::Opaque, AppearanceMode::Clear) => {
            let a = lerp_u8(0xFF, ta, eased);
            (AppearanceMode::Clear, pack_abgr(a, sr, sg, sb))
        }

        // Clear <-> Acrylic: smooth frost fog-in / fog-out via Acrylic (alpha 1 <-> target_a)
        (AppearanceMode::Clear, AppearanceMode::Acrylic) => {
            let a = lerp_u8(1, ta.max(1), eased).max(1);
            (AppearanceMode::Acrylic, pack_abgr(a, tr, tg, tb))
        }
        (AppearanceMode::Acrylic, AppearanceMode::Clear) => {
            let a = lerp_u8(sa.max(1), 1, eased).max(1);
            (AppearanceMode::Acrylic, pack_abgr(a, sr, sg, sb))
        }

        // Light Blur (20%, SWCA=3) <-> Acrylic / Deeper Blur: smooth ramp from alpha=1
        (AppearanceMode::Blur, AppearanceMode::Acrylic) => {
            let a = lerp_u8(1, ta.max(1), eased).max(1);
            (AppearanceMode::Acrylic, pack_abgr(a, tr, tg, tb))
        }
        (AppearanceMode::Acrylic, AppearanceMode::Blur) => {
            let a = lerp_u8(sa.max(1), 1, eased).max(1);
            (AppearanceMode::Acrylic, pack_abgr(a, sr, sg, sb))
        }

        // Acrylic / Blur <-> Opaque: smooth frost-to-solid transition
        (AppearanceMode::Acrylic, AppearanceMode::Opaque) => {
            let a = lerp_u8(sa.max(1), 0xEE, eased).max(1);
            let r = lerp_u8(sr, tr, eased);
            let g = lerp_u8(sg, tg, eased);
            let b = lerp_u8(sb, tb, eased);
            (AppearanceMode::Acrylic, pack_abgr(a, r, g, b))
        }
        (AppearanceMode::Opaque, AppearanceMode::Acrylic) => {
            let a = lerp_u8(0xEE, ta.max(1), eased).max(1);
            let r = lerp_u8(sr, tr, eased);
            let g = lerp_u8(sg, tg, eased);
            let b = lerp_u8(sb, tb, eased);
            (AppearanceMode::Acrylic, pack_abgr(a, r, g, b))
        }
        (AppearanceMode::Blur, AppearanceMode::Opaque) => {
            let a = lerp_u8(1, 0xEE, eased).max(1);
            let r = lerp_u8(dr, tr, eased);
            let g = lerp_u8(dg, tg, eased);
            let b = lerp_u8(db, tb, eased);
            (AppearanceMode::Acrylic, pack_abgr(a, r, g, b))
        }
        (AppearanceMode::Opaque, AppearanceMode::Blur) => {
            let a = lerp_u8(0xEE, 1, eased).max(1);
            let r = lerp_u8(sr, dr, eased);
            let g = lerp_u8(sg, dg, eased);
            let b = lerp_u8(sb, db, eased);
            (AppearanceMode::Acrylic, pack_abgr(a, r, g, b))
        }

        // Win10 / direct Normal transitions: smooth theme-tinted fade
        (AppearanceMode::Normal, AppearanceMode::Clear) => {
            let a = lerp_u8(0xD8, ta, eased);
            (AppearanceMode::Clear, pack_abgr(a, dr, dg, db))
        }
        (AppearanceMode::Clear, AppearanceMode::Normal) => {
            let a = lerp_u8(sa, 0xD8, eased);
            (AppearanceMode::Clear, pack_abgr(a, dr, dg, db))
        }
        (AppearanceMode::Normal, AppearanceMode::Acrylic) => {
            let a = lerp_u8(0xCC, ta.max(1), eased).max(1);
            let r = lerp_u8(dr, tr, eased);
            let g = lerp_u8(dg, tg, eased);
            let b = lerp_u8(db, tb, eased);
            (AppearanceMode::Acrylic, pack_abgr(a, r, g, b))
        }
        (AppearanceMode::Acrylic, AppearanceMode::Normal) => {
            let a = lerp_u8(sa.max(1), 0xCC, eased).max(1);
            let r = lerp_u8(sr, dr, eased);
            let g = lerp_u8(sg, dg, eased);
            let b = lerp_u8(sb, db, eased);
            (AppearanceMode::Acrylic, pack_abgr(a, r, g, b))
        }

        // Direct pairs without intermediate channel (e.g. Clear <-> Blur 20%, Opaque <-> Opaque)
        (AppearanceMode::Opaque, AppearanceMode::Opaque) => {
            let r = lerp_u8(sr, tr, eased);
            let g = lerp_u8(sg, tg, eased);
            let b = lerp_u8(sb, tb, eased);
            (AppearanceMode::Opaque, pack_abgr(0xFF, r, g, b))
        }
        _ => (t_mode, t_abgr),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolate_acrylic_never_hits_zero_alpha_or_black() {
        let start = pack_abgr(0x08, 0xFF, 0xFF, 0xFF);
        let end = pack_abgr(0x8C, 0xFF, 0xFF, 0xFF);
        for step in 0..=10 {
            let t = (step as f64) / 10.0;
            let (m, c) = interpolate_dwm(
                AppearanceMode::Acrylic,
                start,
                AppearanceMode::Acrylic,
                end,
                apple_ease_out(t),
                true,
            );
            assert_eq!(m, AppearanceMode::Acrylic);
            let (a, r, g, b) = unpack_abgr(c);
            assert!(a >= 0x08 && a <= 0x8C, "a={a}");
            assert_eq!((r, g, b), (0xFF, 0xFF, 0xFF));
        }
    }

    #[test]
    fn interpolate_clear_to_opaque_smoothly_ramps_alpha() {
        let (m, c) = interpolate_dwm(
            AppearanceMode::Clear,
            0x0000_0000,
            AppearanceMode::Opaque,
            pack_abgr(0xFF, 0xF3, 0xF3, 0xF3),
            0.5,
            true,
        );
        assert_eq!(m, AppearanceMode::Clear);
        let (a, r, g, b) = unpack_abgr(c);
        assert!(a > 120 && a < 136, "a={a}");
        assert_eq!((r, g, b), (0xF3, 0xF3, 0xF3));
    }
}
