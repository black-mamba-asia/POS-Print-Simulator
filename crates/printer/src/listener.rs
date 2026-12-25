//! TCP listener that behaves like a RAW (JetDirect, port 9100) network
//! printer. One thread accepts; each connection gets a short-lived thread
//! that collects the job, answers status requests and stores the job when
//! the client closes the connection or stays idle past the timeout.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use escpos::status::StatusScanner;

use crate::jobs::{JobSource, JobStore};

/// Largest job kept (protects memory from runaway senders).
pub const MAX_JOB_BYTES: usize = 32 * 1024 * 1024;

pub struct Printer {
    /// Address shown to the user: the IPv4 one when there is one.
    pub addr: SocketAddr,
    /// Every address actually accepted on, IPv4 and IPv6.
    addrs: Vec<SocketAddr>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Printer {
    /// Starts accepting jobs on `bind` (`host:port`, empty host = every
    /// interface).
    ///
    /// On every interface it listens on IPv6 *and* IPv4: a POS that prints to
    /// this machine by name can be handed either kind of address by the
    /// resolver (`<name>.local` answers with IPv6 first on macOS), and a
    /// printer that only accepted IPv4 would look offline to it.
    pub fn start(bind: &str, idle_timeout: Duration, store: Arc<JobStore>) -> io::Result<Printer> {
        let stop = Arc::new(AtomicBool::new(false));
        let mut listeners = Vec::new();
        match all_interfaces(bind) {
            None => listeners.push(TcpListener::bind(bind)?),
            Some(port) => {
                // IPv6 first: where the stack is dual-stack (Linux, macOS) the
                // same socket then also serves IPv4, and the second bind below
                // simply reports the port as taken.
                let v6 = TcpListener::bind(("::", port)).ok();
                // With port 0 the kernel picked one; use the same for IPv4.
                let port = v6.as_ref().and_then(|l| l.local_addr().ok()).map_or(port, |a| a.port());
                let v4 = TcpListener::bind(("0.0.0.0", port));
                match (v6, v4) {
                    (v6, Ok(v4)) => listeners.extend(v6.into_iter().chain([v4])),
                    (Some(v6), Err(e)) => {
                        log::debug!("IPv4 bind on port {port}: {e} (the IPv6 socket serves both)");
                        listeners.push(v6);
                    }
                    (None, Err(e)) => return Err(e),
                }
            }
        }

        let mut addrs = Vec::new();
        let mut threads = Vec::new();
        for ln in listeners {
            let addr = ln.local_addr()?;
            let (st, store) = (stop.clone(), store.clone());
            threads.push(std::thread::Builder::new().name("printer-accept".into()).spawn(move || {
                for conn in ln.incoming() {
                    if st.load(Ordering::SeqCst) {
                        break;
                    }
                    match conn {
                        Ok(s) => {
                            let store = store.clone();
                            let _ = std::thread::Builder::new()
                                .name("printer-conn".into())
                                .stack_size(128 * 1024)
                                .spawn(move || handle(s, idle_timeout, store));
                        }
                        Err(e) => {
                            log::warn!("accept: {e}");
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
            })?);
            log::info!("printer listening on {addr}");
            addrs.push(addr);
        }
        // Prefer the IPv4 address for display: that is what a POS is set to.
        let addr = addrs.iter().find(|a| a.is_ipv4()).copied().unwrap_or(addrs[0]);
        Ok(Printer { addr, addrs, stop, threads })
    }

    pub fn stop(&mut self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        // Wake every blocking accept() with a local connection.
        for a in &self.addrs {
            let mut wake = *a;
            if wake.ip().is_unspecified() {
                wake.set_ip(if wake.is_ipv4() { [127, 0, 0, 1].into() } else { std::net::Ipv6Addr::LOCALHOST.into() });
            }
            let _ = TcpStream::connect_timeout(&wake, Duration::from_millis(500));
        }
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        log::info!("printer stopped");
    }
}

/// The port of a bind address that means "every interface", or `None` when it
/// names one interface to listen on.
fn all_interfaces(bind: &str) -> Option<u16> {
    let (host, port) = bind.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    matches!(host.trim().trim_matches(['[', ']']), "" | "0.0.0.0" | "::" | "*").then_some(port)
}

impl Drop for Printer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn handle(mut s: TcpStream, idle: Duration, store: Arc<JobStore>) {
    // A dual-stack socket reports an IPv4 client as ::ffff:192.168.1.5; show
    // the plain IPv4 address the user knows.
    let peer = s.peer_addr().map(|a| unmap(a).to_string()).unwrap_or_else(|_| "?".into());
    let _ = s.set_read_timeout(Some(idle));
    let _ = s.set_nodelay(true);
    let mut data = Vec::new();
    let mut scanner = StatusScanner::default();
    let mut buf = [0u8; 16 * 1024];
    loop {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let reply = scanner.feed(&buf[..n]);
                if !reply.is_empty() {
                    let _ = s.write_all(&reply);
                }
                if data.len() + n > MAX_JOB_BYTES {
                    log::warn!("job from {peer} exceeds {MAX_JOB_BYTES} bytes, truncated");
                    break;
                }
                data.extend_from_slice(&buf[..n]);
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => {
                log::warn!("read from {peer}: {e}");
                break;
            }
        }
    }
    let _ = s.shutdown(Shutdown::Both);
    if !data.is_empty() && !is_status_only(&data) {
        log::info!("job from {peer}: {} bytes", data.len());
        store.add(peer, JobSource::Network, data);
    }
}

/// IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) back to plain IPv4.
fn unmap(a: SocketAddr) -> SocketAddr {
    match a {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::new(v4.into(), v6.port()),
            None => a,
        },
        _ => a,
    }
}

/// Connections that only poll status (no printable content) are not jobs.
fn is_status_only(data: &[u8]) -> bool {
    use escpos::command::{tokenize, Cmd, DLE, GS};
    tokenize(data).iter().all(|c| {
        matches!(
            c,
            Cmd::Op { prefix: DLE, .. } | Cmd::Op { prefix: GS, code: b'r' | b'I' | b'a', .. } | Cmd::Op { prefix: 0x1B, code: b'@', .. }
        )
    })
}

/// Sends raw bytes to a printer address (Test Print, `sendprint`).
pub fn send(addr: &str, data: &[u8]) -> io::Result<()> {
    // A host name resolves to several addresses (a `.local` name answers with
    // IPv6 first on macOS); try each one before giving up.
    let mut last = io::Error::new(ErrorKind::InvalidInput, format!("cannot resolve {addr}"));
    for sa in addr.to_socket_addrs()? {
        match TcpStream::connect_timeout(&sa, Duration::from_secs(3)) {
            Ok(mut c) => {
                c.write_all(data)?;
                c.flush()?;
                let _ = c.shutdown(Shutdown::Write);
                return Ok(());
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn wait_for(store: &JobStore, n: usize) {
        let t = Instant::now();
        while store.len() < n && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A POS that prints to this machine by name can be handed an IPv6
    /// address, so both families have to reach the same printer.
    #[test]
    fn accepts_ipv4_and_ipv6_on_all_interfaces() {
        let store = JobStore::new();
        let mut p = Printer::start("0.0.0.0:0", Duration::from_millis(300), store.clone()).unwrap();
        let port = p.addr.port();
        // One dual-stack socket (macOS, Linux) or one per family (Windows):
        // either way both families reach the printer.
        assert_ne!(port, 0);

        let mut v4 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        v4.write_all(b"over IPv4\n").unwrap();
        drop(v4);
        wait_for(&store, 1);
        let peer = store.list()[0].peer.clone();
        assert!(!peer.contains("ffff"), "IPv4 peer shown as plain IPv4, got {peer}");

        match TcpStream::connect(("::1", port)) {
            Ok(mut v6) => {
                v6.write_all(b"over IPv6\n").unwrap();
                drop(v6);
                wait_for(&store, 2);
                assert_eq!(store.len(), 2, "the IPv6 job did not arrive");
            }
            // A machine with IPv6 switched off: IPv4 alone is all there is.
            Err(e) => eprintln!("no IPv6 loopback on this machine: {e}"),
        }
        p.stop();
    }

    #[test]
    fn receives_job_and_answers_status() {
        let store = JobStore::new();
        let mut p = Printer::start("127.0.0.1:0", Duration::from_millis(500), store.clone()).unwrap();
        let mut c = TcpStream::connect(p.addr).unwrap();
        c.write_all(&[0x10, 0x04, 0x01]).unwrap();
        let mut r = [0u8; 1];
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        c.read_exact(&mut r).unwrap();
        assert_eq!(r[0], 0x16);
        c.write_all(b"Hello\n").unwrap();
        drop(c);
        wait_for(&store, 1);
        assert_eq!(store.list()[0].data, b"\x10\x04\x01Hello\n");

        // Idle timeout ends a job on a connection that stays open.
        let mut c2 = TcpStream::connect(p.addr).unwrap();
        c2.write_all(b"Second\n").unwrap();
        wait_for(&store, 2);
        assert_eq!(store.len(), 2);

        // Status-only polls are not stored as jobs.
        let mut c3 = TcpStream::connect(p.addr).unwrap();
        c3.write_all(&[0x10, 0x04, 0x01]).unwrap();
        drop(c3);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(store.len(), 2);
        p.stop();
    }
}
