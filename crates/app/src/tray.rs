//! Native Win32 system tray icon, popup menu, dynamic zero-overhead window monitor,
//! sleep/unlock/explorer-restart self-healing watchdog, and taskbar appearance controller.

use std::cell::RefCell;
use std::fs;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

use glassbar_common::{TapBgMode, TapCommand};
use windows_sys::core::PCWSTR;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows_sys::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_WARNING,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, IsWindowVisible,
    KillTimer, LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, SetTimer, TrackPopupMenu, TranslateMessage, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, HICON, HMENU, IMAGE_ICON, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, SM_CXSMICON, SM_CYSMICON,
    SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WM_COMMAND, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_ENDSESSION, WM_LBUTTONDBLCLK, WM_NULL, WM_POWERBROADCAST, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_THEMECHANGED, WM_TIMER, WM_USER, WM_WTSSESSION_CHANGE, WNDCLASSW,
};

use crate::animator::{DwmAnimator, DwmTarget};
use crate::config::{resolve_dwm_policy, AppearanceMode, Config};
use crate::dwm::{
    apply_accent, enumerate_taskbars, enumerate_taskbars_into, find_taskbar_explorer_pid,
    inspect_monitor_windows, is_shell_flyout_window, wide, TaskbarWindow,
};
use crate::guard::{
    detect_windows_version, ensure_system_transparency, is_auto_start_enabled,
    is_system_light_theme, set_auto_start, spawn_transparency_guard,
};
use crate::tap_client::{ensure_injected, send_command};

const WM_TRAYICON: u32 = WM_USER + 1;
const WM_REFRESH_NOW: u32 = WM_APP + 10;
const TIMER_DEBOUNCE: usize = 1;
const TIMER_WATCHDOG: usize = 2;
const TIMER_RESUME_REFRESH: usize = 3;
const TIMER_FAST_UPDATE: usize = 4;
const TIMER_REASSERT_1: usize = 5;
const TIMER_REASSERT_2: usize = 6;
const TRAY_ICON_ID: u32 = 1;

const FAST_EVENT_MS: u32 = 16;
const RESIZE_DEBOUNCE_MS: u32 = 45;
const REASSERT_EARLY_MS: u32 = 40;
const REASSERT_LATE_MS: u32 = 140;

const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const WTS_SESSION_UNLOCK: usize = 0x0008;

// Menu command IDs
const ID_DESKTOP_CLEAR: usize = 1001;
const ID_DESKTOP_ACRYLIC: usize = 1002;
const ID_DESKTOP_BLUR: usize = 1003;
const ID_DESKTOP_OPAQUE: usize = 1004;
const ID_DESKTOP_NORMAL: usize = 1005;

const ID_MAX_FOLLOW_DESKTOP: usize = 1100;
const ID_MAX_NORMAL: usize = 1101;
const ID_MAX_ACRYLIC: usize = 1102;
const ID_MAX_CLEAR: usize = 1103;
const ID_MAX_BLUR: usize = 1104;
const ID_MAX_OPAQUE: usize = 1105;

const ID_TILED_FOLLOW_DESKTOP: usize = 1150;
const ID_TILED_NORMAL: usize = 1151;
const ID_TILED_ACRYLIC: usize = 1152;
const ID_TILED_CLEAR: usize = 1153;
const ID_TILED_BLUR: usize = 1154;
const ID_TILED_OPAQUE: usize = 1155;

const ID_BLUR_20: usize = 1180;
const ID_BLUR_40: usize = 1181;
const ID_BLUR_60: usize = 1182;
const ID_BLUR_80: usize = 1183;
const ID_BLUR_100: usize = 1184;

const ID_TOGGLE_HIDE_LINE: usize = 1201;
const ID_TOGGLE_GUARD: usize = 1202;
const ID_TOGGLE_AUTOSTART: usize = 1203;
const ID_RECONNECT: usize = 1301;
const ID_OPEN_CONFIG: usize = 1302;
const ID_EXIT: usize = 1399;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveRule {
    Desktop,
    Maximized,
    Tiled,
}

impl ActiveRule {
    fn label_zh(self) -> &'static str {
        match self {
            Self::Desktop => "桌面",
            Self::Maximized => "最大化窗口",
            Self::Tiled => "分屏拼满",
        }
    }
}

struct AppState {
    hwnd: HWND,
    icon: HICON,
    taskbar_created_msg: u32,
    config: Config,
    last_config_mtime: Option<SystemTime>,
    /// Last config parse error already shown to the user (avoid repeated balloons).
    last_config_error: Option<String>,
    guard_flag: Arc<AtomicBool>,
    explorer_pid: Option<u32>,
    use_xaml_tap: bool,
    tap_connected: bool,
    last_tap_state: Option<(TapBgMode, bool)>,
    /// Reusable taskbar list buffer + VSync DWM animator (0% CPU when idle).
    taskbars_buf: Vec<TaskbarWindow>,
    per_tb_decisions: Vec<(usize, AppearanceMode, u32)>,
    dwm_targets_buf: Vec<DwmTarget>,
    animator: DwmAnimator,
    active_rule: ActiveRule,
    active_mode: AppearanceMode,
    prev_blur_strength: u8,
    light_theme: bool,
    last_tip: String,
    hooks: Vec<HWINEVENTHOOK>,
    /// Always-on lightweight foreground hook: pins DWM accent when clicking taskbar or opening/closing
    /// Start Menu / Search / Shell flyouts (prevents Windows Explorer from resetting Blur/Acrylic),
    /// and dispatches fast layout checks when maximized/tiled rules are enabled.
    foreground_hook: HWINEVENTHOOK,
    shell_flyout_open: bool,
    watchdog_ticks: u32,
}

fn read_config_mtime() -> Option<SystemTime> {
    fs::metadata(Config::config_path()).ok()?.modified().ok()
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

/// Releases unused startup/UI pages from working set to keep steady-state RAM minimal (~1-3 MB).
fn trim_working_set() {
    unsafe {
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}

/// Loads the embedded multi-resolution Fluent icon resource (`ID = 1`) at native HiDPI tray size.
unsafe fn load_embedded_tray_icon() -> HICON {
    let hinst = GetModuleHandleW(ptr::null());
    let cx = GetSystemMetrics(SM_CXSMICON).max(16);
    let cy = GetSystemMetrics(SM_CYSMICON).max(16);
    let handle = LoadImageW(hinst, 1usize as PCWSTR, IMAGE_ICON, cx, cy, 0);
    handle as HICON
}

/// Runs the native Win32 message loop until the user exits.
pub fn run_tray_app(config: Config) -> Result<(), String> {
    unsafe {
        let hinst = GetModuleHandleW(ptr::null());
        let cls_name = wide("GlassBarHiddenTrayWnd");

        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: cls_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let title = wide("GlassBar");
        let hwnd = CreateWindowExW(
            0,
            cls_name.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            hinst,
            ptr::null(),
        );
        if hwnd.is_null() {
            return Err("CreateWindowExW failed".to_string());
        }

        // Subscribe to lock/unlock session notifications so Win+L unlock immediately restores transparency.
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);

        let taskbar_created_msg = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let icon = load_embedded_tray_icon();
        let guard_flag = Arc::new(AtomicBool::new(config.guard_transparency));

        if config.guard_transparency {
            ensure_system_transparency();
        }

        let hwnd_raw = hwnd as usize;
        spawn_transparency_guard(guard_flag.clone(), move || {
            PostMessageW(hwnd_raw as HWND, WM_REFRESH_NOW, 0, 0);
        });

        let hooks = if config.maximized.enabled || config.tiled.enabled {
            install_win_event_hooks()
        } else {
            Vec::new()
        };
        let foreground_hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            ptr::null_mut(),
            Some(foreground_focus_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );

        let initial_mode = config.desktop.mode;
        let initial_blur = config.blur_strength;
        let light_theme = is_system_light_theme();
        let last_config_mtime = read_config_mtime();
        let use_xaml_tap = detect_windows_version().uses_xaml_taskbar();
        let animator = DwmAnimator::spawn();

        APP.with(|cell| {
            *cell.borrow_mut() = Some(AppState {
                hwnd,
                icon,
                taskbar_created_msg,
                config,
                last_config_mtime,
                last_config_error: None,
                guard_flag,
                explorer_pid: None,
                use_xaml_tap,
                tap_connected: !use_xaml_tap,
                last_tap_state: None,
                taskbars_buf: Vec::with_capacity(4),
                per_tb_decisions: Vec::with_capacity(4),
                dwm_targets_buf: Vec::with_capacity(4),
                animator,
                active_rule: ActiveRule::Desktop,
                active_mode: initial_mode,
                prev_blur_strength: initial_blur,
                light_theme,
                last_tip: String::new(),
                hooks,
                foreground_hook,
                shell_flyout_open: false,
                watchdog_ticks: 0,
            });
        });

        add_tray_icon(hwnd, icon, "GlassBar - 任务栏透明工具");

        APP.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.reconnect_and_apply(true);
            }
        });

        // Trim startup working set once initial setup completes
        trim_working_set();

        // Lightweight 5s watchdog (Explorer PID check + DWM self-heal + 30s TAP ping)
        SetTimer(hwnd, TIMER_WATCHDOG, 5000, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Clean shutdown
        let _ = WTSUnRegisterSessionNotification(hwnd);
        APP.with(|cell| {
            if let Some(mut st) = cell.borrow_mut().take() {
                st.animator.shutdown();
                st.restore_taskbar();
                st.sync_hooks(false);
                st.unhook_foreground();
                remove_tray_icon(st.hwnd);
                if !st.icon.is_null() {
                    DestroyIcon(st.icon);
                }
            }
        });
    }

    Ok(())
}

impl AppState {
    /// Installs or removes global WinEvent hooks dynamically so idle overhead is literal 0%
    /// when maximized-window switching is disabled.
    fn sync_hooks(&mut self, need_hooks: bool) {
        unsafe {
            if need_hooks && self.hooks.is_empty() {
                self.hooks = install_win_event_hooks();
            } else if !need_hooks && !self.hooks.is_empty() {
                for h in self.hooks.drain(..) {
                    if !h.is_null() {
                        UnhookWinEvent(h);
                    }
                }
            }
        }
    }

    fn unhook_foreground(&mut self) {
        unsafe {
            if !self.foreground_hook.is_null() {
                UnhookWinEvent(self.foreground_hook);
                self.foreground_hook = ptr::null_mut();
            }
        }
    }

    fn reconnect_and_apply(&mut self, force_tap: bool) {
        let Some(pid) = find_taskbar_explorer_pid() else {
            self.tap_connected = false;
            return;
        };

        if self.explorer_pid != Some(pid) || (self.use_xaml_tap && !self.tap_connected) || force_tap
        {
            self.explorer_pid = Some(pid);
            self.last_tap_state = None;
            self.animator.clear_cache();
            self.tap_connected = if self.use_xaml_tap {
                ensure_injected(pid).is_ok()
            } else {
                true
            };
        }

        if self.config.guard_transparency {
            ensure_system_transparency();
        }

        self.apply_all_taskbars(force_tap, true, false);
        self.update_tray_tooltip();
    }

    fn reload_config_if_changed(&mut self, force: bool) -> bool {
        let cur_mtime = read_config_mtime();
        if !force && cur_mtime == self.last_config_mtime {
            return false;
        }
        self.last_config_mtime = cur_mtime;
        match Config::try_load() {
            Ok(Some(cfg)) => {
                self.config = cfg;
                self.last_config_error = None;
            }
            Ok(None) => {
                // File deleted: recreate it from the current in-memory settings (never defaults).
                let _ = self.config.save();
                self.last_config_mtime = read_config_mtime();
                return false;
            }
            Err(msg) => {
                // Keep running on the last valid config and NEVER overwrite the user's file.
                if self.last_config_error.as_deref() != Some(msg.as_str()) {
                    unsafe {
                        show_tray_balloon(
                            self.hwnd,
                            "GlassBar 配置文件有误，已保留上次设置",
                            &msg,
                        );
                    }
                    self.last_config_error = Some(msg);
                }
                return false;
            }
        }
        self.guard_flag
            .store(self.config.guard_transparency, Ordering::Relaxed);
        self.sync_hooks(self.config.maximized.enabled || self.config.tiled.enabled);
        true
    }

    fn mode_solidity_rank(mode: AppearanceMode) -> u8 {
        match mode {
            AppearanceMode::Clear => 0,
            AppearanceMode::Blur => 1,
            AppearanceMode::Acrylic => 2,
            AppearanceMode::Opaque => 3,
            AppearanceMode::Normal => 4,
        }
    }

    fn apply_all_taskbars(&mut self, force_tap: bool, force_immediate: bool, animate: bool) {
        enumerate_taskbars_into(&mut self.taskbars_buf);
        if self.taskbars_buf.is_empty() {
            return;
        }

        let prev_rule = self.active_rule;
        let prev_mode = self.active_mode;
        let prev_blur = self.prev_blur_strength;
        let was_xaml_normal = self
            .last_tap_state
            .map(|(bg, _)| bg == TapBgMode::Normal)
            .unwrap_or(false);

        let mut any_hide_bg = false;
        let mut desired_hide_line = false;
        let need_window_scan = self.config.maximized.enabled || self.config.tiled.enabled;

        self.per_tb_decisions.clear();

        let raw_threshold = self.config.tiled.coverage_threshold.clamp(0.50, 1.0);
        let effective_threshold = if raw_threshold >= 0.999 {
            0.995
        } else {
            raw_threshold
        };

        // Pass 1: evaluate per-monitor state so multi-monitor mixed modes work cleanly
        for i in 0..self.taskbars_buf.len() {
            let tb = self.taskbars_buf[i];
            let win_state = if need_window_scan {
                inspect_monitor_windows(tb.monitor, self.config.tiled.enabled)
            } else {
                Default::default()
            };

            let use_maximized = self.config.maximized.enabled && win_state.has_maximized;
            let use_tiled = !use_maximized
                && self.config.tiled.enabled
                && win_state.tiled_coverage >= effective_threshold;

            let (rule, mode, color, hide_line) = if use_maximized {
                (
                    ActiveRule::Maximized,
                    self.config.maximized.mode,
                    self.config.maximized.color.as_str(),
                    self.config.maximized.hide_line,
                )
            } else if use_tiled {
                (
                    ActiveRule::Tiled,
                    self.config.tiled.mode,
                    self.config.tiled.color.as_str(),
                    self.config.tiled.hide_line,
                )
            } else {
                (
                    ActiveRule::Desktop,
                    self.config.desktop.mode,
                    self.config.desktop.color.as_str(),
                    self.config.desktop.hide_line,
                )
            };

            if tb.is_primary || i == 0 {
                self.active_rule = rule;
                self.active_mode = mode;
            }

            if mode.hides_xaml_background() {
                any_hide_bg = true;
            }
            if hide_line && mode.hides_xaml_background() {
                desired_hide_line = true;
            }

            let (eff_mode, abgr) =
                resolve_dwm_policy(color, mode, self.light_theme, self.config.blur_strength);
            self.per_tb_decisions.push((tb.hwnd as usize, eff_mode, abgr));
        }

        self.prev_blur_strength = self.config.blur_strength;

        // Pick asymmetric Apple duration: snappy enter (220ms) when solidifying/maximizing,
        // graceful exit (280ms) when opening back to clear/frosted desktop.
        let (enter_ms, exit_ms) = self.config.animation.effective_durations();
        let is_entering_solid = (prev_rule == ActiveRule::Desktop && self.active_rule != ActiveRule::Desktop)
            || Self::mode_solidity_rank(self.active_mode) > Self::mode_solidity_rank(prev_mode)
            || (self.active_mode == prev_mode && self.config.blur_strength > prev_blur);
        let anim_ms: u16 = if !animate || force_immediate {
            0
        } else if is_entering_solid {
            enter_ms
        } else {
            exit_ms
        };

        let leaving_xaml_normal = self.use_xaml_tap && was_xaml_normal && any_hide_bg && anim_ms > 0;
        let entering_xaml_normal = self.use_xaml_tap && !was_xaml_normal && !any_hide_bg && anim_ms > 0;

        // Pass 2: apply or animate DWM accent per monitor via VSync DwmAnimator.
        let native_fallback_abgr: u32 = if self.light_theme {
            0xFF_F3_F3_F3
        } else {
            0xFF_20_20_20
        };

        self.dwm_targets_buf.clear();
        for i in 0..self.per_tb_decisions.len() {
            let (key, orig_mode, orig_abgr) = self.per_tb_decisions[i];
            let (eff_mode, eff_abgr) =
                if self.use_xaml_tap && any_hide_bg && orig_mode == AppearanceMode::Normal {
                    (AppearanceMode::Opaque, native_fallback_abgr)
                } else {
                    (orig_mode, orig_abgr)
                };

            // On Win11 leaving Normal: prepare DWM underneath immediately (0ms) while XAML
            // BackgroundFill smoothly dissolves 1.0 -> 0.0 over anim_ms (zero double-fade).
            // On Win11 entering Normal: defer SWCA=0 until BackgroundFill finishes fading 0.0 -> 1.0.
            let dwm_dur = if leaving_xaml_normal { 0 } else { anim_ms };
            let defer_normal = entering_xaml_normal && eff_mode == AppearanceMode::Normal;

            self.dwm_targets_buf.push(DwmTarget {
                hwnd: key,
                mode: eff_mode,
                abgr: eff_abgr,
                duration_ms: dwm_dur,
                defer_normal,
                light_theme: self.light_theme,
            });
        }

        self.animator
            .set_targets(&self.dwm_targets_buf, force_immediate);

        let desired_bg_mode = if any_hide_bg {
            TapBgMode::Hide
        } else {
            TapBgMode::Normal
        };

        if self.use_xaml_tap {
            if let Some(pid) = self.explorer_pid {
                let next_tap_state = (desired_bg_mode, desired_hide_line);
                if force_tap || self.last_tap_state != Some(next_tap_state) {
                    let res = send_command(
                        pid,
                        TapCommand::Set {
                            bg_mode: desired_bg_mode,
                            hide_line: desired_hide_line,
                            duration_ms: if force_tap { 0 } else { anim_ms },
                        },
                    );
                    if res.is_ok() {
                        self.tap_connected = true;
                        self.last_tap_state = Some(next_tap_state);
                    } else {
                        self.tap_connected = false;
                    }
                }
            }
        }

        self.update_tray_tooltip();
    }

    fn restore_taskbar(&mut self) {
        for tb in enumerate_taskbars() {
            apply_accent(
                tb.hwnd,
                AppearanceMode::Normal,
                "#00000000",
                self.light_theme,
                self.config.blur_strength,
            );
        }
        if self.use_xaml_tap {
            if let Some(pid) = self.explorer_pid.or_else(find_taskbar_explorer_pid) {
                let _ = send_command(pid, TapCommand::Restore);
            }
        }
        self.last_tap_state = None;
    }

    fn update_tray_tooltip(&mut self) {
        let tip = if self.tap_connected {
            format!(
                "GlassBar - {}：{}",
                self.active_rule.label_zh(),
                self.active_mode.label_zh()
            )
        } else {
            "GlassBar (等待重连)".to_string()
        };
        if tip != self.last_tip {
            unsafe {
                update_tray_icon_tip(self.hwnd, self.icon, &tip);
            }
            self.last_tip = tip;
        }
    }

    fn save_and_refresh(&mut self) {
        let _ = self.config.save();
        self.last_config_mtime = read_config_mtime();
        self.guard_flag
            .store(self.config.guard_transparency, Ordering::Relaxed);
        self.sync_hooks(self.config.maximized.enabled || self.config.tiled.enabled);
        self.apply_all_taskbars(false, false, true);
        trim_working_set();
    }
}

unsafe fn install_win_event_hooks() -> Vec<HWINEVENTHOOK> {
    let ranges = [
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
    ];
    let mut hooks = Vec::new();
    for (min_ev, max_ev) in ranges {
        let h = SetWinEventHook(
            min_ev,
            max_ev,
            ptr::null_mut(),
            Some(win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        if !h.is_null() {
            hooks.push(h);
        }
    }
    hooks
}

/// Fires immediately on foreground window changes:
/// - Clicking the taskbar or opening/closing Start Menu / Search / Quick Settings:
///   immediately pins the current DWM accent at 0ms + 40ms + 140ms so Explorer cannot
///   wipe Blur/Acrylic or turn the taskbar black, leaving the taskbar completely unchanged.
/// - Normal app focus changes: triggers fast 16ms layout evaluation when maximized/tiled rules are enabled.
unsafe extern "system" fn foreground_focus_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    let is_shell = is_shell_flyout_window(hwnd);
    APP.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            let closing_shell = !is_shell && st.shell_flyout_open;
            st.shell_flyout_open = is_shell;
            if is_shell || closing_shell {
                st.animator.reassert_now();
                SetTimer(st.hwnd, TIMER_REASSERT_1, REASSERT_EARLY_MS, None);
                SetTimer(st.hwnd, TIMER_REASSERT_2, REASSERT_LATE_MS, None);
            }
            if !is_shell && (st.config.maximized.enabled || st.config.tiled.enabled) {
                SetTimer(st.hwnd, TIMER_FAST_UPDATE, FAST_EVENT_MS, None);
            }
        }
    });
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != 0 || id_child != 0 || hwnd.is_null() {
        return;
    }
    // Fast pre-filter: ignore invisible helper/background windows before touching timers
    if event == EVENT_OBJECT_LOCATIONCHANGE && IsWindowVisible(hwnd) == 0 {
        return;
    }
    APP.with(|cell| {
        if let Some(st) = cell.borrow().as_ref() {
            if !st.config.maximized.enabled && !st.config.tiled.enabled {
                return;
            }
            if event == EVENT_OBJECT_LOCATIONCHANGE {
                SetTimer(st.hwnd, TIMER_DEBOUNCE, RESIZE_DEBOUNCE_MS, None);
            } else {
                // Instant 16ms (1-frame) coalesced dispatch for foreground / minimize / close
                SetTimer(st.hwnd, TIMER_FAST_UPDATE, FAST_EVENT_MS, None);
            }
        }
    });
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = APP.with(|c| c.borrow().as_ref().map(|s| s.taskbar_created_msg));
    if Some(msg) == taskbar_created && msg != 0 {
        APP.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                add_tray_icon(st.hwnd, st.icon, "GlassBar - 任务栏透明工具");
                st.tap_connected = !st.use_xaml_tap;
                st.reconnect_and_apply(true);
                trim_working_set();
            }
        });
        return 0;
    }

    match msg {
        WM_TRAYICON => {
            let ev = (lparam & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP {
                show_context_menu(hwnd);
                trim_working_set();
            } else if ev == WM_LBUTTONDBLCLK {
                APP.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.reconnect_and_apply(true);
                        trim_working_set();
                    }
                });
            }
            0
        }
        WM_REFRESH_NOW => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.reconnect_and_apply(true);
                    trim_working_set();
                }
            });
            0
        }
        WM_POWERBROADCAST => {
            if wparam == PBT_APMRESUMESUSPEND || wparam == PBT_APMRESUMEAUTOMATIC {
                SetTimer(hwnd, TIMER_RESUME_REFRESH, 600, None);
            }
            1
        }
        WM_WTSSESSION_CHANGE => {
            if wparam == WTS_SESSION_UNLOCK {
                SetTimer(hwnd, TIMER_RESUME_REFRESH, 400, None);
            }
            0
        }
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_THEMECHANGED | WM_DPICHANGED => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.light_theme = is_system_light_theme();
                }
            });
            SetTimer(hwnd, TIMER_RESUME_REFRESH, 250, None);
            0
        }
        WM_TIMER => {
            if wparam == TIMER_REASSERT_1 || wparam == TIMER_REASSERT_2 {
                KillTimer(hwnd, wparam);
                APP.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.animator.reassert_now();
                    }
                });
            } else if wparam == TIMER_FAST_UPDATE || wparam == TIMER_DEBOUNCE {
                KillTimer(hwnd, TIMER_FAST_UPDATE);
                KillTimer(hwnd, TIMER_DEBOUNCE);
                APP.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.apply_all_taskbars(false, false, true);
                    }
                });
            } else if wparam == TIMER_RESUME_REFRESH {
                KillTimer(hwnd, TIMER_RESUME_REFRESH);
                APP.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.reconnect_and_apply(true);
                        trim_working_set();
                    }
                });
            } else if wparam == TIMER_WATCHDOG {
                APP.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.watchdog_ticks = st.watchdog_ticks.wrapping_add(1);
                        let cfg_reloaded = st.reload_config_if_changed(false);
                        let cur_pid = find_taskbar_explorer_pid();
                        if cur_pid != st.explorer_pid || (st.use_xaml_tap && !st.tap_connected) {
                            st.reconnect_and_apply(true);
                            trim_working_set();
                        } else {
                            // Apply hot-reloaded config smoothly; periodically self-heal DWM & ping TAP
                            st.apply_all_taskbars(false, false, cfg_reloaded);
                            st.animator.reassert_now();
                            if st.watchdog_ticks % 6 == 0 {
                                if st.use_xaml_tap {
                                    if let Some(pid) = cur_pid {
                                        if send_command(pid, TapCommand::Ping).is_err() {
                                            st.tap_connected = false;
                                            st.reconnect_and_apply(true);
                                        }
                                    }
                                }
                                trim_working_set();
                            }
                        }
                    }
                });
            }
            0
        }
        WM_COMMAND => {
            let cmd_id = wparam & 0xFFFF;
            handle_menu_command(hwnd, cmd_id);
            0
        }
        WM_ENDSESSION => {
            if wparam != 0 {
                APP.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.restore_taskbar();
                    }
                });
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let menu: HMENU = CreatePopupMenu();
    let desktop_sub: HMENU = CreatePopupMenu();
    let max_sub: HMENU = CreatePopupMenu();
    let tiled_sub: HMENU = CreatePopupMenu();
    let blur_sub: HMENU = CreatePopupMenu();

    let (cfg_clone, connected, active_rule, active_mode) = APP.with(|cell| {
        let borrow = cell.borrow();
        let st = borrow.as_ref().unwrap();
        (
            st.config.clone(),
            st.tap_connected,
            st.active_rule,
            st.active_mode,
        )
    });
    let autostart = is_auto_start_enabled();

    let add_item = |m: HMENU, id: usize, label: &str, checked: bool| {
        let flags = MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED };
        let w = wide(label);
        AppendMenuW(m, flags, id, w.as_ptr());
    };

    let status_text = if connected {
        format!(
            "GlassBar ● 当前：{} → {}",
            active_rule.label_zh(),
            active_mode.label_zh()
        )
    } else {
        "GlassBar ○ 未连接 (点击下方重连)".to_string()
    };
    let w_status = wide(&status_text);
    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, w_status.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());

    add_item(
        desktop_sub,
        ID_DESKTOP_CLEAR,
        "全透明 (Clear)",
        cfg_clone.desktop.mode == AppearanceMode::Clear,
    );
    add_item(
        desktop_sub,
        ID_DESKTOP_ACRYLIC,
        "亚克力 (Acrylic)",
        cfg_clone.desktop.mode == AppearanceMode::Acrylic,
    );
    add_item(
        desktop_sub,
        ID_DESKTOP_BLUR,
        "毛玻璃模糊 (Blur)",
        cfg_clone.desktop.mode == AppearanceMode::Blur,
    );
    add_item(
        desktop_sub,
        ID_DESKTOP_OPAQUE,
        "纯色 (Opaque)",
        cfg_clone.desktop.mode == AppearanceMode::Opaque,
    );
    add_item(
        desktop_sub,
        ID_DESKTOP_NORMAL,
        "系统默认 (Normal)",
        cfg_clone.desktop.mode == AppearanceMode::Normal,
    );
    let w_desk = wide("桌面任务栏样式");
    AppendMenuW(menu, MF_POPUP, desktop_sub as usize, w_desk.as_ptr());

    add_item(
        max_sub,
        ID_MAX_FOLLOW_DESKTOP,
        "跟随桌面（最大化也保持透明）",
        !cfg_clone.maximized.enabled,
    );
    AppendMenuW(max_sub, MF_SEPARATOR, 0, ptr::null());
    add_item(
        max_sub,
        ID_MAX_NORMAL,
        "恢复系统默认 (Normal)",
        cfg_clone.maximized.enabled && cfg_clone.maximized.mode == AppearanceMode::Normal,
    );
    add_item(
        max_sub,
        ID_MAX_ACRYLIC,
        "亚克力 (Acrylic)",
        cfg_clone.maximized.enabled && cfg_clone.maximized.mode == AppearanceMode::Acrylic,
    );
    add_item(
        max_sub,
        ID_MAX_CLEAR,
        "全透明 (Clear)",
        cfg_clone.maximized.enabled && cfg_clone.maximized.mode == AppearanceMode::Clear,
    );
    add_item(
        max_sub,
        ID_MAX_BLUR,
        "毛玻璃模糊 (Blur)",
        cfg_clone.maximized.enabled && cfg_clone.maximized.mode == AppearanceMode::Blur,
    );
    add_item(
        max_sub,
        ID_MAX_OPAQUE,
        "纯色 (Opaque)",
        cfg_clone.maximized.enabled && cfg_clone.maximized.mode == AppearanceMode::Opaque,
    );
    let w_max = wide("窗口最大化时");
    AppendMenuW(menu, MF_POPUP, max_sub as usize, w_max.as_ptr());

    add_item(
        tiled_sub,
        ID_TILED_FOLLOW_DESKTOP,
        "跟随桌面（分屏也保持透明）",
        !cfg_clone.tiled.enabled,
    );
    AppendMenuW(tiled_sub, MF_SEPARATOR, 0, ptr::null());
    add_item(
        tiled_sub,
        ID_TILED_NORMAL,
        "恢复系统默认 (Normal)",
        cfg_clone.tiled.enabled && cfg_clone.tiled.mode == AppearanceMode::Normal,
    );
    add_item(
        tiled_sub,
        ID_TILED_ACRYLIC,
        "亚克力 (Acrylic)",
        cfg_clone.tiled.enabled && cfg_clone.tiled.mode == AppearanceMode::Acrylic,
    );
    add_item(
        tiled_sub,
        ID_TILED_CLEAR,
        "全透明 (Clear)",
        cfg_clone.tiled.enabled && cfg_clone.tiled.mode == AppearanceMode::Clear,
    );
    add_item(
        tiled_sub,
        ID_TILED_BLUR,
        "毛玻璃模糊 (Blur)",
        cfg_clone.tiled.enabled && cfg_clone.tiled.mode == AppearanceMode::Blur,
    );
    add_item(
        tiled_sub,
        ID_TILED_OPAQUE,
        "纯色 (Opaque)",
        cfg_clone.tiled.enabled && cfg_clone.tiled.mode == AppearanceMode::Opaque,
    );
    let w_tiled = wide("分屏/拼满屏幕时");
    AppendMenuW(menu, MF_POPUP, tiled_sub as usize, w_tiled.as_ptr());

    let bs = cfg_clone.blur_strength.min(100);
    add_item(blur_sub, ID_BLUR_20, "微模糊 (20%) — 轻度柔焦", bs <= 25);
    add_item(
        blur_sub,
        ID_BLUR_40,
        "清透模糊 (40%) — 清透深模糊",
        bs > 25 && bs <= 45,
    );
    add_item(
        blur_sub,
        ID_BLUR_60,
        "标准磨砂 (60%) — 均衡磨砂",
        bs > 45 && bs <= 70,
    );
    add_item(
        blur_sub,
        ID_BLUR_80,
        "强磨砂 (80%) — 浓郁磨砂",
        bs > 70 && bs <= 90,
    );
    add_item(blur_sub, ID_BLUR_100, "极重磨砂 (100%) — 厚重雾面", bs > 90);
    let w_blur = wide(&format!("模糊 / 磨砂程度 ({bs}%)"));
    AppendMenuW(menu, MF_POPUP, blur_sub as usize, w_blur.as_ptr());

    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());

    add_item(
        menu,
        ID_TOGGLE_HIDE_LINE,
        "隐藏任务栏顶部分割线",
        cfg_clone.desktop.hide_line,
    );
    add_item(
        menu,
        ID_TOGGLE_GUARD,
        "守护系统透明效果（防远程软件关闭）",
        cfg_clone.guard_transparency,
    );
    add_item(menu, ID_TOGGLE_AUTOSTART, "开机自启动", autostart);

    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
    add_item(menu, ID_RECONNECT, "重新连接并刷新任务栏", false);
    add_item(menu, ID_OPEN_CONFIG, "打开配置文件 (config.toml)", false);
    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
    add_item(menu, ID_EXIT, "退出（还原任务栏）", false);

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        hwnd,
        ptr::null(),
    );
    // Microsoft KB Q135788: force task switch so clicking outside dismisses the tray menu cleanly.
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);
}

unsafe fn handle_menu_command(hwnd: HWND, id: usize) {
    match id {
        ID_DESKTOP_CLEAR
        | ID_DESKTOP_ACRYLIC
        | ID_DESKTOP_BLUR
        | ID_DESKTOP_OPAQUE
        | ID_DESKTOP_NORMAL => {
            let mode = match id {
                ID_DESKTOP_CLEAR => AppearanceMode::Clear,
                ID_DESKTOP_ACRYLIC => AppearanceMode::Acrylic,
                ID_DESKTOP_BLUR => AppearanceMode::Blur,
                ID_DESKTOP_OPAQUE => AppearanceMode::Opaque,
                _ => AppearanceMode::Normal,
            };
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.config.desktop.mode = mode;
                    if mode == AppearanceMode::Clear && st.config.desktop.color == "#01000000" {
                        st.config.desktop.color = "#00000000".to_string();
                    }
                    st.save_and_refresh();
                }
            });
        }
        ID_MAX_FOLLOW_DESKTOP => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.config.maximized.enabled = false;
                    st.save_and_refresh();
                }
            });
        }
        ID_MAX_NORMAL | ID_MAX_ACRYLIC | ID_MAX_CLEAR | ID_MAX_BLUR | ID_MAX_OPAQUE => {
            let mode = match id {
                ID_MAX_ACRYLIC => AppearanceMode::Acrylic,
                ID_MAX_CLEAR => AppearanceMode::Clear,
                ID_MAX_BLUR => AppearanceMode::Blur,
                ID_MAX_OPAQUE => AppearanceMode::Opaque,
                _ => AppearanceMode::Normal,
            };
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.config.maximized.enabled = true;
                    st.config.maximized.mode = mode;
                    st.save_and_refresh();
                }
            });
        }
        ID_TILED_FOLLOW_DESKTOP => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.config.tiled.enabled = false;
                    st.save_and_refresh();
                }
            });
        }
        ID_TILED_NORMAL | ID_TILED_ACRYLIC | ID_TILED_CLEAR | ID_TILED_BLUR | ID_TILED_OPAQUE => {
            let mode = match id {
                ID_TILED_ACRYLIC => AppearanceMode::Acrylic,
                ID_TILED_CLEAR => AppearanceMode::Clear,
                ID_TILED_BLUR => AppearanceMode::Blur,
                ID_TILED_OPAQUE => AppearanceMode::Opaque,
                _ => AppearanceMode::Normal,
            };
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.config.tiled.enabled = true;
                    st.config.tiled.mode = mode;
                    st.save_and_refresh();
                }
            });
        }
        ID_BLUR_20 | ID_BLUR_40 | ID_BLUR_60 | ID_BLUR_80 | ID_BLUR_100 => {
            let strength = match id {
                ID_BLUR_20 => 20,
                ID_BLUR_40 => 40,
                ID_BLUR_60 => 60,
                ID_BLUR_80 => 80,
                _ => 100,
            };
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.config.blur_strength = strength;
                    st.save_and_refresh();
                }
            });
        }
        ID_TOGGLE_HIDE_LINE => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let next = !st.config.desktop.hide_line;
                    st.config.desktop.hide_line = next;
                    st.config.maximized.hide_line = next;
                    st.config.tiled.hide_line = next;
                    st.save_and_refresh();
                }
            });
        }
        ID_TOGGLE_GUARD => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.config.guard_transparency = !st.config.guard_transparency;
                    if st.config.guard_transparency {
                        ensure_system_transparency();
                    }
                    st.save_and_refresh();
                }
            });
        }
        ID_TOGGLE_AUTOSTART => {
            let next = !is_auto_start_enabled();
            let _ = set_auto_start(next);
        }
        ID_RECONNECT => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.light_theme = is_system_light_theme();
                    st.reload_config_if_changed(true);
                    st.reconnect_and_apply(true);
                    trim_working_set();
                }
            });
        }
        ID_OPEN_CONFIG => {
            let path = Config::config_path();
            if !path.exists() {
                APP.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        let _ = st.config.save();
                        st.last_config_mtime = read_config_mtime();
                    }
                });
            }
            let op = wide("open");
            let file = wide(&path.to_string_lossy());
            ShellExecuteW(
                hwnd,
                op.as_ptr(),
                file.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            );
        }
        ID_EXIT => {
            DestroyWindow(hwnd);
        }
        _ => {}
    }
}

fn fill_tip(buf: &mut [u16; 128], text: &str) {
    fill_wide(buf, text);
}

fn fill_wide(buf: &mut [u16], text: &str) {
    buf.fill(0);
    let max = buf.len().saturating_sub(1);
    for (dst, src) in buf.iter_mut().take(max).zip(text.encode_utf16()) {
        *dst = src;
    }
}

/// Shows a non-blocking warning balloon/toast from the tray icon.
unsafe fn show_tray_balloon(hwnd: HWND, title: &str, text: &str) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_ID;
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_WARNING;
    fill_wide(&mut nid.szInfoTitle, title);
    fill_wide(&mut nid.szInfo, text);
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

unsafe fn add_tray_icon(hwnd: HWND, icon: HICON, tip: &str) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_ID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAYICON;
    nid.hIcon = icon;
    fill_tip(&mut nid.szTip, tip);
    Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn update_tray_icon_tip(hwnd: HWND, icon: HICON, tip: &str) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_ID;
    nid.uFlags = NIF_TIP | NIF_ICON;
    nid.hIcon = icon;
    fill_tip(&mut nid.szTip, tip);
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_ID;
    Shell_NotifyIconW(NIM_DELETE, &nid);
}
