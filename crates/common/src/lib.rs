//! Shared constants and IPC protocol between `glassbar` (controller) and `glassbar_tap` (Explorer TAP DLL).

/// Unique CLSID for GlassBar's XAML Diagnostics TAP COM class:
/// `{8F4A2B1C-6D3E-4F90-9A12-47C5E8D0B319}`
pub const TAP_CLSID_DATA1: u32 = 0x8F4A_2B1C;
pub const TAP_CLSID_DATA2: u16 = 0x6D3E;
pub const TAP_CLSID_DATA3: u16 = 0x4F90;
pub const TAP_CLSID_DATA4: [u8; 8] = [0x9A, 0x12, 0x47, 0xC5, 0xE8, 0xD0, 0xB3, 0x19];

/// Named pipe path for communicating with the TAP DLL loaded inside a given `explorer.exe` PID.
pub fn pipe_name_for_pid(explorer_pid: u32) -> String {
    format!(r"\\.\pipe\glassbar-tap-{}", explorer_pid)
}

/// How `glassbar_tap.dll` configures `Rectangle#BackgroundFill` on the XAML UI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TapBgMode {
    /// Restore Windows' original `BackgroundFill.Fill` brush and make visible.
    #[default]
    Normal = 0,
    /// Hide `BackgroundFill` (`Opacity = 0`, `Visibility = Collapsed`) — for Clear / Opaque.
    Hide = 1,
    /// Keep `BackgroundFill` visible and apply a native WinRT `AcrylicBrush(HostBackdrop)`.
    Acrylic = 2,
}

impl TapBgMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Hide,
            2 => Self::Acrylic,
            _ => Self::Normal,
        }
    }
}

/// Text-based single-line commands sent from `glassbar.exe` to `glassbar_tap.dll`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapCommand {
    /// Health check -> replies `PONG ...`
    Ping,
    /// Apply XAML taskbar background & top-border state:
    /// - `bg_mode`: `Normal`, `Hide`, or `Acrylic` (native Win11 XAML HostBackdrop AcrylicBrush)
    /// - `hide_line`: hide `BackgroundStroke` (1px top divider line)
    /// - `argb`: `#AARRGGBB` tint color (used by `Acrylic`; `A` maps to `TintOpacity`)
    /// - `luminosity_pct`: `0..=100` mapped to `IAcrylicBrush2::TintLuminosityOpacity`
    /// - `duration_ms`: `0` for immediate apply, or `> 0` for Apple-eased smooth opacity transition
    Set {
        bg_mode: TapBgMode,
        hide_line: bool,
        argb: u32,
        luminosity_pct: u8,
        duration_ms: u16,
    },
    /// Restore all modified XAML elements to original Windows defaults
    Restore,
    /// Diagnostic dump of matched taskbar XAML elements
    Dump,
}

impl TapCommand {
    pub fn encode(self) -> String {
        match self {
            TapCommand::Ping => "PING\n".to_string(),
            TapCommand::Set {
                bg_mode,
                hide_line,
                argb,
                luminosity_pct,
                duration_ms,
            } => {
                format!(
                    "SET {} {} {:08X} {} {}\n",
                    bg_mode as u8,
                    u8::from(hide_line),
                    argb,
                    luminosity_pct.min(100),
                    duration_ms
                )
            }
            TapCommand::Restore => "RESTORE\n".to_string(),
            TapCommand::Dump => "DUMP\n".to_string(),
        }
    }

    pub fn decode(line: &str) -> Option<Self> {
        let mut parts = line.trim().split_whitespace();
        match parts.next()? {
            "PING" => Some(TapCommand::Ping),
            "RESTORE" => Some(TapCommand::Restore),
            "DUMP" => Some(TapCommand::Dump),
            "SET" => {
                let bg_raw = parts.next()?.parse::<u8>().ok()?;
                let hide_line = parts.next()? != "0";
                let argb = parts
                    .next()
                    .and_then(|s| u32::from_str_radix(s, 16).ok())
                    .unwrap_or(0x28F5F8FF);
                let luminosity_pct = parts
                    .next()
                    .and_then(|s| s.parse::<u8>().ok())
                    .unwrap_or(28)
                    .min(100);
                let duration_ms = parts
                    .next()
                    .and_then(|s| s.parse::<u16>().ok())
                    .unwrap_or(0)
                    .min(2000);
                Some(TapCommand::Set {
                    bg_mode: TapBgMode::from_u8(bg_raw),
                    hide_line,
                    argb,
                    luminosity_pct,
                    duration_ms,
                })
            }
            _ => None,
        }
    }
}

/// Apple-style Ease-Out curve: exact `cubic-bezier(0.25, 1.0, 0.50, 1.0)`.
/// Delivers instant initial response (~68% progress in first 25% of duration, ~90% at 50%)
/// followed by a silky, critically-damped landing with zero overshoot.
#[inline]
pub fn apple_ease_out(t: f64) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    const X1: f64 = 0.25;
    const Y1: f64 = 1.0;
    const X2: f64 = 0.50;
    const Y2: f64 = 1.0;

    // Solve B_x(u) = t via 5 Newton-Raphson iterations (accurate to < 1e-7)
    let mut u = t;
    for _ in 0..5 {
        let inv = 1.0 - u;
        let x = 3.0 * inv * inv * u * X1 + 3.0 * inv * u * u * X2 + u * u * u;
        let dx = 3.0 * inv * inv * X1
            + 6.0 * inv * u * (X2 - X1)
            + 3.0 * u * u * (1.0 - X2);
        if dx.abs() < 1e-7 {
            break;
        }
        u = (u - (x - t) / dx).clamp(0.0, 1.0);
    }
    let inv = 1.0 - u;
    (3.0 * inv * inv * u * Y1 + 3.0 * inv * u * u * Y2 + u * u * u).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_ease_out_is_monotonic_and_fast_out_slow_in() {
        assert_eq!(apple_ease_out(0.0), 0.0);
        assert_eq!(apple_ease_out(1.0), 1.0);
        let q1 = apple_ease_out(0.25);
        let mid = apple_ease_out(0.5);
        let q3 = apple_ease_out(0.75);
        assert!(q1 > 0.60 && q1 < 0.80, "q1={q1}");
        assert!(mid > 0.85 && mid < 0.96, "mid={mid}");
        assert!(q3 > 0.96 && q3 < 1.0, "q3={q3}");
        assert!(q1 < mid && mid < q3);
    }

    #[test]
    fn tap_command_roundtrips_with_and_without_duration() {
        let cmd = TapCommand::Set {
            bg_mode: TapBgMode::Hide,
            hide_line: true,
            argb: 0,
            luminosity_pct: 0,
            duration_ms: 280,
        };
        assert_eq!(TapCommand::decode(&cmd.encode()), Some(cmd));
        // Backward-compatible 4-arg format defaults duration_ms to 0
        assert_eq!(
            TapCommand::decode("SET 1 1 00000000 0"),
            Some(TapCommand::Set {
                bg_mode: TapBgMode::Hide,
                hide_line: true,
                argb: 0,
                luminosity_pct: 0,
                duration_ms: 0,
            })
        );
    }
}
