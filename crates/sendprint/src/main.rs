//! sendprint sends a raw ESC/POS file (or a built-in sample) to a network
//! printer, e.g. to test posprint-sim from another PC:
//!
//!     sendprint -host 192.168.1.10:9100 -sample -cols 32
//!     sendprint -host 127.0.0.1:9100 receipt.bin
//!
//! Flags keep the Go tool's single-dash spelling; `--flag` works too.

use std::process::exit;

const USAGE: &str = "usage: sendprint [-host h:p] [-cols 32|42|48] (-sample | -text '...' | file.bin)";

fn main() {
    let mut host = "127.0.0.1:9100".to_string();
    let mut cols = 42usize;
    let mut sample = false;
    let mut text: Option<String> = None;
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let flag = a.trim_start_matches('-');
        let is_flag = a.starts_with('-') && a.len() > 1;
        let mut value = |name: &str| args.next().unwrap_or_else(|| fail(&format!("-{name} needs a value")));
        match (is_flag, flag) {
            (true, "host") => host = value("host"),
            (true, "cols") => cols = value("cols").parse().unwrap_or_else(|_| fail("-cols must be a number")),
            (true, "sample") => sample = true,
            (true, "text") => text = Some(value("text")),
            (true, "h" | "help") => {
                println!("{USAGE}");
                return;
            }
            (true, _) => fail(&format!("unknown flag {a}\n{USAGE}")),
            (false, _) => files.push(a),
        }
    }

    let data = if sample {
        escpos::sample_receipt(cols, &chrono::Local::now().format("%d/%m/%Y %H:%M").to_string())
    } else if let Some(t) = text {
        let mut b = escpos::Builder::new(cols);
        b.init().text(&(t.replace("\\n", "\n") + "\n")).feed(3).cut();
        b.into_bytes()
    } else if files.len() == 1 {
        std::fs::read(&files[0]).unwrap_or_else(|e| fail(&e.to_string()))
    } else {
        eprintln!("{USAGE}");
        exit(2);
    };

    if let Err(e) = printer::listener::send(&host, &data) {
        fail(&e.to_string());
    }
    println!("sent {} bytes to {host}", data.len());
}

fn fail(msg: &str) -> ! {
    eprintln!("error: {msg}");
    exit(1)
}
