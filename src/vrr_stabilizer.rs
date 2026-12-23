use crate::config::VrrStabilizerConfig;
use crate::icc_mhc2::DetectedDisplay;
use std::collections::HashMap;

/// What to do for one display on a stabilizer tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HzAction {
    /// OLED Guard already asked for this rate: leave the display alone, even if the user or
    /// another tool changed it since (no fighting every second).
    Nothing,
    /// The display is already at the wanted rate: just remember that we asked for it.
    RecordOnly,
    /// Switch the display to the wanted rate.
    Switch,
}

pub fn hz_action(already_requested: Option<u32>, current_hz: u32, desired_hz: u32) -> HzAction {
    if already_requested == Some(desired_hz) {
        HzAction::Nothing
    } else if current_hz == desired_hz {
        HzAction::RecordOnly
    } else {
        HzAction::Switch
    }
}

/// Selects the best supported refresh rate matching a requested target Hz
/// at the display's native resolution.
pub fn pick_closest_supported_hz(supported_hz: &[u32], target_hz: u32) -> Option<u32> {
    if supported_hz.is_empty() {
        return None;
    }
    supported_hz
        .iter()
        .copied()
        .min_by_key(|&hz| hz.abs_diff(target_hz))
}

/// Checks whether an executable basename matches any entry in the user's grey-UI watchlist.
pub fn matches_watchlist(exe_name: &str, watchlist: &[String]) -> bool {
    let lower = exe_name.trim().to_lowercase();
    if lower.is_empty() {
        return false;
    }
    watchlist
        .iter()
        .any(|entry| entry.trim().to_lowercase() == lower)
}

#[derive(Debug, Default)]
pub struct StabilizerState {
    /// Manual hotkey/tray toggle for Menu Anti-Flicker Refresh Cap
    pub manual_menu_cap_active: bool,
    /// Automatic watchlist trigger state
    pub auto_watchlist_active: bool,
    /// Original refresh rates recorded per GDI device (`\\.\DISPLAY1` -> `240`)
    pub original_hz_by_device: HashMap<String, u32>,
    /// Refresh rate OLED Guard last *requested* per GDI device. A rate is only requested once,
    /// so later manual changes (Windows Settings, other tools) are respected.
    pub applied_hz_by_device: HashMap<String, u32>,
    /// Display list cached between ticks; cleared on WM_DISPLAYCHANGE or after a switch.
    pub displays_cache: Option<Vec<DetectedDisplay>>,
    /// Whether the menu cap (manual or watchlist) was active on the previous tick
    pub last_cap_active: bool,
}

impl StabilizerState {
    /// Forget the cached display list (call on WM_DISPLAYCHANGE).
    pub fn invalidate_displays(&mut self) {
        self.displays_cache = None;
    }

    /// True while the menu anti-flicker cap is wanted (hotkey/tray or watchlist app in front).
    pub fn cap_active(&self) -> bool {
        self.manual_menu_cap_active || self.auto_watchlist_active
    }

    /// Returns true exactly once when the cap switches from active to inactive, so the
    /// caller can put the original refresh rate back even when nothing else would
    /// (desktop max-Hz lock off, or the stabilizer disabled).
    pub fn take_cap_release(&mut self) -> bool {
        let active = self.cap_active();
        let released = self.last_cap_active && !active;
        self.last_cap_active = active;
        released
    }

    pub fn desired_target_hz(&self, max_hz: u32, cfg: &VrrStabilizerConfig) -> Option<u32> {
        if self.manual_menu_cap_active || self.auto_watchlist_active {
            return Some(cfg.menu_anti_flicker_hz.max(60));
        }
        if cfg.enabled && cfg.lock_max_hz_on_desktop && max_hz > 0 {
            return Some(max_hz);
        }
        None
    }
}

#[cfg(windows)]
pub mod win_stabilizer {
    use super::*;
    use crate::config::AppConfig;
    use crate::icc_mhc2::win_provision::{matching_displays, to_wide};
    use std::path::Path;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsExW, DISP_CHANGE_SUCCESSFUL, DEVMODEW, DM_DISPLAYFREQUENCY,
        DM_PELSWIDTH, DM_PELSHEIGHT, EDS_RAWMODE, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsExW,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    /// Queries the lowercase filename (e.g. `"discord.exe"`) of the current foreground window.
    pub fn foreground_process_name() -> Option<String> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return None;
            }
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buf = [0u16; 512];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                buf.as_mut_ptr(),
                &mut size,
            );
            CloseHandle(handle);
            if ok == 0 || size == 0 {
                return None;
            }
            let full = String::from_utf16_lossy(&buf[..size as usize]);
            Path::new(&full)
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
        }
    }

    pub fn list_supported_hz_at_current_res(gdi_device: &str) -> (u32, u32, u32, Vec<u32>) {
        if gdi_device.is_empty() {
            return (0, 0, 0, Vec::new());
        }
        let dev_w = to_wide(gdi_device);
        let mut cur: DEVMODEW = unsafe { std::mem::zeroed() };
        cur.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        let ok = unsafe {
            EnumDisplaySettingsExW(dev_w.as_ptr(), ENUM_CURRENT_SETTINGS, &mut cur, 0)
        };
        if ok == 0 {
            return (0, 0, 0, Vec::new());
        }

        let w = cur.dmPelsWidth;
        let h = cur.dmPelsHeight;
        let cur_hz = cur.dmDisplayFrequency;
        let mut rates = Vec::new();

        let mut idx = 0u32;
        loop {
            let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
            dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            if unsafe { EnumDisplaySettingsExW(dev_w.as_ptr(), idx, &mut dm, EDS_RAWMODE) } == 0 {
                break;
            }
            if dm.dmPelsWidth == w
                && dm.dmPelsHeight == h
                && dm.dmDisplayFrequency >= 48
                && !rates.contains(&dm.dmDisplayFrequency)
            {
                rates.push(dm.dmDisplayFrequency);
            }
            idx += 1;
        }
        rates.sort_unstable();
        (w, h, cur_hz, rates)
    }

    pub fn set_display_refresh_rate(gdi_device: &str, target_hz: u32) -> Result<u32, String> {
        let (w, h, cur_hz, supported) = list_supported_hz_at_current_res(gdi_device);
        if w == 0 || h == 0 {
            return Err(format!("Could not query current mode for {gdi_device}"));
        }
        let chosen_hz = pick_closest_supported_hz(&supported, target_hz).unwrap_or(target_hz);
        if chosen_hz == cur_hz {
            return Ok(chosen_hz);
        }

        let dev_w = to_wide(gdi_device);
        let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if unsafe { EnumDisplaySettingsExW(dev_w.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm, 0) }
            == 0
        {
            return Err(format!("EnumDisplaySettingsExW failed on {gdi_device}"));
        }

        dm.dmPelsWidth = w;
        dm.dmPelsHeight = h;
        dm.dmDisplayFrequency = chosen_hz;
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;

        // Dynamic mode switch (dwFlags = 0) so an unexpected reboot never leaves a capped Hz permanently saved
        let res = unsafe {
            ChangeDisplaySettingsExW(dev_w.as_ptr(), &dm, std::ptr::null_mut(), 0, std::ptr::null())
        };
        if res == DISP_CHANGE_SUCCESSFUL {
            Ok(chosen_hz)
        } else {
            Err(format!(
                "ChangeDisplaySettingsExW({gdi_device} -> {chosen_hz} Hz) returned error code {res}"
            ))
        }
    }

    /// Periodic tick called by the daemon loop to enforce steady desktop max Hz or menu anti-flicker Hz.
    pub fn tick_stabilizer(state: &mut StabilizerState, cfg: &AppConfig) {
        if cfg.stabilizer.auto_switch_watchlist {
            if let Some(proc_name) = foreground_process_name() {
                state.auto_watchlist_active =
                    matches_watchlist(&proc_name, &cfg.stabilizer.grey_app_watchlist);
            }
        } else {
            state.auto_watchlist_active = false;
        }

        // Leaving a watchlist app (or turning the cap off) must undo the cap even when
        // desired_target_hz() would return None below.
        if state.take_cap_release() {
            restore_original_refresh_rates(state);
        }

        if !cfg.stabilizer.enabled && !state.manual_menu_cap_active {
            return;
        }

        // Enumerating every display mode is expensive: reuse the list until the display setup changes.
        let displays = match &state.displays_cache {
            Some(d) => d.clone(),
            None => {
                let d = matching_displays(cfg);
                state.displays_cache = Some(d.clone());
                d
            }
        };
        for disp in displays {
            if disp.gdi_device_name.is_empty() {
                continue;
            }
            state
                .original_hz_by_device
                .entry(disp.gdi_device_name.clone())
                .or_insert(disp.current_hz.max(60));

            if let Some(desired) = state.desired_target_hz(disp.max_hz, &cfg.stabilizer) {
                let already = state
                    .applied_hz_by_device
                    .get(&disp.gdi_device_name)
                    .copied();
                match hz_action(already, disp.current_hz, desired) {
                    HzAction::Nothing => {}
                    HzAction::RecordOnly => {
                        state
                            .applied_hz_by_device
                            .insert(disp.gdi_device_name.clone(), desired);
                    }
                    HzAction::Switch => {
                        // Record the request even if the exact rate isn't supported (closest one is
                        // used) or the switch fails, so it isn't retried every second.
                        let _ = set_display_refresh_rate(&disp.gdi_device_name, desired);
                        state
                            .applied_hz_by_device
                            .insert(disp.gdi_device_name.clone(), desired);
                        state.displays_cache = None;
                    }
                }
            }
        }
    }

    /// Restores every display back to its original (or max) refresh rate on shutdown/revert.
    pub fn restore_original_refresh_rates(state: &mut StabilizerState) {
        for (gdi, &orig_hz) in &state.original_hz_by_device {
            let _ = set_display_refresh_rate(gdi, orig_hz);
        }
        state.applied_hz_by_device.clear();
        state.displays_cache = None;
        state.manual_menu_cap_active = false;
        state.auto_watchlist_active = false;
        state.last_cap_active = false;
    }
}
