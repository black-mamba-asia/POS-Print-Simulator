//! Settings saved as JSON in the app directory.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// TCP port of the printer (RAW/JetDirect).
    pub port: u16,
    /// Paper width in Font A columns: 32 (58 mm), 42 or 48 (80 mm).
    pub columns: u32,
    /// Bind address of the printer; empty = all interfaces.
    pub bind: String,
    /// A connection with no data for this long ends the job.
    pub idle_timeout_ms: u64,
    /// Announce the printer on the LAN over mDNS/DNS-SD, so it can be found
    /// without typing an address.
    pub advertise: bool,
    /// Receipt zoom in the main window, 0.3..=3.0.
    pub zoom: f32,
    /// Receipt zoom in pinned (compact, on-top) mode.
    pub pin_zoom: f32,
    pub sound: bool,
    /// Closing the window hides it to the system tray instead of quitting.
    pub close_to_tray: bool,
    pub show_jobs: bool,
    pub pinned: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            port: 9100,
            columns: 42,
            bind: String::new(),
            // Long enough for a slow sender, short enough to end a job
            // promptly when the client leaves the connection open.
            idle_timeout_ms: 3000,
            advertise: true,
            zoom: 1.0,
            pin_zoom: 0.7,
            sound: true,
            close_to_tray: true,
            show_jobs: true,
            pinned: false,
        }
    }
}

impl Config {
    fn path(dir: &Path) -> PathBuf {
        dir.join("config.json")
    }

    pub fn load(dir: &Path) -> Config {
        let mut c: Config = std::fs::read(Self::path(dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        c.sanitize();
        c
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let b = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(Self::path(dir), b)
    }

    pub fn sanitize(&mut self) {
        if !matches!(self.columns, 32 | 42 | 48) {
            self.columns = 42;
        }
        if self.port == 0 {
            self.port = 9100;
        }
        self.idle_timeout_ms = self.idle_timeout_ms.clamp(200, 120_000);
        self.zoom = self.zoom.clamp(0.3, 3.0);
        self.pin_zoom = self.pin_zoom.clamp(0.3, 3.0);
    }

    pub fn bind_addr(&self) -> String {
        let host = if self.bind.trim().is_empty() { "0.0.0.0" } else { self.bind.trim() };
        format!("{host}:{}", self.port)
    }
}

/// Config and log directory: %AppData%\posprint-sim (Windows),
/// ~/.config/posprint-sim (Linux), ~/Library/Application Support/posprint-sim (macOS).
pub fn app_dir() -> PathBuf {
    let base = directories::BaseDirs::new()
        .map(|b| b.config_dir().to_path_buf())
        .unwrap_or_else(std::env::temp_dir);
    let d = base.join("posprint-sim");
    let _ = std::fs::create_dir_all(&d);
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_sanitize() {
        let dir = std::env::temp_dir().join(format!("posprint-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Config { columns: 48, port: 9101, ..Default::default() };
        c.save(&dir).unwrap();
        assert_eq!(Config::load(&dir), c);
        c.columns = 50;
        c.sanitize();
        assert_eq!(c.columns, 42);
        let _ = std::fs::remove_dir_all(dir);
    }
}
