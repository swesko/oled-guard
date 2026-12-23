use crate::config::IccGuardConfig;

/// Chromaticity coordinates (CIE 1931 xy) + luminance metadata for a target display.
/// Populated dynamically from the OS/EDID on Windows, or sensible OLED defaults when offline.
#[derive(Debug, Clone, Copy)]
pub struct DisplayColorMetadata {
    pub red_xy: (f64, f64),
    pub green_xy: (f64, f64),
    pub blue_xy: (f64, f64),
    pub white_xy: (f64, f64),
    pub min_luminance_nits: f64,
    pub peak_luminance_nits: f64,
    pub full_frame_luminance_nits: f64,
}

impl DisplayColorMetadata {
    /// Standard sRGB / Rec.709 primaries with OLED luminance metadata
    pub fn default_sdr(cfg: &IccGuardConfig) -> Self {
        Self {
            red_xy: (0.6400, 0.3300),
            green_xy: (0.3000, 0.6000),
            blue_xy: (0.1500, 0.0600),
            white_xy: (0.3127, 0.3290),
            min_luminance_nits: 0.0001,
            peak_luminance_nits: cfg.fallback_peak_nits.max(250.0),
            full_frame_luminance_nits: cfg.fallback_full_frame_nits.max(120.0),
        }
    }

    /// DCI-P3 D65 wide-gamut OLED primaries (typical native gamut of WOLED & QD-OLED monitors)
    pub fn default_hdr_p3(cfg: &IccGuardConfig) -> Self {
        Self {
            red_xy: (0.6800, 0.3200),
            green_xy: (0.2650, 0.6900),
            blue_xy: (0.1500, 0.0600),
            white_xy: (0.3127, 0.3290),
            min_luminance_nits: 0.0001,
            peak_luminance_nits: cfg.fallback_peak_nits.max(400.0),
            full_frame_luminance_nits: cfg.fallback_full_frame_nits.max(150.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalMode {
    Sdr,
    HdrPq,
}

/// Prefix shared by every color profile file OLED Guard writes (used to find them again on revert).
pub const PROFILE_FILE_PREFIX: &str = "oled-guard-mhc2-";

/// Per-monitor profile file name, e.g. `oled-guard-mhc2-sdr-1a2b3c4d.icm`.
/// Each display gets its own file so one monitor's profile never overwrites another's.
/// `device_key` is the monitor device path (stable across reboots), or the GDI name as a fallback.
pub fn profile_file_name(device_key: &str, hdr: bool) -> String {
    // FNV-1a 32-bit: tiny, stable, no extra dependency
    let mut h: u32 = 0x811c_9dc5;
    for b in device_key.to_lowercase().bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    format!(
        "{PROFILE_FILE_PREFIX}{}-{h:08x}.icm",
        if hdr { "hdr" } else { "sdr" }
    )
}

/// ST.2084 (PQ) EOTF: normalized code value 0..1 -> luminance in nits.
pub fn pq_to_nits(e: f64) -> f64 {
    const M1: f64 = 2610.0 / 16384.0;
    const M2: f64 = 2523.0 / 4096.0 * 128.0;
    const C1: f64 = 3424.0 / 4096.0;
    const C2: f64 = 2413.0 / 4096.0 * 32.0;
    const C3: f64 = 2392.0 / 4096.0 * 32.0;
    let p = e.clamp(0.0, 1.0).powf(1.0 / M2);
    let num = (p - C1).max(0.0);
    let den = C2 - C3 * p;
    10000.0 * (num / den).powf(1.0 / M1)
}

/// Converts Unix seconds to a UTC (year, month, day, hour, minute, second) for the ICC header.
pub fn utc_from_unix(secs: u64) -> (u16, u16, u16, u16, u16, u16) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (
        y as u16,
        m as u16,
        d as u16,
        (rem / 3600) as u16,
        (rem % 3600 / 60) as u16,
        (rem % 60) as u16,
    )
}

/// Generates the 1D calibration LUT in wire-format space [0.0, 1.0].
///
/// Design properties:
/// 1. `lut[0] == 0.0` strictly: RGB(0,0,0) remains true 0-nit OLED pixel-off black.
/// 2. Smooth C1 Hermite near-black toe lift across `(0, knee]`: elevates dark grey shades
///    (e.g. 1%..8% grey) above the OLED TCON static-dimming black-crush threshold so
///    LEA/CPC dimming never collapses dark grey menus into a growing pitch-black blob.
/// 3. Strictly monotonically increasing (`lut[i+1] > lut[i]`) with zero gradient discontinuity.
pub fn build_near_black_guard_lut(cfg: &IccGuardConfig, mode: SignalMode) -> Vec<f64> {
    let n = cfg.lut_entries.clamp(64, 4096);
    let (toe_lift, knee, white_cap) = match mode {
        SignalMode::Sdr => (
            cfg.sdr_toe_lift.clamp(0.0, 0.05),
            cfg.sdr_toe_knee.clamp(0.03, 0.30),
            cfg.sdr_white_cap.clamp(0.90, 1.0),
        ),
        SignalMode::HdrPq => (
            cfg.hdr_pq_toe_lift.clamp(0.0, 0.04),
            cfg.hdr_pq_toe_knee.clamp(0.05, 0.28),
            1.0, // Never compress HDR peak highlights!
        ),
    };

    let mut lut = Vec::with_capacity(n);
    for i in 0..n {
        if i == 0 {
            lut.push(0.0);
            continue;
        }
        let x = (i as f64) / ((n - 1) as f64);
        let base = x * white_cap;

        let lifted = if toe_lift > 0.0 && x < knee {
            // Normalized position within the near-black toe region: t in (0, 1)
            let t = x / knee;
            // Smooth C1 decay envelope: E(0) = 1, E(1) = 0, E'(1) = 0
            // Rapidly engages at code 1/255 and smoothly vanishes at `knee` with zero kink.
            let decay = (1.0 - t) * (1.0 - t) * (1.0 + 0.5 * t);
            // Smooth ramp-in over the very first ~0.15% so ultra-deep 10-bit HDR shadows don't jump abruptly
            let micro_ramp = (x / 0.0025).min(1.0).sqrt();
            base + toe_lift * decay * micro_ramp
        } else {
            base
        };

        lut.push(lifted.clamp(0.0, 1.0));
    }

    // Enforce strict monotonicity to guarantee Windows MHC2 validation acceptance
    for i in 1..n {
        if lut[i] <= lut[i - 1] {
            lut[i] = (lut[i - 1] + 1.0 / 65535.0).min(1.0);
        }
    }
    lut
}

fn f64_to_s15fixed16(val: f64) -> i32 {
    let scaled = (val * 65536.0).round();
    scaled.clamp(i32::MIN as f64, i32::MAX as f64) as i32
}

fn xy_to_xyz(x: f64, y: f64) -> [f64; 3] {
    if y.abs() < 1e-6 {
        return [0.0, 0.0, 0.0];
    }
    [x / y, 1.0, (1.0 - x - y) / y]
}

fn mat3_mul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    out
}

fn mat3_vec(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn mat3_inv(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv_det = 1.0 / det;
    Some([
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * inv_det,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv_det,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv_det,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * inv_det,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv_det,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv_det,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * inv_det,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv_det,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv_det,
        ],
    ])
}

/// Computes Bradford chromatic adaptation matrix from source white XYZ to ICC PCS D50,
/// plus the D50-adapted RGB colorant XYZ columns required by ICC v4.
fn compute_pcs_colorants_and_chad(meta: &DisplayColorMetadata) -> ([[f64; 3]; 3], [f64; 3], [f64; 3], [f64; 3]) {
    const D50: [f64; 3] = [0.9642, 1.0000, 0.8249];
    const BRADFORD: [[f64; 3]; 3] = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    const BRADFORD_INV: [[f64; 3]; 3] = [
        [0.9869929, -0.1470543, 0.1599627],
        [0.4323053, 0.5183603, 0.0492912],
        [-0.0085287, 0.0400428, 0.9684867],
    ];

    let src_w = xy_to_xyz(meta.white_xy.0, meta.white_xy.1);
    let cone_src = mat3_vec(&BRADFORD, src_w);
    let cone_dst = mat3_vec(&BRADFORD, D50);

    let scale = [
        [cone_dst[0] / cone_src[0].max(1e-6), 0.0, 0.0],
        [0.0, cone_dst[1] / cone_src[1].max(1e-6), 0.0],
        [0.0, 0.0, cone_dst[2] / cone_src[2].max(1e-6)],
    ];
    let chad = mat3_mul(&mat3_mul(&BRADFORD_INV, &scale), &BRADFORD);

    let r_xyz = xy_to_xyz(meta.red_xy.0, meta.red_xy.1);
    let g_xyz = xy_to_xyz(meta.green_xy.0, meta.green_xy.1);
    let b_xyz = xy_to_xyz(meta.blue_xy.0, meta.blue_xy.1);

    let prim_mat = [
        [r_xyz[0], g_xyz[0], b_xyz[0]],
        [r_xyz[1], g_xyz[1], b_xyz[1]],
        [r_xyz[2], g_xyz[2], b_xyz[2]],
    ];

    let s = if let Some(inv) = mat3_inv(&prim_mat) {
        mat3_vec(&inv, src_w)
    } else {
        [0.4124, 0.3576, 0.1805]
    };

    let r_col = [r_xyz[0] * s[0], r_xyz[1] * s[0], r_xyz[2] * s[0]];
    let g_col = [g_xyz[0] * s[1], g_xyz[1] * s[1], g_xyz[2] * s[1]];
    let b_col = [b_xyz[0] * s[2], b_xyz[1] * s[2], b_xyz[2] * s[2]];

    (
        chad,
        mat3_vec(&chad, r_col),
        mat3_vec(&chad, g_col),
        mat3_vec(&chad, b_col),
    )
}

fn encode_xyz_tag(xyz: [f64; 3]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(20);
    buf.extend_from_slice(b"XYZ ");
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&f64_to_s15fixed16(xyz[0]).to_be_bytes());
    buf.extend_from_slice(&f64_to_s15fixed16(xyz[1]).to_be_bytes());
    buf.extend_from_slice(&f64_to_s15fixed16(xyz[2]).to_be_bytes());
    buf
}

fn encode_sf32_tag(values: &[f64]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(8 + values.len() * 4);
    buf.extend_from_slice(b"sf32");
    buf.extend_from_slice(&0u32.to_be_bytes());
    for &v in values {
        buf.extend_from_slice(&f64_to_s15fixed16(v).to_be_bytes());
    }
    buf
}

fn encode_mluc_tag(text: &str) -> Vec<u8> {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let str_byte_len = (utf16.len() * 2) as u32;
    let mut buf = Vec::with_capacity(28 + utf16.len() * 2);
    buf.extend_from_slice(b"mluc");
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&1u32.to_be_bytes()); // 1 record
    buf.extend_from_slice(&12u32.to_be_bytes()); // record size
    buf.extend_from_slice(b"enUS");
    buf.extend_from_slice(&str_byte_len.to_be_bytes());
    buf.extend_from_slice(&28u32.to_be_bytes()); // offset from start of mluc tag
    for ch in utf16 {
        buf.extend_from_slice(&ch.to_be_bytes());
    }
    buf
}

fn encode_gamma22_curv_tag() -> Vec<u8> {
    let mut buf = Vec::with_capacity(12);
    buf.extend_from_slice(b"curv");
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&1u32.to_be_bytes()); // 1 entry = u8Fixed8 gamma
    // 2.2 * 256 = 563 (0x0233)
    buf.extend_from_slice(&563u16.to_be_bytes());
    buf.extend_from_slice(&0u16.to_be_bytes()); // 4-byte alignment padding
    buf
}

fn encode_vcgt_tag(lut: &[f64]) -> Vec<u8> {
    // 256-entry 16-bit RGB table for legacy Windows Calibration Loader compatibility
    let entries = 256usize;
    let mut buf = Vec::with_capacity(18 + entries * 3 * 2);
    buf.extend_from_slice(b"vcgt");
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&0u32.to_be_bytes()); // formula/table type: 0 = table
    buf.extend_from_slice(&3u16.to_be_bytes()); // 3 channels (R, G, B)
    buf.extend_from_slice(&(entries as u16).to_be_bytes()); // 256 entries
    buf.extend_from_slice(&2u16.to_be_bytes()); // 2 bytes per entry (u16)

    for _channel in 0..3 {
        for i in 0..entries {
            let pos = (i as f64) / ((entries - 1) as f64) * ((lut.len() - 1) as f64);
            let idx = (pos.floor() as usize).min(lut.len() - 1);
            let next = (idx + 1).min(lut.len() - 1);
            let frac = pos - (idx as f64);
            let val = lut[idx] * (1.0 - frac) + lut[next] * frac;
            let u16_val = (val.clamp(0.0, 1.0) * 65535.0).round() as u16;
            buf.extend_from_slice(&u16_val.to_be_bytes());
        }
    }
    buf
}

/// Encodes the official Microsoft Hardware Calibration v2 (`MHC2`) private ICC tag.
///
/// Layout per Microsoft Learn specification:
/// - 0..4:   'MHC2' (0x4D484332)
/// - 4..8:   0 (reserved)
/// - 8..12:  uInt32Number: 1DLUT entry count (<= 4096)
/// - 12..16: s15Fixed16Number: ST.2086 min luminance in nits
/// - 16..20: s15Fixed16Number: ST.2086 peak luminance in nits
/// - 20..24: uInt32Number: byte offset to 3x4 XYZ adjustment matrix (36)
/// - 24..28: uInt32Number: byte offset to Red sf32 1DLUT
/// - 28..32: uInt32Number: byte offset to Green sf32 1DLUT
/// - 32..36: uInt32Number: byte offset to Blue sf32 1DLUT
/// - 36..84: 12 x s15Fixed16Number: 3x4 row-major identity matrix [1,0,0,0, 0,1,0,0, 0,0,1,0]
/// - 84..:   Red, Green, Blue 'sf32' LUT arrays
fn encode_mhc2_tag(lut: &[f64], min_nits: f64, peak_nits: f64) -> Vec<u8> {
    let count = lut.len() as u32;
    let lut_array_bytes = encode_sf32_tag(lut);
    let lut_len_bytes = lut_array_bytes.len() as u32;

    let matrix_offset: u32 = 36;
    let red_offset: u32 = matrix_offset + 48; // 84
    let green_offset: u32 = red_offset + lut_len_bytes;
    let blue_offset: u32 = green_offset + lut_len_bytes;

    let mut buf = Vec::with_capacity((blue_offset + lut_len_bytes) as usize);
    buf.extend_from_slice(b"MHC2");
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&count.to_be_bytes());
    buf.extend_from_slice(&f64_to_s15fixed16(min_nits.max(0.0)).to_be_bytes());
    buf.extend_from_slice(&f64_to_s15fixed16(peak_nits.max(80.0)).to_be_bytes());
    buf.extend_from_slice(&matrix_offset.to_be_bytes());
    buf.extend_from_slice(&red_offset.to_be_bytes());
    buf.extend_from_slice(&green_offset.to_be_bytes());
    buf.extend_from_slice(&blue_offset.to_be_bytes());

    // 3x4 row-major identity XYZ-to-XYZ matrix (driver supplies source->XYZ and XYZ->wire RGB)
    let identity_3x4: [f64; 12] = [
        1.0, 0.0, 0.0, 0.0, // row 0
        0.0, 1.0, 0.0, 0.0, // row 1
        0.0, 0.0, 1.0, 0.0, // row 2
    ];
    for v in identity_3x4 {
        buf.extend_from_slice(&f64_to_s15fixed16(v).to_be_bytes());
    }

    // R, G, B 1D LUT blocks
    buf.extend_from_slice(&lut_array_bytes);
    buf.extend_from_slice(&lut_array_bytes);
    buf.extend_from_slice(&lut_array_bytes);
    buf
}

/// Generates a complete, valid ICC v4.3 Display Profile containing ST.2086 metadata,
/// Microsoft `MHC2` GPU hardware LUTs, and legacy `vcgt` fallback curves.
pub fn generate_mhc2_icc_profile(
    description: &str,
    cfg: &IccGuardConfig,
    meta: &DisplayColorMetadata,
    mode: SignalMode,
) -> Vec<u8> {
    let lut = build_near_black_guard_lut(cfg, mode);
    let (chad, r_pcs, g_pcs, b_pcs) = compute_pcs_colorants_and_chad(meta);
    let wtpt_xyz = xy_to_xyz(meta.white_xy.0, meta.white_xy.1);
    let lumi_xyz = [0.0, meta.full_frame_luminance_nits.max(80.0), 0.0];
    let chad_flat = [
        chad[0][0], chad[0][1], chad[0][2], chad[1][0], chad[1][1], chad[1][2], chad[2][0],
        chad[2][1], chad[2][2],
    ];

    let trc_bytes = encode_gamma22_curv_tag();

    let mut tags: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"desc", encode_mluc_tag(description)),
        (
            *b"cprt",
            encode_mluc_tag("OLED Guard Universal Display Profile (MIT)"),
        ),
        (*b"wtpt", encode_xyz_tag(wtpt_xyz)),
        (*b"lumi", encode_xyz_tag(lumi_xyz)),
        (*b"chad", encode_sf32_tag(&chad_flat)),
        (*b"rXYZ", encode_xyz_tag(r_pcs)),
        (*b"gXYZ", encode_xyz_tag(g_pcs)),
        (*b"bXYZ", encode_xyz_tag(b_pcs)),
        (*b"rTRC", trc_bytes.clone()),
        (*b"gTRC", trc_bytes.clone()),
        (*b"bTRC", trc_bytes),
        (
            *b"MHC2",
            encode_mhc2_tag(&lut, meta.min_luminance_nits, meta.peak_luminance_nits),
        ),
    ];

    if mode == SignalMode::Sdr {
        tags.push((*b"vcgt", encode_vcgt_tag(&lut)));
    }

    let tag_count = tags.len() as u32;
    let tag_table_bytes = 4 + (tags.len() * 12);
    let mut current_offset = (128 + tag_table_bytes) as u32;
    // Align first tag to 4-byte boundary
    while current_offset % 4 != 0 {
        current_offset += 1;
    }

    let mut tag_records: Vec<([u8; 4], u32, u32)> = Vec::with_capacity(tags.len());
    let mut payload = Vec::new();

    for (sig, data) in &tags {
        let size = data.len() as u32;
        let offset = current_offset;
        tag_records.push((*sig, offset, size));
        payload.extend_from_slice(data);
        let pad = (4 - (data.len() % 4)) % 4;
        payload.extend(std::iter::repeat(0u8).take(pad));
        current_offset += size + (pad as u32);
    }

    let total_size = current_offset;
    let mut profile = Vec::with_capacity(total_size as usize);

    // 128-byte ICC v4.3 Header
    profile.extend_from_slice(&total_size.to_be_bytes()); // 0..4: Profile size
    profile.extend_from_slice(b"MSFT"); // 4..8: Preferred CMM
    profile.extend_from_slice(&0x04300000u32.to_be_bytes()); // 8..12: Version 4.3.0.0
    profile.extend_from_slice(b"mntr"); // 12..16: Display device class
    profile.extend_from_slice(b"RGB "); // 16..20: Color space
    profile.extend_from_slice(b"XYZ "); // 20..24: PCS
    // 24..36: Date/time of creation (UTC)
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (yy, mo, dd, hh, mi, ss) = utc_from_unix(now);
    for v in [yy, mo, dd, hh, mi, ss] {
        profile.extend_from_slice(&v.to_be_bytes());
    }
    profile.extend_from_slice(b"acsp"); // 36..40: Magic 'acsp'
    profile.extend_from_slice(b"MSFT"); // 40..44: Primary platform
    profile.extend_from_slice(&0u32.to_be_bytes()); // 44..48: Flags
    profile.extend_from_slice(b"OLED"); // 48..52: Device manufacturer
    profile.extend_from_slice(b"GRD1"); // 52..56: Device model
    profile.extend_from_slice(&0u64.to_be_bytes()); // 56..64: Device attributes
    profile.extend_from_slice(&0u32.to_be_bytes()); // 64..68: Perceptual rendering intent
    // 68..80: PCS illuminant D50 (0.9642, 1.0000, 0.8249)
    profile.extend_from_slice(&0x0000F6D6u32.to_be_bytes());
    profile.extend_from_slice(&0x00010000u32.to_be_bytes());
    profile.extend_from_slice(&0x0000D32Du32.to_be_bytes());
    profile.extend_from_slice(b"OLGD"); // 80..84: Creator signature
    profile.extend(std::iter::repeat(0u8).take(44)); // 84..128: Profile ID (16) + Reserved (28)
    debug_assert_eq!(profile.len(), 128);

    // Tag table
    profile.extend_from_slice(&tag_count.to_be_bytes());
    for (sig, offset, size) in tag_records {
        profile.extend_from_slice(&sig);
        profile.extend_from_slice(&offset.to_be_bytes());
        profile.extend_from_slice(&size.to_be_bytes());
    }
    while profile.len() % 4 != 0 {
        profile.push(0);
    }

    profile.extend_from_slice(&payload);
    debug_assert_eq!(profile.len(), total_size as usize);
    profile
}

/// Validates an ICC + MHC2 profile byte buffer for structural and Windows MHC2 compliance.
pub fn validate_mhc2_icc_profile(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 132 {
        return Err("Profile shorter than 132-byte ICC header + tag count".into());
    }
    let declared_size = u32::from_be_bytes(bytes[0..4].try_into().unwrap()) as usize;
    if declared_size != bytes.len() {
        return Err(format!(
            "Declared ICC size ({declared_size}) != actual length ({})",
            bytes.len()
        ));
    }
    if &bytes[12..16] != b"mntr" {
        return Err("ICC profile class is not 'mntr' (Display)".into());
    }
    if &bytes[36..40] != b"acsp" {
        return Err("Missing 'acsp' ICC signature at offset 36".into());
    }

    let tag_count = u32::from_be_bytes(bytes[128..132].try_into().unwrap()) as usize;
    if bytes.len() < 132 + tag_count * 12 {
        return Err("Truncated ICC tag table".into());
    }

    let required: [&[u8; 4]; 8] = [
        b"desc", b"wtpt", b"lumi", b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"MHC2",
    ];
    let mut found_mhc2: Option<(usize, usize)> = None;
    let mut seen = Vec::with_capacity(tag_count);

    for i in 0..tag_count {
        let base = 132 + i * 12;
        let sig: [u8; 4] = bytes[base..base + 4].try_into().unwrap();
        let offset = u32::from_be_bytes(bytes[base + 4..base + 8].try_into().unwrap()) as usize;
        let size = u32::from_be_bytes(bytes[base + 8..base + 12].try_into().unwrap()) as usize;
        if offset % 4 != 0 {
            return Err(format!("Tag {:?} offset {offset} is not 4-byte aligned", sig));
        }
        if offset + size > bytes.len() {
            return Err(format!("Tag {:?} exceeds buffer bounds", sig));
        }
        if &sig == b"MHC2" {
            found_mhc2 = Some((offset, size));
        }
        seen.push(sig);
    }

    for req in required {
        if !seen.contains(req) {
            return Err(format!(
                "Missing required MHC2 display tag: {}",
                std::str::from_utf8(req).unwrap_or("?")
            ));
        }
    }

    let (mhc_off, mhc_size) = found_mhc2.ok_or("MHC2 tag missing")?;
    if mhc_size < 36 {
        return Err("MHC2 tag smaller than 36-byte header".into());
    }
    let mhc = &bytes[mhc_off..mhc_off + mhc_size];
    if &mhc[0..4] != b"MHC2" {
        return Err("Invalid MHC2 type signature".into());
    }
    let lut_len = u32::from_be_bytes(mhc[8..12].try_into().unwrap()) as usize;
    if lut_len == 0 || lut_len > 4096 {
        return Err(format!("Invalid MHC2 LUT entry count: {lut_len}"));
    }
    let peak_fixed = i32::from_be_bytes(mhc[16..20].try_into().unwrap());
    if peak_fixed <= 0 {
        return Err("MHC2 ST.2086 peak luminance must be > 0".into());
    }

    for ch_idx in 0..3 {
        let off_pos = 24 + ch_idx * 4;
        let rel_off = u32::from_be_bytes(mhc[off_pos..off_pos + 4].try_into().unwrap()) as usize;
        let needed = 8 + lut_len * 4;
        if rel_off + needed > mhc.len() {
            return Err(format!("MHC2 channel {ch_idx} LUT exceeds MHC2 tag bounds"));
        }
        if &mhc[rel_off..rel_off + 4] != b"sf32" {
            return Err(format!("MHC2 channel {ch_idx} LUT missing 'sf32' signature"));
        }
        let first_val =
            i32::from_be_bytes(mhc[rel_off + 8..rel_off + 12].try_into().unwrap());
        if first_val != 0 {
            return Err(format!(
                "MHC2 channel {ch_idx} LUT[0] must be 0 (pure OLED black), got {first_val}"
            ));
        }
    }

    Ok(())
}

// ============================================================================
// Windows Display Enumeration & Per-User MHC2 Color Profile Provisioning
// ============================================================================

#[derive(Debug, Clone)]
pub struct DetectedDisplay {
    pub friendly_name: String,
    pub gdi_device_name: String,
    pub monitor_device_path: String,
    pub adapter_luid_low: u32,
    pub adapter_luid_high: i32,
    pub target_id: u32,
    /// Display-config *source* id. `ColorProfileAddDisplayAssociation` and
    /// `ColorProfileRemoveDisplayAssociation` take this, not the target id.
    pub source_id: u32,
    pub hdr_enabled: bool,
    pub hdr_supported: bool,
    pub current_hz: u32,
    pub max_hz: u32,
    pub width: u32,
    pub height: u32,
    pub metadata: DisplayColorMetadata,
}

#[cfg(windows)]
pub mod win_provision {
    use super::*;
    use crate::config::AppConfig;
    use std::ffi::OsStr;
    use std::fs;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use windows_sys::Win32::Devices::Display::{
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
        DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
        DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
        DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
    };
    use windows_sys::Win32::Foundation::{BOOL, LUID};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplaySettingsExW, DEVMODEW, EDS_RAWMODE, ENUM_CURRENT_SETTINGS,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::UI::ColorSystem::{
        InstallColorProfileW, UninstallColorProfileW, WcsAssociateColorProfileWithDevice,
        WcsDisassociateColorProfileFromDevice, WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER,
    };

    /// File names used by v0.1.0 (one file shared by every monitor). Still removed on revert.
    const LEGACY_SDR_PROFILE_FILENAME: &str = "oled-guard-mhc2-sdr.icm";
    const LEGACY_HDR_PROFILE_FILENAME: &str = "oled-guard-mhc2-hdr.icm";

    fn device_key(d: &DetectedDisplay) -> &str {
        if d.monitor_device_path.is_empty() {
            &d.gdi_device_name
        } else {
            &d.monitor_device_path
        }
    }

    #[repr(i32)]
    #[derive(Clone, Copy)]
    enum ColorProfileSubtype {
        StandardDisplayColorMode = 7, // CPST_STANDARD_DISPLAY_COLOR_MODE (SDR / ACM)
        ExtendedDisplayColorMode = 8, // CPST_EXTENDED_DISPLAY_COLOR_MODE (HDR)
    }

    type FnColorProfileAddDisplayAssociation = unsafe extern "system" fn(
        scope: i32,
        profile_name: *const u16,
        target_adapter_id: LUID,
        source_id: u32,
        set_as_default: BOOL,
        associate_as_advanced_color: BOOL,
    ) -> i32;

    type FnColorProfileRemoveDisplayAssociation = unsafe extern "system" fn(
        scope: i32,
        profile_name: *const u16,
        target_adapter_id: LUID,
        source_id: u32,
        dissociate_advanced_color: BOOL,
    ) -> i32;

    // Newer Windows 11 API also exposes ColorProfileSetDisplayDefaultAssociation,
    // while Windows 10 2004+ exposes ColorProfileAddDisplayAssociation in mscms.dll.
    pub fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn wide_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len]).trim().to_string()
    }

    pub fn enumerate_displays(cfg: &AppConfig) -> Vec<DetectedDisplay> {
        let mut num_paths = 0u32;
        let mut num_modes = 0u32;
        let status = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut num_paths, &mut num_modes)
        };
        if status != 0 || num_paths == 0 {
            return Vec::new();
        }

        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> =
            vec![unsafe { std::mem::zeroed() }; num_paths as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> =
            vec![unsafe { std::mem::zeroed() }; num_modes as usize];

        let q_status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut num_paths,
                paths.as_mut_ptr(),
                &mut num_modes,
                modes.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if q_status != 0 {
            return Vec::new();
        }
        paths.truncate(num_paths as usize);

        let mut out = Vec::new();
        for path in &paths {
            let adapter_id = path.targetInfo.adapterId;
            let target_id = path.targetInfo.id;
            let source_id = path.sourceInfo.id;

            let mut target_name: DISPLAYCONFIG_TARGET_DEVICE_NAME = unsafe { std::mem::zeroed() };
            target_name.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: adapter_id,
                id: target_id,
            };
            let _ = unsafe { DisplayConfigGetDeviceInfo(&mut target_name.header) };

            let mut friendly = wide_to_string(&target_name.monitorFriendlyDeviceName);
            if friendly.is_empty() {
                friendly = format!("Display Target #{target_id}");
            }
            let monitor_path = wide_to_string(&target_name.monitorDevicePath);

            let mut src_name: DISPLAYCONFIG_SOURCE_DEVICE_NAME = unsafe { std::mem::zeroed() };
            src_name.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: adapter_id,
                id: source_id,
            };
            let _ = unsafe { DisplayConfigGetDeviceInfo(&mut src_name.header) };
            let gdi_name = wide_to_string(&src_name.viewGdiDeviceName);

            let mut adv_color: DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO =
                unsafe { std::mem::zeroed() };
            adv_color.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                adapterId: adapter_id,
                id: target_id,
            };
            let adv_ok = unsafe { DisplayConfigGetDeviceInfo(&mut adv_color.header) } == 0;
            let bitfield = unsafe { adv_color.Anonymous.value };
            let hdr_supported = adv_ok && (bitfield & 0x1 != 0);
            let hdr_enabled = adv_ok && (bitfield & 0x2 != 0);

            let (width, height, current_hz, max_hz) = query_gdi_refresh_rates(&gdi_name);

            let metadata = if hdr_enabled || hdr_supported {
                DisplayColorMetadata::default_hdr_p3(&cfg.icc)
            } else {
                DisplayColorMetadata::default_sdr(&cfg.icc)
            };

            out.push(DetectedDisplay {
                friendly_name: friendly,
                gdi_device_name: gdi_name,
                monitor_device_path: monitor_path,
                adapter_luid_low: adapter_id.LowPart,
                adapter_luid_high: adapter_id.HighPart,
                target_id,
                source_id,
                hdr_enabled,
                hdr_supported,
                current_hz,
                max_hz,
                width,
                height,
                metadata,
            });
        }

        out
    }

    fn query_gdi_refresh_rates(gdi_name: &str) -> (u32, u32, u32, u32) {
        if gdi_name.is_empty() {
            return (0, 0, 0, 0);
        }
        let wide = to_wide(gdi_name);
        let mut cur: DEVMODEW = unsafe { std::mem::zeroed() };
        cur.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        let ok = unsafe {
            EnumDisplaySettingsExW(wide.as_ptr(), ENUM_CURRENT_SETTINGS, &mut cur, 0)
        };
        if ok == 0 {
            return (0, 0, 0, 0);
        }

        let w = cur.dmPelsWidth;
        let h = cur.dmPelsHeight;
        let cur_hz = cur.dmDisplayFrequency;
        let mut max_hz = cur_hz;

        let mut mode_idx = 0u32;
        loop {
            let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
            dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            let res =
                unsafe { EnumDisplaySettingsExW(wide.as_ptr(), mode_idx, &mut dm, EDS_RAWMODE) };
            if res == 0 {
                break;
            }
            if dm.dmPelsWidth == w && dm.dmPelsHeight == h && dm.dmDisplayFrequency > max_hz {
                max_hz = dm.dmDisplayFrequency;
            }
            mode_idx += 1;
        }
        (w, h, cur_hz, max_hz)
    }

    pub fn matching_displays(cfg: &AppConfig) -> Vec<DetectedDisplay> {
        let all = enumerate_displays(cfg);
        if cfg.monitor_filter.trim().is_empty() {
            return all;
        }
        let needle = cfg.monitor_filter.to_lowercase();
        all.into_iter()
            .filter(|d| {
                d.friendly_name.to_lowercase().contains(&needle)
                    || d.gdi_device_name.to_lowercase().contains(&needle)
            })
            .collect()
    }

    fn profile_staging_dir() -> PathBuf {
        AppConfig::config_dir().join("profiles")
    }

    pub fn apply_mhc2_profiles(cfg: &AppConfig) -> Result<Vec<String>, String> {
        let displays = matching_displays(cfg);
        if displays.is_empty() {
            return Err("No matching active displays found".into());
        }

        let dir = profile_staging_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("Failed to create profiles dir: {e}"))?;

        let mut logs = Vec::new();
        let mscms = unsafe { LoadLibraryW(to_wide("mscms.dll").as_ptr()) };
        let fn_add: Option<FnColorProfileAddDisplayAssociation> = if !mscms.is_null() {
            unsafe {
                GetProcAddress(mscms, b"ColorProfileAddDisplayAssociation\0".as_ptr())
                    .map(|p| std::mem::transmute(p))
            }
        } else {
            None
        };

        for disp in &displays {
            let luid = LUID {
                LowPart: disp.adapter_luid_low,
                HighPart: disp.adapter_luid_high,
            };

            if cfg.icc.apply_sdr {
                let desc = format!("OLED Guard SDR Near-Black Guard ({})", disp.friendly_name);
                let bytes =
                    generate_mhc2_icc_profile(&desc, &cfg.icc, &disp.metadata, SignalMode::Sdr);
                validate_mhc2_icc_profile(&bytes)?;
                let sdr_name = profile_file_name(device_key(disp), false);
                let path = dir.join(&sdr_name);
                fs::write(&path, &bytes)
                    .map_err(|e| format!("Failed to write SDR profile: {e}"))?;

                install_and_associate(
                    &path,
                    &sdr_name,
                    luid,
                    disp.source_id,
                    &disp.monitor_device_path,
                    ColorProfileSubtype::StandardDisplayColorMode,
                    fn_add,
                )?;
                logs.push(format!(
                    "Applied SDR MHC2 Near-Black Guard -> {} ({} entries, toe lift {:.3})",
                    disp.friendly_name, cfg.icc.lut_entries, cfg.icc.sdr_toe_lift
                ));
            }

            if cfg.icc.apply_hdr && disp.hdr_supported {
                let desc = format!("OLED Guard HDR PQ Near-Black Guard ({})", disp.friendly_name);
                let bytes =
                    generate_mhc2_icc_profile(&desc, &cfg.icc, &disp.metadata, SignalMode::HdrPq);
                validate_mhc2_icc_profile(&bytes)?;
                let hdr_name = profile_file_name(device_key(disp), true);
                let path = dir.join(&hdr_name);
                fs::write(&path, &bytes)
                    .map_err(|e| format!("Failed to write HDR profile: {e}"))?;

                install_and_associate(
                    &path,
                    &hdr_name,
                    luid,
                    disp.source_id,
                    &disp.monitor_device_path,
                    ColorProfileSubtype::ExtendedDisplayColorMode,
                    fn_add,
                )?;
                logs.push(format!(
                    "Applied HDR PQ MHC2 Near-Black Guard -> {} (PQ toe lift {:.3})",
                    disp.friendly_name, cfg.icc.hdr_pq_toe_lift
                ));
            }
        }

        Ok(logs)
    }

    fn install_and_associate(
        full_path: &PathBuf,
        filename: &str,
        adapter_luid: LUID,
        source_id: u32,
        monitor_device_path: &str,
        subtype: ColorProfileSubtype,
        fn_add: Option<FnColorProfileAddDisplayAssociation>,
    ) -> Result<(), String> {
        let path_w = to_wide(&full_path.to_string_lossy());
        let installed = unsafe { InstallColorProfileW(std::ptr::null(), path_w.as_ptr()) };
        if installed == 0 {
            return Err(format!(
                "InstallColorProfileW failed for {}",
                full_path.display()
            ));
        }

        let name_w = to_wide(filename);
        let is_hdr = matches!(subtype, ColorProfileSubtype::ExtendedDisplayColorMode);

        if let Some(add_assoc) = fn_add {
            let hr = unsafe {
                add_assoc(
                    WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER,
                    name_w.as_ptr(),
                    adapter_luid,
                    source_id,
                    1, // set_as_default = TRUE
                    if is_hdr { 1 } else { 0 },
                )
            };
            if hr == 0 {
                return Ok(());
            }
        }

        // Fallback to WcsAssociateColorProfileWithDevice for SDR if modern entrypoint fails
        if !is_hdr && !monitor_device_path.is_empty() {
            let dev_w = to_wide(monitor_device_path);
            let ok = unsafe {
                WcsAssociateColorProfileWithDevice(
                    WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER,
                    name_w.as_ptr(),
                    dev_w.as_ptr(),
                )
            };
            if ok != 0 {
                return Ok(());
            }
        }

        Err(format!(
            "Failed to associate color profile {filename} with display source #{source_id}"
        ))
    }

    /// Removes OLED Guard's color profiles: dissociates them from every active display (not only
    /// the ones matching `monitor_filter`), then uninstalls every `oled-guard-mhc2-*.icm` it wrote,
    /// so nothing is left behind in `spool\drivers\color`.
    pub fn remove_mhc2_profiles(cfg: &AppConfig) -> Result<Vec<String>, String> {
        let displays = enumerate_displays(cfg);
        let mscms = unsafe { LoadLibraryW(to_wide("mscms.dll").as_ptr()) };
        let fn_remove: Option<FnColorProfileRemoveDisplayAssociation> = if !mscms.is_null() {
            unsafe {
                GetProcAddress(mscms, b"ColorProfileRemoveDisplayAssociation\0".as_ptr())
                    .map(|p| std::mem::transmute(p))
            }
        } else {
            None
        };

        // Every profile name we may have written: per-monitor names + the v0.1.0 shared names +
        // anything still in our staging folder (monitors that are disconnected now).
        let mut names: Vec<String> = vec![
            LEGACY_SDR_PROFILE_FILENAME.to_string(),
            LEGACY_HDR_PROFILE_FILENAME.to_string(),
        ];
        for d in &displays {
            names.push(profile_file_name(device_key(d), false));
            names.push(profile_file_name(device_key(d), true));
        }
        if let Ok(entries) = fs::read_dir(profile_staging_dir()) {
            for e in entries.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n.starts_with(PROFILE_FILE_PREFIX) && n.ends_with(".icm") {
                    names.push(n);
                }
            }
        }
        names.sort();
        names.dedup();

        let mut logs = Vec::new();
        for disp in &displays {
            let luid = LUID {
                LowPart: disp.adapter_luid_low,
                HighPart: disp.adapter_luid_high,
            };
            for fname in &names {
                let is_hdr = fname.contains("-hdr");
                let name_w = to_wide(fname);
                if let Some(rem) = fn_remove {
                    let _ = unsafe {
                        rem(
                            WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER,
                            name_w.as_ptr(),
                            luid,
                            disp.source_id,
                            if is_hdr { 1 } else { 0 },
                        )
                    };
                }
                if !is_hdr && !disp.monitor_device_path.is_empty() {
                    let dev_w = to_wide(&disp.monitor_device_path);
                    let _ = unsafe {
                        WcsDisassociateColorProfileFromDevice(
                            WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER,
                            name_w.as_ptr(),
                            dev_w.as_ptr(),
                        )
                    };
                }
            }
            logs.push(format!(
                "Removed OLED Guard MHC2 profiles from {}",
                disp.friendly_name
            ));
        }

        // Uninstall (and delete) the installed copies, then our staging copies.
        let mut uninstalled = 0;
        for fname in &names {
            let name_w = to_wide(fname);
            if unsafe { UninstallColorProfileW(std::ptr::null(), name_w.as_ptr(), 1) } != 0 {
                uninstalled += 1;
            }
            let _ = fs::remove_file(profile_staging_dir().join(fname));
        }
        logs.push(format!(
            "Uninstalled {uninstalled} OLED Guard profile file(s) from the Windows color store"
        ));
        Ok(logs)
    }
}
