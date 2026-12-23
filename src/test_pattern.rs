use crate::config::AppConfig;
use std::fs;
use std::path::PathBuf;

/// Writes a self-contained HTML diagnostic test suite to disk so the user can visually verify:
/// 1. Near-black grey steps (RGB 0..24) — confirming RGB 0 is pure 0-nit black while RGB 1..12 don't crush
/// 2. Static Grey Menu "Black Blob" Stress Test — high-contrast static menu over adjustable 3%..15% dark grey
/// 3. VRR Frame-Time Fluctuation Simulator — intentional erratic FPS swings (45 <-> 240 FPS) to test VRR flicker
pub fn write_diagnostic_html() -> Result<PathBuf, String> {
    let dir = AppConfig::config_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create config dir: {e}"))?;
    let path = dir.join("oled-guard-diagnostic.html");
    fs::write(&path, DIAGNOSTIC_HTML)
        .map_err(|e| format!("Failed to write diagnostic HTML: {e}"))?;
    Ok(path)
}

pub const DIAGNOSTIC_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>OLED Guard — Grey Uniformity, Static Blob & VRR Flicker Diagnostic</title>
<style>
  :root { --bg-grey: 18; }
  * { box-sizing: border-box; margin: 0; padding: 0; font-family: system-ui, -apple-system, Segoe UI, sans-serif; }
  body {
    background-color: rgb(var(--bg-grey), var(--bg-grey), var(--bg-grey));
    color: #e4e4e7;
    min-height: 100vh;
    display: flex;
    flex-direction: column;
    transition: background-color 0.08s linear;
  }
  header {
    background: rgba(10, 10, 12, 0.88);
    border-bottom: 1px solid #27272a;
    padding: 14px 24px;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
  }
  header h1 { font-size: 16px; font-weight: 600; letter-spacing: -0.01em; }
  .controls { display: flex; flex-wrap: wrap; gap: 16px; align-items: center; font-size: 13px; }
  .controls label { display: flex; align-items: center; gap: 8px; }
  button {
    background: #27272a; color: #fafafa; border: 1px solid #3f3f46;
    padding: 6px 12px; border-radius: 6px; cursor: pointer; font-size: 13px;
  }
  button.active { background: #2563eb; border-color: #3b82f6; }
  main {
    flex: 1; display: grid; grid-template-columns: 320px 1fr; gap: 28px;
    padding: 32px; align-items: start;
  }
  .static-menu-card {
    background: #18181b; border: 2px solid #f4f4f5; border-radius: 10px;
    padding: 20px; box-shadow: 0 12px 32px rgba(0,0,0,0.45);
  }
  .static-menu-card h2 { font-size: 15px; color: #ffffff; margin-bottom: 10px; }
  .menu-item {
    padding: 10px 12px; border-radius: 6px; margin-top: 8px;
    background: #27272a; color: #ffffff; font-weight: 600; font-size: 13px;
    display: flex; justify-content: space-between;
  }
  .panel {
    background: rgba(9, 9, 11, 0.55); border: 1px solid rgba(255,255,255,0.08);
    border-radius: 10px; padding: 20px;
  }
  .panel h3 { font-size: 14px; margin-bottom: 12px; color: #f4f4f5; }
  .swatches {
    display: grid; grid-template-columns: repeat(auto-fill, minmax(72px, 1fr)); gap: 8px;
  }
  .swatch {
    height: 64px; border: 1px solid rgba(255,255,255,0.07); border-radius: 6px;
    display: flex; flex-direction: column; justify-content: flex-end;
    padding: 6px; font-size: 11px; color: #a1a1aa;
  }
  .timer-badge {
    font-variant-numeric: tabular-nums; font-weight: 600; color: #60a5fa;
  }
  canvas { width: 100%; height: 48px; border-radius: 6px; margin-top: 12px; background: #000; }
</style>
</head>
<body>
<header>
  <h1>OLED Guard Diagnostic — Near-Black Crush, Static Grey Blob & VRR Flicker</h1>
  <div class="controls">
    <label>
      Background Grey: <strong id="greyLabel">RGB(18,18,18) / ~7%</strong>
      <input type="range" id="greySlider" min="0" max="64" value="18">
    </label>
    <button id="vrrBtn">Simulate Erratic VRR Menu FPS: OFF</button>
    <button id="fsBtn">Fullscreen (F11)</button>
    <span>Static Hold Timer: <span class="timer-badge" id="holdTimer">0s</span></span>
  </div>
</header>
<main>
  <div class="static-menu-card">
    <h2>HIGH-CONTRAST STATIC MENU</h2>
    <p style="font-size:12px;color:#a1a1aa;line-height:1.5;margin-bottom:10px;">
      Leave this menu still over the dark grey background for 45–90 seconds. Without OLED Guard,
      WOLED LEA/CPC static dimming can push surrounding dark grey below 0 nits (growing black blob).
    </p>
    <div class="menu-item"><span>INVENTORY</span><span>[TAB]</span></div>
    <div class="menu-item"><span>LOADOUT &amp; SKILLS</span><span>[K]</span></div>
    <div class="menu-item"><span>MAP &amp; QUESTS</span><span>[M]</span></div>
    <div class="menu-item"><span>GRAPHICS SETTINGS</span><span>[ESC]</span></div>
  </div>

  <div class="panel">
    <h3>Near-Black Reference Steps (RGB 0 = True 0-Nit OLED Black; RGB 1–16 Should Remain Distinct)</h3>
    <div class="swatches" id="swatches"></div>
    <canvas id="vrrCanvas" width="600" height="48"></canvas>
    <p style="font-size:12px;color:#a1a1aa;margin-top:8px;" id="fpsReadout">
      VRR Stress Animator idle. Toggle "Simulate Erratic VRR Menu FPS" above to alternate fast/stalled frames.
    </p>
  </div>
</main>
<script>
  const swatchesEl = document.getElementById('swatches');
  const levels = [0, 1, 2, 3, 4, 5, 6, 8, 10, 12, 14, 16, 20, 24, 30, 38];
  for (const v of levels) {
    const d = document.createElement('div');
    d.className = 'swatch';
    d.style.backgroundColor = `rgb(${v},${v},${v})`;
    d.innerHTML = `<span>RGB ${v}</span><span>${((v/255)*100).toFixed(1)}%</span>`;
    swatchesEl.appendChild(d);
  }

  const slider = document.getElementById('greySlider');
  const label = document.getElementById('greyLabel');
  let staticStart = Date.now();
  slider.addEventListener('input', () => {
    const v = Number(slider.value);
    document.documentElement.style.setProperty('--bg-grey', v);
    label.textContent = `RGB(${v},${v},${v}) / ~${((v/255)*100).toFixed(1)}%`;
    staticStart = Date.now();
  });

  setInterval(() => {
    const s = Math.floor((Date.now() - staticStart) / 1000);
    document.getElementById('holdTimer').textContent = `${s}s`;
  }, 500);

  document.getElementById('fsBtn').addEventListener('click', () => {
    if (!document.fullscreenElement) document.documentElement.requestFullscreen();
    else document.exitFullscreen();
  });

  let vrrSim = false;
  const vrrBtn = document.getElementById('vrrBtn');
  const canvas = document.getElementById('vrrCanvas');
  const ctx = canvas.getContext('2d');
  let xPos = 0;
  let frameIdx = 0;

  vrrBtn.addEventListener('click', () => {
    vrrSim = !vrrSim;
    vrrBtn.classList.toggle('active', vrrSim);
    vrrBtn.textContent = `Simulate Erratic VRR Menu FPS: ${vrrSim ? 'ON' : 'OFF'}`;
    if (vrrSim) requestAnimationFrame(loop);
  });

  function loop() {
    if (!vrrSim) return;
    frameIdx++;
    // Intentionally stall every 5th frame by 22ms to provoke wild 45Hz <-> 240Hz VRR swings
    if (frameIdx % 5 === 0) {
      const t0 = performance.now();
      while (performance.now() - t0 < 22) {}
    }
    ctx.fillStyle = '#09090b';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    xPos = (xPos + 7) % canvas.width;
    ctx.fillStyle = '#3b82f6';
    ctx.fillRect(xPos, 8, 36, 32);
    requestAnimationFrame(loop);
  }
</script>
</body>
</html>
"#;
