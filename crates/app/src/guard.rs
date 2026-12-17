//! Registry helpers for:
//! 1. Guarding Windows `EnableTransparency = 1` (preventing remote tools like UU远程 from breaking transparency).
//! 2. Managing Windows startup entry (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\GlassBar`).

use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LPARAM, WPARAM};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegNotifyChangeKeyValue, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, KEY_SET_VALUE,
    REG_DWORD, REG_NOTIFY_CHANGE_LAST_SET, REG_SZ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

use crate::dwm::wide;

const PERSONALIZE_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const AUTO_START_VALUE_NAME: &str = "GlassBar";

/// Reads `SystemUsesLightTheme` (`true` = Light taskbar, `false` = Dark taskbar).
pub fn is_system_light_theme() -> bool {
    unsafe {
        let sub = wide(PERSONALIZE_SUBKEY);
        let mut hkey: HKEY = ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != ERROR_SUCCESS {
            return false;
        }
        let val_name = wide("SystemUsesLightTheme");
        let mut data: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let mut ty: u32 = 0;
        let res = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            ptr::null(),
            &mut ty,
            (&mut data as *mut u32) as *mut u8,
            &mut size,
        );
        RegCloseKey(hkey);
        res == ERROR_SUCCESS && ty == REG_DWORD && data != 0
    }
}

/// Reads `EnableTransparency` (returns `Some(true)` if 1, `Some(false)` if 0).
pub fn read_system_transparency() -> Option<bool> {
    unsafe {
        let sub = wide(PERSONALIZE_SUBKEY);
        let mut hkey: HKEY = ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != ERROR_SUCCESS {
            return None;
        }
        let val_name = wide("EnableTransparency");
        let mut data: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let mut ty: u32 = 0;
        let res = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            ptr::null(),
            &mut ty,
            (&mut data as *mut u32) as *mut u8,
            &mut size,
        );
        RegCloseKey(hkey);
        if res == ERROR_SUCCESS && ty == REG_DWORD {
            Some(data != 0)
        } else {
            None
        }
    }
}

/// Ensures `EnableTransparency = 1` and notifies Windows shell if it was flipped from 0 -> 1.
/// Returns `true` if a repair was actually performed.
pub fn ensure_system_transparency() -> bool {
    if read_system_transparency() == Some(true) {
        return false;
    }

    unsafe {
        let sub = wide(PERSONALIZE_SUBKEY);
        let mut hkey: HKEY = ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_SET_VALUE, &mut hkey)
            != ERROR_SUCCESS
        {
            return false;
        }
        let val_name = wide("EnableTransparency");
        let one: u32 = 1;
        let res = RegSetValueExW(
            hkey,
            val_name.as_ptr(),
            0,
            REG_DWORD,
            (&one as *const u32) as *const u8,
            std::mem::size_of::<u32>() as u32,
        );
        RegCloseKey(hkey);

        if res == ERROR_SUCCESS {
            let param = wide("ImmersiveColorSet");
            let mut _result = 0usize;
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0 as WPARAM,
                param.as_ptr() as LPARAM,
                SMTO_ABORTIFHUNG,
                1000,
                &mut _result,
            );
            return true;
        }
    }
    false
}

/// Spawns a zero-CPU-overhead registry watcher thread using `RegNotifyChangeKeyValue`.
/// Whenever `Personalize` changes and `guard_enabled` is true, repairs `EnableTransparency`
/// and invokes `on_repaired` so the controller re-applies taskbar styles.
pub fn spawn_transparency_guard(
    guard_enabled: Arc<AtomicBool>,
    on_repaired: impl Fn() + Send + 'static,
) {
    std::thread::spawn(move || {
        let sub = wide(PERSONALIZE_SUBKEY);
        loop {
            let mut hkey: HKEY = ptr::null_mut();
            let open_res = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    sub.as_ptr(),
                    0,
                    KEY_NOTIFY | KEY_READ,
                    &mut hkey,
                )
            };
            if open_res != ERROR_SUCCESS {
                std::thread::sleep(std::time::Duration::from_secs(5));
                continue;
            }

            // Blocks kernel-side with 0% CPU until any value in Personalize changes.
            let wait_res = unsafe {
                RegNotifyChangeKeyValue(
                    hkey,
                    0,
                    REG_NOTIFY_CHANGE_LAST_SET,
                    ptr::null_mut(),
                    0,
                )
            };
            unsafe { RegCloseKey(hkey) };

            if wait_res != ERROR_SUCCESS {
                std::thread::sleep(std::time::Duration::from_secs(2));
                continue;
            }

            if guard_enabled.load(Ordering::Relaxed) {
                // Small delay to avoid racing with the app that toggled it
                std::thread::sleep(std::time::Duration::from_millis(150));
                if ensure_system_transparency() {
                    on_repaired();
                }
            }
        }
    });
}

pub fn is_auto_start_enabled() -> bool {
    unsafe {
        let sub = wide(RUN_SUBKEY);
        let mut hkey: HKEY = ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != ERROR_SUCCESS {
            return false;
        }
        let val = wide(AUTO_START_VALUE_NAME);
        let mut ty = 0u32;
        let mut size = 0u32;
        let res = RegQueryValueExW(
            hkey,
            val.as_ptr(),
            ptr::null(),
            &mut ty,
            ptr::null_mut(),
            &mut size,
        );
        RegCloseKey(hkey);
        res == ERROR_SUCCESS && ty == REG_SZ && size > 0
    }
}

pub fn set_auto_start(enable: bool) -> Result<(), String> {
    unsafe {
        let sub = wide(RUN_SUBKEY);
        let mut hkey: HKEY = ptr::null_mut();
        let res = RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_SET_VALUE, &mut hkey);
        if res != ERROR_SUCCESS {
            return Err(format!("RegOpenKeyExW failed: {res}"));
        }
        let val = wide(AUTO_START_VALUE_NAME);
        let op_res = if enable {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let quoted = format!("\"{}\"", exe.display());
            let wdata = wide(&quoted);
            RegSetValueExW(
                hkey,
                val.as_ptr(),
                0,
                REG_SZ,
                wdata.as_ptr() as *const u8,
                (wdata.len() * std::mem::size_of::<u16>()) as u32,
            )
        } else {
            RegDeleteValueW(hkey, val.as_ptr())
        };
        RegCloseKey(hkey);

        if op_res == ERROR_SUCCESS || (!enable && op_res == 2 /* ERROR_FILE_NOT_FOUND */) {
            Ok(())
        } else {
            Err(format!("RegSet/Delete failed: {op_res}"))
        }
    }
}
