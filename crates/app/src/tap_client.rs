//! Injects `glassbar_tap.dll` into `explorer.exe` via Windows' `InitializeXamlDiagnosticsEx`
//! and communicates with it over a per-PID Named Pipe.

use std::path::PathBuf;
use std::ptr;
use std::time::{Duration, Instant};

use glassbar_common::{
    pipe_name_for_pid, TapCommand, TAP_CLSID_DATA1, TAP_CLSID_DATA2, TAP_CLSID_DATA3,
    TAP_CLSID_DATA4,
};
use windows_sys::core::{GUID, HRESULT, PCWSTR};
use windows_sys::Win32::Foundation::{CloseHandle, FreeLibrary, FALSE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Pipes::{PeekNamedPipe, WaitNamedPipeW};

use crate::dwm::wide;

const TAP_CLSID: GUID = GUID {
    data1: TAP_CLSID_DATA1,
    data2: TAP_CLSID_DATA2,
    data3: TAP_CLSID_DATA3,
    data4: TAP_CLSID_DATA4,
};

type PfnInitializeXamlDiagnosticsEx = unsafe extern "system" fn(
    end_point_name: PCWSTR,
    pid: u32,
    wsz_dll_xaml_diagnostics: PCWSTR,
    wsz_tap_dll_name: PCWSTR,
    tap_clsid: GUID,
    wsz_initialization_data: PCWSTR,
) -> HRESULT;

pub fn tap_dll_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| "cannot resolve exe directory".to_string())?;
    let dll = dir.join("glassbar_tap.dll");
    if dll.exists() {
        return Ok(dll);
    }
    Err(format!("未找到 glassbar_tap.dll: {}", dll.display()))
}

/// Sends a single command over the per-PID named pipe and returns the response string.
///
/// Never blocks indefinitely: the reply is polled with `PeekNamedPipe` against a deadline
/// (600ms for normal commands, 3s for `DUMP`), so a hung Explorer UI thread can no longer
/// freeze the tray message loop.
pub fn send_command(explorer_pid: u32, cmd: TapCommand) -> Result<String, String> {
    let pipe_path = pipe_name_for_pid(explorer_pid);
    let wpipe = wide(&pipe_path);
    let timeout_ms: u64 = match cmd {
        TapCommand::Dump => 3000,
        _ => 600,
    };

    unsafe {
        let _ = WaitNamedPipeW(wpipe.as_ptr(), 300);
        let handle = CreateFileW(
            wpipe.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            0,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(format!(
                "pipe connect failed (err={})",
                windows_sys::Win32::Foundation::GetLastError()
            ));
        }

        let payload = cmd.encode();
        let mut written = 0u32;
        let ok_w = WriteFile(
            handle,
            payload.as_ptr(),
            payload.len() as u32,
            &mut written,
            ptr::null_mut(),
        );
        if ok_w == FALSE {
            let err = windows_sys::Win32::Foundation::GetLastError();
            CloseHandle(handle);
            return Err(format!("pipe write failed (err={err})"));
        }

        let mut resp = Vec::new();
        let mut buf = [0u8; 4096];
        let start = Instant::now();
        let deadline = start + Duration::from_millis(timeout_ms);
        let mut timed_out = false;
        loop {
            let mut avail: u32 = 0;
            let ok_peek = PeekNamedPipe(
                handle,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut avail,
                ptr::null_mut(),
            );
            if ok_peek == FALSE {
                // Server closed its end after writing the full reply -> done.
                break;
            }
            if avail > 0 {
                let to_read = avail.min(buf.len() as u32);
                let mut read_n = 0u32;
                let ok_r = ReadFile(handle, buf.as_mut_ptr(), to_read, &mut read_n, ptr::null_mut());
                if ok_r == FALSE || read_n == 0 {
                    break;
                }
                resp.extend_from_slice(&buf[..read_n as usize]);
                if resp.len() >= 65536 {
                    break;
                }
                continue;
            }
            let now = Instant::now();
            if now >= deadline {
                timed_out = true;
                break;
            }
            // Spin-yield for the first ~3ms (typical reply < 1ms), then back off to 1ms sleeps.
            if now.duration_since(start) < Duration::from_millis(3) {
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        CloseHandle(handle);
        if timed_out && resp.is_empty() {
            return Err(format!("pipe reply timeout ({timeout_ms}ms)"));
        }
        Ok(String::from_utf8_lossy(&resp).to_string())
    }
}

/// Ensures `glassbar_tap.dll` is injected and responding in `explorer_pid`.
pub fn ensure_injected(explorer_pid: u32) -> Result<String, String> {
    // Fast path: already loaded and pipe alive!
    if let Ok(pong) = send_command(explorer_pid, TapCommand::Ping) {
        return Ok(pong);
    }

    let dll_path = tap_dll_path()?;
    let w_dll_path = wide(&dll_path.to_string_lossy());
    let w_xaml_dll = wide("Windows.UI.Xaml.dll");

    unsafe {
        let hmod = LoadLibraryW(w_xaml_dll.as_ptr());
        if hmod.is_null() {
            return Err(format!(
                "LoadLibraryW(Windows.UI.Xaml.dll) failed (err={})",
                windows_sys::Win32::Foundation::GetLastError()
            ));
        }

        let proc = match GetProcAddress(hmod, c"InitializeXamlDiagnosticsEx".as_ptr() as *const u8)
        {
            Some(p) => p,
            None => {
                FreeLibrary(hmod);
                return Err("GetProcAddress(InitializeXamlDiagnosticsEx) failed".to_string());
            }
        };
        let init_fn: PfnInitializeXamlDiagnosticsEx = std::mem::transmute(proc);

        let w_init_data = wide("glassbar");
        let mut last_hr: HRESULT = -1;
        let mut injected = false;

        // Try VisualDiagConnection1..=16 so we coexist cleanly if another TAP occupied slot 1.
        for idx in 1..=16 {
            let endpoint = wide(&format!("VisualDiagConnection{idx}"));
            let hr = init_fn(
                endpoint.as_ptr(),
                explorer_pid,
                ptr::null(),
                w_dll_path.as_ptr(),
                TAP_CLSID,
                w_init_data.as_ptr(),
            );
            if hr >= 0 {
                injected = true;
                break;
            }
            last_hr = hr;
        }

        // Unload Windows.UI.Xaml.dll from glassbar.exe immediately after injection to keep RAM minimal.
        FreeLibrary(hmod);

        if !injected {
            return Err(format!(
                "InitializeXamlDiagnosticsEx failed on all slots (last hr=0x{:08X})",
                last_hr as u32
            ));
        }
    }

    // Wait up to 2.5 seconds for TAP's named pipe & initial visual tree replay to come online.
    let deadline = Instant::now() + Duration::from_millis(2500);
    while Instant::now() < deadline {
        if let Ok(pong) = send_command(explorer_pid, TapCommand::Ping) {
            return Ok(pong);
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    Err("TAP DLL 已注入，但等待命名管道响应超时".to_string())
}
