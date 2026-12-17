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
    Set {
        bg_mode: TapBgMode,
        hide_line: bool,
        argb: u32,
        luminosity_pct: u8,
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
            } => {
                format!(
                    "SET {} {} {:08X} {}\n",
                    bg_mode as u8,
                    u8::from(hide_line),
                    argb,
                    luminosity_pct.min(100)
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
                Some(TapCommand::Set {
                    bg_mode: TapBgMode::from_u8(bg_raw),
                    hide_line,
                    argb,
                    luminosity_pct,
                })
            }
            _ => None,
        }
    }
}
