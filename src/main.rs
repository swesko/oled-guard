pub mod config;
pub mod dither_overlay;
pub mod icc_mhc2;
pub mod test_pattern;
pub mod tray_ui;
pub mod vrr_stabilizer;

use clap::{Parser, Subcommand, ValueEnum};
use config::{AppConfig, GuardPreset};
use icc_mhc2::{
    DisplayColorMetadata, SignalMode, generate_mhc2_icc_profile, validate_mhc2_icc_profile,
};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPreset {
    WoledBalanced,
    WoledStrong,
    QdoledSubtle,
}

impl From<CliPreset> for GuardPreset {
    fn from(val: CliPreset) -> Self {
        match val {
            CliPreset::WoledBalanced => GuardPreset::WoledBalanced,
            CliPreset::WoledStrong => GuardPreset::WoledStrong,
            CliPreset::QdoledSubtle => GuardPreset::QdoledSubtle,
        }
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "oled-guard",
    version,
    about = "Universal Windows 11 OLED companion for near-black crush, static grey dark blobs, and VRR flicker"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run the background Windows 11 System Tray app (default when launched without arguments)
    Tray,

    /// Show detected displays, HDR/SDR status, refresh rates, and active OLED Guard configuration
    Status,

    /// Generate and immediately apply the Microsoft MHC2 Near-Black Crush Guard ICC profiles (SDR + HDR)
    Apply {
        /// Optional preset override
        #[arg(short, long, value_enum)]
        preset: Option<CliPreset>,

        /// Optional substring to target a specific monitor name (e.g. "27GR95QE" or "LG")
        #[arg(short, long)]
        monitor: Option<String>,

        /// Custom SDR near-black toe lift [0.000..0.045]
        #[arg(long)]
        sdr_toe_lift: Option<f64>,

        /// Custom HDR PQ near-black toe lift [0.000..0.035]
        #[arg(long)]
        hdr_toe_lift: Option<f64>,
    },

    /// Remove OLED Guard MHC2 color profiles and restore native display settings
    Revert,

    /// Export a standalone validated MHC2 ICC v4 profile (.icm) to disk without installing
    ExportIcc {
        /// Output .icm file path
        #[arg(short, long)]
        output: PathBuf,

        /// Generate HDR ST.2084 PQ MHC2 profile instead of SDR profile
        #[arg(long)]
        hdr: bool,

        /// Preset to use for LUT generation
        #[arg(short, long, value_enum, default_value = "woled-balanced")]
        preset: CliPreset,
    },

    /// Generate and open the interactive Grey Uniformity, Static Blob & VRR Flicker HTML test bench
    TestPattern,
}

fn main() {
    let cli = Cli::parse();
    let mut cfg = AppConfig::load_or_default();

    match cli.command {
        None | Some(Commands::Tray) => {
            #[cfg(windows)]
            {
                tray_ui::win_tray::detach_console_if_standalone();
                if let Err(e) = tray_ui::win_tray::run_tray_daemon(cfg) {
                    eprintln!("OLED Guard tray error: {e}");
                    std::process::exit(1);
                }
            }
            #[cfg(not(windows))]
            {
                println!(
                    "OLED Guard Tray Daemon targets Windows 11. Use `export-icc` or `test-pattern` on Linux/macOS."
                );
            }
        }
        Some(Commands::Status) => {
            println!("OLED Guard v{}", env!("CARGO_PKG_VERSION"));
            println!("Config file : {}", AppConfig::config_path().display());
            println!("Preset      : {}", cfg.preset.as_str());
            println!(
                "MHC2 Guard  : {} (SDR={}, HDR={}, SDR toe={:.3}, HDR PQ toe={:.3})",
                if cfg.icc.enabled { "ENABLED" } else { "disabled" },
                cfg.icc.apply_sdr,
                cfg.icc.apply_hdr,
                cfg.icc.sdr_toe_lift,
                cfg.icc.hdr_pq_toe_lift
            );
            println!(
                "Anti-Blob   : {} (amp={} LSB, pulse={}ms every {}ms, AFK pause={}s)",
                if cfg.dither.enabled { "ENABLED" } else { "disabled" },
                cfg.dither.amplitude_lsb,
                cfg.dither.pulse_duration_ms,
                cfg.dither.pulse_interval_ms,
                cfg.dither.afk_timeout_secs
            );
            println!(
                "Stabilizer  : {} (desktop max Hz={}, menu anti-flicker cap={}Hz)",
                if cfg.stabilizer.enabled {
                    "ENABLED"
                } else {
                    "disabled"
                },
                cfg.stabilizer.lock_max_hz_on_desktop,
                cfg.stabilizer.menu_anti_flicker_hz
            );

            #[cfg(windows)]
            {
                let displays = icc_mhc2::win_provision::enumerate_displays(&cfg);
                println!("\nDetected Active Displays ({}):", displays.len());
                for (i, d) in displays.iter().enumerate() {
                    println!(
                        "  [{}] {} ({}) — {}x{} @ {}Hz (max {}Hz) | HDR supported={}, active={}",
                        i + 1,
                        d.friendly_name,
                        d.gdi_device_name,
                        d.width,
                        d.height,
                        d.current_hz,
                        d.max_hz,
                        d.hdr_supported,
                        d.hdr_enabled
                    );
                }
            }
        }
        Some(Commands::Apply {
            preset,
            monitor,
            sdr_toe_lift,
            hdr_toe_lift,
        }) => {
            if let Some(p) = preset {
                cfg.apply_preset(p.into());
            }
            if let Some(m) = monitor {
                cfg.monitor_filter = m;
            }
            if let Some(sdr) = sdr_toe_lift {
                cfg.preset = GuardPreset::Custom;
                cfg.icc.sdr_toe_lift = sdr.clamp(0.0, 0.045);
            }
            if let Some(hdr) = hdr_toe_lift {
                cfg.preset = GuardPreset::Custom;
                cfg.icc.hdr_pq_toe_lift = hdr.clamp(0.0, 0.035);
            }
            cfg.icc.enabled = true;
            let _ = cfg.save();

            #[cfg(windows)]
            {
                match icc_mhc2::win_provision::apply_mhc2_profiles(&cfg) {
                    Ok(logs) => {
                        for line in logs {
                            println!("✓ {line}");
                        }
                    }
                    Err(e) => {
                        eprintln!("✗ Failed to apply MHC2 profiles: {e}");
                        std::process::exit(1);
                    }
                }
            }
            #[cfg(not(windows))]
            {
                println!(
                    "Saved configuration to {}. Run `oled-guard apply` on Windows 11 to associate with live displays.",
                    AppConfig::config_path().display()
                );
            }
        }
        Some(Commands::Revert) => {
            #[cfg(windows)]
            {
                match icc_mhc2::win_provision::remove_mhc2_profiles(&cfg) {
                    Ok(logs) => {
                        for line in logs {
                            println!("✓ {line}");
                        }
                    }
                    Err(e) => {
                        eprintln!("✗ Failed to remove MHC2 profiles: {e}");
                        std::process::exit(1);
                    }
                }
            }
            #[cfg(not(windows))]
            {
                println!("`revert` removes Windows Color System associations on Windows 11.");
            }
        }
        Some(Commands::ExportIcc {
            output,
            hdr,
            preset,
        }) => {
            let template = AppConfig::from_preset(preset.into());
            let (mode, meta, desc) = if hdr {
                (
                    SignalMode::HdrPq,
                    DisplayColorMetadata::default_hdr_p3(&template.icc),
                    format!("OLED Guard HDR PQ Near-Black Guard ({})", template.preset.as_str()),
                )
            } else {
                (
                    SignalMode::Sdr,
                    DisplayColorMetadata::default_sdr(&template.icc),
                    format!("OLED Guard SDR Near-Black Guard ({})", template.preset.as_str()),
                )
            };

            let bytes = generate_mhc2_icc_profile(&desc, &template.icc, &meta, mode);
            if let Err(e) = validate_mhc2_icc_profile(&bytes) {
                eprintln!("Internal MHC2 validation failed: {e}");
                std::process::exit(1);
            }
            if let Some(parent) = output.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            if let Err(e) = fs::write(&output, &bytes) {
                eprintln!("Failed to write {}: {e}", output.display());
                std::process::exit(1);
            }
            println!(
                "✓ Exported validated {} MHC2 ICC v4 profile ({} bytes) -> {}",
                if hdr { "HDR PQ" } else { "SDR" },
                bytes.len(),
                output.display()
            );
        }
        Some(Commands::TestPattern) => match test_pattern::write_diagnostic_html() {
            Ok(path) => {
                println!("✓ Generated diagnostic test bench -> {}", path.display());
                #[cfg(windows)]
                {
                    unsafe {
                        let verb = icc_mhc2::win_provision::to_wide("open");
                        let target = icc_mhc2::win_provision::to_wide(&path.to_string_lossy());
                        windows_sys::Win32::UI::Shell::ShellExecuteW(
                            std::ptr::null_mut(),
                            verb.as_ptr(),
                            target.as_ptr(),
                            std::ptr::null(),
                            std::ptr::null(),
                            windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
                        );
                    }
                }
            }
            Err(e) => {
                eprintln!("✗ {e}");
                std::process::exit(1);
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dither_overlay::{
        SAMPLE_COUNT, StaticGreyDetector, fill_checkerboard_premultiplied_bgra,
    };
    use crate::vrr_stabilizer::{StabilizerState, matches_watchlist, pick_closest_supported_hz};

    #[test]
    fn sdr_and_hdr_mhc2_profiles_validate_and_preserve_pure_black() {
        for preset in [
            GuardPreset::WoledBalanced,
            GuardPreset::WoledStrong,
            GuardPreset::QdoledSubtle,
        ] {
            let cfg = AppConfig::from_preset(preset);

            // SDR profile validation
            let sdr_lut = icc_mhc2::build_near_black_guard_lut(&cfg.icc, SignalMode::Sdr);
            assert_eq!(sdr_lut[0], 0.0, "RGB(0,0,0) must stay 0.0 pure OLED black");
            // Code ~16/1023 (~1.5% dark grey) must be lifted above linear identity
            let idx_dark_grey = 16;
            let raw_x = (idx_dark_grey as f64) / ((sdr_lut.len() - 1) as f64);
            assert!(
                sdr_lut[idx_dark_grey] > raw_x + 0.004,
                "Near-black grey must be lifted above crush threshold"
            );
            for w in sdr_lut.windows(2) {
                assert!(w[1] > w[0], "SDR LUT must be strictly monotonic");
            }

            let sdr_bytes = generate_mhc2_icc_profile(
                "Test SDR",
                &cfg.icc,
                &DisplayColorMetadata::default_sdr(&cfg.icc),
                SignalMode::Sdr,
            );
            validate_mhc2_icc_profile(&sdr_bytes).expect("Valid SDR MHC2 ICC v4 profile");

            // HDR PQ profile validation
            let hdr_lut = icc_mhc2::build_near_black_guard_lut(&cfg.icc, SignalMode::HdrPq);
            assert_eq!(hdr_lut[0], 0.0, "HDR PQ 0 must stay 0.0 pure black");
            // Highlights (e.g. PQ = 0.75 ~ 1000 nits) must remain completely untouched
            let hi_idx = (hdr_lut.len() * 3) / 4;
            let hi_x = (hi_idx as f64) / ((hdr_lut.len() - 1) as f64);
            assert!(
                (hdr_lut[hi_idx] - hi_x).abs() < 1e-6,
                "HDR highlights above knee must be bit-accurate 1:1"
            );

            let hdr_bytes = generate_mhc2_icc_profile(
                "Test HDR",
                &cfg.icc,
                &DisplayColorMetadata::default_hdr_p3(&cfg.icc),
                SignalMode::HdrPq,
            );
            validate_mhc2_icc_profile(&hdr_bytes).expect("Valid HDR MHC2 ICC v4 profile");
        }
    }

    #[test]
    fn static_grey_detector_triggers_on_static_grey_and_pauses_when_afk() {
        let cfg = AppConfig::default().dither;
        let mut detector = StaticGreyDetector::new();

        // Fill 64x36 frame with dark neutral grey RGB(24, 24, 24)
        let mut grey_frame = vec![0u8; SAMPLE_COUNT * 4];
        for px in grey_frame.chunks_exact_mut(4) {
            px[0] = 24;
            px[1] = 24;
            px[2] = 24;
            px[3] = 255;
        }

        // Frame 1 seeds previous luma buffer (not yet static across 2 frames)
        let r1 = detector.analyze_bgra_grid(&grey_frame, 2, &cfg);
        assert!(!r1.should_pulse);

        // Frame 2 with identical dark grey + active user -> triggers anti-blob pulse!
        let r2 = detector.analyze_bgra_grid(&grey_frame, 5, &cfg);
        assert!(r2.static_grey_ratio > 0.99);
        assert!(r2.should_pulse);

        // Same static grey frame when user is AFK (>= 90s) -> MUST pause for burn-in safety!
        let r_afk = detector.analyze_bgra_grid(&grey_frame, cfg.afk_timeout_secs + 5, &cfg);
        assert!(r_afk.afk_paused);
        assert!(!r_afk.should_pulse);

        // Pure black RGB(0,0,0) frame -> should NOT trigger grey dither
        let black_frame = vec![0u8; SAMPLE_COUNT * 4];
        let _ = detector.analyze_bgra_grid(&black_frame, 1, &cfg);
        let r_black = detector.analyze_bgra_grid(&black_frame, 1, &cfg);
        assert!(!r_black.should_pulse);
    }

    #[test]
    fn anti_blob_skips_fullscreen_shell_states() {
        use crate::dither_overlay::is_fullscreen_notification_state;
        // QUNS_NOT_PRESENT=1, QUNS_ACCEPTS_NOTIFICATIONS=5, QUNS_QUIET_TIME=6, QUNS_APP=7: normal desktop
        for normal in [1, 5, 6, 7] {
            assert!(!is_fullscreen_notification_state(normal));
        }
        // QUNS_BUSY=2 (borderless fullscreen), QUNS_RUNNING_D3D_FULL_SCREEN=3, QUNS_PRESENTATION_MODE=4
        for fullscreen in [2, 3, 4] {
            assert!(is_fullscreen_notification_state(fullscreen));
        }
    }

    #[test]
    fn profile_names_are_per_monitor_stable_and_prefixed() {
        use crate::icc_mhc2::{PROFILE_FILE_PREFIX, profile_file_name};
        let a = profile_file_name(r"\\?\DISPLAY#GSM5BBF#5&abc", false);
        let b = profile_file_name(r"\\?\DISPLAY#DEL4321#5&def", false);
        assert_ne!(a, b, "two monitors must not share a profile file");
        assert_eq!(a, profile_file_name(r"\\?\display#gsm5bbf#5&ABC", false), "stable, case-insensitive");
        assert!(a.starts_with(PROFILE_FILE_PREFIX) && a.ends_with(".icm") && a.contains("-sdr-"));
        assert!(profile_file_name("x", true).contains("-hdr-"));
    }

    #[test]
    fn pq_knee_values_match_the_documented_nits() {
        use crate::icc_mhc2::pq_to_nits;
        assert_eq!(pq_to_nits(0.0), 0.0);
        assert!((pq_to_nits(1.0) - 10000.0).abs() < 1.0);
        let knee = pq_to_nits(AppConfig::default().icc.hdr_pq_toe_knee);
        assert!(knee > 0.7 && knee < 1.4, "PQ 0.15 is about 1 nit, got {knee}");
        let q = pq_to_nits(0.25);
        assert!(q > 4.0 && q < 6.0, "PQ 0.25 is about 5 nits, got {q}");
    }

    #[test]
    fn icc_header_date_conversion() {
        use crate::icc_mhc2::utc_from_unix;
        assert_eq!(utc_from_unix(0), (1970, 1, 1, 0, 0, 0));
        // 2026-12-23 16:30:05 UTC
        assert_eq!(utc_from_unix(1_798_043_405), (2026, 12, 23, 16, 30, 5));
        // leap day
        assert_eq!(utc_from_unix(951_782_400), (2000, 2, 29, 0, 0, 0));
    }

    #[test]
    fn checkerboard_dither_has_zero_net_dc_offset_and_alternates_phase() {
        let mut p0 = vec![0u8; 4 * 4 * 4];
        let mut p1 = vec![0u8; 4 * 4 * 4];
        fill_checkerboard_premultiplied_bgra(&mut p0, 4, 4, 2, 0);
        fill_checkerboard_premultiplied_bgra(&mut p1, 4, 4, 2, 1);

        assert_ne!(p0, p1, "Phases 0 and 1 must invert spatial polarity");
        // Pixel (0,0) in phase 0 is bright (2,2,2,2) and in phase 1 is dark (0,0,0,2)
        assert_eq!(&p0[0..4], &[2, 2, 2, 2]);
        assert_eq!(&p1[0..4], &[0, 0, 0, 2]);
    }

    #[test]
    fn vrr_stabilizer_picks_closest_hz_and_matches_watchlist() {
        let rates = vec![60, 120, 144, 240];
        assert_eq!(pick_closest_supported_hz(&rates, 120), Some(120));
        assert_eq!(pick_closest_supported_hz(&rates, 119), Some(120));
        assert_eq!(pick_closest_supported_hz(&rates, 240), Some(240));

        let cfg = AppConfig::default().stabilizer;
        assert!(matches_watchlist("Discord.exe", &cfg.grey_app_watchlist));
        assert!(matches_watchlist("xboxpcapp.exe", &cfg.grey_app_watchlist));
        assert!(!matches_watchlist("cyberpunk2077.exe", &cfg.grey_app_watchlist));

        let mut st = StabilizerState::default();
        assert_eq!(st.desired_target_hz(240, &cfg), Some(240));
        st.manual_menu_cap_active = true;
        assert_eq!(st.desired_target_hz(240, &cfg), Some(120));
    }

    #[test]
    fn refresh_lock_requests_once_and_respects_manual_changes() {
        use crate::vrr_stabilizer::{HzAction, hz_action};
        // first tick: display at 120 Hz, lock wants 240 -> switch
        assert_eq!(hz_action(None, 120, 240), HzAction::Switch);
        // display already at max when OLED Guard starts -> just remember it
        assert_eq!(hz_action(None, 240, 240), HzAction::RecordOnly);
        // user later picks 120 Hz in Windows Settings -> leave it alone
        assert_eq!(hz_action(Some(240), 120, 240), HzAction::Nothing);
        // 120 Hz requested but the closest supported mode was 144 -> don't retry every second
        assert_eq!(hz_action(Some(120), 144, 120), HzAction::Nothing);
        // menu cap turns on (new desired rate) -> switch
        assert_eq!(hz_action(Some(240), 240, 120), HzAction::Switch);
    }

    #[test]
    fn menu_cap_release_fires_once_when_watchlist_app_leaves() {
        let mut st = StabilizerState::default();
        assert!(!st.take_cap_release(), "nothing to release at start");

        st.auto_watchlist_active = true; // e.g. discord.exe in front
        assert!(!st.take_cap_release());
        assert!(!st.take_cap_release(), "still active: no release");

        st.auto_watchlist_active = false; // back to the desktop
        assert!(st.take_cap_release(), "must release once so the old Hz is restored");
        assert!(!st.take_cap_release(), "only once");

        // With the desktop lock off, nothing else would restore the refresh rate
        let mut cfg = AppConfig::default().stabilizer;
        cfg.lock_max_hz_on_desktop = false;
        assert_eq!(st.desired_target_hz(240, &cfg), None);
    }
}
