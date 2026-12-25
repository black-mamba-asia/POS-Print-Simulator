//! Interpreter: turns ESC/POS commands into a printer-independent document
//! of blocks (text lines, images, barcodes, 2D codes, cuts...).
//!
//! All positions and sizes are in printer dots. A paper of `columns` Font A
//! columns is `columns * 12` dots wide (32 col = 384 dots/58 mm, 48 col =
//! 576 dots/80 mm). Font B is 9 dots wide, so the same paper fits 42/64
//! Font B columns, like a real printer.

use crate::codepage::CodePage;
use crate::command::{self, Cmd, CR, DLE, ESC, FF, FS, GS, HT, LF};

pub const FONT_A_W: u32 = 12;
pub const FONT_A_H: u32 = 24;
pub const FONT_B_W: u32 = 9;
pub const FONT_B_H: u32 = 17;
pub const DEFAULT_LINE_SPACING: u32 = 30;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub font_b: bool,
    pub bold: bool,
    /// 0 = off, 1 = 1 dot, 2 = 2 dots.
    pub underline: u8,
    /// Width multiplier 1..=8.
    pub w: u8,
    /// Height multiplier 1..=8.
    pub h: u8,
    pub invert: bool,
}

impl Style {
    pub fn normal() -> Style {
        Style { w: 1, h: 1, ..Default::default() }
    }
    pub fn cell_w(&self) -> u32 {
        (if self.font_b { FONT_B_W } else { FONT_A_W }) * self.w as u32
    }
    pub fn cell_h(&self) -> u32 {
        (if self.font_b { FONT_B_H } else { FONT_A_H }) * self.h as u32
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub x: u32,
    pub ch: char,
    pub style: Style,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextLine {
    pub cells: Vec<Cell>,
    pub align: Align,
    /// Height of the tallest character.
    pub char_height: u32,
    /// Total advance of the line (>= char_height).
    pub height: u32,
}

impl TextLine {
    pub fn width(&self) -> u32 {
        self.cells.iter().map(|c| c.x + c.style.cell_w()).max().unwrap_or(0)
    }
}

/// A 1-bit image, rows packed MSB first (`(width + 7) / 8` bytes per row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Bitmap {
    pub fn new(width: u32, height: u32) -> Bitmap {
        let rb = width.div_ceil(8) as usize;
        Bitmap { width, height, data: vec![0; rb * height as usize] }
    }
    pub fn row_bytes(&self) -> usize {
        self.width.div_ceil(8) as usize
    }
    pub fn get(&self, x: u32, y: u32) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let i = y as usize * self.row_bytes() + (x / 8) as usize;
        self.data[i] & (0x80 >> (x % 8)) != 0
    }
    pub fn set(&mut self, x: u32, y: u32) {
        if x >= self.width || y >= self.height {
            return;
        }
        let rb = self.row_bytes();
        self.data[y as usize * rb + (x / 8) as usize] |= 0x80 >> (x % 8);
    }
    /// Raster data as sent by `GS v 0`, scaled by sx/sy.
    pub fn from_raster(width_bytes: u32, height: u32, data: &[u8], sx: u32, sy: u32) -> Bitmap {
        let w = width_bytes * 8;
        let mut b = Bitmap::new(w * sx, height * sy);
        for y in 0..height {
            for x in 0..w {
                let i = (y * width_bytes + x / 8) as usize;
                if i < data.len() && data[i] & (0x80 >> (x % 8)) != 0 {
                    for dy in 0..sy {
                        for dx in 0..sx {
                            b.set(x * sx + dx, y * sy + dy);
                        }
                    }
                }
            }
        }
        b
    }
    /// Column-format data from `ESC *` (8 or 24 dots per column).
    pub fn from_columns(cols: u32, dots: u32, data: &[u8], sx: u32, sy: u32) -> Bitmap {
        let per = dots / 8;
        let mut b = Bitmap::new(cols * sx, dots * sy);
        for c in 0..cols {
            for k in 0..per {
                let byte = data.get((c * per + k) as usize).copied().unwrap_or(0);
                for bit in 0..8 {
                    if byte & (0x80 >> bit) != 0 {
                        let y = k * 8 + bit;
                        for dy in 0..sy {
                            for dx in 0..sx {
                                b.set(c * sx + dx, y * sy + dy);
                            }
                        }
                    }
                }
            }
        }
        b
    }
    /// Appends `other` below this bitmap (same width).
    pub fn append(&mut self, other: &Bitmap) {
        debug_assert_eq!(self.width, other.width);
        self.data.extend_from_slice(&other.data);
        self.height += other.height;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarcodeKind {
    UpcA,
    UpcE,
    Ean13,
    Ean8,
    Code39,
    Itf,
    Codabar,
    Code93,
    Code128,
    Other(u8),
}

impl BarcodeKind {
    fn from_m(m: u8) -> BarcodeKind {
        match m {
            0 | 65 => BarcodeKind::UpcA,
            1 | 66 => BarcodeKind::UpcE,
            2 | 67 => BarcodeKind::Ean13,
            3 | 68 => BarcodeKind::Ean8,
            4 | 69 => BarcodeKind::Code39,
            5 | 70 => BarcodeKind::Itf,
            6 | 71 => BarcodeKind::Codabar,
            72 => BarcodeKind::Code93,
            73 => BarcodeKind::Code128,
            m => BarcodeKind::Other(m),
        }
    }
    pub fn name(&self) -> String {
        match self {
            BarcodeKind::UpcA => "UPC-A".into(),
            BarcodeKind::UpcE => "UPC-E".into(),
            BarcodeKind::Ean13 => "EAN13".into(),
            BarcodeKind::Ean8 => "EAN8".into(),
            BarcodeKind::Code39 => "CODE39".into(),
            BarcodeKind::Itf => "ITF".into(),
            BarcodeKind::Codabar => "CODABAR".into(),
            BarcodeKind::Code93 => "CODE93".into(),
            BarcodeKind::Code128 => "CODE128".into(),
            BarcodeKind::Other(m) => format!("barcode type {m}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text(TextLine),
    Image { bitmap: Bitmap, align: Align, strip: bool },
    Barcode { kind: BarcodeKind, data: Vec<u8>, height: u32, module: u32, hri: u8, hri_font_b: bool, align: Align },
    Qr { data: Vec<u8>, module: u32, ec: u8, align: Align },
    /// PDF417 and other 2D codes, drawn as an illustration.
    Code2D { kind: String, data: Vec<u8>, align: Align },
    NvLogo { key: String, align: Align },
    Feed(u32),
    Cut { partial: bool },
    Drawer { pin: u8 },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    pub columns: u32,
    pub paper_dots: u32,
    pub blocks: Vec<Block>,
    pub warnings: Vec<String>,
    pub cuts: usize,
    pub status_requests: usize,
}

impl Document {
    /// Plain-text version of the receipt (for copy and `.txt` export).
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for b in &self.blocks {
            match b {
                Block::Text(l) => {
                    let off = align_offset(l.align, l.width(), self.paper_dots);
                    let mut s = String::new();
                    let mut col = 0usize;
                    for c in &l.cells {
                        let want = ((c.x + off) / FONT_A_W) as usize;
                        while col < want {
                            s.push(' ');
                            col += 1;
                        }
                        s.push(c.ch);
                        col += (c.style.cell_w() as usize).div_ceil(FONT_A_W as usize).max(1);
                    }
                    out.push_str(s.trim_end());
                    out.push('\n');
                }
                Block::Image { bitmap, strip, .. } => {
                    if !*strip || bitmap.height > 0 {
                        out.push_str(&format!("[image {}x{}]\n", bitmap.width, bitmap.height));
                    }
                }
                Block::Barcode { kind, data, .. } => {
                    out.push_str(&format!("[{}: {}]\n", kind.name(), hri_text(*kind, data)))
                }
                Block::Qr { data, .. } => out.push_str(&format!("[QR: {}]\n", String::from_utf8_lossy(data))),
                Block::Code2D { kind, data, .. } => {
                    out.push_str(&format!("[{kind}: {}]\n", String::from_utf8_lossy(data)))
                }
                Block::NvLogo { key, .. } => out.push_str(&format!("[NV logo {key}]\n")),
                Block::Feed(_) => {}
                Block::Cut { partial } => out.push_str(if *partial { "--- partial cut ---\n" } else { "--- cut ---\n" }),
                Block::Drawer { pin } => out.push_str(&format!("[cash drawer pin {pin}]\n")),
            }
        }
        out
    }
}

pub fn align_offset(a: Align, width: u32, paper: u32) -> u32 {
    let free = paper.saturating_sub(width);
    match a {
        Align::Left => 0,
        Align::Center => free / 2,
        Align::Right => free,
    }
}

/// Human readable text for a barcode (CODE128 code-set selectors removed).
pub fn hri_text(kind: BarcodeKind, data: &[u8]) -> String {
    if kind == BarcodeKind::Code128 {
        let mut s = String::new();
        let mut set_c = false;
        let mut i = 0;
        while i < data.len() {
            if data[i] == b'{' && i + 1 < data.len() {
                match data[i + 1] {
                    b'{' => s.push('{'),
                    b'C' => set_c = true,
                    b'A' | b'B' => set_c = false,
                    _ => {}
                }
                i += 2;
                continue;
            }
            if set_c {
                s.push_str(&format!("{:02}", data[i].min(99)));
            } else {
                s.push(data[i] as char);
            }
            i += 1;
        }
        return s;
    }
    String::from_utf8_lossy(data).into_owned()
}

struct Graphic {
    bitmap: Bitmap,
}

struct State {
    doc: Document,
    style: Style,
    align: Align,
    line_align: Option<Align>,
    line: Vec<Cell>,
    x: u32,
    line_spacing: u32,
    code_page: CodePage,
    tabs: Vec<u32>,
    bc_height: u32,
    bc_module: u32,
    hri: u8,
    hri_font_b: bool,
    qr_module: u32,
    qr_ec: u8,
    store_2d: Vec<(u8, Vec<u8>)>,
    graphic: Option<Graphic>,
    after_strip: bool,
    unknown: Vec<(String, usize)>,
}

impl State {
    fn new(columns: u32) -> State {
        let columns = columns.clamp(16, 96);
        State {
            doc: Document { columns, paper_dots: columns * FONT_A_W, ..Default::default() },
            style: Style::normal(),
            align: Align::Left,
            line_align: None,
            line: Vec::new(),
            x: 0,
            line_spacing: DEFAULT_LINE_SPACING,
            code_page: CodePage::Pc437,
            tabs: (1..=32).map(|i| i * 8).collect(),
            bc_height: 162,
            bc_module: 3,
            hri: 0,
            hri_font_b: false,
            qr_module: 3,
            qr_ec: 49,
            store_2d: Vec::new(),
            graphic: None,
            after_strip: false,
            unknown: Vec::new(),
        }
    }

    fn reset(&mut self) {
        self.style = Style::normal();
        self.align = Align::Left;
        self.line_spacing = DEFAULT_LINE_SPACING;
        self.code_page = CodePage::Pc437;
        self.tabs = (1..=32).map(|i| i * 8).collect();
        self.bc_height = 162;
        self.bc_module = 3;
        self.hri = 0;
        self.hri_font_b = false;
    }

    fn push(&mut self, b: Block) {
        self.after_strip = false;
        self.doc.blocks.push(b);
    }

    fn flush_line(&mut self, force: bool) {
        if self.line.is_empty() && !force {
            return;
        }
        let char_height = self.line.iter().map(|c| c.style.cell_h()).max().unwrap_or(self.style.cell_h());
        let height = char_height.max(self.line_spacing);
        let align = self.line_align.take().unwrap_or(self.align);
        let cells = std::mem::take(&mut self.line);
        self.x = 0;
        self.push(Block::Text(TextLine { cells, align, char_height, height }));
    }

    /// Prints any pending text before a non-text block.
    fn flush_pending(&mut self) {
        if !self.line.is_empty() {
            self.flush_line(false);
        }
        self.x = 0;
    }

    fn put_char(&mut self, ch: char) {
        self.after_strip = false;
        let cw = self.style.cell_w();
        if self.x + cw > self.doc.paper_dots && (!self.line.is_empty() || self.x > 0) {
            self.flush_line(true);
        }
        if self.line.is_empty() {
            self.line_align.get_or_insert(self.align);
        }
        self.line.push(Cell { x: self.x, ch, style: self.style });
        self.x += cw;
    }

    fn tab(&mut self) {
        let cw = self.style.cell_w().max(1);
        let col = self.x / cw;
        if let Some(&stop) = self.tabs.iter().find(|&&t| t > col) {
            let nx = stop * cw;
            if nx < self.doc.paper_dots {
                self.x = nx;
                if self.line.is_empty() {
                    self.line_align.get_or_insert(self.align);
                }
            }
        }
    }

    fn warn_unknown(&mut self, bytes: &[u8]) {
        let name = command::describe(bytes);
        if let Some(e) = self.unknown.iter_mut().find(|(n, _)| *n == name) {
            e.1 += 1;
        } else {
            self.unknown.push((name, 1));
        }
    }

    fn feed(&mut self, dots: u32) {
        if dots > 0 {
            self.push(Block::Feed(dots));
        }
    }

    fn cut(&mut self, partial: bool) {
        self.flush_pending();
        self.doc.cuts += 1;
        self.push(Block::Cut { partial });
    }

    fn image(&mut self, bitmap: Bitmap) {
        self.flush_pending();
        let align = self.align;
        self.push(Block::Image { bitmap, align, strip: false });
    }

    fn op(&mut self, prefix: u8, code: u8, args: &[u8], data: &[u8]) {
        let a0 = args.first().copied().unwrap_or(0);
        match (prefix, code) {
            (ESC, b'@') => {
                self.flush_pending();
                self.reset();
            }
            (ESC, b'!') => {
                self.style.font_b = a0 & 0x01 != 0;
                self.style.bold = a0 & 0x08 != 0;
                self.style.h = if a0 & 0x10 != 0 { 2 } else { 1 };
                self.style.w = if a0 & 0x20 != 0 { 2 } else { 1 };
                self.style.underline = if a0 & 0x80 != 0 { 1 } else { 0 };
            }
            (ESC, b'E') | (ESC, b'G') => self.style.bold = a0 & 1 != 0,
            (ESC, b'-') => {
                self.style.underline = match a0 {
                    1 | b'1' => 1,
                    2 | b'2' => 2,
                    _ => 0,
                }
            }
            (ESC, b'M') => self.style.font_b = matches!(a0, 1 | b'1'),
            (ESC, b'a') => {
                self.align = match a0 {
                    1 | b'1' => Align::Center,
                    2 | b'2' => Align::Right,
                    _ => Align::Left,
                };
                if self.line.is_empty() {
                    self.line_align = None;
                }
            }
            (ESC, b'd') => {
                self.flush_pending();
                self.feed(a0 as u32 * self.line_spacing);
            }
            (ESC, b'J') => {
                self.flush_pending();
                self.feed(a0 as u32);
            }
            (ESC, b'2') => self.line_spacing = DEFAULT_LINE_SPACING,
            (ESC, b'3') => self.line_spacing = a0 as u32,
            (ESC, b't') => match CodePage::from_escpos(a0) {
                Some(cp) => self.code_page = cp,
                None => {
                    self.code_page = CodePage::Pc437;
                    let w = format!("code page ESC t {a0} not supported, using PC437");
                    if !self.doc.warnings.contains(&w) {
                        self.doc.warnings.push(w);
                    }
                }
            },
            (ESC, b'D') => {
                self.tabs = data.iter().take_while(|&&c| c != 0).map(|&c| c as u32).collect();
            }
            (ESC, b'$') => {
                self.x = (args[0] as u32 + args[1] as u32 * 256).min(self.doc.paper_dots);
                if self.line.is_empty() {
                    self.line_align.get_or_insert(self.align);
                }
            }
            (ESC, b'\\') => {
                let d = i16::from_le_bytes([args[0], args[1]]) as i64;
                self.x = (self.x as i64 + d).clamp(0, self.doc.paper_dots as i64) as u32;
            }
            (ESC, b'i') => self.cut(false),
            (ESC, b'm') => self.cut(true),
            (ESC, b'p') => {
                self.flush_pending();
                self.push(Block::Drawer { pin: if matches!(a0, 1 | b'1') { 5 } else { 2 } });
            }
            (ESC, b'*') => {
                let m = a0;
                let cols = args[1] as u32 + args[2] as u32 * 256;
                let (dots, sx, sy) = match m {
                    0 => (8, 2, 3),
                    1 => (8, 1, 3),
                    32 => (24, 2, 1),
                    _ => (24, 1, 1),
                };
                let bmp = Bitmap::from_columns(cols, dots, data, sx, sy);
                self.flush_pending();
                let align = self.align;
                if self.after_strip {
                    if let Some(Block::Image { bitmap, strip: true, .. }) = self.doc.blocks.last_mut() {
                        if bitmap.width == bmp.width {
                            bitmap.append(&bmp);
                            return;
                        }
                    }
                }
                self.push(Block::Image { bitmap: bmp, align, strip: true });
                self.after_strip = true;
            }
            // Accepted and ignored: no visible effect in the simulator.
            (ESC, b' ') | (ESC, b'V') | (ESC, b'{') | (ESC, b'U') | (ESC, b'R') | (ESC, b'r') | (ESC, b'c')
            | (ESC, b'=') | (ESC, b'%') | (ESC, b'?') | (ESC, b'&') | (ESC, b'e') | (ESC, b'<') | (ESC, b'L')
            | (ESC, b'S') | (ESC, b'T') | (ESC, b'W') | (ESC, b'K') | (ESC, 0x0C) | (ESC, 0x19) => {}

            (GS, b'!') => {
                self.style.w = ((a0 >> 4) & 0x07) + 1;
                self.style.h = (a0 & 0x07) + 1;
            }
            (GS, b'B') => self.style.invert = a0 & 1 != 0,
            (GS, b'h') => self.bc_height = (a0 as u32).max(1),
            (GS, b'w') => self.bc_module = (a0 as u32).clamp(1, 6),
            (GS, b'H') => self.hri = (a0 % 48) & 3,
            (GS, b'f') => self.hri_font_b = matches!(a0, 1 | b'1'),
            (GS, b'V') => {
                let partial = matches!(a0, 1 | 49 | 66 | 98 | 104);
                if matches!(a0, 65 | 66 | 97 | 98 | 103 | 104) {
                    self.flush_pending();
                    let n = args.get(1).copied().unwrap_or(0) as u32;
                    self.feed(n);
                }
                self.cut(partial);
            }
            (GS, b'v') => {
                let m = a0 % 48;
                let xb = args[2] as u32 + args[3] as u32 * 256;
                let y = args[4] as u32 + args[5] as u32 * 256;
                let sx = if m & 1 != 0 { 2 } else { 1 };
                let sy = if m & 2 != 0 { 2 } else { 1 };
                self.image(Bitmap::from_raster(xb, y, data, sx, sy));
            }
            (GS, b'k') => {
                let kind = BarcodeKind::from_m(a0);
                let mut d = data.to_vec();
                if a0 <= 6 {
                    d.pop(); // NUL terminator
                }
                self.flush_pending();
                let align = self.align;
                let (height, module, hri, hri_font_b) = (self.bc_height, self.bc_module, self.hri, self.hri_font_b);
                self.push(Block::Barcode { kind, data: d, height, module, hri, hri_font_b, align });
            }
            (GS, b'*') => {
                // Downloaded bit image: x*8 columns, y*8 rows, column format.
                let x = args[0] as u32 * 8;
                let y = args[1] as u32 * 8;
                let mut b = Bitmap::new(x, y);
                for c in 0..x {
                    for k in 0..args[1] as u32 {
                        let byte = data.get((c * args[1] as u32 + k) as usize).copied().unwrap_or(0);
                        for bit in 0..8 {
                            if byte & (0x80 >> bit) != 0 {
                                b.set(c, k * 8 + bit);
                            }
                        }
                    }
                }
                self.graphic = Some(Graphic { bitmap: b });
            }
            (GS, b'/') => {
                if let Some(g) = &self.graphic {
                    let s = (a0 % 48) as u32;
                    let (sx, sy) = (if s & 1 != 0 { 2 } else { 1 }, if s & 2 != 0 { 2 } else { 1 });
                    let b = scale(&g.bitmap, sx, sy);
                    self.image(b);
                }
            }
            (GS, b'L') | (GS, b'W') | (GS, b'P') | (GS, b'a') | (GS, b'b') | (GS, b'T') | (GS, b'\\')
            | (GS, b'^') | (GS, b':') | (GS, b'E') | (GS, b'J') => {}
            (GS, b'r') | (GS, b'I') => self.doc.status_requests += 1,

            (DLE, 0x04) | (DLE, 0x05) => self.doc.status_requests += 1,
            (DLE, 0x14) => {
                if a0 == 1 {
                    self.flush_pending();
                    self.push(Block::Drawer { pin: if args[1] == 1 { 5 } else { 2 } });
                }
            }

            (FS, b'p') => {
                self.flush_pending();
                let align = self.align;
                self.push(Block::NvLogo { key: format!("#{a0}"), align });
            }
            (FS, b'.') | (FS, b'&') | (FS, b'!') | (FS, b'-') | (FS, b'C') | (FS, b'W') | (FS, b'S') | (FS, b'q') => {}
            _ => {
                let mut b = vec![prefix, code];
                b.extend_from_slice(args);
                self.warn_unknown(&b);
            }
        }
    }

    fn ext(&mut self, prefix: u8, sel: u8, body: &[u8]) {
        match (prefix, sel) {
            (GS, b'k') => self.code2d(body),
            (GS, b'L') => self.graphics(body),
            (GS, b'C') | (GS, b'E') | (GS, b'D') | (GS, b'H') | (GS, b'K') | (GS, b'A') | (GS, b'M') | (GS, b'N')
            | (GS, b'P') | (GS, b'Q') | (GS, b'z') | (FS, _) => {}
            _ => self.warn_unknown(&[prefix, b'(', sel]),
        }
    }

    fn code2d(&mut self, body: &[u8]) {
        if body.len() < 2 {
            return;
        }
        let (cn, fnc, p) = (body[0], body[1], &body[2..]);
        match (cn, fnc) {
            (49, 67) => self.qr_module = (p.first().copied().unwrap_or(3) as u32).clamp(1, 16),
            (49, 69) => self.qr_ec = p.first().copied().unwrap_or(49),
            (_, 80) => {
                // m (=48) followed by data.
                let d = p.get(1..).unwrap_or(&[]).to_vec();
                self.store_2d.retain(|(c, _)| *c != cn);
                self.store_2d.push((cn, d));
            }
            (_, 81) => {
                let data = self.store_2d.iter().find(|(c, _)| *c == cn).map(|(_, d)| d.clone()).unwrap_or_default();
                self.flush_pending();
                let align = self.align;
                if cn == 49 {
                    let (module, ec) = (self.qr_module, self.qr_ec);
                    self.push(Block::Qr { data, module, ec, align });
                } else {
                    let kind = match cn {
                        48 => "PDF417",
                        50 => "MaxiCode",
                        51 => "GS1 DataBar",
                        52 => "Composite",
                        53 => "Aztec",
                        54 => "DataMatrix",
                        _ => "2D code",
                    }
                    .to_string();
                    self.push(Block::Code2D { kind, data, align });
                }
            }
            _ => {}
        }
    }

    /// `GS ( L` / `GS 8 L` graphics. body = m fn ...
    fn graphics(&mut self, body: &[u8]) {
        if body.len() < 2 {
            return;
        }
        let fnc = body[1];
        match fnc {
            // a bx by c xL xH yL yH data
            112 => {
                if body.len() < 10 {
                    return;
                }
                let (bx, by) = (body[3].max(1) as u32, body[4].max(1) as u32);
                let x = body[6] as u32 + body[7] as u32 * 256;
                let y = body[8] as u32 + body[9] as u32 * 256;
                let data = &body[10..];
                let xb = x.div_ceil(8);
                let mut b = Bitmap::from_raster(xb, y, data, bx, by);
                b.width = b.width.min(x * bx).max(1);
                // Re-pack only if width changed (keep stride consistent).
                if b.width != xb * 8 * bx {
                    b = repack(&b, x * bx);
                }
                self.graphic = Some(Graphic { bitmap: b });
            }
            50 | 2 => {
                if let Some(g) = self.graphic.take() {
                    self.image(g.bitmap.clone());
                    self.graphic = Some(g);
                }
            }
            69 | 85 => {
                let key = body.get(2..4).map(|k| String::from_utf8_lossy(k).into_owned()).unwrap_or_default();
                self.flush_pending();
                let align = self.align;
                self.push(Block::NvLogo { key, align });
            }
            _ => {}
        }
    }
}

fn scale(b: &Bitmap, sx: u32, sy: u32) -> Bitmap {
    if sx == 1 && sy == 1 {
        return b.clone();
    }
    let mut o = Bitmap::new(b.width * sx, b.height * sy);
    for y in 0..o.height {
        for x in 0..o.width {
            if b.get(x / sx, y / sy) {
                o.set(x, y);
            }
        }
    }
    o
}

fn repack(b: &Bitmap, width: u32) -> Bitmap {
    let mut o = Bitmap::new(width, b.height);
    for y in 0..b.height {
        for x in 0..width {
            if b.get(x, y) {
                o.set(x, y);
            }
        }
    }
    o
}

/// Parses a complete print job.
pub fn parse(data: &[u8], columns: u32) -> Document {
    let mut st = State::new(columns);
    for cmd in command::tokenize(data) {
        match cmd {
            Cmd::Text(t) => {
                for &b in t {
                    let ch = st.code_page.decode(b);
                    st.put_char(ch);
                }
            }
            Cmd::Ctrl(LF) => {
                if st.after_strip && st.line.is_empty() {
                    continue;
                }
                st.flush_line(true);
            }
            Cmd::Ctrl(CR) => {}
            Cmd::Ctrl(HT) => st.tab(),
            Cmd::Ctrl(FF) => st.flush_pending(),
            Cmd::Ctrl(_) => {}
            Cmd::Op { prefix, code, args, data } => st.op(prefix, code, args, data),
            Cmd::Ext { prefix, sel, body } => st.ext(prefix, sel, body),
            Cmd::Ext4 { body } => st.graphics(body),
            Cmd::Unknown { bytes } => {
                if bytes.len() == 1 && bytes[0] == 0 {
                    continue; // stray NUL padding is common
                }
                st.warn_unknown(bytes)
            }
        }
    }
    st.flush_pending();
    for (name, n) in std::mem::take(&mut st.unknown) {
        let w = if n > 1 { format!("unknown command {name} skipped ({n}x)") } else { format!("unknown command {name} skipped") };
        st.doc.warnings.push(w);
    }
    st.doc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(d: &Document) -> Vec<String> {
        d.to_text().lines().map(|s| s.to_string()).collect()
    }

    #[test]
    fn plain_text() {
        let d = parse(b"Hello\nWorld\n", 42);
        assert_eq!(lines(&d), vec!["Hello", "World"]);
        assert_eq!(d.paper_dots, 504);
    }

    #[test]
    fn auto_wrap() {
        let d = parse(&[b'x'; 40], 32);
        assert_eq!(lines(&d), vec!["x".repeat(32), "x".repeat(8)]);
    }

    #[test]
    fn double_width_takes_two_columns() {
        let mut data = vec![GS, b'!', 0x10];
        data.extend_from_slice(&[b'A'; 20]);
        let d = parse(&data, 32);
        let Block::Text(l) = &d.blocks[0] else { panic!() };
        assert_eq!(l.cells.len(), 16);
    }

    #[test]
    fn font_b_columns() {
        // 42 Font B characters fit on 32-column (58 mm) paper.
        let mut data = vec![ESC, b'M', 1];
        data.extend_from_slice(&[b'b'; 42]);
        let d = parse(&data, 32);
        assert_eq!(d.blocks.len(), 1);
    }

    #[test]
    fn center_align() {
        let d = parse(&[ESC, b'a', 1, b'H', b'I', LF], 32);
        assert_eq!(lines(&d), vec![format!("{}HI", " ".repeat(15))]);
    }

    #[test]
    fn cut_and_warning() {
        let d = parse(&[b'A', LF, GS, b'V', 66, 3, ESC, 0xF0], 42);
        assert_eq!(d.cuts, 1);
        assert!(d.blocks.iter().any(|b| matches!(b, Block::Cut { partial: true })));
        assert_eq!(d.warnings.len(), 1);
    }

    #[test]
    fn raster_image() {
        let d = parse(&[GS, b'v', b'0', 0, 1, 0, 2, 0, 0xF0, 0x0F], 32);
        let Block::Image { bitmap, .. } = &d.blocks[0] else { panic!() };
        assert_eq!((bitmap.width, bitmap.height), (8, 2));
        assert!(bitmap.get(0, 0) && !bitmap.get(4, 0) && bitmap.get(7, 1));
    }

    #[test]
    fn bit_image_strips_merge() {
        let mut data = vec![ESC, b'3', 24];
        for _ in 0..3 {
            data.extend_from_slice(&[ESC, b'*', 33, 2, 0]);
            data.extend_from_slice(&[0xFF; 6]);
            data.push(LF);
        }
        let d = parse(&data, 32);
        let imgs: Vec<_> = d.blocks.iter().filter(|b| matches!(b, Block::Image { .. })).collect();
        assert_eq!(imgs.len(), 1);
        let Block::Image { bitmap, .. } = imgs[0] else { panic!() };
        assert_eq!(bitmap.height, 72);
    }

    #[test]
    fn qr_store_and_print() {
        let mut data = vec![GS, b'(', b'k', 3, 0, 49, 67, 5];
        data.extend_from_slice(&[GS, b'(', b'k', 7, 0, 49, 80, 48, b'a', b'b', b'c', b'd']);
        data.extend_from_slice(&[GS, b'(', b'k', 3, 0, 49, 81, 48]);
        let d = parse(&data, 42);
        assert_eq!(d.blocks, vec![Block::Qr { data: b"abcd".to_vec(), module: 5, ec: 49, align: Align::Left }]);
    }

    #[test]
    fn code_page_1252() {
        let d = parse(&[ESC, b't', 16, 0x80, LF], 32);
        assert_eq!(lines(&d), vec!["€"]);
    }

    #[test]
    fn code128_hri() {
        assert_eq!(hri_text(BarcodeKind::Code128, &[b'{', b'B', b'A', b'{', b'C', 12, 34]), "A1234");
    }
}
