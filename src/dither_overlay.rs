use crate::config::DitherGuardConfig;

pub const SAMPLE_GRID_W: usize = 64;
pub const SAMPLE_GRID_H: usize = 36;
pub const SAMPLE_COUNT: usize = SAMPLE_GRID_W * SAMPLE_GRID_H;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticGreyAnalysis {
    pub grey_ratio: f32,
    pub static_grey_ratio: f32,
    pub user_idle_secs: u64,
    pub afk_paused: bool,
    pub should_pulse: bool,
}

/// Cross-platform static dark-grey screen analyzer.
/// Evaluates a downsampled 64x36 BGRA frame buffer to determine whether static
/// dark/mid-grey menus or UI backgrounds are displayed while the user is active.
pub struct StaticGreyDetector {
    prev_luma: Vec<u8>,
    has_prev: bool,
}

impl Default for StaticGreyDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl StaticGreyDetector {
    pub fn new() -> Self {
        Self {
            prev_luma: vec![0u8; SAMPLE_COUNT],
            has_prev: false,
        }
    }

    /// Analyzes a `SAMPLE_COUNT * 4` byte BGRA buffer.
    pub fn analyze_bgra_grid(
        &mut self,
        bgra: &[u8],
        user_idle_secs: u64,
        cfg: &DitherGuardConfig,
    ) -> StaticGreyAnalysis {
        let total = (bgra.len() / 4).min(SAMPLE_COUNT);
        if total == 0 {
            return StaticGreyAnalysis {
                grey_ratio: 0.0,
                static_grey_ratio: 0.0,
                user_idle_secs,
                afk_paused: user_idle_secs >= cfg.afk_timeout_secs,
                should_pulse: false,
            };
        }

        let mut grey_tiles = 0usize;
        let mut static_grey_tiles = 0usize;

        for i in 0..total {
            let b = bgra[i * 4];
            let g = bgra[i * 4 + 1];
            let r = bgra[i * 4 + 2];

            let luma = (((77u32 * r as u32) + (150u32 * g as u32) + (29u32 * b as u32)) >> 8) as u8;
            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            let chroma = max_c - min_c;

            let is_grey = luma >= cfg.grey_min_luma
                && luma <= cfg.grey_max_luma
                && chroma <= cfg.max_chroma_delta;

            if is_grey {
                grey_tiles += 1;
                if self.has_prev && self.prev_luma[i].abs_diff(luma) <= 2 {
                    static_grey_tiles += 1;
                }
            }
            self.prev_luma[i] = luma;
        }

        self.has_prev = true;

        let grey_ratio = (grey_tiles as f32) / (total as f32);
        let static_grey_ratio = (static_grey_tiles as f32) / (total as f32);
        let afk_paused = user_idle_secs >= cfg.afk_timeout_secs;
        let should_pulse = cfg.enabled
            && !afk_paused
            && static_grey_ratio >= cfg.static_grey_ratio_threshold;

        StaticGreyAnalysis {
            grey_ratio,
            static_grey_ratio,
            user_idle_secs,
            afk_paused,
            should_pulse,
        }
    }

    pub fn reset(&mut self) {
        self.has_prev = false;
    }
}

/// True when the Windows shell reports that a fullscreen app (a game, video or presentation)
/// owns the screen: `QUNS_BUSY` (2), `QUNS_RUNNING_D3D_FULL_SCREEN` (3) or
/// `QUNS_PRESENTATION_MODE` (4).
///
/// The anti-blob overlay is a topmost window over the whole desktop. Showing it over a
/// fullscreen game forces DWM composition, which drops the game out of independent flip:
/// with G-SYNC set to "fullscreen only" VRR switches off for the pulse and back on after it,
/// which is exactly the kind of refresh change that causes OLED VRR flicker and stutter.
pub fn is_fullscreen_notification_state(state: i32) -> bool {
    matches!(state, 2..=4)
}

/// Fills a premultiplied BGRA buffer with a sub-pixel checkerboard dither pattern.
/// Alternating pixels use `(0,0,0, alpha)` and `(alpha,alpha,alpha, alpha)` so net average
/// luminance shift across any 2x2 pixel quad is strictly 0.000%, while individual sub-pixels
/// modulate by `±amplitude_lsb` between Phase 0 and Phase 1 to reset OLED static-logo timers.
pub fn fill_checkerboard_premultiplied_bgra(
    buf: &mut [u8],
    width: usize,
    height: usize,
    amplitude_lsb: u8,
    phase: u8,
) {
    let a = amplitude_lsb.clamp(1, 6);
    for y in 0..height {
        let row_offset = y * width * 4;
        for x in 0..width {
            let idx = row_offset + x * 4;
            if idx + 3 >= buf.len() {
                return;
            }
            let bright = ((x + y + (phase as usize)) & 1) == 0;
            if bright {
                // Premultiplied white at alpha `a`: B=a, G=a, R=a, A=a
                buf[idx] = a;
                buf[idx + 1] = a;
                buf[idx + 2] = a;
                buf[idx + 3] = a;
            } else {
                // Premultiplied black at alpha `a`: B=0, G=0, R=0, A=a
                buf[idx] = 0;
                buf[idx + 1] = 0;
                buf[idx + 2] = 0;
                buf[idx + 3] = a;
            }
        }
    }
}

#[cfg(windows)]
pub mod win_overlay {
    use super::*;
    use crate::icc_mhc2::win_provision::to_wide;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BLENDFUNCTION, BITMAPINFO, BITMAPINFOHEADER,
        CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject,
        DIB_RGB_COLORS, GetDC, GetDIBits, HALFTONE, HBITMAP, ReleaseDC, SRCCOPY, SelectObject,
        SetStretchBltMode, StretchBlt,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows_sys::Win32::UI::Shell::SHQueryUserNotificationState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, RegisterClassW,
        SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE,
        SW_SHOWNOACTIVATE, SetWindowDisplayAffinity, ShowWindow, ULW_ALPHA, UpdateLayeredWindow,
        WDA_EXCLUDEFROMCAPTURE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    unsafe extern "system" fn overlay_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// True while a fullscreen game, video or presentation is in front (see
    /// [`is_fullscreen_notification_state`]). Pulses must be skipped then.
    pub fn fullscreen_app_in_foreground() -> bool {
        let mut state = 0i32;
        let hr = unsafe { SHQueryUserNotificationState(&mut state) };
        hr >= 0 && is_fullscreen_notification_state(state)
    }

    /// Queries seconds elapsed since last user keyboard/mouse input via Win32 `GetLastInputInfo`.
    pub fn query_user_idle_secs() -> u64 {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        let ok = unsafe { GetLastInputInfo(&mut lii) };
        if ok == 0 {
            return 0;
        }
        let now = unsafe { GetTickCount() };
        let elapsed_ms = now.wrapping_sub(lii.dwTime);
        (elapsed_ms / 1000) as u64
    }

    /// Captures a downsampled `64x36` BGRA grid of the primary screen for static-grey detection.
    pub fn sample_screen_grid_bgra(out_bgra: &mut [u8]) -> bool {
        if out_bgra.len() < SAMPLE_COUNT * 4 {
            return false;
        }
        unsafe {
            let screen_dc = GetDC(null_mut());
            if screen_dc.is_null() {
                return false;
            }
            let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let w = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
            let h = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);

            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_null() {
                ReleaseDC(null_mut(), screen_dc);
                return false;
            }

            let bmp = CreateCompatibleBitmap(screen_dc, SAMPLE_GRID_W as i32, SAMPLE_GRID_H as i32);
            if bmp.is_null() {
                DeleteDC(mem_dc);
                ReleaseDC(null_mut(), screen_dc);
                return false;
            }

            let old = SelectObject(mem_dc, bmp);
            SetStretchBltMode(mem_dc, HALFTONE);
            let blt_ok = StretchBlt(
                mem_dc,
                0,
                0,
                SAMPLE_GRID_W as i32,
                SAMPLE_GRID_H as i32,
                screen_dc,
                x,
                y,
                w,
                h,
                SRCCOPY,
            );

            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = SAMPLE_GRID_W as i32;
            bmi.bmiHeader.biHeight = -(SAMPLE_GRID_H as i32); // top-down
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;

            let lines = if blt_ok != 0 {
                GetDIBits(
                    mem_dc,
                    bmp,
                    0,
                    SAMPLE_GRID_H as u32,
                    out_bgra.as_mut_ptr() as *mut _,
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            } else {
                0
            };

            SelectObject(mem_dc, old);
            DeleteObject(bmp);
            DeleteDC(mem_dc);
            ReleaseDC(null_mut(), screen_dc);
            lines > 0
        }
    }

    pub struct DitherOverlayWindow {
        hwnd: HWND,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        visible: bool,
        cached_amp: u8,
        phase: u8,
        /// The two checkerboard phases, built once per (width, height, amplitude) instead of
        /// allocating and filling a full-desktop bitmap on every 45 ms pulse step.
        phase_bitmaps: [HBITMAP; 2],
        bitmap_key: (i32, i32, u8),
    }

    impl DitherOverlayWindow {
        pub fn new() -> Result<Self, String> {
            unsafe {
                let hinstance = GetModuleHandleW(null());
                let class_name = to_wide("OledGuardAntiBlobOverlayClass");

                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(overlay_wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: null_mut(),
                    hCursor: null_mut(),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: class_name.as_ptr(),
                };
                let _ = RegisterClassW(&wc);

                let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
                let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
                let width = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(640);
                let height = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(480);

                let ex_style = WS_EX_TOPMOST
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE;

                let hwnd = CreateWindowExW(
                    ex_style,
                    class_name.as_ptr(),
                    to_wide("OLED Guard Anti-Blob Overlay").as_ptr(),
                    WS_POPUP,
                    x,
                    y,
                    width,
                    height,
                    null_mut(),
                    null_mut(),
                    hinstance,
                    null(),
                );

                if hwnd.is_null() {
                    return Err("Failed to create click-through Anti-Blob overlay window".into());
                }

                // Exclude from screenshots, OBS, and our own screen grey detector!
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

                Ok(Self {
                    hwnd,
                    x,
                    y,
                    width,
                    height,
                    visible: false,
                    cached_amp: 0,
                    phase: 0,
                    phase_bitmaps: [null_mut(), null_mut()],
                    bitmap_key: (0, 0, 0),
                })
            }
        }

        /// Renders one phase of the sub-pixel checkerboard pulse via `UpdateLayeredWindow`.
        fn free_bitmaps(&mut self) {
            for b in &mut self.phase_bitmaps {
                if !b.is_null() {
                    unsafe { DeleteObject(*b) };
                    *b = null_mut();
                }
            }
        }

        /// (Re)builds both phase bitmaps when the desktop size or amplitude changed.
        unsafe fn ensure_bitmaps(&mut self, screen_dc: windows_sys::Win32::Graphics::Gdi::HDC) -> bool {
            let key = (self.width, self.height, self.cached_amp);
            if self.bitmap_key == key && self.phase_bitmaps.iter().all(|b| !b.is_null()) {
                return true;
            }
            self.free_bitmaps();
            self.bitmap_key = (0, 0, 0);

            let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = self.width;
            bmi.bmiHeader.biHeight = -self.height; // top-down DIB
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;

            let byte_len = (self.width as usize) * (self.height as usize) * 4;
            let row_bytes = (self.width as usize) * 4;
            for phase in 0..2u8 {
                let mut bits_ptr: *mut core::ffi::c_void = null_mut();
                let dib = unsafe {
                    CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, null_mut(), 0)
                };
                if dib.is_null() || bits_ptr.is_null() {
                    if !dib.is_null() {
                        unsafe { DeleteObject(dib) };
                    }
                    self.free_bitmaps();
                    return false;
                }
                let slice = unsafe { std::slice::from_raw_parts_mut(bits_ptr as *mut u8, byte_len) };
                // Fast row-pair fill: row 0 & row 1 repeat vertically across the entire screen
                if self.height >= 2 {
                    fill_checkerboard_premultiplied_bgra(
                        &mut slice[0..row_bytes * 2],
                        self.width as usize,
                        2,
                        self.cached_amp,
                        phase,
                    );
                    let pair_bytes = row_bytes * 2;
                    let mut offset = pair_bytes;
                    while offset + pair_bytes <= byte_len {
                        slice.copy_within(0..pair_bytes, offset);
                        offset += pair_bytes;
                    }
                    if offset < byte_len {
                        slice.copy_within(0..row_bytes, offset);
                    }
                } else {
                    fill_checkerboard_premultiplied_bgra(
                        slice,
                        self.width as usize,
                        self.height as usize,
                        self.cached_amp,
                        phase,
                    );
                }
                self.phase_bitmaps[phase as usize] = dib;
            }
            self.bitmap_key = key;
            true
        }

        /// Renders one phase of the sub-pixel checkerboard pulse via `UpdateLayeredWindow`.
        pub fn step_pulse(&mut self, amplitude_lsb: u8) {
            unsafe {
                self.x = GetSystemMetrics(SM_XVIRTUALSCREEN);
                self.y = GetSystemMetrics(SM_YVIRTUALSCREEN);
                self.width = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(640);
                self.height = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(480);
                self.phase ^= 1;
                self.cached_amp = amplitude_lsb.clamp(1, 6);

                let screen_dc = GetDC(null_mut());
                if screen_dc.is_null() {
                    return;
                }
                if !self.ensure_bitmaps(screen_dc) {
                    ReleaseDC(null_mut(), screen_dc);
                    return;
                }
                let mem_dc = CreateCompatibleDC(screen_dc);
                if mem_dc.is_null() {
                    ReleaseDC(null_mut(), screen_dc);
                    return;
                }

                let old = SelectObject(mem_dc, self.phase_bitmaps[self.phase as usize]);
                let pt_dst = POINT {
                    x: self.x,
                    y: self.y,
                };
                let size = SIZE {
                    cx: self.width,
                    cy: self.height,
                };
                let pt_src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };

                if !self.visible {
                    ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    self.visible = true;
                }

                let _ = UpdateLayeredWindow(
                    self.hwnd,
                    screen_dc,
                    &pt_dst,
                    &size,
                    mem_dc,
                    &pt_src,
                    0,
                    &blend,
                    ULW_ALPHA,
                );

                SelectObject(mem_dc, old);
                DeleteDC(mem_dc);
                ReleaseDC(null_mut(), screen_dc);
            }
        }

        /// Hides the overlay completely between brief pulses so DWM incurs zero composition overhead.
        pub fn hide(&mut self) {
            if self.visible && !self.hwnd.is_null() {
                unsafe {
                    ShowWindow(self.hwnd, SW_HIDE);
                }
                self.visible = false;
            }
        }
    }

    impl Drop for DitherOverlayWindow {
        fn drop(&mut self) {
            self.free_bitmaps();
            if !self.hwnd.is_null() {
                unsafe {
                    ShowWindow(self.hwnd, SW_HIDE);
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }
}
