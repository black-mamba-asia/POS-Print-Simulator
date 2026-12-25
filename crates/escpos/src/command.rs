//! Tokenizer: splits a raw ESC/POS byte stream into commands.
//!
//! The tokenizer only knows how long each command is and what its arguments
//! are. It never interprets state, so the printer listener can run it on a
//! partial stream to answer status requests (`DLE EOT`, `GS r`, `GS I`) while
//! the rest of the job is still arriving.

pub const LF: u8 = 0x0A;
pub const CR: u8 = 0x0D;
pub const HT: u8 = 0x09;
pub const FF: u8 = 0x0C;
pub const DLE: u8 = 0x10;
pub const CAN: u8 = 0x18;
pub const ESC: u8 = 0x1B;
pub const FS: u8 = 0x1C;
pub const GS: u8 = 0x1D;

/// One token of the stream. Borrowed slices point into the input buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd<'a> {
    /// A run of printable bytes (0x20..=0xFF, excluding control codes).
    Text(&'a [u8]),
    /// A single-byte control code: LF, CR, HT, FF, CAN.
    Ctrl(u8),
    /// A known command. `prefix` is ESC/GS/DLE/FS, `code` the next byte,
    /// `args` the fixed arguments and `data` any trailing payload.
    Op { prefix: u8, code: u8, args: &'a [u8], data: &'a [u8] },
    /// `GS ( x pL pH ...` and `FS ( x pL pH ...` style commands with a
    /// two-byte length. `body` is the pL/pH-counted payload.
    Ext { prefix: u8, sel: u8, body: &'a [u8] },
    /// `GS 8 L p1 p2 p3 p4 ...` (four-byte length graphics command).
    Ext4 { body: &'a [u8] },
    /// An unknown sequence. `len` bytes are skipped.
    Unknown { bytes: &'a [u8] },
}

/// Result of trying to read one command.
#[derive(Debug, PartialEq, Eq)]
pub enum Next<'a> {
    Cmd(Cmd<'a>, usize),
    /// More bytes are needed to finish the command at this position.
    Incomplete,
}

fn need(buf: &[u8], n: usize) -> bool {
    buf.len() >= n
}

/// Reads one command from the start of `buf`.
pub fn next(buf: &[u8]) -> Next<'_> {
    if buf.is_empty() {
        return Next::Incomplete;
    }
    let b = buf[0];
    match b {
        LF | CR | HT | FF | CAN => Next::Cmd(Cmd::Ctrl(b), 1),
        ESC => esc(buf),
        GS => gs(buf),
        DLE => dle(buf),
        FS => fs(buf),
        0x00..=0x1F | 0x7F => Next::Cmd(Cmd::Unknown { bytes: &buf[..1] }, 1),
        _ => {
            let n = buf.iter().position(|&c| c < 0x20 || c == 0x7F).unwrap_or(buf.len());
            Next::Cmd(Cmd::Text(&buf[..n]), n)
        }
    }
}

/// Fixed-length helper: prefix + code + `n` argument bytes.
fn fixed(buf: &[u8], n: usize) -> Next<'_> {
    if !need(buf, 2 + n) {
        return Next::Incomplete;
    }
    Next::Cmd(Cmd::Op { prefix: buf[0], code: buf[1], args: &buf[2..2 + n], data: &[] }, 2 + n)
}

/// Fixed args followed by `data_len` bytes of payload.
fn with_data(buf: &[u8], nargs: usize, data_len: usize) -> Next<'_> {
    let total = 2 + nargs + data_len;
    if !need(buf, total) {
        return Next::Incomplete;
    }
    Next::Cmd(
        Cmd::Op { prefix: buf[0], code: buf[1], args: &buf[2..2 + nargs], data: &buf[2 + nargs..total] },
        total,
    )
}

fn unknown(buf: &[u8], n: usize) -> Next<'_> {
    let n = n.min(buf.len());
    Next::Cmd(Cmd::Unknown { bytes: &buf[..n] }, n)
}

fn esc(buf: &[u8]) -> Next<'_> {
    if !need(buf, 2) {
        return Next::Incomplete;
    }
    match buf[1] {
        b'@' | b'2' | b'i' | b'm' | b'<' | b'L' | b'S' | 0x0C => fixed(buf, 0),
        b'!' | b'E' | b'G' | b'-' | b'M' | b'a' | b'd' | b'J' | b'e' | b't' | b'R' | b'r' | b'3'
        | b' ' | b'V' | b'{' | b'U' | b'%' | b'?' | b'=' | b'T' | b'K' | b'c' | 0x19 => {
            if buf[1] == b'c' {
                // ESC c 3 n / ESC c 4 n / ESC c 5 n / ESC c 0 n / ESC c 1 n
                return fixed(buf, 2);
            }
            fixed(buf, 1)
        }
        b'$' | b'\\' => fixed(buf, 2),
        b'p' => fixed(buf, 3),
        b'W' => fixed(buf, 8),
        b'D' => {
            // Tab positions terminated by NUL (at most 32 + NUL).
            match buf[2..].iter().position(|&c| c == 0) {
                Some(p) => with_data(buf, 0, p + 1),
                None if buf.len() > 2 + 33 => unknown(buf, 2),
                None => Next::Incomplete,
            }
        }
        b'*' => {
            if !need(buf, 5) {
                return Next::Incomplete;
            }
            let m = buf[2];
            let n = buf[3] as usize + buf[4] as usize * 256;
            let per = if m == 32 || m == 33 { 3 } else { 1 };
            with_data(buf, 3, n * per)
        }
        b'&' => {
            // ESC & y c1 c2 [x d1..d(y*x)]...: user-defined characters.
            if !need(buf, 5) {
                return Next::Incomplete;
            }
            let y = buf[2] as usize;
            let (c1, c2) = (buf[3], buf[4]);
            let mut pos = 5;
            for _ in c1..=c2.max(c1) {
                if !need(buf, pos + 1) {
                    return Next::Incomplete;
                }
                let x = buf[pos] as usize;
                pos += 1 + x * y;
            }
            if !need(buf, pos) {
                return Next::Incomplete;
            }
            with_data(buf, 3, pos - 5)
        }
        _ => unknown(buf, 2),
    }
}

fn gs(buf: &[u8]) -> Next<'_> {
    if !need(buf, 2) {
        return Next::Incomplete;
    }
    match buf[1] {
        b':' => fixed(buf, 0),
        b'!' | b'B' | b'h' | b'w' | b'H' | b'f' | b'r' | b'I' | b'a' | b'b' | b'T' | b'/' | b'E' | b'J' => {
            fixed(buf, 1)
        }
        b'L' | b'W' | b'P' | b'\\' => fixed(buf, 2),
        b'^' => fixed(buf, 3),
        b'V' => {
            if !need(buf, 3) {
                return Next::Incomplete;
            }
            match buf[2] {
                65 | 66 | 97 | 98 | 103 | 104 => fixed(buf, 2),
                _ => fixed(buf, 1),
            }
        }
        b'v' => {
            // GS v 0 m xL xH yL yH d...
            if !need(buf, 8) {
                return Next::Incomplete;
            }
            let x = buf[4] as usize + buf[5] as usize * 256;
            let y = buf[6] as usize + buf[7] as usize * 256;
            with_data(buf, 6, x * y)
        }
        b'*' => {
            // GS * x y d...(x*y*8): define downloaded bit image.
            if !need(buf, 4) {
                return Next::Incomplete;
            }
            let n = buf[2] as usize * buf[3] as usize * 8;
            with_data(buf, 2, n)
        }
        b'k' => {
            if !need(buf, 3) {
                return Next::Incomplete;
            }
            let m = buf[2];
            if m <= 6 {
                match buf[3..].iter().position(|&c| c == 0) {
                    Some(p) => with_data(buf, 1, p + 1),
                    None if buf.len() > 3 + 255 => unknown(buf, 3),
                    None => Next::Incomplete,
                }
            } else {
                if !need(buf, 4) {
                    return Next::Incomplete;
                }
                let n = buf[3] as usize;
                with_data(buf, 2, n)
            }
        }
        b'(' => ext(buf),
        b'8' => {
            // GS 8 L p1 p2 p3 p4 m fn ...
            if !need(buf, 7) {
                return Next::Incomplete;
            }
            if buf[2] != b'L' {
                return unknown(buf, 3);
            }
            let len = u32::from_le_bytes([buf[3], buf[4], buf[5], buf[6]]) as usize;
            let total = 7 + len;
            if !need(buf, total) {
                return Next::Incomplete;
            }
            Next::Cmd(Cmd::Ext4 { body: &buf[7..total] }, total)
        }
        _ => unknown(buf, 2),
    }
}

fn ext(buf: &[u8]) -> Next<'_> {
    // prefix ( sel pL pH body
    if !need(buf, 5) {
        return Next::Incomplete;
    }
    let len = buf[3] as usize + buf[4] as usize * 256;
    let total = 5 + len;
    if !need(buf, total) {
        return Next::Incomplete;
    }
    Next::Cmd(Cmd::Ext { prefix: buf[0], sel: buf[2], body: &buf[5..total] }, total)
}

fn dle(buf: &[u8]) -> Next<'_> {
    if !need(buf, 2) {
        return Next::Incomplete;
    }
    match buf[1] {
        0x04 | 0x05 => fixed(buf, 1),
        0x14 => fixed(buf, 3),
        _ => unknown(buf, 1),
    }
}

fn fs(buf: &[u8]) -> Next<'_> {
    if !need(buf, 2) {
        return Next::Incomplete;
    }
    match buf[1] {
        b'.' | b'&' => fixed(buf, 0),
        b'!' | b'-' | b'C' | b'W' => fixed(buf, 1),
        b'p' | b'S' => fixed(buf, 2),
        b'(' => ext(buf),
        b'q' => {
            // FS q n [xL xH yL yH d...]...: define NV bit images.
            if !need(buf, 3) {
                return Next::Incomplete;
            }
            let count = buf[2] as usize;
            let mut pos = 3;
            for _ in 0..count {
                if !need(buf, pos + 4) {
                    return Next::Incomplete;
                }
                let x = buf[pos] as usize + buf[pos + 1] as usize * 256;
                let y = buf[pos + 2] as usize + buf[pos + 3] as usize * 256;
                pos += 4 + x * y * 8;
            }
            if !need(buf, pos) {
                return Next::Incomplete;
            }
            with_data(buf, 1, pos - 3)
        }
        _ => unknown(buf, 2),
    }
}

/// Iterates over all complete commands in `buf`. A trailing incomplete
/// command is returned as `Unknown` so nothing is lost.
pub fn tokenize(buf: &[u8]) -> Vec<Cmd<'_>> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < buf.len() {
        match next(&buf[pos..]) {
            Next::Cmd(c, n) => {
                out.push(c);
                pos += n;
            }
            Next::Incomplete => {
                out.push(Cmd::Unknown { bytes: &buf[pos..] });
                break;
            }
        }
    }
    out
}

/// Human readable name of a command prefix + code, used in warnings.
pub fn describe(bytes: &[u8]) -> String {
    let name = |b: u8| match b {
        ESC => "ESC".to_string(),
        GS => "GS".to_string(),
        FS => "FS".to_string(),
        DLE => "DLE".to_string(),
        0x20..=0x7E => format!("{}", b as char),
        _ => format!("0x{b:02X}"),
    };
    bytes.iter().take(3).map(|&b| name(b)).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_lf() {
        let c = tokenize(b"Hello\nWorld");
        assert_eq!(c, vec![Cmd::Text(b"Hello"), Cmd::Ctrl(LF), Cmd::Text(b"World")]);
    }

    #[test]
    fn incomplete_raster_waits() {
        let mut d = vec![GS, b'v', b'0', 0, 1, 0, 2, 0];
        assert_eq!(next(&d), Next::Incomplete);
        d.extend_from_slice(&[0xFF, 0x00]);
        assert!(matches!(next(&d), Next::Cmd(Cmd::Op { code: b'v', .. }, 10)));
    }

    #[test]
    fn qr_ext() {
        let d = [GS, b'(', b'k', 3, 0, 49, 67, 6];
        assert_eq!(next(&d), Next::Cmd(Cmd::Ext { prefix: GS, sel: b'k', body: &[49, 67, 6] }, 8));
    }

    #[test]
    fn barcode_formats() {
        let a = [GS, b'k', 4, b'A', b'B', 0];
        assert!(matches!(next(&a), Next::Cmd(Cmd::Op { data: b"AB\0", .. }, 6)));
        let b = [GS, b'k', 73, 3, b'{', b'B', b'X'];
        assert!(matches!(next(&b), Next::Cmd(Cmd::Op { data: b"{BX", .. }, 7)));
    }

    #[test]
    fn status_request() {
        let d = [DLE, 0x04, 1];
        assert!(matches!(next(&d), Next::Cmd(Cmd::Op { prefix: DLE, code: 4, args: &[1], .. }, 3)));
    }
}
