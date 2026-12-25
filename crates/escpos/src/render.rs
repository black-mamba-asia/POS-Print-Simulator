//! Renders a [`Document`] into a grayscale bitmap at printer resolution
//! (1 pixel = 1 printer dot). Text is rasterized from the bundled Hack
//! monospace font and stretched to the printer cell size, so double
//! width/height characters look like they do on a real thermal printer.

use std::collections::HashMap;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont};

use crate::doc::{align_offset, hri_text, Align, BarcodeKind, Bitmap, Block, Document, Style, FONT_B_H, FONT_B_W};

pub const WHITE: u8 = 255;
pub const BLACK: u8 = 0;
const MUTED: u8 = 150;

/// A grayscale image, one byte per dot (255 = paper, 0 = black).
#[derive(Clone, Debug)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Canvas {
    fn new(width: u32) -> Canvas {
        Canvas { width, height: 0, pixels: Vec::new() }
    }
    fn grow(&mut self, h: u32) {
        if h > self.height {
            self.pixels.resize((self.width * h) as usize, WHITE);
            self.height = h;
        }
    }
    fn put(&mut self, x: i64, y: i64, v: u8) {
        if x < 0 || y < 0 || x >= self.width as i64 {
            return;
        }
        let (x, y) = (x as u32, y as u32);
        self.grow(y + 1);
        self.pixels[(y * self.width + x) as usize] = v;
    }
    fn fill(&mut self, x: i64, y: i64, w: u32, h: u32, v: u8) {
        for dy in 0..h as i64 {
            for dx in 0..w as i64 {
                self.put(x + dx, y + dy, v);
            }
        }
    }
    pub fn get(&self, x: u32, y: u32) -> u8 {
        self.pixels[(y * self.width + x) as usize]
    }
}

#[derive(Hash, PartialEq, Eq, Clone, Copy)]
struct GlyphKey {
    ch: char,
    w: u32,
    h: u32,
}

/// Rasterizes glyphs into 1-bit cell masks, with a cache.
pub struct Rasterizer {
    font: FontRef<'static>,
    cache: HashMap<GlyphKey, Vec<bool>>,
}

impl Default for Rasterizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Rasterizer {
    pub fn new() -> Rasterizer {
        let font = FontRef::try_from_slice(epaint_default_fonts::HACK_REGULAR).expect("bundled font");
        Rasterizer { font, cache: HashMap::new() }
    }

    /// Returns a `w * h` mask for `ch` drawn to fill a printer cell.
    fn glyph(&mut self, ch: char, w: u32, h: u32) -> &Vec<bool> {
        let key = GlyphKey { ch, w, h };
        if !self.cache.contains_key(&key) {
            let mask = self.raster(ch, w, h);
            self.cache.insert(key, mask);
        }
        &self.cache[&key]
    }

    fn raster(&self, ch: char, w: u32, h: u32) -> Vec<bool> {
        let mut mask = vec![false; (w * h) as usize];
        if ch == ' ' {
            return mask;
        }
        // Box-drawing characters are drawn by hand so they join up between cells.
        if let Some(m) = box_drawing(ch, w, h) {
            return m;
        }
        let font = &self.font;
        let id = {
            let id = font.glyph_id(ch);
            if id.0 == 0 {
                font.glyph_id('?')
            } else {
                id
            }
        };
        let hu = font.height_unscaled();
        let adv = font.h_advance_unscaled(font.glyph_id('0'));
        // Cell: the glyph's line height maps to h, its advance to w.
        let scale = PxScale { x: w as f32 * hu / adv, y: h as f32 };
        let sf = font.as_scaled(scale);
        let glyph = id.with_scale_and_position(scale, ab_glyph::point(0.0, sf.ascent()));
        if let Some(og) = font.outline_glyph(glyph) {
            let bb = og.px_bounds();
            og.draw(|gx, gy, c| {
                if c > 0.45 {
                    let x = bb.min.x as i32 + gx as i32;
                    let y = bb.min.y as i32 + gy as i32;
                    if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
                        mask[(y as u32 * w + x as u32) as usize] = true;
                    }
                }
            });
        }
        mask
    }

    fn draw_char(&mut self, c: &mut Canvas, x: i64, y: i64, ch: char, st: &Style) {
        let (cw, chh) = (st.cell_w(), st.cell_h());
        // Rasterize at base size per multiplier so strokes scale like a printer (pixel doubling).
        let (bw, bh) = (cw / st.w as u32, chh / st.h as u32);
        let (sx, sy) = (st.w as u32, st.h as u32);
        let mask = self.glyph(ch, bw, bh).clone();
        let (fg, bg) = if st.invert { (WHITE, BLACK) } else { (BLACK, WHITE) };
        if st.invert {
            c.fill(x, y, cw, chh, bg);
        }
        c.grow((y + chh as i64).max(0) as u32);
        for gy in 0..bh {
            for gx in 0..bw {
                let on = mask[(gy * bw + gx) as usize] || (st.bold && gx > 0 && mask[(gy * bw + gx - 1) as usize]);
                if on {
                    c.fill(x + (gx * sx) as i64, y + (gy * sy) as i64, sx, sy, fg);
                }
            }
        }
        if st.underline > 0 {
            let t = st.underline as u32;
            c.fill(x, y + chh as i64 - t as i64, cw, t, fg);
        }
    }

    /// Draws a single line of plain text (used for labels and HRI).
    fn label(&mut self, c: &mut Canvas, text: &str, y: i64, align: Align, font_b: bool, shade: u8) -> u32 {
        let st = Style { font_b, ..Style::normal() };
        let cw = st.cell_w();
        let max_chars = (c.width / cw).max(1) as usize;
        let chars: Vec<char> = text.chars().collect();
        let mut yy = y;
        for chunk in chars.chunks(max_chars) {
            let w = chunk.len() as u32 * cw;
            let x0 = align_offset(align, w, c.width) as i64;
            for (i, &ch) in chunk.iter().enumerate() {
                let mask = self.glyph(ch, cw, st.cell_h()).clone();
                for gy in 0..st.cell_h() {
                    for gx in 0..cw {
                        if mask[(gy * cw + gx) as usize] {
                            c.put(x0 + (i as u32 * cw + gx) as i64, yy + gy as i64, shade);
                        }
                    }
                }
            }
            yy += st.cell_h() as i64 + 2;
        }
        c.grow(yy.max(0) as u32);
        (yy - y) as u32
    }
}

fn box_drawing(ch: char, w: u32, h: u32) -> Option<Vec<bool>> {
    // (left, right, up, down) arms, 1 = single, 2 = double.
    let (l, r, u, d) = match ch {
        '─' => (1, 1, 0, 0),
        '│' => (0, 0, 1, 1),
        '┌' => (0, 1, 0, 1),
        '┐' => (1, 0, 0, 1),
        '└' => (0, 1, 1, 0),
        '┘' => (1, 0, 1, 0),
        '├' => (0, 1, 1, 1),
        '┤' => (1, 0, 1, 1),
        '┬' => (1, 1, 0, 1),
        '┴' => (1, 1, 1, 0),
        '┼' => (1, 1, 1, 1),
        '═' => (2, 2, 0, 0),
        '║' => (0, 0, 2, 2),
        '╔' => (0, 2, 0, 2),
        '╗' => (2, 0, 0, 2),
        '╚' => (0, 2, 2, 0),
        '╝' => (2, 0, 2, 0),
        '╠' => (0, 2, 2, 2),
        '╣' => (2, 0, 2, 2),
        '╦' => (2, 2, 0, 2),
        '╩' => (2, 2, 2, 0),
        '╬' => (2, 2, 2, 2),
        '█' => {
            return Some(vec![true; (w * h) as usize]);
        }
        _ => return None,
    };
    let mut m = vec![false; (w * h) as usize];
    let (cx, cy) = (w / 2, h / 2);
    let mut set = |x: u32, y: u32| {
        if x < w && y < h {
            m[(y * w + x) as usize] = true;
        }
    };
    let hline = |set: &mut dyn FnMut(u32, u32), x0: u32, x1: u32, kind: u32| {
        let ys: Vec<u32> = if kind == 2 { vec![cy - 2, cy + 2] } else { vec![cy] };
        for y in ys {
            for x in x0..x1 {
                set(x, y);
            }
        }
    };
    let vline = |set: &mut dyn FnMut(u32, u32), y0: u32, y1: u32, kind: u32| {
        let xs: Vec<u32> = if kind == 2 { vec![cx - 2, cx + 2] } else { vec![cx] };
        for x in xs {
            for y in y0..y1 {
                set(x, y);
            }
        }
    };
    if l > 0 {
        hline(&mut set, 0, cx + 3, l);
    }
    if r > 0 {
        hline(&mut set, cx.saturating_sub(2), w, r);
    }
    if u > 0 {
        vline(&mut set, 0, cy + 3, u);
    }
    if d > 0 {
        vline(&mut set, cy.saturating_sub(2), h, d);
    }
    Some(m)
}

fn blit(c: &mut Canvas, b: &Bitmap, x0: i64, y0: i64) {
    c.grow((y0 + b.height as i64).max(0) as u32);
    for y in 0..b.height {
        for x in 0..b.width {
            if b.get(x, y) {
                c.put(x0 + x as i64, y0 + y as i64, BLACK);
            }
        }
    }
}

/// Encodes a 1D barcode into modules (1 = bar). `None` if the data is not
/// valid for the symbology.
pub fn encode_barcode(kind: BarcodeKind, data: &[u8]) -> Option<Vec<u8>> {
    use barcoders::sym::{codabar::Codabar, code128::Code128, code39::Code39, code93::Code93, ean13::EAN13, ean8::EAN8, tf::TF};
    let s = String::from_utf8_lossy(data).into_owned();
    let digits = |s: &str, n: usize| -> String { s.chars().take(n).collect() };
    match kind {
        BarcodeKind::UpcA => EAN13::new(format!("0{}", digits(&s, 11))).ok().map(|b| b.encode()),
        BarcodeKind::Ean13 => EAN13::new(digits(&s, 12)).ok().map(|b| b.encode()),
        BarcodeKind::Ean8 => EAN8::new(digits(&s, 7)).ok().map(|b| b.encode()),
        BarcodeKind::Code39 => Code39::new(s.trim_matches('*')).ok().map(|b| b.encode()),
        BarcodeKind::Code93 => Code93::new(&s).ok().map(|b| b.encode()),
        BarcodeKind::Itf => TF::interleaved(&s).ok().map(|b| b.encode()),
        BarcodeKind::Codabar => Codabar::new(&s).ok().map(|b| b.encode()),
        BarcodeKind::Code128 => {
            // ESC/POS uses "{A" "{B" "{C" selectors; set C bytes are values 0..99.
            let mut out = String::new();
            let mut set_c = false;
            let mut i = 0;
            while i < data.len() {
                if data[i] == b'{' && i + 1 < data.len() {
                    match data[i + 1] {
                        b'A' => {
                            out.push('À');
                            set_c = false
                        }
                        b'B' => {
                            out.push('Ɓ');
                            set_c = false
                        }
                        b'C' => {
                            out.push('Ć');
                            set_c = true
                        }
                        b'{' => out.push('{'),
                        _ => {}
                    }
                    i += 2;
                    continue;
                }
                if set_c {
                    out.push_str(&format!("{:02}", data[i].min(99)));
                } else {
                    out.push(data[i] as char);
                }
                i += 1;
            }
            if !out.starts_with(['À', 'Ɓ', 'Ć']) {
                out.insert(0, 'Ɓ');
            }
            Code128::new(out).ok().map(|b| b.encode())
        }
        BarcodeKind::UpcE | BarcodeKind::Other(_) => None,
    }
}

/// Deterministic pseudo pattern for symbologies we only illustrate.
fn pseudo_bits(data: &[u8], n: usize) -> Vec<bool> {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    (0..n)
        .map(|_| {
            h ^= h << 13;
            h ^= h >> 7;
            h ^= h << 17;
            h & 1 == 1
        })
        .collect()
}

/// Renders a whole document.
pub fn render(doc: &Document, r: &mut Rasterizer) -> Canvas {
    let mut c = Canvas::new(doc.paper_dots);
    let mut y: i64 = 8;
    for b in &doc.blocks {
        match b {
            Block::Text(l) => {
                let off = align_offset(l.align, l.width(), doc.paper_dots) as i64;
                for cell in &l.cells {
                    let top = y + (l.char_height - cell.style.cell_h()) as i64;
                    r.draw_char(&mut c, off + cell.x as i64, top, cell.ch, &cell.style);
                }
                y += l.height as i64;
                c.grow(y as u32);
            }
            Block::Image { bitmap, align, .. } => {
                let x = align_offset(*align, bitmap.width, doc.paper_dots) as i64;
                blit(&mut c, bitmap, x, y);
                y += bitmap.height as i64;
            }
            Block::Barcode { kind, data, height, module, hri, hri_font_b, align } => {
                let text = hri_text(*kind, data);
                if hri & 1 != 0 {
                    y += r.label(&mut c, &text, y, *align, *hri_font_b, BLACK) as i64;
                }
                let (bits, real) = match encode_barcode(*kind, data) {
                    Some(m) => (m.into_iter().map(|v| v == 1).collect::<Vec<_>>(), true),
                    None => (pseudo_bits(data, 40 + data.len() * 11), false),
                };
                let mut m = *module;
                while m > 1 && bits.len() as u32 * m > doc.paper_dots {
                    m -= 1;
                }
                let w = bits.len() as u32 * m;
                let x0 = align_offset(*align, w, doc.paper_dots) as i64;
                for (i, on) in bits.iter().enumerate() {
                    if *on {
                        c.fill(x0 + (i as u32 * m) as i64, y, m, *height, if real { BLACK } else { MUTED });
                    }
                }
                c.grow((y + *height as i64) as u32);
                y += *height as i64 + 4;
                if hri & 2 != 0 || !real {
                    let t = if real { text } else { format!("{}: {}", kind.name(), text) };
                    y += r.label(&mut c, &t, y, *align, *hri_font_b || !real, BLACK) as i64;
                }
            }
            Block::Qr { data, module, ec, align } => {
                use qrcode::{EcLevel, QrCode};
                let level = match ec {
                    48 => EcLevel::L,
                    50 => EcLevel::Q,
                    51 => EcLevel::H,
                    _ => EcLevel::M,
                };
                match QrCode::with_error_correction_level(data, level) {
                    Ok(q) => {
                        let n = q.width() as u32;
                        let colors = q.to_colors();
                        let mut m = *module;
                        while m > 1 && (n + 8) * m > doc.paper_dots {
                            m -= 1;
                        }
                        let x0 = align_offset(*align, n * m, doc.paper_dots) as i64;
                        y += (4 * m) as i64; // quiet zone above
                        for qy in 0..n {
                            for qx in 0..n {
                                if colors[(qy * n + qx) as usize] == qrcode::Color::Dark {
                                    c.fill(x0 + (qx * m) as i64, y + (qy * m) as i64, m, m, BLACK);
                                }
                            }
                        }
                        y += (n * m + 4 * m) as i64;
                        c.grow(y as u32);
                    }
                    Err(_) => {
                        y += r.label(&mut c, "[QR data too long]", y, *align, true, BLACK) as i64;
                    }
                }
                y += r.label(&mut c, &String::from_utf8_lossy(data), y, *align, true, MUTED) as i64;
            }
            Block::Code2D { kind, data, align } => {
                let (cols, rows, m) = (34u32, 12u32, 4u32);
                let bits = pseudo_bits(data, (cols * rows) as usize);
                let x0 = align_offset(*align, cols * m, doc.paper_dots) as i64;
                for ry in 0..rows {
                    for cx in 0..cols {
                        if cx < 2 || cx >= cols - 2 || bits[(ry * cols + cx) as usize] {
                            c.fill(x0 + (cx * m) as i64, y + (ry * m) as i64, m, m, MUTED);
                        }
                    }
                }
                y += (rows * m + 4) as i64;
                c.grow(y as u32);
                let t = format!("{kind}: {}", String::from_utf8_lossy(data));
                y += r.label(&mut c, &t, y, *align, true, BLACK) as i64;
            }
            Block::NvLogo { key, align } => {
                let (w, h) = (doc.paper_dots.min(240), 72u32);
                let x0 = align_offset(*align, w, doc.paper_dots) as i64;
                for i in 0..w as i64 {
                    if (i / 6) % 2 == 0 {
                        c.put(x0 + i, y, MUTED);
                        c.put(x0 + i, y + h as i64 - 1, MUTED);
                    }
                }
                for j in 0..h as i64 {
                    if (j / 6) % 2 == 0 {
                        c.put(x0, y + j, MUTED);
                        c.put(x0 + w as i64 - 1, y + j, MUTED);
                    }
                }
                let label = format!("NV logo {key}");
                let lw = label.len() as u32 * FONT_B_W;
                let lx = x0 + (w.saturating_sub(lw) / 2) as i64;
                let mut tmp = Canvas::new(lw.max(1));
                r.label(&mut tmp, &label, 0, Align::Left, true, MUTED);
                for ty in 0..tmp.height {
                    for tx in 0..tmp.width {
                        let v = tmp.get(tx, ty);
                        if v != WHITE {
                            c.put(lx + tx as i64, y + (h as i64 - FONT_B_H as i64) / 2 + ty as i64, v);
                        }
                    }
                }
                y += h as i64 + 4;
                c.grow(y as u32);
            }
            Block::Feed(d) => {
                y += *d as i64;
                c.grow(y as u32);
            }
            Block::Cut { partial } => {
                y += 12;
                let dash = if *partial { 4 } else { 8 };
                for x in 0..doc.paper_dots as i64 {
                    if (x / dash) % 2 == 0 {
                        c.fill(x, y, 1, 2, MUTED);
                    }
                }
                y += 6;
                let t = if *partial { "partial cut" } else { "cut" };
                y += r.label(&mut c, t, y, Align::Center, true, MUTED) as i64;
                y += 12;
                c.grow(y as u32);
            }
            Block::Drawer { pin } => {
                y += r.label(&mut c, &format!("[ cash drawer pin {pin} ]"), y, Align::Center, true, MUTED) as i64;
            }
        }
    }
    c.grow((y + 16).max(1) as u32);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_text_with_ink() {
        let d = crate::doc::parse(b"Hello\n", 32);
        let mut r = Rasterizer::new();
        let c = render(&d, &mut r);
        assert_eq!(c.width, 384);
        assert!(c.pixels.iter().any(|&p| p == BLACK));
    }

    #[test]
    fn barcodes_encode() {
        assert!(encode_barcode(BarcodeKind::Ean13, b"4006381333931").is_some());
        assert!(encode_barcode(BarcodeKind::Code128, b"{BABC123").is_some());
        assert!(encode_barcode(BarcodeKind::Code128, &[b'{', b'C', 12, 34, 56]).is_some());
        assert!(encode_barcode(BarcodeKind::Code39, b"ABC-1").is_some());
    }
}
