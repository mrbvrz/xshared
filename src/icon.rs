use std::f64::consts::FRAC_PI_4;

/// SDF for a vertical capsule centered at `(cx, cy)` with half-height `hh` and radius `rad`.
fn sdf_vertical_capsule(x: f64, y: f64, cx: f64, cy: f64, hh: f64, rad: f64) -> f64 {
    let dx = (x - cx).abs();
    let dy = ((y - cy).abs() - hh).max(0.0);
    dx.hypot(dy) - rad
}

/// SDF for a line segment capsule from `(ax, ay)` to `(bx, by)` with radius `rad`.
fn sdf_segment_capsule(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64, rad: f64) -> f64 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay)).clamp(0.0, 1.0);
    (pax - bax * h).hypot(pay - bay * h) - rad
}

/// Renders the xshared macOS Sonoma/Sequoia Squircle App Icon as raw RGBA pixels (`size * size * 4`).
/// Follows the exact Squelch macOS icon architecture:
/// - macOS Squircle grid (`box_half = size * 0.41`, `corner_radius = box_half * 0.45`)
/// - Cukup Persimmon-to-Roasted-Terracotta gradient (`#F2976C` -> `#E87D4B` -> `#9E3E16`) + radial glow
/// - Top inner specular rim highlight
/// - Subtle concentric LAN broadcast ring (`ring_radius = box_half * 0.74`)
/// - Crisp white bidirectional transfer emblem (Upload & Download capsule arrows + side pulse bars)
pub fn render_mac_app_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f64;
    let half = s / 2.0;
    let box_half = s * 0.41;
    let corner_radius = box_half * 0.45;
    let bar_thickness = box_half * 0.072;

    let mut rgba = vec![0u8; (size * size * 4) as usize];

    for py in 0..size {
        let dy_center = (py as f64) + 0.5 - half;
        let norm_y = ((py as f64) - (half - box_half)) / (box_half * 2.0);

        for px in 0..size {
            let dx_center = (px as f64) + 0.5 - half;

            // Signed distance to rounded macOS squircle box
            let qx = dx_center.abs() - (box_half - corner_radius);
            let qy = dy_center.abs() - (box_half - corner_radius);
            let dist_squircle =
                qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner_radius;

            let squircle_alpha = (0.5 - dist_squircle).clamp(0.0, 1.0);
            if squircle_alpha <= 0.0 {
                continue;
            }

            // Warm Cukup Persimmon -> Terracotta -> Deep Espresso gradient + subtle radial glow
            let t_grad = norm_y.clamp(0.0, 1.0);
            let radial_glow = (1.0
                - dx_center.hypot(dy_center - box_half * 0.28) / (box_half * 1.35))
                .max(0.0);

            let mut r = 236.0 + (154.0 - 236.0) * t_grad + radial_glow * 22.0;
            let mut g = 124.0 + (54.0 - 124.0) * t_grad + radial_glow * 30.0;
            let mut b = 72.0 + (22.0 - 72.0) * t_grad + radial_glow * 16.0;

            // Subtle inner specular rim on top edge of squircle
            if dist_squircle > -2.2 && dy_center < 0.0 {
                let rim = (1.0 - (dist_squircle + 1.0).abs() / 1.2).max(0.0) * 0.36;
                r += (255.0 - r) * rim;
                g += (255.0 - g) * rim;
                b += (255.0 - b) * rim;
            }

            // Subtle concentric LAN broadcast ring inside squircle
            let center_dist = dx_center.hypot(dy_center);
            let ring_radius = box_half * 0.74;
            let ring_dist = (center_dist - ring_radius).abs() - s * 0.006;
            let ring_cov = (0.5 - ring_dist).clamp(0.0, 1.0) * 0.17;
            if ring_cov > 0.0 {
                r += (255.0 - r) * ring_cov;
                g += (255.0 - g) * ring_cov;
                b += (255.0 - b) * ring_cov;
            }

            // Inner geometric emblem:
            // 1. Left Upload Arrow (pointing up, centered at x = -0.175 * box_half)
            let up_x = -0.175 * box_half;
            let up_top_y = -0.42 * box_half;
            let up_bot_y = 0.34 * box_half;
            let up_mid_y = (up_top_y + up_bot_y) * 0.5;
            let up_hh = (up_bot_y - up_top_y) * 0.5;
            let head_span = 0.145 * box_half;

            let d_up_stem = sdf_vertical_capsule(
                dx_center,
                dy_center,
                up_x,
                up_mid_y,
                up_hh,
                bar_thickness,
            );
            let d_up_wing_l = sdf_segment_capsule(
                dx_center,
                dy_center,
                up_x,
                up_top_y,
                up_x - head_span,
                up_top_y + head_span,
                bar_thickness,
            );
            let d_up_wing_r = sdf_segment_capsule(
                dx_center,
                dy_center,
                up_x,
                up_top_y,
                up_x + head_span,
                up_top_y + head_span,
                bar_thickness,
            );

            // 2. Right Download Arrow (pointing down, centered at x = +0.175 * box_half)
            let dn_x = 0.175 * box_half;
            let dn_top_y = -0.34 * box_half;
            let dn_bot_y = 0.42 * box_half;
            let dn_mid_y = (dn_top_y + dn_bot_y) * 0.5;
            let dn_hh = (dn_bot_y - dn_top_y) * 0.5;

            let d_dn_stem = sdf_vertical_capsule(
                dx_center,
                dy_center,
                dn_x,
                dn_mid_y,
                dn_hh,
                bar_thickness,
            );
            let d_dn_wing_l = sdf_segment_capsule(
                dx_center,
                dy_center,
                dn_x,
                dn_bot_y,
                dn_x - head_span,
                dn_bot_y - head_span,
                bar_thickness,
            );
            let d_dn_wing_r = sdf_segment_capsule(
                dx_center,
                dy_center,
                dn_x,
                dn_bot_y,
                dn_x + head_span,
                dn_bot_y - head_span,
                bar_thickness,
            );

            // 3. Outer subtle LAN signal capsule bars at x = -0.49 and +0.49 (echoing Squelch's outer bars)
            let d_outer_l = sdf_vertical_capsule(
                dx_center,
                dy_center,
                -0.49 * box_half,
                0.0,
                0.15 * box_half,
                bar_thickness * 0.94,
            );
            let d_outer_r = sdf_vertical_capsule(
                dx_center,
                dy_center,
                0.49 * box_half,
                0.0,
                0.15 * box_half,
                bar_thickness * 0.94,
            );

            let min_emblem_dist = d_up_stem
                .min(d_up_wing_l)
                .min(d_up_wing_r)
                .min(d_dn_stem)
                .min(d_dn_wing_l)
                .min(d_dn_wing_r)
                .min(d_outer_l)
                .min(d_outer_r);

            let fg_cov = (0.5 - min_emblem_dist).clamp(0.0, 1.0);
            if fg_cov > 0.0 {
                // Warm cream-white emblem (#FAF8F5) matching Cukup Terang canvas
                r += (252.0 - r) * fg_cov;
                g += (250.0 - g) * fg_cov;
                b += (247.0 - b) * fg_cov;
            }

            let idx = ((py * size + px) * 4) as usize;
            rgba[idx] = r.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = g.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = b.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = (squircle_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    let _ = FRAC_PI_4;
    rgba
}

fn crc32(buf: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in buf {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn make_png_chunk(chunk_type: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(chunk_type);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    out
}

pub fn render_mac_app_icon_png(size: u32) -> Vec<u8> {
    let rgba = render_mac_app_icon_rgba(size);
    let row_bytes = (size * 4) as usize;
    let mut raw = Vec::with_capacity((size as usize) * (row_bytes + 1));

    for y in 0..(size as usize) {
        raw.push(0); // filter 0
        let start = y * row_bytes;
        raw.extend_from_slice(&rgba[start..start + row_bytes]);
    }

    let compressed = zlib_compress_uncompressed(&raw);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);

    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    png.extend_from_slice(&make_png_chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&make_png_chunk(b"IDAT", &compressed));
    png.extend_from_slice(&make_png_chunk(b"IEND", &[]));
    png
}

fn zlib_compress_uncompressed(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    // Zlib header: CMF=0x78, FLG=0x01
    out.push(0x78);
    out.push(0x01);

    let chunks: Vec<&[u8]> = data.chunks(65_535).collect();
    for (i, chunk) in chunks.iter().enumerate() {
        let is_last = i + 1 == chunks.len();
        out.push(if is_last { 0x01 } else { 0x00 });
        let len = chunk.len() as u16;
        let nlen = !len;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(chunk);
    }

    // Adler-32 checksum
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + (b as u32)) % 65_521;
        s2 = (s2 + s1) % 65_521;
    }
    let adler = (s2 << 16) | s1;
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

pub fn render_mac_app_icon_svg() -> &'static str {
    r##"<svg width="512" height="512" viewBox="0 0 256 256" fill="none" xmlns="http://www.w3.org/2000/svg" aria-label="xshared App Icon">
  <defs>
    <linearGradient id="xsharedBgGrad" x1="128" y1="23" x2="128" y2="233" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#F2976C" />
      <stop offset="45%" stop-color="#E87D4B" />
      <stop offset="100%" stop-color="#9A3616" />
    </linearGradient>
  </defs>
  <!-- macOS Squircle Body -->
  <rect x="23" y="23" width="210" height="210" rx="47" fill="url(#xsharedBgGrad)" stroke="rgba(255,255,255,0.28)" stroke-width="2" />
  <!-- Subtle Concentric LAN Broadcast Ring -->
  <circle cx="128" cy="128" r="77" stroke="rgba(255,255,255,0.18)" stroke-width="3" />
  <!-- Outer LAN Signal Capsule Bars -->
  <rect x="69.5" y="112.2" width="14.2" height="31.5" rx="7.1" fill="#FCFAF7" />
  <rect x="172.3" y="112.2" width="14.2" height="31.5" rx="7.1" fill="#FCFAF7" />
  <!-- Left Upload Capsule Arrow -->
  <path d="M109.6 163.7V83.9M94.4 99.1L109.6 83.9L124.8 99.1" stroke="#FCFAF7" stroke-width="15.1" stroke-linecap="round" stroke-linejoin="round" />
  <!-- Right Download Capsule Arrow -->
  <path d="M146.4 92.3V172.1M131.2 156.9L146.4 172.1L161.6 156.9" stroke="#FCFAF7" stroke-width="15.1" stroke-linecap="round" stroke-linejoin="round" />
</svg>
"##
}

/// Builds a multi-resolution Windows `.ico` file containing PNG frames (16, 32, 48, 64, 128, 256 px).
pub fn render_windows_ico() -> Vec<u8> {
    let sizes: &[u32] = &[16, 32, 48, 64, 128, 256];
    let frames: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .map(|&sz| (sz, render_mac_app_icon_png(sz)))
        .collect();

    let count = frames.len() as u16;
    let mut ico = Vec::new();

    // ICONDIR header (6 bytes): reserved=0, type=1 (ICO), count
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&count.to_le_bytes());

    let mut data_offset: u32 = 6 + (frames.len() as u32) * 16;

    // ICONDIRENTRY (16 bytes per frame)
    for (sz, png_data) in &frames {
        let dim_byte = if *sz >= 256 { 0u8 } else { *sz as u8 };
        ico.push(dim_byte); // width
        ico.push(dim_byte); // height
        ico.push(0); // color count
        ico.push(0); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // color planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        ico.extend_from_slice(&(png_data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&data_offset.to_le_bytes());
        data_offset += png_data.len() as u32;
    }

    for (_, png_data) in &frames {
        ico.extend_from_slice(png_data);
    }

    ico
}

/// Builds a multi-resolution Apple `.icns` file in pure Rust without requiring macOS `iconutil`.
pub fn render_apple_icns() -> Vec<u8> {
    let types: &[(&[u8; 4], u32)] = &[
        (b"icp4", 16),
        (b"icp5", 32),
        (b"icp6", 64),
        (b"ic07", 128),
        (b"ic08", 256),
        (b"ic09", 512),
        (b"ic10", 1024),
    ];

    let mut body = Vec::new();
    for &(ostype, sz) in types {
        let png = render_mac_app_icon_png(sz);
        let chunk_len = (8 + png.len()) as u32;
        body.extend_from_slice(ostype);
        body.extend_from_slice(&chunk_len.to_be_bytes());
        body.extend_from_slice(&png);
    }

    let total_len = (8 + body.len()) as u32;
    let mut icns = Vec::with_capacity(total_len as usize);
    icns.extend_from_slice(b"icns");
    icns.extend_from_slice(&total_len.to_be_bytes());
    icns.extend_from_slice(&body);
    icns
}

