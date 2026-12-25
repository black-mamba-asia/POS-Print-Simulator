//! Regenerates the app icon files in `crates/app/assets` (drawn in code):
//!
//! ```text
//! cargo run -p posprint-sim --example make_icons
//! ```
//!
//! - `icon.icns`: macOS app bundle
//! - `icon.ico`: embedded in the Windows .exe
//! - `icon.png`: window / taskbar / dock icon at runtime (256x256)
//!
//! and the tile images the MSIX package for the Microsoft Store refers to,
//! in `packaging/windows/Assets`, so every icon has one source.

use std::path::Path;

type Rgb = [f32; 3];

fn rounded_rect(x: f32, y: f32, [x0, y0, x1, y1]: [f32; 4], r: f32) -> bool {
    if x < x0 || x > x1 || y < y0 || y > y1 {
        return false;
    }
    let dx = (x0 + r - x).max(x - (x1 - r)).max(0.0);
    let dy = (y0 + r - y).max(y - (y1 - r)).max(0.0);
    dx * dx + dy * dy <= r * r
}

/// Colour at a point of the 1024x1024 design, `None` where transparent.
fn sample(x: f32, y: f32) -> Option<Rgb> {
    const TILE: [f32; 4] = [100.0, 100.0, 924.0, 924.0];
    const BLUE: Rgb = [32.0, 120.0, 220.0];
    const INK: Rgb = [52.0, 56.0, 70.0];
    if !rounded_rect(x, y, TILE, 185.0) {
        return None;
    }
    // Paper with a zig-zag torn bottom edge.
    let tooth = ((x - 312.0).rem_euclid(80.0) - 40.0).abs();
    if (312.0..=712.0).contains(&x) && y >= 220.0 && y <= 764.0 + tooth {
        let bar = |x0, y0, x1, y1| rounded_rect(x, y, [x0, y0, x1, y1], 12.0);
        return Some(if bar(372.0, 284.0, 652.0, 344.0) {
            BLUE
        } else if bar(372.0, 404.0, 652.0, 436.0)
            || bar(372.0, 480.0, 572.0, 512.0)
            || bar(372.0, 556.0, 652.0, 588.0)
            || bar(512.0, 652.0, 652.0, 704.0)
        {
            INK
        } else {
            [252.0, 252.0, 248.0]
        });
    }
    let t = (y - TILE[1]) / (TILE[3] - TILE[1]);
    let (top, bottom) = ([64.0, 156.0, 250.0], [18.0, 78.0, 176.0]);
    Some(std::array::from_fn(|i| top[i] + (bottom[i] - top[i]) * t))
}

/// Anti-aliased RGBA render. `margin` is the part of the design cropped away on each side.
fn render(size: u32, margin: f32) -> Vec<u8> {
    let sub = (2048 / size).clamp(4, 16);
    let scale = (1024.0 - 2.0 * margin) / (size * sub) as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let (mut sum, mut hits) = ([0.0f32; 3], 0u32);
            for i in 0..sub * sub {
                let x = margin + ((px * sub + i % sub) as f32 + 0.5) * scale;
                let y = margin + ((py * sub + i / sub) as f32 + 0.5) * scale;
                if let Some(c) = sample(x, y) {
                    hits += 1;
                    (0..3).for_each(|k| sum[k] += c[k]);
                }
            }
            let n = hits.max(1) as f32;
            out.extend(sum.map(|s| (s / n).round() as u8));
            out.push((hits * 255 / (sub * sub)) as u8);
        }
    }
    out
}

fn png(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, size, size);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(rgba)).expect("encode png");
    out
}

/// macOS container: PNG entries for 16 to 512 pt, 1x and 2x.
fn icns() -> Vec<u8> {
    let mut body = Vec::new();
    for (kind, size) in [
        (b"icp4", 16), (b"icp5", 32), (b"ic11", 32), (b"ic12", 64), (b"ic07", 128),
        (b"ic13", 256), (b"ic08", 256), (b"ic14", 512), (b"ic09", 512), (b"ic10", 1024),
    ] {
        let data = png(size, &render(size, 0.0));
        body.extend(kind);
        body.extend((data.len() as u32 + 8).to_be_bytes());
        body.extend(data);
    }
    let mut out = b"icns".to_vec();
    out.extend((body.len() as u32 + 8).to_be_bytes());
    out.extend(body);
    out
}

/// 32-bit bitmap ICO entry (bottom-up BGRA followed by an empty AND mask).
fn bmp(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(40u32.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend((size * 2).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend([0u8; 24]);
    for row in rgba.chunks_exact(size as usize * 4).rev() {
        for p in row.chunks_exact(4) {
            out.extend([p[2], p[1], p[0], p[3]]);
        }
    }
    out.resize(out.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
    out
}

/// Windows icon: bitmaps for small sizes, PNG for 256.
fn ico() -> Vec<u8> {
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
    let images = sizes.map(|s| {
        let rgba = render(s, 80.0);
        if s == 256 { png(s, &rgba) } else { bmp(s, &rgba) }
    });
    let mut out = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (s, img) in sizes.iter().zip(&images) {
        let dim = *s as u8; // 256 is stored as 0
        out.extend([dim, dim, 0, 0, 1, 0, 32, 0]);
        out.extend((img.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += img.len() as u32;
    }
    images.iter().for_each(|i| out.extend(i));
    out
}

/// Tiles named in `packaging/windows/AppxManifest.xml`. The names carry no
/// scale qualifier, so Windows uses them as they are, with no `.pri` file.
const MSIX_TILES: [(&str, u32); 3] = [("Square44x44Logo", 44), ("Square150x150Logo", 150), ("StoreLogo", 50)];

fn main() -> std::io::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("icon.icns"), icns())?;
    std::fs::write(dir.join("icon.ico"), ico())?;
    std::fs::write(dir.join("icon.png"), png(256, &render(256, 0.0)))?;
    println!("icons written to {}", dir.display());

    let tiles = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/Assets");
    std::fs::create_dir_all(&tiles)?;
    for (name, size) in MSIX_TILES {
        // The same margin as the .ico, so the tile matches the taskbar icon.
        std::fs::write(tiles.join(format!("{name}.png")), png(size, &render(size, 80.0)))?;
    }
    println!("MSIX tiles written to {}", tiles.display());
    Ok(())
}
