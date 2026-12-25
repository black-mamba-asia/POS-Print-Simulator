//! Where the POS has to print to: this machine's LAN address and host name.
//!
//! Nothing here sends a packet. The UDP trick only asks the routing table
//! which local address would be used to reach another machine.

use std::net::UdpSocket;

/// Best guess of this machine's LAN address: the source address of the
/// default route. Falls back to loopback when the machine is offline.
pub fn local_ip() -> String {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            // TEST-NET-1 (RFC 5737): routable on paper, never answered.
            s.connect("192.0.2.1:9")?;
            s.local_addr()
        })
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into())
}

/// Short host name of this machine, e.g. `kasir-01`, or `None` when it is
/// unknown or cannot be typed into a printer address.
///
/// With mDNS (built into macOS and Windows 10+, `avahi-daemon` on Linux)
/// other machines on the same LAN reach this one as `<name>.local`
/// whatever address DHCP hands out, so it survives an IP change.
pub fn hostname() -> Option<String> {
    let raw = raw_hostname()?;
    // `hostname` can answer with an FQDN; mDNS uses the first label only.
    let name = raw.trim().trim_end_matches('.').split('.').next()?.trim();
    let usable = !name.is_empty()
        && name.len() <= 63
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    usable.then(|| name.to_string())
}

/// `<hostname>.local`: the mDNS name of this machine, when it has a usable
/// host name.
pub fn mdns_name() -> Option<String> {
    hostname().map(|h| format!("{h}.local"))
}

#[cfg(windows)]
fn raw_hostname() -> Option<String> {
    // Always set by Windows, and the name its mDNS responder publishes.
    std::env::var("COMPUTERNAME").ok()
}

#[cfg(target_os = "macos")]
fn raw_hostname() -> Option<String> {
    // LocalHostName is exactly the name Bonjour publishes as <name>.local.
    run("scutil", &["--get", "LocalHostName"]).or_else(|| run("hostname", &["-s"]))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn raw_hostname() -> Option<String> {
    std::fs::read_to_string("/etc/hostname").ok().or_else(|| run("hostname", &["-s"]))
}

#[cfg(unix)]
fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(cmd).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_ip_is_an_address() {
        assert!(local_ip().parse::<std::net::IpAddr>().is_ok());
    }

    #[test]
    fn hostname_is_usable_in_an_address() {
        if let Some(h) = hostname() {
            assert!(!h.contains('.') && !h.contains(' ') && !h.is_empty());
            assert_eq!(mdns_name(), Some(format!("{h}.local")));
        }
    }
}
