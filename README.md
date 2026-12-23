# OLED Guard (`oled-guard.exe`)

A single-binary, zero-dependency **universal Windows 11 OLED companion** built in Rust to mitigate the three most distracting WOLED & QD-OLED desktop/menu artifacts—across **any GPU** (NVIDIA, AMD, Intel) and **any OLED monitor** (LG `27GR95QE` / UltraGear / C-Series, ASUS ROG, MSI, Samsung Odyssey, Alienware):

1. **Near-Black Crush Guard (Microsoft `MHC2` + `vcgt` ICC v4 Pipeline — SDR & HDR)**
   - Uses Windows 10/11's GPU-accelerated **Microsoft Hardware Calibration (`MHC2`)** pipeline (`ColorProfileAddDisplayAssociation` per-user scope—no Administrator prompt or monitor firmware flashing required).
   - Preserves **`RGB(0, 0, 0)` at exact `0.0` nits** (true pixel-off OLED black), while smoothly lifting near-black greys (`~1%–8%` dark grey in SDR and below `~1 nit` in `ST.2084` PQ HDR with the default knee) above the OLED TCON's black-crush cliff so static dimming never collapses dark-grey menus into a spreading pitch-black blob.
   - Leaves HDR highlights above the dark-grey toe **100% bit-for-bit untouched** and automatically reapplies on monitor sleep/wake or HDR toggles (`WM_DISPLAYCHANGE`).

2. **Smart Anti-Blob Temporal Dither Overlay (In-Game Menus & Grey Desktop Apps)**
   - Samples a lightweight `64×36` screen grid once per second (`<0.05%` CPU). When static dark/mid-grey UI regions are detected while you are actively using the PC, briefly pulses an imperceptible `±1 LSB` (`1/255`) zero-DC checkerboard phase flip (`360 ms` every `~3.8 s`) over a click-through `WDA_EXCLUDEFROMCAPTURE` layered window.
   - Prevents OLED static-logo / `LEA Refresh` dimming masks from accumulating and growing dark blobs around static menus—and **automatically pauses when you go AFK (`90s` default)** so native burn-in protection and screen sleep work normally.

3. **Universal Refresh-Rate & VRR Menu Stabilizer**
   - Sets your monitor to its maximum refresh rate once at start (and again after the menu cap ends) without overriding later manual changes, plus provides an instant global hotkey (**`Ctrl + Alt + Shift + F`**) and optional per-app watchlist to cap refresh rate (e.g. `120 Hz`) in erratic in-game menus where wild `48–240 Hz` VRR swings cause gamma flicker.

---

## Quick Start (Windows 11)

### Option A: System Tray App (Recommended)
Double-click `oled-guard.exe` (or run `oled-guard.exe tray`).
- **Right-click the Shield icon** in the Windows 11 system tray to:
  - Toggle **Near-Black Crush Guard**, **Smart Anti-Blob Dither**, or **Refresh Stabilizer**
  - Switch presets: **`WOLED Balanced`** (recommended for LG `27GR95QE`), **`WOLED Strong Anti-Crush`**, or **`QD-OLED Subtle`**
  - Press **`Ctrl + Alt + Shift + F`** inside any flickering game menu to toggle the Menu Anti-Flicker Refresh Cap
  - Launch the built-in **Grey / Blob / VRR Diagnostic Test Pattern** in your browser
  - Enable **Start Automatically with Windows** or click **Revert All Profiles & Exit** at any time

### Option B: Command-Line (PowerShell / Terminal)

```powershell
# Inspect detected displays, refresh rates, HDR status, and active settings
.\oled-guard.exe status

# Apply SDR + HDR MHC2 Near-Black Crush Guard immediately
.\oled-guard.exe apply --preset woled-balanced

# Target a specific monitor by name or tune custom SDR/HDR toe lift
.\oled-guard.exe apply --monitor "27GR95QE" --sdr-toe-lift 0.016 --hdr-toe-lift 0.013

# Open the interactive dark-grey & static-menu diagnostic HTML suite
.\oled-guard.exe test-pattern

# Export standalone .icm files without installing
.\oled-guard.exe export-icc --preset woled-balanced --output .\oled-guard-sdr.icm
.\oled-guard.exe export-icc --preset woled-balanced --hdr --output .\oled-guard-hdr.icm

# Cleanly remove OLED Guard MHC2 color profiles and restore native defaults
.\oled-guard.exe revert
```

---

## Configuration

Settings are saved automatically at `%APPDATA%\OledGuard\config.toml` and can be customized freely (toe-lift strength, pulse interval, AFK timeout, menu anti-flicker Hz, and watchlist executables).

## Building from Source

```bash
# Run unit tests
cargo test

# Native Windows build
cargo build --release
```
