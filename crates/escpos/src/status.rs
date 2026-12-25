//! Answers to real-time status requests, so a POS that polls the printer
//! sees it as online with paper and no errors.
//!
//! NOTE: the exact bytes the Go version replied with are not in the uploaded
//! source; these follow the Epson ESC/POS reference values for an idle,
//! online printer (verify against the Go `internal/app` code when available).

use crate::command::{Cmd, DLE, GS};

pub fn reply(cmd: &Cmd<'_>) -> Option<Vec<u8>> {
    let Cmd::Op { prefix, code, args, .. } = cmd else { return None };
    let n = args.first().copied().unwrap_or(0);
    match (*prefix, *code) {
        // DLE EOT n: 1 printer, 2 offline cause, 3 error cause, 4 paper sensor.
        (DLE, 0x04) => Some(vec![match n {
            1 => 0x16,
            _ => 0x12,
        }]),
        // GS r n: 1/49 paper sensor, 2/50 drawer kick connector.
        (GS, b'r') => Some(vec![0x00]),
        // GS I n: printer ID.
        (GS, b'I') => Some(match n {
            1 | 49 => vec![0x20],
            2 | 50 => vec![0x02],
            3 | 51 => vec![0x10],
            65 => block(b"1.00"),
            66 => block(b"POSPRINT-SIM"),
            67 => block(b"SIM-THERMAL"),
            68 => block(b"00000001"),
            69 => block(b"ANK"),
            _ => vec![0x00],
        }),
        _ => None,
    }
}

fn block(s: &[u8]) -> Vec<u8> {
    let mut v = vec![0x5F];
    v.extend_from_slice(s);
    v.push(0x00);
    v
}

/// Scans a growing stream and answers status requests as soon as they are
/// complete. Keep one per connection and feed it every chunk.
#[derive(Default)]
pub struct StatusScanner {
    buf: Vec<u8>,
}

impl StatusScanner {
    /// Feeds new bytes; returns the bytes to write back to the client.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<u8> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        let mut pos = 0;
        while let crate::command::Next::Cmd(c, n) = crate::command::next(&self.buf[pos..]) {
            if let Some(r) = reply(&c) {
                out.extend_from_slice(&r);
            }
            pos += n;
        }
        self.buf.drain(..pos);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_across_chunks() {
        let mut s = StatusScanner::default();
        assert!(s.feed(b"Hello").is_empty());
        assert!(s.feed(&[DLE, 0x04]).is_empty());
        assert_eq!(s.feed(&[1, b'x']), vec![0x16]);
        // A status-looking sequence inside raster data must not be answered.
        let mut img = vec![GS, b'v', b'0', 0, 3, 0, 1, 0];
        img.extend_from_slice(&[DLE, 0x04, 1]);
        assert!(s.feed(&img).is_empty());
    }
}
