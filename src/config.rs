use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GuardPreset {
    /// Balanced universal profile for WOLED & QD-OLED (default, ideal for LG 27GR95QE)
    WoledBalanced,
    /// Stronger near-black toe lift + faster anti-blob pulse for stubborn grey menu crush
    WoledStrong,
    /// Lighter near-black lift tuned for QD-OLED panels
    QdoledSubtle,
    /// User-defined manual parameters
    Custom,
}

impl GuardPreset {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::WoledBalanced => "woled-balanced",
            Self::WoledStrong => "woled-strong",
            Self::QdoledSubtle => "qdoled-subtle",
            Self::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct IccGuardConfig {
    /// Enable Microsoft MHC2 + VCGT ICC Near-Black Crush Guard
    pub enabled: bool,
    /// Apply profile to SDR display mode (CPST_STANDARD_DISPLAY_COLOR_MODE)
    pub apply_sdr: bool,
    /// Apply PQ-aware profile to HDR display mode (CPST_EXTENDED_DISPLAY_COLOR_MODE)
    pub apply_hdr: bool,
    /// Near-black toe lift in normalized wire units [0.000..0.045].
    /// Lifts dark greys (RGB 1..20) above the OLED TCON black-crush cutoff while keeping RGB(0,0,0) = 0.0.
    pub sdr_toe_lift: f64,
    /// Normalized wire value where the SDR toe lift smoothly rejoins the 1:1 curve [0.04..0.25].
    pub sdr_toe_knee: f64,
    /// Near-black toe lift in PQ wire space for HDR mode [0.000..0.035].
    pub hdr_pq_toe_lift: f64,
    /// PQ code value where the HDR toe lift smoothly rejoins exact 1:1 PQ output (0.15 = ~1 nit, 0.25 = ~5 nits).
    pub hdr_pq_toe_knee: f64,
    /// Subtle sustained full-white cap [0.92..1.00] in SDR to reduce aggressive ABL brightness dips.
    pub sdr_white_cap: f64,
    /// Number of 1D LUT entries written into MHC2 tag (256..=4096).
    pub lut_entries: usize,
    /// Fallback peak luminance (nits) if OS/EDID reports 0 or generic SDR value.
    pub fallback_peak_nits: f64,
    /// Fallback max full-frame luminance (nits) if OS/EDID does not report it.
    pub fallback_full_frame_nits: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DitherGuardConfig {
    /// Enable Smart Anti-Blob Temporal Dither overlay on static dark-grey screens
    pub enabled: bool,
    /// Sub-pixel dither alpha amplitude in 8-bit LSB units (1..=4, default 1 = imperceptible)
    pub amplitude_lsb: u8,
    /// Interval between brief anti-static reset pulses (milliseconds)
    pub pulse_interval_ms: u64,
    /// Duration of each temporal phase-alternation pulse (milliseconds)
    pub pulse_duration_ms: u64,
    /// Minimum average tile luma (0..255) considered dark grey (above pure black)
    pub grey_min_luma: u8,
    /// Maximum average tile luma (0..255) considered dark/mid grey
    pub grey_max_luma: u8,
    /// Maximum RGB channel spread (max(R,G,B) - min(R,G,B)) to classify a tile as neutral grey
    pub max_chroma_delta: u8,
    /// Minimum fraction of sampled screen tiles that must be static & grey to trigger pulse [0.10..0.95]
    pub static_grey_ratio_threshold: f32,
    /// Seconds of user input inactivity before dithering automatically pauses for burn-in safety
    pub afk_timeout_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VrrStabilizerConfig {
    /// Enable automatic refresh-rate stabilizer
    pub enabled: bool,
    /// Lock desktop & grey-UI apps to maximum steady physical refresh rate (prevents Windows DRR jumps)
    pub lock_max_hz_on_desktop: bool,
    /// Optional fixed refresh rate (e.g., 120 or 60 Hz) toggled via hotkey (Ctrl+Alt+Shift+F) or menu mode
    /// to eliminate severe VRR gamma flicker in erratic in-game menus.
    pub menu_anti_flicker_hz: u32,
    /// Automatically activate menu_anti_flicker_hz when foreground process matches watchlist
    pub auto_switch_watchlist: bool,
    /// Process names (lowercase) known for grey static backgrounds where steady refresh prevents flicker
    pub grey_app_watchlist: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub preset: GuardPreset,
    /// Optional substring filter for target monitor friendly name (empty = all detected monitors / primary OLED)
    pub monitor_filter: String,
    pub icc: IccGuardConfig,
    pub dither: DitherGuardConfig,
    pub stabilizer: VrrStabilizerConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self::from_preset(GuardPreset::WoledBalanced)
    }
}

// Missing fields in an older/newer config.toml fall back to the balanced preset's values.
impl Default for IccGuardConfig {
    fn default() -> Self {
        AppConfig::default().icc
    }
}
impl Default for DitherGuardConfig {
    fn default() -> Self {
        AppConfig::default().dither
    }
}
impl Default for VrrStabilizerConfig {
    fn default() -> Self {
        AppConfig::default().stabilizer
    }
}

impl Default for GuardPreset {
    fn default() -> Self {
        GuardPreset::WoledBalanced
    }
}

impl AppConfig {
    pub fn from_preset(preset: GuardPreset) -> Self {
        let (sdr_toe_lift, sdr_toe_knee, hdr_pq_toe_lift, sdr_white_cap, amp, interval_ms) =
            match preset {
                GuardPreset::WoledBalanced | GuardPreset::Custom => {
                    (0.013, 0.095, 0.011, 0.990, 1, 3800)
                }
                GuardPreset::WoledStrong => (0.021, 0.125, 0.017, 0.975, 2, 2600),
                GuardPreset::QdoledSubtle => (0.008, 0.075, 0.007, 0.995, 1, 4500),
            };

        Self {
            preset,
            monitor_filter: String::new(),
            icc: IccGuardConfig {
                enabled: true,
                apply_sdr: true,
                apply_hdr: true,
                sdr_toe_lift,
                sdr_toe_knee,
                hdr_pq_toe_lift,
                hdr_pq_toe_knee: 0.150,
                sdr_white_cap,
                lut_entries: 1024,
                fallback_peak_nits: 800.0,
                fallback_full_frame_nits: 200.0,
            },
            dither: DitherGuardConfig {
                enabled: true,
                amplitude_lsb: amp,
                pulse_interval_ms: interval_ms,
                pulse_duration_ms: 360,
                grey_min_luma: 5,
                grey_max_luma: 105,
                max_chroma_delta: 20,
                static_grey_ratio_threshold: 0.22,
                afk_timeout_secs: 90,
            },
            stabilizer: VrrStabilizerConfig {
                enabled: true,
                lock_max_hz_on_desktop: true,
                menu_anti_flicker_hz: 120,
                auto_switch_watchlist: false,
                grey_app_watchlist: vec![
                    "xboxpcapp.exe".to_string(),
                    "discord.exe".to_string(),
                    "spotify.exe".to_string(),
                    "steamwebhelper.exe".to_string(),
                    "epicgameslauncher.exe".to_string(),
                ],
            },
        }
    }

    pub fn apply_preset(&mut self, preset: GuardPreset) {
        let template = Self::from_preset(preset);
        self.preset = preset;
        self.icc.sdr_toe_lift = template.icc.sdr_toe_lift;
        self.icc.sdr_toe_knee = template.icc.sdr_toe_knee;
        self.icc.hdr_pq_toe_lift = template.icc.hdr_pq_toe_lift;
        self.icc.hdr_pq_toe_knee = template.icc.hdr_pq_toe_knee;
        self.icc.sdr_white_cap = template.icc.sdr_white_cap;
        self.dither.amplitude_lsb = template.dither.amplitude_lsb;
        self.dither.pulse_interval_ms = template.dither.pulse_interval_ms;
    }

    pub fn config_dir() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            PathBuf::from(appdata).join("OledGuard")
        } else if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home).join(".config").join("oled-guard")
        } else {
            PathBuf::from(".").join("oled-guard-data")
        }
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    pub fn load_or_default() -> Self {
        let path = Self::config_path();
        match fs::read_to_string(&path) {
            Ok(raw) => match Self::parse(&raw) {
                Ok(cfg) => cfg,
                Err(e) => {
                    // Never silently wipe the user's settings: keep the broken file next to the new one.
                    let backup = path.with_extension("toml.bak");
                    let _ = fs::copy(&path, &backup);
                    eprintln!(
                        "OLED Guard: could not read {} ({e}). Saved a copy as {} and started from defaults.",
                        path.display(),
                        backup.display()
                    );
                    let cfg = Self::default();
                    let _ = cfg.save();
                    cfg
                }
            },
            Err(_) => {
                let cfg = Self::default();
                let _ = cfg.save();
                cfg
            }
        }
    }

    /// Parses config text, filling missing fields with defaults and clamping every number to a safe range.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let mut cfg = toml::from_str::<Self>(raw).map_err(|e| e.to_string())?;
        cfg.validate();
        Ok(cfg)
    }

    /// Clamps all numeric settings to the ranges the rest of the app expects.
    pub fn validate(&mut self) {
        let i = &mut self.icc;
        i.sdr_toe_lift = finite_or(i.sdr_toe_lift, 0.013).clamp(0.0, 0.045);
        i.sdr_toe_knee = finite_or(i.sdr_toe_knee, 0.095).clamp(0.03, 0.30);
        i.hdr_pq_toe_lift = finite_or(i.hdr_pq_toe_lift, 0.011).clamp(0.0, 0.035);
        i.hdr_pq_toe_knee = finite_or(i.hdr_pq_toe_knee, 0.150).clamp(0.05, 0.28);
        i.sdr_white_cap = finite_or(i.sdr_white_cap, 0.99).clamp(0.90, 1.0);
        i.lut_entries = i.lut_entries.clamp(256, 4096);
        i.fallback_peak_nits = finite_or(i.fallback_peak_nits, 800.0).clamp(80.0, 10000.0);
        i.fallback_full_frame_nits = finite_or(i.fallback_full_frame_nits, 200.0).clamp(50.0, 10000.0);

        let d = &mut self.dither;
        d.amplitude_lsb = d.amplitude_lsb.clamp(1, 4);
        d.pulse_interval_ms = d.pulse_interval_ms.clamp(1000, 60_000);
        d.pulse_duration_ms = d.pulse_duration_ms.clamp(90, 2000);
        d.grey_max_luma = d.grey_max_luma.max(d.grey_min_luma);
        d.static_grey_ratio_threshold = if d.static_grey_ratio_threshold.is_finite() {
            d.static_grey_ratio_threshold.clamp(0.10, 0.95)
        } else {
            0.22
        };
        d.afk_timeout_secs = d.afk_timeout_secs.clamp(10, 3600);

        let s = &mut self.stabilizer;
        if s.menu_anti_flicker_hz != 0 {
            s.menu_anti_flicker_hz = s.menu_anti_flicker_hz.clamp(48, 1000);
        } else {
            s.menu_anti_flicker_hz = 120;
        }
        for exe in &mut s.grey_app_watchlist {
            *exe = exe.trim().to_lowercase();
        }
        s.grey_app_watchlist.retain(|e| !e.is_empty());
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let path = Self::config_path();
        self.save_to(&path)?;
        Ok(path)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
        }
        let serialized =
            toml::to_string_pretty(self).map_err(|e| format!("Failed to serialize config: {e}"))?;
        fs::write(path, serialized).map_err(|e| format!("Failed to write config: {e}"))
    }
}

fn finite_or(v: f64, fallback: f64) -> f64 {
    if v.is_finite() { v } else { fallback }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_config_keeps_values_and_fills_missing_fields() {
        let raw = "preset = \"woled-strong\"\n[dither]\nafk_timeout_secs = 300\n";
        let cfg = AppConfig::parse(raw).expect("older/partial config must load");
        assert_eq!(cfg.preset, GuardPreset::WoledStrong);
        assert_eq!(cfg.dither.afk_timeout_secs, 300);
        // fields that were missing come from the defaults
        assert_eq!(cfg.dither.pulse_duration_ms, AppConfig::default().dither.pulse_duration_ms);
        assert!(cfg.icc.enabled);
    }

    #[test]
    fn out_of_range_numbers_are_clamped() {
        let raw = "[dither]\npulse_interval_ms = 0\namplitude_lsb = 9\n[stabilizer]\nmenu_anti_flicker_hz = 5000\n[icc]\nsdr_toe_lift = 0.5\nlut_entries = 2\n";
        let cfg = AppConfig::parse(raw).unwrap();
        assert_eq!(cfg.dither.pulse_interval_ms, 1000);
        assert_eq!(cfg.dither.amplitude_lsb, 4);
        assert_eq!(cfg.stabilizer.menu_anti_flicker_hz, 1000);
        assert_eq!(cfg.icc.sdr_toe_lift, 0.045);
        assert_eq!(cfg.icc.lut_entries, 256);
    }

    #[test]
    fn broken_config_is_an_error_not_silently_defaulted() {
        assert!(AppConfig::parse("preset = [this is not toml").is_err());
    }
}
