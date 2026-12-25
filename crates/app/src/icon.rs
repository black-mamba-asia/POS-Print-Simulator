//! Tray icon drawn in code (a small receipt). The app icon files in `assets/`
//! come from `examples/make_icons.rs`.

pub const SIZE: u32 = 32;

/// RGBA pixels of a 32x32 receipt icon.
pub fn rgba() -> Vec<u8> {
    let mut p = vec![0u8; (SIZE * SIZE * 4) as usize];
    let mut put = |x: u32, y: u32, c: [u8; 4]| {
        if x < SIZE && y < SIZE {
            let i = ((y * SIZE + x) * 4) as usize;
            p[i..i + 4].copy_from_slice(&c);
        }
    };
    let paper = [250, 250, 245, 255];
    let edge = [60, 60, 70, 255];
    let ink = [40, 40, 50, 255];
    let accent = [32, 120, 220, 255];
    for y in 2..30 {
        for x in 6..26 {
            // Zig-zag torn bottom edge.
            let tooth = (x % 4) as i32;
            let limit = 27 + if tooth < 2 { tooth } else { 4 - tooth };
            if (y as i32) <= limit {
                let border = x == 6 || x == 25 || y == 2;
                put(x, y, if border { edge } else { paper });
            }
        }
    }
    for x in 9..23 {
        put(x, 6, accent);
        put(x, 7, accent);
    }
    for (row, len) in [(11, 12), (14, 9), (17, 12), (20, 7)] {
        for x in 9..9 + len {
            put(x, row, ink);
        }
    }
    for x in 16..23 {
        put(x, 23, ink);
        put(x, 24, ink);
    }
    p
}
