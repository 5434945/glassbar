#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod animator;
mod config;
mod dwm;
mod guard;
mod tap_client;
mod tray;

use std::ptr;

use glassbar_common::{TapBgMode, TapCommand};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::Ime::{ImmDisableIME, ImmDisableTextFrameService};

use crate::config::{AppearanceMode, Config};
use crate::dwm::{
    apply_accent, enumerate_taskbars, find_taskbar_explorer_pid, inspect_monitor_windows, wide,
};
use crate::guard::{
    detect_windows_version, ensure_system_transparency, is_system_light_theme,
    read_system_transparency, set_auto_start,
};
use crate::tap_client::{ensure_injected, send_command};

fn attach_console_for_cli() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn main() {
    // GlassBar has no text input UI. Disable IMM32 + TSF IME injection process-wide BEFORE
    // creating any window so third-party IMEs (e.g. Sogou Pinyin) cannot inject ~35MB / 350+ handles
    // into our lightweight tray process when the context menu opens.
    unsafe {
        let _ = ImmDisableIME(u32::MAX);
        let _ = ImmDisableTextFrameService(u32::MAX);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();

    if !args.is_empty() {
        attach_console_for_cli();
        if let Err(e) = handle_cli(&args) {
            eprintln!("[GlassBar] 错误: {e}");
            std::process::exit(1);
        }
        return;
    }

    // Single-instance mutex for normal tray mode
    let mutex_name = wide(r"Local\GlassBarSingleInstanceMutex");
    let hmutex = unsafe { CreateMutexW(ptr::null(), 1, mutex_name.as_ptr()) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if !hmutex.is_null() {
            unsafe { CloseHandle(hmutex) };
        }
        return;
    }

    let cfg = Config::load_or_create();
    if let Err(e) = tray::run_tray_app(cfg) {
        attach_console_for_cli();
        eprintln!("[GlassBar] 启动失败: {e}");
    }

    if !hmutex.is_null() {
        unsafe { CloseHandle(hmutex) };
    }
}

fn handle_cli(args: &[String]) -> Result<(), String> {
    match args[0].as_str() {
        "--status" => {
            let win_ver = detect_windows_version();
            let pid = find_taskbar_explorer_pid().ok_or("未找到 Shell_TrayWnd (explorer.exe)")?;
            let trans = read_system_transparency();
            println!("OS: {}", win_ver.label());
            println!(
                "Engine: {}",
                if win_ver.uses_xaml_taskbar() {
                    "Win11 XAML TAP + DWM"
                } else {
                    "Win10 Pure DWM (no TAP required)"
                }
            );
            println!("Explorer PID: {pid}");
            println!("EnableTransparency: {:?}", trans);
            if win_ver.uses_xaml_taskbar() {
                match send_command(pid, TapCommand::Ping) {
                    Ok(p) => println!("TAP Status: {}", p.trim()),
                    Err(e) => println!("TAP Status: 未连接 ({e})"),
                }
            } else {
                println!("TAP Status: 已跳过 (Win10 原生 DWM 任务栏，无需注入)");
            }
            Ok(())
        }
        "--dump" => {
            let win_ver = detect_windows_version();
            if !win_ver.uses_xaml_taskbar() {
                println!(
                    "OS: {} — Windows 10 使用原生 Win32/DWM 任务栏，无 XAML BackgroundFill 节点，无需注入 TAP。",
                    win_ver.label()
                );
                return Ok(());
            }
            let pid = find_taskbar_explorer_pid().ok_or("未找到 Shell_TrayWnd (explorer.exe)")?;
            let pong = ensure_injected(pid)?;
            println!("PING: {}", pong.trim());
            let dump = send_command(pid, TapCommand::Dump)?;
            println!("{dump}");
            Ok(())
        }
        "--apply" => {
            let win_ver = detect_windows_version();
            let mode_str = args.get(1).map(|s| s.as_str()).unwrap_or("acrylic");
            let mode = match mode_str {
                "clear" => AppearanceMode::Clear,
                "acrylic" => AppearanceMode::Acrylic,
                "blur" => AppearanceMode::Blur,
                "opaque" => AppearanceMode::Opaque,
                "normal" => AppearanceMode::Normal,
                other => return Err(format!("未知模式: {other}")),
            };
            let color = args.get(2).map(|s| s.as_str()).unwrap_or("#01000000");
            ensure_system_transparency();
            let cfg = Config::load_or_create();
            let light = is_system_light_theme();
            let blur_strength = args
                .get(3)
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(cfg.blur_strength);
            let pid = find_taskbar_explorer_pid().ok_or("未找到 Shell_TrayWnd (explorer.exe)")?;
            if win_ver.uses_xaml_taskbar() {
                let pong = ensure_injected(pid)?;
                println!("TAP: {}", pong.trim());
            }
            for tb in enumerate_taskbars() {
                apply_accent(tb.hwnd, mode, color, light, blur_strength);
            }
            if win_ver.uses_xaml_taskbar() {
                let bg_mode = if mode.hides_xaml_background() {
                    TapBgMode::Hide
                } else {
                    TapBgMode::Normal
                };
                let resp = send_command(
                    pid,
                    TapCommand::Set {
                        bg_mode,
                        hide_line: mode.hides_xaml_background(),
                        argb: 0,
                        luminosity_pct: 0,
                        duration_ms: 0,
                    },
                )?;
                println!("APPLY ({mode:?}, blur={blur_strength}%): {}", resp.trim());
            } else {
                println!(
                    "APPLY (Win10 Pure DWM, {mode:?}, blur={blur_strength}%): OK"
                );
            }
            Ok(())
        }
        "--restore" => {
            let win_ver = detect_windows_version();
            let light = is_system_light_theme();
            for tb in enumerate_taskbars() {
                apply_accent(tb.hwnd, AppearanceMode::Normal, "#00000000", light, 40);
            }
            if win_ver.uses_xaml_taskbar() {
                if let Some(pid) = find_taskbar_explorer_pid() {
                    if let Ok(resp) = send_command(pid, TapCommand::Restore) {
                        println!("RESTORE: {}", resp.trim());
                    }
                }
            }
            println!("任务栏已还原。");
            Ok(())
        }
        "--autostart-on" => {
            set_auto_start(true)?;
            println!("已开启 GlassBar 开机自启。");
            Ok(())
        }
        "--autostart-off" => {
            set_auto_start(false)?;
            println!("已关闭 GlassBar 开机自启。");
            Ok(())
        }
        "--layout" => {
            let cfg = Config::load_or_create();
            let taskbars = enumerate_taskbars();
            for (idx, tb) in taskbars.iter().enumerate() {
                let st = inspect_monitor_windows(tb.monitor, true);
                let raw_threshold = cfg.tiled.coverage_threshold.clamp(0.50, 1.0);
                let effective_threshold = if raw_threshold >= 0.999 {
                    0.995
                } else {
                    raw_threshold
                };
                let active_rule = if cfg.maximized.enabled && st.has_maximized {
                    "maximized"
                } else if cfg.tiled.enabled && st.tiled_coverage >= effective_threshold {
                    "tiled"
                } else {
                    "desktop"
                };
                println!(
                    "Monitor {}: maximized={} tiled_coverage={:.1}% (threshold={:.0}%, windows={}) -> active_rule={}",
                    idx + 1,
                    st.has_maximized,
                    st.tiled_coverage * 100.0,
                    raw_threshold * 100.0,
                    st.visible_window_count,
                    active_rule
                );
            }
            Ok(())
        }
        "--bench-scan" => {
            let iters: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(500);
            let taskbars = enumerate_taskbars();
            let mon = taskbars.first().ok_or("未找到任务栏")?.monitor;
            let t0 = std::time::Instant::now();
            let mut last_cov = 0.0f32;
            for _ in 0..iters {
                let st = inspect_monitor_windows(mon, true);
                last_cov = st.tiled_coverage;
            }
            let elapsed = t0.elapsed();
            let avg_us = (elapsed.as_secs_f64() * 1_000_000.0) / (iters as f64);
            println!(
                "BENCH_SCAN: {} iters in {:.2}ms (avg {:.1} us/scan, last_cov={:.1}%)",
                iters,
                elapsed.as_secs_f64() * 1000.0,
                avg_us,
                last_cov * 100.0
            );
            Ok(())
        }
        "--help" | "-h" => {
            println!("GlassBar - Windows 11 原生 Rust 任务栏透明工具");
            println!("用法:");
            println!("  glassbar.exe                  后台托盘运行");
            println!("  glassbar.exe --status         查看 Explorer PID、系统透明开关与 TAP 状态");
            println!("  glassbar.exe --layout         检测当前各显示器最大化/分屏拼满覆盖率");
            println!("  glassbar.exe --dump           注入并导出任务栏 XAML 视觉树匹配详情");
            println!("  glassbar.exe --apply [clear|acrylic|blur|opaque|normal] [#AARRGGBB]");
            println!("  glassbar.exe --restore        立即还原任务栏为系统默认样式");
            println!("  glassbar.exe --autostart-on   开启开机自启");
            println!("  glassbar.exe --autostart-off  关闭开机自启");
            Ok(())
        }
        other => Err(format!("未知参数: {other} (使用 --help 查看用法)")),
    }
}
