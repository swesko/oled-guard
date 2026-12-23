#[cfg(windows)]
pub mod win_tray {
    use crate::config::{AppConfig, GuardPreset};
    use crate::dither_overlay::{
        SAMPLE_COUNT, StaticGreyDetector,
        win_overlay::{
            DitherOverlayWindow, fullscreen_app_in_foreground, query_user_idle_secs,
            sample_screen_grid_bgra,
        },
    };
    use crate::icc_mhc2::win_provision::{
        apply_mhc2_profiles, matching_displays, remove_mhc2_profiles, to_wide,
    };
    use crate::test_pattern::write_diagnostic_html;
    use crate::vrr_stabilizer::{
        StabilizerState,
        win_stabilizer::{restore_original_refresh_rates, tick_stabilizer},
    };
    use std::cell::RefCell;
    use std::ptr::{null, null_mut};
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
        RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
    };
    use windows_sys::Win32::UI::Shell::{
         NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
        ShellExecuteW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetCursorPos, GetMessageW, IDI_SHIELD, KillTimer, LoadIconW,
        MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, PostQuitMessage,
        RegisterClassW, SW_SHOWNORMAL, SetForegroundWindow, SetTimer, TPM_BOTTOMALIGN,
        PostMessageW, TPM_LEFTALIGN, TPM_RETURNCMD, TrackPopupMenu, TranslateMessage, WM_APP,
        WM_DESTROY,
        WM_DISPLAYCHANGE, WM_HOTKEY, WM_RBUTTONUP, WM_LBUTTONDBLCLK, WM_TIMER, WNDCLASSW,
    };

    const WM_TRAYICON: u32 = WM_APP + 42;
    /// Deferred WM_DISPLAYCHANGE handling (see `tray_wnd_proc`).
    const WM_APP_DISPLAY_CHANGED: u32 = WM_APP + 43;
    const HOTKEY_ID_MENU_CAP: i32 = 1001;
    const TIMER_ID_MAIN: usize = 1;
    const TIMER_ID_PULSE: usize = 2;

    const CMD_TOGGLE_ICC: usize = 2001;
    const CMD_TOGGLE_DITHER: usize = 2002;
    const CMD_TOGGLE_STABILIZER: usize = 2003;
    const CMD_TOGGLE_MENU_CAP: usize = 2004;
    const CMD_PRESET_BALANCED: usize = 2010;
    const CMD_PRESET_STRONG: usize = 2011;
    const CMD_PRESET_QDOLED: usize = 2012;
    const CMD_OPEN_DIAGNOSTIC: usize = 2020;
    const CMD_OPEN_CONFIG_DIR: usize = 2021;
    const CMD_TOGGLE_AUTOSTART: usize = 2022;
    const CMD_REVERT_AND_EXIT: usize = 2030;
    const CMD_EXIT_KEEP_ICC: usize = 2031;

    struct DaemonRuntime {
        cfg: AppConfig,
        detector: StaticGreyDetector,
        sample_buf: Vec<u8>,
        overlay: Option<DitherOverlayWindow>,
        stabilizer: StabilizerState,
        last_pulse_start: Instant,
        pulse_steps_remaining: u8,
        last_static_grey_pct: f32,
    }

    thread_local! {
        static RUNTIME: RefCell<Option<DaemonRuntime>> = const { RefCell::new(None) };
    }

    /// Detaches from the console window when double-clicked directly from Windows Explorer
    /// so no black terminal window stays open in the taskbar.
    pub fn detach_console_if_standalone() {
        unsafe {
            let mut pids = [0u32; 2];
            let count = GetConsoleProcessList(pids.as_mut_ptr(), 2);
            if count == 1 {
                let _ = FreeConsole();
            }
        }
    }

    fn is_autostart_enabled() -> bool {
        unsafe {
            let mut hkey: HKEY = null_mut();
            let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
                return false;
            }
            let val_name = to_wide("OledGuard");
            let mut data_len = 0u32;
            let exists = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut data_len,
            ) == 0
                && data_len > 0;
            RegCloseKey(hkey);
            exists
        }
    }

    fn set_autostart(enable: bool) {
        unsafe {
            let mut hkey: HKEY = null_mut();
            let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            ) != 0
            {
                return;
            }
            let val_name = to_wide("OledGuard");
            if enable {
                if let Ok(exe) = std::env::current_exe() {
                    let cmd = format!("\"{}\" tray", exe.display());
                    let wide = to_wide(&cmd);
                    let byte_len = (wide.len() * 2) as u32;
                    let _ = RegSetValueExW(
                        hkey,
                        val_name.as_ptr(),
                        0,
                        REG_SZ,
                        wide.as_ptr() as *const u8,
                        byte_len,
                    );
                }
            } else {
                let _ = RegDeleteValueW(hkey, val_name.as_ptr());
            }
            RegCloseKey(hkey);
        }
    }

    fn open_in_shell(path: &std::path::Path) {
        unsafe {
            let verb = to_wide("open");
            let target = to_wide(&path.to_string_lossy());
            ShellExecuteW(
                null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
        }
    }

    pub fn run_tray_daemon(cfg: AppConfig) -> Result<(), String> {
        if cfg.icc.enabled {
            let _ = apply_mhc2_profiles(&cfg);
        }

        let overlay = DitherOverlayWindow::new().ok();
        let runtime = DaemonRuntime {
            cfg,
            detector: StaticGreyDetector::new(),
            sample_buf: vec![0u8; SAMPLE_COUNT * 4],
            overlay,
            stabilizer: StabilizerState::default(),
            last_pulse_start: Instant::now(),
            pulse_steps_remaining: 0,
            last_static_grey_pct: 0.0,
        };

        RUNTIME.with(|cell| {
            *cell.borrow_mut() = Some(runtime);
        });

        unsafe {
            let hinstance = GetModuleHandleW(null());
            let class_name = to_wide("OledGuardTrayHostClass");
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(tray_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: LoadIconW(null_mut(), IDI_SHIELD),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                to_wide("OLED Guard Tray Host").as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinstance,
                null(),
            );
            if hwnd.is_null() {
                return Err("Failed to create Win32 tray host window".into());
            }

            // Register global hotkey Ctrl + Alt + Shift + F for instant in-game menu VRR anti-flicker toggle
            let _ = RegisterHotKey(
                hwnd,
                HOTKEY_ID_MENU_CAP,
                MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
                b'F' as u32,
            );

            // Add system tray icon
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
            nid.uCallbackMessage = WM_TRAYICON;
            nid.hIcon = LoadIconW(null_mut(), IDI_SHIELD);
            let tip = to_wide("OLED Guard — Near-Black, Anti-Blob & VRR Stabilizer");
            for (i, &ch) in tip.iter().take(nid.szTip.len() - 1).enumerate() {
                nid.szTip[i] = ch;
            }
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);

            // 1 Hz main monitor/grey-detector/stabilizer tick
            SetTimer(hwnd, TIMER_ID_MAIN, 1000, None);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = KillTimer(hwnd, TIMER_ID_MAIN);
            let _ = KillTimer(hwnd, TIMER_ID_PULSE);
            let _ = UnregisterHotKey(hwnd, HOTKEY_ID_MENU_CAP);
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let _ = DestroyWindow(hwnd);
        }

        RUNTIME.with(|cell| {
            if let Some(mut rt) = cell.borrow_mut().take() {
                if let Some(ref mut ov) = rt.overlay {
                    ov.hide();
                }
                restore_original_refresh_rates(&mut rt.stabilizer);
            }
        });

        Ok(())
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TIMER => {
                if wparam == TIMER_ID_MAIN {
                    handle_main_tick(hwnd);
                } else if wparam == TIMER_ID_PULSE {
                    handle_pulse_step(hwnd);
                }
                0
            }
            WM_HOTKEY => {
                if wparam as i32 == HOTKEY_ID_MENU_CAP {
                    RUNTIME.with(|cell| {
                        let Ok(mut borrow) = cell.try_borrow_mut() else { return };
                        if let Some(ref mut rt) = *borrow {
                            rt.stabilizer.manual_menu_cap_active =
                                !rt.stabilizer.manual_menu_cap_active;
                            if !rt.stabilizer.manual_menu_cap_active {
                                restore_original_refresh_rates(&mut rt.stabilizer);
                            }
                            tick_stabilizer(&mut rt.stabilizer, &rt.cfg);
                        }
                    });
                }
                0
            }
            WM_DISPLAYCHANGE => {
                // ChangeDisplaySettingsExW (called by the stabilizer while RUNTIME is already
                // borrowed) sends WM_DISPLAYCHANGE to this window *synchronously*. Borrowing
                // RUNTIME here would panic and abort the process, so defer the work until the
                // current handler has returned.
                unsafe {
                    PostMessageW(hwnd, WM_APP_DISPLAY_CHANGED, 0, 0);
                }
                0
            }
            WM_APP_DISPLAY_CHANGED => {
                // Reapply MHC2 color profile automatically after monitor sleep/wake or HDR toggle
                let handled = RUNTIME.with(|cell| {
                    let Ok(mut borrow) = cell.try_borrow_mut() else { return false };
                    if let Some(ref mut rt) = *borrow {
                        if rt.cfg.icc.enabled {
                            let _ = apply_mhc2_profiles(&rt.cfg);
                        }
                        rt.stabilizer.invalidate_displays();
                        rt.detector.reset();
                    }
                    true
                });
                if !handled {
                    unsafe {
                        PostMessageW(hwnd, WM_APP_DISPLAY_CHANGED, 0, 0);
                    }
                }
                0
            }
            WM_TRAYICON => {
                let event = (lparam as u32) & 0xFFFF;
                if event == WM_RBUTTONUP {
                    show_context_menu(hwnd);
                } else if event == WM_LBUTTONDBLCLK {
                    if let Ok(path) = write_diagnostic_html() {
                        open_in_shell(&path);
                    }
                }
                0
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn handle_main_tick(hwnd: HWND) {
        RUNTIME.with(|cell| {
            // try_borrow_mut: never panic (= abort inside a window procedure) on re-entry
            let Ok(mut borrow) = cell.try_borrow_mut() else { return };
            let Some(ref mut rt) = *borrow else { return };

            tick_stabilizer(&mut rt.stabilizer, &rt.cfg);

            if !rt.cfg.dither.enabled {
                if let Some(ref mut ov) = rt.overlay {
                    ov.hide();
                }
                return;
            }

            // Never pulse the topmost overlay over a fullscreen game or video: it would knock the
            // game out of independent flip / G-SYNC and cause the very flicker we try to avoid.
            if fullscreen_app_in_foreground() {
                if let Some(ref mut ov) = rt.overlay {
                    ov.hide();
                }
                rt.pulse_steps_remaining = 0;
                rt.detector.reset();
                return;
            }

            let idle_secs = query_user_idle_secs();
            if sample_screen_grid_bgra(&mut rt.sample_buf) {
                let analysis =
                    rt.detector
                        .analyze_bgra_grid(&rt.sample_buf, idle_secs, &rt.cfg.dither);
                rt.last_static_grey_pct = analysis.static_grey_ratio * 100.0;

                if analysis.afk_paused {
                    if let Some(ref mut ov) = rt.overlay {
                        ov.hide();
                    }
                    rt.pulse_steps_remaining = 0;
                    return;
                }

                let elapsed_ms = rt.last_pulse_start.elapsed().as_millis() as u64;
                if analysis.should_pulse
                    && rt.pulse_steps_remaining == 0
                    && elapsed_ms >= rt.cfg.dither.pulse_interval_ms
                {
                    let steps = ((rt.cfg.dither.pulse_duration_ms / 45).clamp(2, 20)) as u8;
                    rt.pulse_steps_remaining = steps;
                    rt.last_pulse_start = Instant::now();
                    unsafe {
                        SetTimer(hwnd, TIMER_ID_PULSE, 45, None);
                    }
                }
            }
        });
    }

    fn handle_pulse_step(hwnd: HWND) {
        RUNTIME.with(|cell| {
            // try_borrow_mut: never panic (= abort inside a window procedure) on re-entry
            let Ok(mut borrow) = cell.try_borrow_mut() else { return };
            let Some(ref mut rt) = *borrow else { return };

            if rt.pulse_steps_remaining > 0 && fullscreen_app_in_foreground() {
                rt.pulse_steps_remaining = 0; // a game went fullscreen mid-pulse
            }
            if rt.pulse_steps_remaining > 0 {
                rt.pulse_steps_remaining -= 1;
                let amp = rt.cfg.dither.amplitude_lsb;
                if let Some(ref mut ov) = rt.overlay {
                    ov.step_pulse(amp);
                }
            }

            if rt.pulse_steps_remaining == 0 {
                if let Some(ref mut ov) = rt.overlay {
                    ov.hide();
                }
                unsafe {
                    let _ = KillTimer(hwnd, TIMER_ID_PULSE);
                }
            }
        });
    }

    fn show_context_menu(hwnd: HWND) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }

            let mut revert_on_exit = false;

            RUNTIME.with(|cell| {
                let borrow = cell.borrow();
                let Some(ref rt) = *borrow else { return };

                let displays = matching_displays(&rt.cfg);
                let disp_summary = if let Some(d) = displays.first() {
                    format!(
                        "OLED Guard — {} ({}Hz, {}, Static Grey {:.0}%)",
                        d.friendly_name,
                        d.current_hz,
                        if d.hdr_enabled { "HDR" } else { "SDR" },
                        rt.last_static_grey_pct
                    )
                } else {
                    "OLED Guard — Active".to_string()
                };

                let _ = AppendMenuW(
                    menu,
                    MF_STRING | MF_GRAYED,
                    0,
                    to_wide(&disp_summary).as_ptr(),
                );
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, null());

                let flag_icc = if rt.cfg.icc.enabled {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | flag_icc,
                    CMD_TOGGLE_ICC,
                    to_wide("Near-Black Crush Guard (MHC2 SDR + HDR)").as_ptr(),
                );

                let flag_dither = if rt.cfg.dither.enabled {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | flag_dither,
                    CMD_TOGGLE_DITHER,
                    to_wide("Smart Anti-Blob Dither (Static Grey Menus)").as_ptr(),
                );

                let flag_stab = if rt.cfg.stabilizer.enabled {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | flag_stab,
                    CMD_TOGGLE_STABILIZER,
                    to_wide("Steady Desktop Refresh Stabilizer").as_ptr(),
                );

                let flag_cap = if rt.stabilizer.manual_menu_cap_active {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
                let cap_label = format!(
                    "Menu Anti-Flicker {}Hz Cap (Ctrl+Alt+Shift+F)",
                    rt.cfg.stabilizer.menu_anti_flicker_hz
                );
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | flag_cap,
                    CMD_TOGGLE_MENU_CAP,
                    to_wide(&cap_label).as_ptr(),
                );

                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, null());

                let p_bal = if rt.cfg.preset == GuardPreset::WoledBalanced {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | p_bal,
                    CMD_PRESET_BALANCED,
                    to_wide("Preset: WOLED Balanced (LG 27GR95QE Recommended)").as_ptr(),
                );

                let p_str = if rt.cfg.preset == GuardPreset::WoledStrong {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | p_str,
                    CMD_PRESET_STRONG,
                    to_wide("Preset: WOLED Strong Anti-Crush").as_ptr(),
                );

                let p_qd = if rt.cfg.preset == GuardPreset::QdoledSubtle {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | p_qd,
                    CMD_PRESET_QDOLED,
                    to_wide("Preset: QD-OLED Subtle").as_ptr(),
                );

                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, null());

                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    CMD_OPEN_DIAGNOSTIC,
                    to_wide("Open Grey / Blob / VRR Diagnostic Test Pattern").as_ptr(),
                );
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    CMD_OPEN_CONFIG_DIR,
                    to_wide("Open Config Folder").as_ptr(),
                );

                let auto_flag = if is_autostart_enabled() {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | auto_flag,
                    CMD_TOGGLE_AUTOSTART,
                    to_wide("Start Automatically with Windows").as_ptr(),
                );

                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, null());
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    CMD_REVERT_AND_EXIT,
                    to_wide("Revert All Profiles & Exit").as_ptr(),
                );
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    CMD_EXIT_KEEP_ICC,
                    to_wide("Exit (Keep MHC2 Profile Active)").as_ptr(),
                );
            });

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);

            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                hwnd,
                null(),
            ) as usize;
            DestroyMenu(menu);

            if cmd == 0 {
                return;
            }

            RUNTIME.with(|cell| {
                let Ok(mut borrow) = cell.try_borrow_mut() else { return };
                let Some(ref mut rt) = *borrow else { return };

                match cmd {
                    CMD_TOGGLE_ICC => {
                        rt.cfg.icc.enabled = !rt.cfg.icc.enabled;
                        if rt.cfg.icc.enabled {
                            let _ = apply_mhc2_profiles(&rt.cfg);
                        } else {
                            let _ = remove_mhc2_profiles(&rt.cfg);
                        }
                        let _ = rt.cfg.save();
                    }
                    CMD_TOGGLE_DITHER => {
                        rt.cfg.dither.enabled = !rt.cfg.dither.enabled;
                        if !rt.cfg.dither.enabled {
                            if let Some(ref mut ov) = rt.overlay {
                                ov.hide();
                            }
                        }
                        let _ = rt.cfg.save();
                    }
                    CMD_TOGGLE_STABILIZER => {
                        rt.cfg.stabilizer.enabled = !rt.cfg.stabilizer.enabled;
                        if !rt.cfg.stabilizer.enabled && !rt.stabilizer.manual_menu_cap_active {
                            restore_original_refresh_rates(&mut rt.stabilizer);
                        }
                        let _ = rt.cfg.save();
                    }
                    CMD_TOGGLE_MENU_CAP => {
                        rt.stabilizer.manual_menu_cap_active =
                            !rt.stabilizer.manual_menu_cap_active;
                        if !rt.stabilizer.manual_menu_cap_active {
                            restore_original_refresh_rates(&mut rt.stabilizer);
                        }
                        tick_stabilizer(&mut rt.stabilizer, &rt.cfg);
                    }
                    CMD_PRESET_BALANCED => {
                        rt.cfg.apply_preset(GuardPreset::WoledBalanced);
                        if rt.cfg.icc.enabled {
                            let _ = apply_mhc2_profiles(&rt.cfg);
                        }
                        let _ = rt.cfg.save();
                    }
                    CMD_PRESET_STRONG => {
                        rt.cfg.apply_preset(GuardPreset::WoledStrong);
                        if rt.cfg.icc.enabled {
                            let _ = apply_mhc2_profiles(&rt.cfg);
                        }
                        let _ = rt.cfg.save();
                    }
                    CMD_PRESET_QDOLED => {
                        rt.cfg.apply_preset(GuardPreset::QdoledSubtle);
                        if rt.cfg.icc.enabled {
                            let _ = apply_mhc2_profiles(&rt.cfg);
                        }
                        let _ = rt.cfg.save();
                    }
                    CMD_OPEN_DIAGNOSTIC => {
                        if let Ok(path) = write_diagnostic_html() {
                            open_in_shell(&path);
                        }
                    }
                    CMD_OPEN_CONFIG_DIR => {
                        let dir = AppConfig::config_dir();
                        let _ = std::fs::create_dir_all(&dir);
                        open_in_shell(&dir);
                    }
                    CMD_TOGGLE_AUTOSTART => {
                        set_autostart(!is_autostart_enabled());
                    }
                    CMD_REVERT_AND_EXIT => {
                        let _ = remove_mhc2_profiles(&rt.cfg);
                        restore_original_refresh_rates(&mut rt.stabilizer);
                        revert_on_exit = true;
                    }
                    CMD_EXIT_KEEP_ICC => {
                        restore_original_refresh_rates(&mut rt.stabilizer);
                        revert_on_exit = true;
                    }
                    _ => {}
                }
            });

            if revert_on_exit {
                PostQuitMessage(0);
            }
        }
    }
}
