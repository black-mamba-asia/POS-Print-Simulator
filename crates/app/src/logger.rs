//! Minimal logger: stderr plus posprint-sim.log in the app directory
//! (the Windows GUI build has no console).

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

struct Logger {
    file: Option<Mutex<File>>,
}

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info && (m.target().starts_with("posprint") || m.target().starts_with("printer"))
            || m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let line = format!("{} {:<5} {}\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), r.level(), r.args());
        let _ = std::io::stderr().write_all(line.as_bytes());
        if let Some(f) = &self.file {
            let _ = f.lock().unwrap().write_all(line.as_bytes());
        }
    }
    fn flush(&self) {}
}

pub fn init(dir: &Path) {
    let file = File::create(dir.join("posprint-sim.log")).ok().map(Mutex::new);
    let _ = log::set_boxed_logger(Box::new(Logger { file }));
    log::set_max_level(log::LevelFilter::Info);
}
