//! Single instance. The first instance listens on a localhost control port
//! (default 127.0.0.1:9180, the old UI port). A second launch connects,
//! asks it to show its window, and exits.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::time::Duration;

const HELLO: &str = "posprint-sim";

pub enum Claim {
    /// We are the only instance; serve this listener.
    Primary(TcpListener),
    /// Another simulator is running and was asked to show itself.
    AlreadyRunning,
    /// The port is taken by something else.
    PortInUse(std::io::Error),
}

pub fn claim(addr: &str) -> Claim {
    match TcpListener::bind(addr) {
        Ok(l) => Claim::Primary(l),
        Err(e) => {
            if ask(addr, "show").as_deref() == Some(HELLO) {
                Claim::AlreadyRunning
            } else {
                Claim::PortInUse(e)
            }
        }
    }
}

fn ask(addr: &str, cmd: &str) -> Option<String> {
    let sa = addr.to_socket_addrs().ok()?.next()?;
    let mut s = TcpStream::connect_timeout(&sa, Duration::from_secs(1)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    writeln!(s, "{cmd}").ok()?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).ok()?;
    Some(line.trim().to_string())
}

/// Serves control requests; `on_show` runs when another launch asks to show the window.
pub fn serve(l: TcpListener, on_show: impl Fn() + Send + 'static) {
    let _ = std::thread::Builder::new().name("control".into()).stack_size(64 * 1024).spawn(move || {
        for s in l.incoming().flatten() {
            if !s.peer_addr().map(|a| a.ip().is_loopback()).unwrap_or(false) {
                continue;
            }
            let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
            let mut r = BufReader::new(&s);
            let mut line = String::new();
            if r.read_line(&mut line).is_ok() {
                let _ = (&s).write_all(format!("{HELLO}\n").as_bytes());
                if line.trim() == "show" {
                    on_show();
                }
            }
        }
    });
}
