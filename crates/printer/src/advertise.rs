//! Announces the simulator on the LAN as a network printer (DNS-SD over
//! mDNS), so "search for a printer" in a POS, or Add Printer in Windows and
//! macOS, finds it without anyone typing an address.
//!
//! The announcement carries the machine's addresses, kept up to date by the
//! mDNS daemon, so it also survives the DHCP address changes that make a
//! typed-in IP go stale.

use std::time::Duration;

use mdns_sd::{DaemonEvent, ServiceDaemon, ServiceInfo};

/// DNS-SD type of a RAW/JetDirect printer: what real network thermal
/// printers answer to on port 9100.
pub const SERVICE_TYPE: &str = "_pdl-datastream._tcp.local.";

/// Longest host label we build, leaving room for the `-posprint` suffix
/// inside the 63-byte DNS label limit.
const HOST_BASE_MAX: usize = 50;

/// A live announcement. Dropping it takes the printer off the network again.
pub struct Advert {
    daemon: ServiceDaemon,
    fullname: String,
    host_name: String,
    stopped: bool,
}

impl Advert {
    /// Announces this printer on `port`. `host` is the machine's name, used
    /// to tell several simulators apart; the announcement itself uses a name
    /// of our own, never the one the operating system already publishes.
    pub fn start(port: u16, host: Option<&str>) -> Result<Advert, String> {
        let instance = match host {
            Some(h) => format!("POS Print Simulator ({h})"),
            None => "POS Print Simulator".to_string(),
        };
        let host_name = format!("{}.local.", host_label(host));
        let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
        let props = [
            ("txtvers", "1"),
            ("ty", instance.as_str()),
            ("product", "(POS Print Simulator)"),
            ("pdl", "application/octet-stream"),
            ("note", "simulator, not a real printer"),
            ("transparent", "T"),
            ("binary", "T"),
        ];
        // No addresses are given: the daemon fills in this machine's own and
        // follows them when the network changes.
        let info = ServiceInfo::new(SERVICE_TYPE, &instance, &host_name, (), port, &props[..])
            .map_err(|e| e.to_string())?
            .enable_addr_auto();
        let fullname = info.get_fullname().to_string();
        daemon.register(info).map_err(|e| e.to_string())?;

        // The daemon reports its errors and any name it had to change here.
        if let Ok(events) = daemon.monitor() {
            std::thread::Builder::new()
                .name("mdns-monitor".into())
                .spawn(move || {
                    while let Ok(e) = events.recv() {
                        match e {
                            DaemonEvent::Error(e) => log::warn!("mDNS: {e}"),
                            DaemonEvent::NameChange(c) => log::info!("mDNS renamed us to {}", c.new_name),
                            _ => {}
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        log::info!("announced on mDNS as {fullname} ({host_name}:{port})");
        Ok(Advert { daemon, fullname, host_name, stopped: false })
    }

    /// Instance name other machines see, e.g.
    /// `POS Print Simulator (kasir-01)._pdl-datastream._tcp.local.`
    pub fn fullname(&self) -> &str {
        &self.fullname
    }

    /// Host name published for this service, e.g. `kasir-01-posprint.local.`
    pub fn host_name(&self) -> &str {
        &self.host_name
    }

    /// Takes the announcement back (a DNS-SD "goodbye") and stops the daemon.
    pub fn stop(&mut self) {
        if std::mem::replace(&mut self.stopped, true) {
            return;
        }
        // Short waits: this runs on the UI thread when the port changes.
        if let Ok(done) = self.daemon.unregister(&self.fullname) {
            let _ = done.recv_timeout(Duration::from_millis(400));
        }
        if let Ok(done) = self.daemon.shutdown() {
            let _ = done.recv_timeout(Duration::from_millis(400));
        }
        log::info!("mDNS announcement withdrawn");
    }
}

impl Drop for Advert {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The DNS label this service is published under: the machine's name with a
/// suffix, so it never collides with the `<machine>.local` record the
/// operating system's own responder owns.
fn host_label(host: Option<&str>) -> String {
    match host {
        Some(h) => {
            let base: String = h.to_ascii_lowercase().replace('_', "-").chars().take(HOST_BASE_MAX).collect();
            let base = base.trim_matches('-');
            if base.is_empty() {
                "posprint-sim".into()
            } else {
                format!("{base}-posprint")
            }
        }
        None => "posprint-sim".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_label_is_a_valid_dns_label() {
        for (input, want) in [
            (Some("kasir-01"), "kasir-01-posprint"),
            (Some("MacBook"), "macbook-posprint"),
            (Some("under_score"), "under-score-posprint"),
            (Some("-"), "posprint-sim"),
            (None, "posprint-sim"),
        ] {
            let got = host_label(input);
            assert_eq!(got, want);
            assert!(got.len() <= 63);
            assert!(got.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        }
        assert!(host_label(Some(&"x".repeat(80))).len() <= 63);
    }

    /// Registering and withdrawing has to work on a machine with a network;
    /// a sandbox without one only has to not hang or panic.
    #[test]
    fn registers_and_withdraws() {
        match Advert::start(9100, Some("test-host")) {
            Ok(mut a) => {
                assert!(a.fullname().ends_with(SERVICE_TYPE));
                assert_eq!(a.host_name(), "test-host-posprint.local.");
                a.stop();
                a.stop(); // withdrawing twice is harmless
            }
            Err(e) => eprintln!("no mDNS on this machine: {e}"),
        }
    }
}
