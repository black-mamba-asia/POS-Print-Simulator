//! Builds ESC/POS byte streams (used by Test Print and `sendprint`).

use crate::command::{ESC, GS, LF};

#[derive(Default)]
pub struct Builder {
    pub columns: usize,
    buf: Vec<u8>,
}

impl Builder {
    pub fn new(columns: usize) -> Builder {
        Builder { columns, buf: Vec::new() }
    }
    pub fn bytes(&self) -> Vec<u8> {
        self.buf.clone()
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }
    pub fn raw(&mut self, b: &[u8]) -> &mut Self {
        self.buf.extend_from_slice(b);
        self
    }
    pub fn init(&mut self) -> &mut Self {
        self.raw(&[ESC, b'@'])
    }
    /// Text in the WPC1252 code page (characters outside it become '?').
    pub fn text(&mut self, s: &str) -> &mut Self {
        for ch in s.chars() {
            let b = match ch {
                '\n' => LF,
                c if (c as u32) < 0x80 => c as u8,
                c if (0xA0..=0xFF).contains(&(c as u32)) => c as u8,
                '€' => 0x80,
                _ => b'?',
            };
            self.buf.push(b);
        }
        self
    }
    pub fn line(&mut self, s: &str) -> &mut Self {
        self.text(s).raw(&[LF])
    }
    pub fn code_page_1252(&mut self) -> &mut Self {
        self.raw(&[ESC, b't', 16])
    }
    pub fn align(&mut self, n: u8) -> &mut Self {
        self.raw(&[ESC, b'a', n])
    }
    pub fn bold(&mut self, on: bool) -> &mut Self {
        self.raw(&[ESC, b'E', on as u8])
    }
    pub fn underline(&mut self, n: u8) -> &mut Self {
        self.raw(&[ESC, b'-', n])
    }
    pub fn font_b(&mut self, on: bool) -> &mut Self {
        self.raw(&[ESC, b'M', on as u8])
    }
    pub fn invert(&mut self, on: bool) -> &mut Self {
        self.raw(&[GS, b'B', on as u8])
    }
    /// Character size, multipliers 1..=8.
    pub fn size(&mut self, w: u8, h: u8) -> &mut Self {
        let n = ((w.clamp(1, 8) - 1) << 4) | (h.clamp(1, 8) - 1);
        self.raw(&[GS, b'!', n])
    }
    pub fn feed(&mut self, lines: u8) -> &mut Self {
        self.raw(&[ESC, b'd', lines])
    }
    pub fn cut(&mut self) -> &mut Self {
        self.raw(&[GS, b'V', 66, 0])
    }
    /// A full-width rule of `ch`.
    pub fn rule(&mut self, ch: char) -> &mut Self {
        let s: String = std::iter::repeat_n(ch, self.columns).collect();
        self.line(&s)
    }
    /// Left and right text on one line, padded to the paper width.
    pub fn lr(&mut self, left: &str, right: &str) -> &mut Self {
        let (l, r) = (left.chars().count(), right.chars().count());
        let pad = self.columns.saturating_sub(l + r).max(1);
        let s = format!("{left}{}{right}", " ".repeat(pad));
        self.line(&s)
    }
    pub fn qr(&mut self, data: &str, module: u8) -> &mut Self {
        let d = data.as_bytes();
        let len = d.len() + 3;
        self.raw(&[GS, b'(', b'k', 4, 0, 49, 65, 50, 0]);
        self.raw(&[GS, b'(', b'k', 3, 0, 49, 67, module]);
        self.raw(&[GS, b'(', b'k', 3, 0, 49, 69, 49]);
        self.raw(&[GS, b'(', b'k', (len & 0xFF) as u8, (len >> 8) as u8, 49, 80, 48]);
        self.raw(d);
        self.raw(&[GS, b'(', b'k', 3, 0, 49, 81, 48])
    }
    /// CODE128 (code set B) with HRI below.
    pub fn code128(&mut self, data: &str) -> &mut Self {
        let mut d = b"{B".to_vec();
        d.extend_from_slice(data.as_bytes());
        self.raw(&[GS, b'h', 60, GS, b'w', 2, GS, b'H', 2]);
        self.raw(&[GS, b'k', 73, d.len() as u8]);
        self.raw(&d)
    }
    /// Raster image from rows of '#' (black) and other characters (white).
    pub fn raster(&mut self, rows: &[&str]) -> &mut Self {
        let w = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        let wb = w.div_ceil(8);
        let h = rows.len();
        self.raw(&[GS, b'v', b'0', 3, (wb & 0xFF) as u8, (wb >> 8) as u8, (h & 0xFF) as u8, (h >> 8) as u8]);
        for r in rows {
            let mut row = vec![0u8; wb];
            for (x, c) in r.bytes().enumerate() {
                if c == b'#' {
                    row[x / 8] |= 0x80 >> (x % 8);
                }
            }
            self.raw(&row);
        }
        self
    }
}

/// The built-in sample receipt (Test Print / `sendprint -sample`).
/// `when` is a preformatted local date-time string.
///
/// It is written to exercise the feature set: alignment, both fonts, double
/// width and height, underline, inverse, a QR code and a barcode.
pub fn sample_receipt(columns: usize, when: &str) -> Vec<u8> {
    let mut b = Builder::new(columns);
    b.init().code_page_1252().align(1);
    b.raster(&[
        "     ######     ",
        "   ##########   ",
        "  ####    ####  ",
        "  ###      ###  ",
        "  ###      ###  ",
        "  ####    ####  ",
        "   ##########   ",
        "     ######     ",
    ]);
    b.size(2, 2).bold(true).line("TOKO CONTOH").size(1, 1).bold(false);
    b.line("Jl. Simulasi No. 9100").line("Telp. 021-555-0100");
    b.align(0).rule('-');
    b.lr("No: SIM-0001", when);
    b.lr("Kasir: Demo", &format!("{columns} kolom"));
    b.rule('-');
    let items = [("Kopi Susu Gula Aren", 2, 18000), ("Roti Bakar Coklat Keju", 1, 22000), ("Air Mineral 600ml", 3, 5000)];
    let mut total = 0;
    for (name, qty, price) in items {
        b.line(name);
        b.lr(&format!("  {qty} x {}", rupiah(price)), &rupiah(qty * price));
        total += qty * price;
    }
    b.rule('-');
    b.lr("Subtotal", &rupiah(total));
    let tax = total / 10;
    b.lr("PB1 10%", &rupiah(tax));
    b.bold(true).size(1, 2).lr("TOTAL", &rupiah(total + tax)).size(1, 1).bold(false);
    b.lr("Tunai", &rupiah(100000));
    b.lr("Kembali", &rupiah(100000 - total - tax));
    b.rule('=');
    b.font_b(true).line("Font B: teks kecil untuk catatan kaki.").font_b(false);
    b.underline(1).text("Underline").underline(0).text(" ").invert(true).text(" Invert ").invert(false).line("");
    b.align(1).qr("https://example.com/struk/SIM-0001", 4).line("");
    b.code128("SIM0001");
    b.line("Terima kasih!");
    b.feed(3).cut();
    b.into_bytes()
}

fn rupiah(v: i64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{parse, Block};

    #[test]
    fn sample_parses_cleanly() {
        for cols in [32, 42, 48] {
            let d = parse(&sample_receipt(cols, "21/12/2026 22:00"), cols as u32);
            assert!(d.warnings.is_empty(), "{:?}", d.warnings);
            assert_eq!(d.cuts, 1);
            assert!(d.blocks.iter().any(|b| matches!(b, Block::Qr { .. })));
            assert!(d.blocks.iter().any(|b| matches!(b, Block::Barcode { .. })));
            let text = d.to_text();
            assert!(text.contains("TOTAL"));
            assert!(text.lines().filter(|l| !l.starts_with("Font B") && !l.starts_with('[')).all(|l| l.chars().count() <= cols), "{text}");
        }
    }

    #[test]
    fn rupiah_format() {
        assert_eq!(rupiah(1234567), "1.234.567");
        assert_eq!(rupiah(500), "500");
    }
}
