//! posprint-sim: network thermal printer simulator (native Rust + egui).
//!
//! Listens for raw ESC/POS print jobs on TCP (default port 9100) and shows
//! each job as a simulated 32/42/48-column receipt in a native window, with
//! a system tray icon and a stay-on-top (pinned) mode.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod control;
mod icon;
mod logger;
#[cfg(target_os = "macos")]
mod macos;
mod sound;
mod tray;
mod ui;

use std::sync::mpsc;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use eframe::egui;
use printer::{app_dir, Config, JobStore, Printer};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Shown in About and by `-version`.
const AUTHOR: &str = "Black Mamba Asia";

/// Messages from the tray, the listener and other instances to the UI.
pub enum Cmd {
    NewJob,
    Show,
    ToggleWindow,
    TogglePin,
    TestPrint,
    About,
    Quit,
}

struct Args {
    port: Option<u16>,
    cols: Option<u32>,
    bind: Option<String>,
    ui: String,
    no_window: bool,
    keep: bool,
    no_mdns: bool,
}

const USAGE: &str = "posprint-sim [-port 9100] [-cols 32|42|48] [-bind addr] [-ui 127.0.0.1:9180] [-nowindow] [-keep] [-nomdns] [-version]

  -port      TCP port of the printer (RAW/JetDirect)
  -cols      paper width in columns: 32 (58mm), 42 (default) or 48 (80mm)
  -bind      printer bind address, empty = all interfaces
  -ui        local control address used to keep a single instance
  -nowindow  headless: no window, jobs are written to the log
  -keep      keep running in the tray when the window is closed
  -nomdns    do not announce the printer on the network";

fn parse_args() -> Args {
    let mut a =
        Args { port: None, cols: None, bind: None, ui: "127.0.0.1:9180".into(), no_window: false, keep: false, no_mdns: false };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let (name, inline) = match arg.trim_start_matches('-').split_once('=') {
            Some((n, v)) => (n.to_string(), Some(v.to_string())),
            None => (arg.trim_start_matches('-').to_string(), None),
        };
        let mut val = || inline.clone().or_else(|| it.next()).unwrap_or_else(|| die(&format!("-{name} needs a value")));
        match name.as_str() {
            "port" => a.port = Some(val().parse().unwrap_or_else(|_| die("-port must be a number"))),
            "cols" => a.cols = Some(val().parse().unwrap_or_else(|_| die("-cols must be a number"))),
            "bind" => a.bind = Some(val()),
            "ui" => a.ui = val(),
            "nowindow" => a.no_window = true,
            "keep" => a.keep = true,
            "nomdns" => a.no_mdns = true,
            "version" => {
                println!("posprint-sim {VERSION} — by {AUTHOR}");
                std::process::exit(0);
            }
            "h" | "help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            _ => die(&format!("unknown flag {arg}\n\n{USAGE}")),
        }
    }
    a
}

fn die(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(2)
}

fn main() {
    let args = parse_args();
    let dir = app_dir();
    logger::init(&dir);

    let mut cfg = Config::load(&dir);
    if let Some(p) = args.port {
        cfg.port = p;
    }
    if let Some(c) = args.cols {
        cfg.columns = c;
    }
    if let Some(b) = &args.bind {
        cfg.bind = b.clone();
    }
    if args.keep {
        cfg.close_to_tray = true;
    }
    if args.no_mdns {
        cfg.advertise = false;
    }
    cfg.sanitize();
    if !dir.join("config.json").exists() {
        let _ = cfg.save(&dir);
    }

    // Single instance: if another simulator owns the control port, ask it
    // to show its window and exit.
    let control = match control::claim(&args.ui) {
        control::Claim::Primary(l) => Some(l),
        control::Claim::AlreadyRunning => {
            log::info!("simulator already running, showing its window");
            return;
        }
        control::Claim::PortInUse(e) => {
            log::warn!("control port {} is in use ({e}); single-instance check disabled", args.ui);
            None
        }
    };

    let store = JobStore::new();
    let idle = Duration::from_millis(cfg.idle_timeout_ms);
    let printer = Printer::start(&cfg.bind_addr(), idle, store.clone())
        .map_err(|e| format!("cannot listen on {}: {e} (change it in Settings)", cfg.bind_addr()));
    if let Err(e) = &printer {
        log::warn!("{e}");
    }
    log::info!("posprint-sim {VERSION} by {AUTHOR}");

    if args.no_window {
        run_headless(cfg, store, printer, control);
        return;
    }

    let (tx, rx) = mpsc::channel::<Cmd>();
    let ctx_cell: Arc<OnceLock<egui::Context>> = Arc::new(OnceLock::new());
    {
        let (tx, cell) = (tx.clone(), ctx_cell.clone());
        store.on_new(move |_| {
            let _ = tx.send(Cmd::NewJob);
            if let Some(c) = cell.get() {
                c.request_repaint();
            }
        });
    }
    if let Some(l) = control {
        let (tx, cell) = (tx.clone(), ctx_cell.clone());
        control::serve(l, move || {
            let _ = tx.send(Cmd::Show);
            if let Some(c) = cell.get() {
                c.request_repaint();
            }
        });
    }

    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    let size = if cfg.pinned { [300.0, 720.0] } else { [820.0, 720.0] };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("POS Print Simulator")
        .with_app_id("posprint-sim")
        .with_inner_size(size)
        .with_min_inner_size([220.0, 200.0])
        .with_icon(Arc::new(icon))
        .with_drag_and_drop(true);
    if cfg.pinned {
        viewport = viewport.with_always_on_top();
    }
    let options = eframe::NativeOptions {
        viewport,
        // Only repaint on input or new jobs: near-zero CPU while idle.
        run_and_return: false,
        ..Default::default()
    };

    let res = eframe::run_native(
        "posprint-sim",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let _ = ctx_cell.set(ctx.clone());
            ctx.options_mut(|o| o.zoom_with_keyboard = false);
            ctx.set_visuals(egui::Visuals::light());
            #[cfg(target_os = "macos")]
            {
                let (tx, ctx) = (tx.clone(), ctx.clone());
                macos::on_reopen(move || {
                    let _ = tx.send(Cmd::Show);
                    ctx.request_repaint();
                });
            }
            // The tray is created once the event loop runs (required on macOS).
            let tray = match tray::build(tx.clone(), ctx.clone(), cfg.pinned) {
                Ok(t) => Some(t),
                Err(e) => {
                    log::warn!("system tray unavailable: {e}");
                    None
                }
            };
            Ok(Box::new(ui::App::new(cfg, app_dir(), store, printer, rx, tray)))
        }),
    );
    if let Err(e) = res {
        log::error!("window: {e}");
    }
    log::info!("shutting down");
}

/// Headless mode: no window; every job is logged as plain text.
fn run_headless(cfg: Config, store: Arc<JobStore>, printer: Result<Printer, String>, control: Option<std::net::TcpListener>) {
    if printer.is_err() {
        std::process::exit(1);
    }
    if let Some(l) = control {
        control::serve(l, || log::info!("show requested, but running with -nowindow"));
    }
    let cols = cfg.columns;
    store.on_new(move |job| {
        let doc = escpos::parse(&job.data, cols);
        log::info!("job #{} from {} ({} bytes)\n{}", job.id, job.peer, job.data.len(), doc.to_text());
        for w in &doc.warnings {
            log::warn!("job #{}: {w}", job.id);
        }
    });
    let by_name = printer::net::mdns_name().map(|n| format!(" (or {n}:{})", cfg.port)).unwrap_or_default();
    log::info!("headless mode, printer on {}{by_name}", cfg.bind_addr());
    // Kept alive for as long as the process runs.
    let _advert = cfg.advertise.then(|| match printer::Advert::start(cfg.port, printer::net::hostname().as_deref()) {
        Ok(a) => Some(a),
        Err(e) => {
            log::warn!("cannot announce the printer on the network: {e}");
            None
        }
    });
    let _printer = printer;
    loop {
        std::thread::park();
    }
}
