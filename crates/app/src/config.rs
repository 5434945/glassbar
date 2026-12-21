use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppearanceMode {
    Clear,
    Acrylic,
    Blur,
    Opaque,
    Normal,
}

impl AppearanceMode {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Clear => "全透明 (Clear)",
            Self::Acrylic => "亚克力 (Acrylic)",
            Self::Blur => "毛玻璃模糊 (Blur)",
            Self::Opaque => "纯色 (Opaque)",
            Self::Normal => "系统默认 (Normal)",
        }
    }

    pub fn hides_xaml_background(self) -> bool {
        !matches!(self, Self::Normal)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleConfig {
    pub mode: AppearanceMode,
    /// Color in `#AARRGGBB` hex format (e.g. `#00000000` for clear, `#20000000` for light dark acrylic).
    pub color: String,
    pub hide_line: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaximizedRuleConfig {
    /// When `false`, maximized windows follow `desktop` style (taskbar stays transparent).
    pub enabled: bool,
    pub mode: AppearanceMode,
    pub color: String,
    pub hide_line: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TiledRuleConfig {
    /// When `false`, tiled/split-screen windows follow `desktop` style.
    pub enabled: bool,
    pub mode: AppearanceMode,
    pub color: String,
    pub hide_line: bool,
    /// Minimum fraction of the monitor work area covered by visible windows (0.50..=1.00, default 1.00 = 100%).
    #[serde(default = "default_coverage_threshold")]
    pub coverage_threshold: f32,
}

fn default_coverage_threshold() -> f32 {
    1.0
}

impl Default for TiledRuleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: AppearanceMode::Normal,
            color: "#00000000".to_string(),
            hide_line: false,
            coverage_threshold: default_coverage_threshold(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnimationPreset {
    /// Apple-style smooth transition (enter 220ms / exit 280ms, cubic-bezier(0.25, 1, 0.5, 1)).
    #[default]
    Apple,
    /// ProMotion-inspired snappy transition (enter 140ms / exit 180ms).
    Snappy,
    /// Gentle relaxed transition (enter 320ms / exit 420ms).
    Gentle,
    /// Disable transitions (0ms instant switch).
    Off,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnimationConfig {
    /// Enable smooth Apple-style taskbar transitions (default true).
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Speed preset: "apple" | "snappy" | "gentle" | "off" (default "apple").
    #[serde(default)]
    pub preset: AnimationPreset,
    /// Optional custom enter duration in ms (desktop -> maximized/tiled/solid). 0 = use preset.
    #[serde(default)]
    pub enter_ms: u16,
    /// Optional custom exit duration in ms (returning to clearer desktop state). 0 = use preset.
    #[serde(default)]
    pub exit_ms: u16,
}

fn default_true() -> bool {
    true
}

impl Default for AnimationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            preset: AnimationPreset::Apple,
            enter_ms: 0,
            exit_ms: 0,
        }
    }
}

impl AnimationConfig {
    /// Returns `(enter_ms, exit_ms)` clamped to safe bounds (`0..=1200`).
    pub fn effective_durations(&self) -> (u16, u16) {
        if !self.enabled || self.preset == AnimationPreset::Off {
            return (0, 0);
        }
        let (def_enter, def_exit) = match self.preset {
            AnimationPreset::Apple => (220u16, 280u16),
            AnimationPreset::Snappy => (140u16, 180u16),
            AnimationPreset::Gentle => (320u16, 420u16),
            AnimationPreset::Off => (0u16, 0u16),
        };
        let enter = if self.enter_ms > 0 {
            self.enter_ms.min(1200)
        } else {
            def_enter
        };
        let exit = if self.exit_ms > 0 {
            self.exit_ms.min(1200)
        } else {
            def_exit
        };
        (enter, exit)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub desktop: RuleConfig,
    pub maximized: MaximizedRuleConfig,
    #[serde(default)]
    pub tiled: TiledRuleConfig,
    /// Apple-style transition animation settings (configured in `config.toml`).
    #[serde(default)]
    pub animation: AnimationConfig,
    /// Blur / frosted glass intensity (0..=100, default 40).
    /// - 0..=20: Light DWM blur-behind (vivid wallpaper colors)
    /// - 21..=100: Deep frosted acrylic blur with smoothly scaled frost opacity
    #[serde(default = "default_blur_strength")]
    pub blur_strength: u8,
    /// Automatically keep Windows `EnableTransparency = 1` if remote tools (e.g. UU远程) disable it.
    pub guard_transparency: bool,
}

fn default_blur_strength() -> u8 {
    40
}

impl Default for Config {
    fn default() -> Self {
        Self {
            desktop: RuleConfig {
                mode: AppearanceMode::Clear,
                color: "#00000000".to_string(),
                hide_line: true,
            },
            maximized: MaximizedRuleConfig {
                enabled: false,
                mode: AppearanceMode::Normal,
                color: "#00000000".to_string(),
                hide_line: false,
            },
            tiled: TiledRuleConfig::default(),
            animation: AnimationConfig::default(),
            blur_strength: default_blur_strength(),
            guard_transparency: true,
        }
    }
}

impl Config {
    pub fn config_path() -> PathBuf {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                return dir.join("config.toml");
            }
        }
        PathBuf::from("config.toml")
    }

    /// Loads `config.toml` strictly.
    /// - `Ok(Some(cfg))`: parsed successfully
    /// - `Ok(None)`: file does not exist
    /// - `Err(msg)`: file exists but is unreadable or has a syntax/type error (with line info)
    pub fn try_load() -> Result<Option<Self>, String> {
        let path = Self::config_path();
        let raw = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("无法读取 config.toml: {e}")),
        };
        toml::from_str::<Config>(&raw)
            .map(Some)
            .map_err(|e| summarize_toml_error(&e.to_string()))
    }

    /// Loads config for startup / CLI use.
    /// Creates a default file ONLY when none exists; a broken file is never overwritten.
    pub fn load_or_create() -> Self {
        match Self::try_load() {
            Ok(Some(cfg)) => cfg,
            Ok(None) => {
                let cfg = Self::default();
                let _ = cfg.save();
                cfg
            }
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        let body = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        let header = "# GlassBar 配置文件 (Windows 10/11 原生 Rust 任务栏透明工具)\n\
                      # mode 可选: \"clear\" | \"acrylic\" | \"blur\" | \"opaque\" | \"normal\"\n\
                      # color 格式: \"#AARRGGBB\" (例如 \"#00000000\" 全透, \"#30000000\" 浅黑半透)\n\
                      # animation.preset 可选: \"apple\" (苹果丝滑 220/280ms) | \"snappy\" (140/180ms) | \"gentle\" (320/420ms) | \"off\"\n\n";
        fs::write(&path, format!("{header}{body}")).map_err(|e| e.to_string())
    }
}

/// Condenses a multi-line `toml` error into one short line fit for a tray balloon,
/// e.g. `TOML parse error at line 9, column 8: invalid string`.
fn summarize_toml_error(full: &str) -> String {
    let mut lines = full.lines().map(str::trim).filter(|l| !l.is_empty());
    let head = lines.next().unwrap_or("config.toml 解析失败").to_string();
    let detail = full
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && !l.starts_with('|') && !l.contains(" | "))
        .unwrap_or("");
    let mut msg = if detail.is_empty() || detail == head {
        head
    } else {
        format!("{head}: {detail}")
    };
    if msg.chars().count() > 240 {
        msg = msg.chars().take(240).collect();
    }
    msg
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn broken_toml_yields_short_line_numbered_error() {
        let broken = "blur_strength = 20\nguard_transparency = true\n[desktop]\nmode = \"blur\n";
        let err = toml::from_str::<Config>(broken).unwrap_err();
        let msg = summarize_toml_error(&err.to_string());
        assert!(msg.contains("line 4"), "msg={msg}");
        assert!(!msg.contains('\n'));
        assert!(msg.chars().count() <= 240);
    }

    #[test]
    fn default_config_roundtrips_and_animation_defaults_to_apple() {
        let cfg = Config::default();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.animation.effective_durations(), (220, 280));
        // Old config files without [animation] still load
        let legacy = text.split("[animation]").next().unwrap();
        assert!(toml::from_str::<Config>(legacy).is_ok());
    }
}

/// Parses `#AARRGGBB` (or `#RRGGBB`) into `(a, r, g, b)`.
pub fn parse_hex_argb(hex: &str) -> (u8, u8, u8, u8) {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 8 {
        let a = u8::from_str_radix(&s[0..2], 16).unwrap_or(0);
        let r = u8::from_str_radix(&s[2..4], 16).unwrap_or(0);
        let g = u8::from_str_radix(&s[4..6], 16).unwrap_or(0);
        let b = u8::from_str_radix(&s[6..8], 16).unwrap_or(0);
        (a, r, g, b)
    } else if s.len() == 6 {
        let r = u8::from_str_radix(&s[0..2], 16).unwrap_or(0);
        let g = u8::from_str_radix(&s[2..4], 16).unwrap_or(0);
        let b = u8::from_str_radix(&s[4..6], 16).unwrap_or(0);
        (0xFF, r, g, b)
    } else {
        (0, 0, 0, 0)
    }
}

/// Resolves `(effective_mode, 0xAABBGGRR)` for `SetWindowCompositionAttribute`.
/// For `Blur` and `Acrylic`, maps `blur_strength` (0..=100) smoothly across visually-verified
/// DWM blur & frosted-acrylic levels (never turning black on Win11 26H2).
pub fn resolve_dwm_policy(
    hex: &str,
    mode: AppearanceMode,
    light_theme: bool,
    blur_strength: u8,
) -> (AppearanceMode, u32) {
    let (a, r, g, b) = parse_hex_argb(hex);
    let is_default_zero = a <= 1 && r == 0 && g == 0 && b == 0;
    let s = blur_strength.min(100);

    let (eff_mode, ea, er, eg, eb) = match mode {
        AppearanceMode::Normal => (AppearanceMode::Normal, 0, 0, 0, 0),
        AppearanceMode::Clear => (AppearanceMode::Clear, a, r, g, b),
        AppearanceMode::Blur => {
            if s <= 20 {
                // Light pure DWM blur-behind (preserves vivid wallpaper hues)
                (AppearanceMode::Blur, 0, 0, 0, 0)
            } else {
                // Smoothly scale deep frosted blur alpha from 0x01 (at 21..=40) up to 0x8C (at 100)
                let frost_a: u8 = if s <= 40 {
                    // 21..=40: ultra-clear deep blur (0x01 -> 0x08)
                    (1 + ((s as u32 - 21) * 7) / 19) as u8
                } else {
                    // 41..=100: standard -> heavy -> ultra frosted (0x0A -> 0x8C)
                    (10 + ((s as u32 - 40) * 130) / 60) as u8
                };
                let (tr, tg, tb) = if is_default_zero {
                    if light_theme {
                        (0xFF, 0xFF, 0xFF)
                    } else {
                        (0x20, 0x20, 0x24)
                    }
                } else {
                    (r, g, b)
                };
                (AppearanceMode::Acrylic, frost_a.max(1), tr, tg, tb)
            }
        }
        AppearanceMode::Acrylic => {
            let (tr, tg, tb) = if is_default_zero {
                if light_theme {
                    (0xFF, 0xFF, 0xFF)
                } else {
                    (0x20, 0x20, 0x24)
                }
            } else {
                (r, g, b)
            };
            let frost_a: u8 = if is_default_zero {
                // Map 0..=100 smoothly from airy glass (0x08) to deep frost (0x90)
                (8 + ((s as u32) * 136) / 100) as u8
            } else {
                a.max(1)
            };
            (AppearanceMode::Acrylic, frost_a, tr, tg, tb)
        }
        AppearanceMode::Opaque => {
            if is_default_zero {
                if light_theme {
                    (AppearanceMode::Opaque, 0xFF, 0xF3, 0xF3, 0xF3)
                } else {
                    (AppearanceMode::Opaque, 0xFF, 0x20, 0x20, 0x20)
                }
            } else {
                (AppearanceMode::Opaque, 0xFF, r, g, b)
            }
        }
    };

    let abgr = ((ea as u32) << 24) | ((eb as u32) << 16) | ((eg as u32) << 8) | (er as u32);
    (eff_mode, abgr)
}
