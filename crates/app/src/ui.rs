//! The egui window: compact top bar, optional job list, receipt view,
//! settings, pinned (stay-on-top) mode and tray integration.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Key, RichText, TextureHandle, TextureOptions, Vec2, ViewportCommand, WindowLevel};
use escpos::{Document, Rasterizer};
use printer::{Advert, Config, Job, JobSource, JobStore, Printer};

use crate::Cmd;

/// Width of the window in pinned mode, in points (fits a 42-column receipt at 70%).
const PIN_W: f32 = 300.0;
/// Tallest texture tile; long receipts are split so any GPU can hold them.
const TILE_H: usize = 2048;
const HEX_LIMIT: usize = 64 * 1024;
/// How often the shown LAN address is re-checked while the window is open:
/// DHCP can hand this machine a new address at any time.
const NET_POLL: Duration = Duration::from_secs(5);
/// Factory port of a RAW/JetDirect network printer.
const DEFAULT_PORT: u16 = 9100;

struct View {
    job_id: u64,
    columns: u32,
    doc: Document,
    tiles: Vec<(TextureHandle, Vec2)>,
    hex: Option<String>,
}

pub struct App {
    cfg: Config,
    dir: PathBuf,
    store: Arc<JobStore>,
    printer: Option<Printer>,
    printer_err: Option<String>,
    advert: Option<Advert>,
    rast: Rasterizer,
    rx: Receiver<Cmd>,
    tray: Option<crate::tray::Tray>,
    selected: Option<u64>,
    follow_latest: bool,
    view: Option<View>,
    show_hex: bool,
    settings: Option<Config>,
    about: bool,
    toast: Option<(String, Instant)>,
    visible: bool,
    quitting: bool,
    normal_size: Option<Vec2>,
    pin_applied: Option<bool>,
    local_ip: String,
    host_name: Option<String>,
    net_checked: Instant,
    last_title: String,
}

impl App {
    pub fn new(
        cfg: Config,
        dir: PathBuf,
        store: Arc<JobStore>,
        printer: Result<Printer, String>,
        rx: Receiver<Cmd>,
        tray: Option<crate::tray::Tray>,
    ) -> App {
        let (printer, printer_err) = match printer {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        };
        let host_name = printer::net::hostname();
        let advert = cfg.advertise.then(|| start_advert(cfg.port, host_name.as_deref())).flatten();
        App {
            cfg,
            dir,
            store,
            printer,
            printer_err,
            advert,
            rast: Rasterizer::new(),
            rx,
            tray,
            selected: None,
            follow_latest: true,
            view: None,
            show_hex: false,
            settings: None,
            about: false,
            toast: None,
            visible: true,
            quitting: false,
            normal_size: None,
            pin_applied: None,
            local_ip: printer::net::local_ip(),
            host_name,
            net_checked: Instant::now(),
            last_title: String::new(),
        }
    }

    /// Host part of the address the POS prints to: the bind address when one
    /// is set, otherwise this machine's LAN address.
    fn host(&self) -> String {
        if self.cfg.bind.trim().is_empty() { self.local_ip.clone() } else { self.cfg.bind.trim().to_string() }
    }

    fn address(&self) -> String {
        format!("{}:{}", self.host(), self.cfg.port)
    }

    /// `<hostname>.local:<port>`: the same printer reached by name, which
    /// survives an IP change. `None` when this machine has no usable name.
    fn mdns_address(&self) -> Option<String> {
        self.host_name.as_ref().map(|h| format!("{h}.local:{}", self.cfg.port))
    }

    /// DHCP can move this machine to another address while the app runs, so
    /// the address shown in the bar is re-checked every [`NET_POLL`].
    fn refresh_net(&mut self) {
        if self.net_checked.elapsed() < NET_POLL {
            return;
        }
        self.net_checked = Instant::now();
        let ip = printer::net::local_ip();
        if ip == self.local_ip {
            return;
        }
        log::info!("LAN address changed: {} -> {ip}", self.local_ip);
        self.local_ip = ip;
        // The mDNS name can change with the network (macOS adds a suffix).
        self.host_name = printer::net::hostname();
        if self.cfg.bind.trim().is_empty() {
            let addr = self.address();
            self.say(format!("this PC is now {addr} — update the POS"));
        }
    }

    fn say(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn save_cfg(&mut self) {
        if let Err(e) = self.cfg.save(&self.dir) {
            log::warn!("save config: {e}");
        }
    }

    /// Re-announces the printer on the LAN, or takes the announcement back
    /// when it has been switched off.
    fn restart_advert(&mut self) {
        if let Some(mut a) = self.advert.take() {
            a.stop();
        }
        if self.cfg.advertise {
            self.advert = start_advert(self.cfg.port, self.host_name.as_deref());
        }
    }

    fn restart_printer(&mut self) {
        if let Some(mut p) = self.printer.take() {
            p.stop();
        }
        let idle = Duration::from_millis(self.cfg.idle_timeout_ms);
        match Printer::start(&self.cfg.bind_addr(), idle, self.store.clone()) {
            Ok(p) => {
                self.printer = Some(p);
                self.printer_err = None;
            }
            Err(e) => self.printer_err = Some(format!("cannot listen on {}: {e}", self.cfg.bind_addr())),
        }
    }

    fn test_print(&mut self) {
        let now = chrono::Local::now().format("%d/%m/%Y %H:%M").to_string();
        let data = escpos::sample_receipt(self.cfg.columns as usize, &now);
        let addr = format!("127.0.0.1:{}", self.cfg.port);
        let store = self.store.clone();
        let ok = self.printer.is_some();
        // Same TCP path as a real POS; fall back to adding it directly if the
        // listener is not running or not bound on loopback.
        std::thread::spawn(move || {
            if !ok || printer::listener::send(&addr, &data).is_err() {
                store.add("test print".into(), JobSource::File, data);
            }
        });
    }

    fn jobs(&self) -> Vec<Arc<Job>> {
        self.store.list()
    }

    fn current_job(&self, jobs: &[Arc<Job>]) -> Option<Arc<Job>> {
        match self.selected {
            Some(id) => jobs.iter().find(|j| j.id == id).cloned().or_else(|| jobs.last().cloned()),
            None => jobs.last().cloned(),
        }
    }

    fn step(&mut self, delta: i64) {
        let jobs = self.jobs();
        if jobs.is_empty() {
            return;
        }
        let cur = self.current_job(&jobs).map(|j| j.id);
        let idx = jobs.iter().position(|j| Some(j.id) == cur).unwrap_or(jobs.len() - 1) as i64;
        let n = (idx + delta).clamp(0, jobs.len() as i64 - 1) as usize;
        self.selected = Some(jobs[n].id);
        // Going back in history stops following new jobs; returning to the newest resumes it.
        self.follow_latest = n == jobs.len() - 1;
    }

    fn handle_cmds(&mut self, ctx: &egui::Context) {
        while let Ok(cmd) = self.rx.try_recv() {
            match cmd {
                Cmd::NewJob => {
                    if self.follow_latest {
                        self.selected = None;
                    }
                    if self.cfg.sound {
                        crate::sound::ding();
                    }
                }
                Cmd::Show => self.set_visible(ctx, true),
                Cmd::ToggleWindow => self.set_visible(ctx, !self.visible),
                Cmd::TogglePin => {
                    self.cfg.pinned = !self.cfg.pinned;
                    self.save_cfg();
                    if !self.visible {
                        self.set_visible(ctx, true);
                    }
                }
                Cmd::TestPrint => self.test_print(),
                Cmd::About => {
                    self.about = true;
                    self.set_visible(ctx, true);
                }
                Cmd::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    fn set_visible(&mut self, ctx: &egui::Context, v: bool) {
        self.visible = v;
        ctx.send_viewport_cmd(ViewportCommand::Visible(v));
        if v {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }

    /// Applies pinned mode: always on top and a narrow window.
    fn apply_pin(&mut self, ctx: &egui::Context) {
        if self.pin_applied == Some(self.cfg.pinned) {
            return;
        }
        let first = self.pin_applied.is_none();
        self.pin_applied = Some(self.cfg.pinned);
        if let Some(t) = &self.tray {
            t.pin.set_checked(self.cfg.pinned);
        }
        let size = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size()));
        if self.cfg.pinned {
            if !first {
                self.normal_size = size;
            }
            let h = size.map(|s| s.y).unwrap_or(700.0);
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop));
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::new(220.0, 200.0)));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(PIN_W, h)));
        } else {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::Normal));
            if !first {
                let s = self.normal_size.unwrap_or(Vec2::new(820.0, 720.0));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(s));
            }
        }
    }

    fn ensure_view(&mut self, ctx: &egui::Context, job: &Job) {
        if let Some(v) = &self.view {
            if v.job_id == job.id && v.columns == self.cfg.columns {
                if self.show_hex && v.hex.is_none() {
                    self.view.as_mut().unwrap().hex = Some(hex_dump(&job.data));
                }
                return;
            }
        }
        let doc = escpos::parse(&job.data, self.cfg.columns);
        let canvas = escpos::render(&doc, &mut self.rast);
        let w = canvas.width as usize;
        let mut tiles = Vec::new();
        for (i, chunk) in canvas.pixels.chunks(w * TILE_H).enumerate() {
            let h = chunk.len() / w;
            let img = egui::ColorImage::from_gray([w, h], chunk);
            let tex = ctx.load_texture(format!("receipt-{}-{i}", job.id), img, TextureOptions::LINEAR);
            tiles.push((tex, Vec2::new(w as f32, h as f32)));
        }
        let hex = self.show_hex.then(|| hex_dump(&job.data));
        // Replacing the view drops the previous job's textures.
        self.view = Some(View { job_id: job.id, columns: self.cfg.columns, doc, tiles, hex });
    }

    fn zoom(&self) -> f32 {
        if self.cfg.pinned {
            self.cfg.pin_zoom
        } else {
            self.cfg.zoom
        }
    }

    fn set_zoom(&mut self, z: f32) {
        let z = (z * 20.0).round() / 20.0;
        let z = z.clamp(0.3, 3.0);
        if self.cfg.pinned {
            self.cfg.pin_zoom = z;
        } else {
            self.cfg.zoom = z;
        }
        self.save_cfg();
    }

    fn open_file(&mut self) {
        if let Some(p) = rfd::FileDialog::new().add_filter("ESC/POS", &["bin", "prn", "raw", "txt"]).pick_file() {
            self.load_path(&p);
        }
    }

    fn load_path(&mut self, p: &std::path::Path) {
        match std::fs::read(p) {
            Ok(data) => {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let job = self.store.add(name, JobSource::File, data);
                self.selected = Some(job.id);
            }
            Err(e) => self.say(format!("cannot open {}: {e}", p.display())),
        }
    }

    fn save_as(&mut self, job: &Job, kind: &str) {
        let base = format!("job-{}-{}", job.id, job.received.format("%Y%m%d-%H%M%S"));
        let (ext, bytes): (&str, Option<Vec<u8>>) = match kind {
            "txt" => ("txt", self.view.as_ref().map(|v| v.doc.to_text().into_bytes())),
            "bin" => ("bin", Some(job.data.clone())),
            _ => ("png", None),
        };
        let Some(path) = rfd::FileDialog::new().set_file_name(format!("{base}.{ext}")).add_filter(ext, &[ext]).save_file()
        else {
            return;
        };
        let res = match bytes {
            Some(b) => std::fs::write(&path, b),
            None => {
                let doc = escpos::parse(&job.data, self.cfg.columns);
                let c = escpos::render(&doc, &mut self.rast);
                write_png(&path, &c)
            }
        };
        match res {
            Ok(()) => self.say(format!("saved {}", path.display())),
            Err(e) => self.say(format!("save failed: {e}")),
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, jobs: &[Arc<Job>], cur: Option<&Arc<Job>>) {
        let pinned = self.cfg.pinned;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if !pinned && ui.selectable_label(self.cfg.show_jobs, "☰").on_hover_text("Show or hide the job list").clicked() {
                self.cfg.show_jobs = !self.cfg.show_jobs;
                self.save_cfg();
            }
            let idx = cur.and_then(|c| jobs.iter().position(|j| j.id == c.id));
            if ui.add_enabled(idx.is_some_and(|i| i > 0), egui::Button::new("‹")).on_hover_text("Previous job (←)").clicked() {
                self.step(-1);
            }
            let pos = match idx {
                Some(i) => format!("{}/{}", i + 1, jobs.len()),
                None => "0/0".into(),
            };
            ui.label(RichText::new(pos).monospace());
            if ui
                .add_enabled(idx.is_some_and(|i| i + 1 < jobs.len()), egui::Button::new("›"))
                .on_hover_text("Next job (→)")
                .clicked()
            {
                self.step(1);
            }
            if !pinned {
                ui.separator();
                let addr = self.address();
                let (txt, color) = match &self.printer_err {
                    None => (format!("• {addr}"), Color32::from_rgb(40, 160, 80)),
                    Some(_) => (format!("• {addr} (offline)"), Color32::from_rgb(200, 60, 50)),
                };
                let hover = match &self.printer_err {
                    Some(e) => e.clone(),
                    None => match self.mdns_address() {
                        Some(m) => format!("Printer address. Click to copy.\nBy name: {m}"),
                        None => "Printer address. Click to copy.".into(),
                    },
                };
                let resp = ui
                    .add(egui::Label::new(RichText::new(txt).color(color)).sense(egui::Sense::click()))
                    .on_hover_text(hover);
                if resp.clicked() {
                    ui.ctx().copy_text(addr.clone());
                    self.say(format!("copied {addr}"));
                }
                resp.context_menu(|ui| self.copy_menu(ui));
                ui.menu_button("📋", |ui| self.copy_menu(ui)).response.on_hover_text("Copy the printer address");
                ui.separator();
                let mut cols = self.cfg.columns;
                egui::ComboBox::from_id_salt("cols")
                    .width(70.0)
                    .selected_text(format!("{cols} col"))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut cols, 32, "32 col (58 mm)");
                        ui.selectable_value(&mut cols, 42, "42 col");
                        ui.selectable_value(&mut cols, 48, "48 col (80 mm)");
                    });
                if cols != self.cfg.columns {
                    self.cfg.columns = cols;
                    self.save_cfg();
                }
            }
            ui.separator();
            if ui.small_button("−").on_hover_text("Zoom out (Ctrl + scroll)").clicked() {
                self.set_zoom(self.zoom() - 0.1);
            }
            ui.label(RichText::new(format!("{:>3.0}%", self.zoom() * 100.0)).monospace());
            if ui.small_button("+").on_hover_text("Zoom in (Ctrl + scroll)").clicked() {
                self.set_zoom(self.zoom() + 0.1);
            }
            ui.separator();
            if pinned && ui.small_button("↔").on_hover_text("Reset pinned window width").clicked() {
                let h = ui.ctx().input(|i| i.viewport().inner_rect.map(|r| r.height())).unwrap_or(700.0);
                ui.ctx().send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(PIN_W, h)));
            }
            let pin_txt = if pinned { "📌 Unpin" } else { "📌" };
            if ui.selectable_label(pinned, pin_txt).on_hover_text("Stay on top in a compact window").clicked() {
                self.cfg.pinned = !pinned;
                self.save_cfg();
            }
            if !pinned {
                if ui.button("Test Print").clicked() {
                    self.test_print();
                }
                ui.menu_button("More", |ui| self.menu(ui, cur));
            }
        });
    }

    /// Copies the address the POS needs, in each form a POS may ask for:
    /// IP only, IP with port, or the machine name (which keeps working when
    /// DHCP changes the IP).
    fn copy_menu(&mut self, ui: &mut egui::Ui) {
        let host = self.host();
        let port = self.cfg.port;
        let mut copy: Option<String> = None;
        ui.label(RichText::new("Copy printer address").strong());
        if ui.button(format!("IP  ·  {host}")).clicked() {
            copy = Some(host.clone());
        }
        if ui.button(format!("IP and port  ·  {host}:{port}")).clicked() {
            copy = Some(format!("{host}:{port}"));
        }
        if ui.button(format!("Port  ·  {port}")).clicked() {
            copy = Some(port.to_string());
        }
        match self.host_name.clone() {
            Some(name) => {
                ui.separator();
                if ui.button(format!("Name  ·  {name}.local")).clicked() {
                    copy = Some(format!("{name}.local"));
                }
                if ui.button(format!("Name and port  ·  {name}.local:{port}")).clicked() {
                    copy = Some(format!("{name}.local:{port}"));
                }
                ui.label(
                    RichText::new(
                        "The name keeps working after the IP changes,\n\
                         if the POS accepts a name instead of an IP.",
                    )
                    .small()
                    .weak(),
                );
            }
            None => {
                ui.separator();
                ui.label(RichText::new("This machine has no usable network name.").small().weak());
            }
        }
        ui.separator();
        if ui.button("Change port…").clicked() {
            self.settings = Some(self.cfg.clone());
            ui.close();
        }
        if let Some(v) = copy {
            ui.ctx().copy_text(v.clone());
            self.say(format!("copied {v}"));
            ui.close();
        }
    }

    fn menu(&mut self, ui: &mut egui::Ui, cur: Option<&Arc<Job>>) {
        if ui.button("Open .bin / .prn file…").clicked() {
            self.open_file();
        }
        ui.separator();
        ui.add_enabled_ui(cur.is_some(), |ui| {
            if ui.button("Copy text").clicked() {
                if let Some(v) = &self.view {
                    ui.ctx().copy_text(v.doc.to_text());
                    self.say("receipt text copied");
                }
            }
            if let Some(j) = cur {
                if ui.button("Save as .txt…").clicked() {
                    self.save_as(j, "txt");
                }
                if ui.button("Save raw .bin…").clicked() {
                    self.save_as(j, "bin");
                }
                if ui.button("Export image (.png)…").clicked() {
                    self.save_as(j, "png");
                }
            }
            ui.checkbox(&mut self.show_hex, "Hex dump");
        });
        ui.separator();
        if ui.checkbox(&mut self.cfg.sound, "Sound on new job").changed() {
            self.save_cfg();
        }
        if ui.button("Clear history").clicked() {
            self.store.clear();
            self.view = None;
            self.selected = None;
            self.follow_latest = true;
        }
        if ui.button("Settings…").clicked() {
            self.settings = Some(self.cfg.clone());
        }
        if ui.button("About…").clicked() {
            self.about = true;
        }
        ui.separator();
        if ui.button("Quit").clicked() {
            self.quitting = true;
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn job_list(&mut self, ui: &mut egui::Ui, jobs: &[Arc<Job>], cur: Option<&Arc<Job>>) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if jobs.is_empty() {
                ui.weak("No jobs yet");
            }
            for j in jobs.iter().rev() {
                let selected = cur.is_some_and(|c| c.id == j.id);
                let src = match j.source {
                    // host part of host:port, IPv6 included.
                    JobSource::Network => j.peer.rsplit_once(':').map_or(j.peer.clone(), |(h, _)| h.to_string()),
                    JobSource::File => j.peer.clone(),
                };
                let text = format!("#{} {}  {}\n{}", j.id, j.received.format("%H:%M:%S"), human_bytes(j.data.len()), src);
                if ui.selectable_label(selected, RichText::new(text).size(12.0)).clicked() {
                    self.selected = Some(j.id);
                    self.follow_latest = jobs.last().is_some_and(|l| l.id == j.id);
                }
            }
        });
    }

    fn receipt(&mut self, ui: &mut egui::Ui, job: Option<&Arc<Job>>) {
        let Some(job) = job else {
            ui.centered_and_justified(|ui| {
                let msg = match &self.printer_err {
                    Some(e) => format!("Printer is offline: {e}\nChange the port in Settings."),
                    None => {
                        let by_name = match self.mdns_address() {
                            Some(m) => format!("\nIf this PC's IP changes, try the name {m} instead."),
                            None => String::new(),
                        };
                        format!(
                            "Waiting for print jobs on {}\n\nSet the POS printer to Network/LAN, port {}.{by_name}\nOr drop a .bin/.prn file here.",
                            self.address(),
                            self.cfg.port
                        )
                    }
                };
                ui.label(RichText::new(msg).weak());
            });
            return;
        };
        self.ensure_view(ui.ctx(), job);
        let mut zoom = self.zoom();
        let Some(view) = &self.view else { return };
        if self.cfg.pinned {
            // Pinned window: always fit the paper to the narrow window.
            let paper_w = view.tiles.first().map(|t| t.1.x).unwrap_or(1.0);
            zoom = zoom.min(((ui.available_width() - 12.0) / paper_w).max(0.2));
        }
        if !view.doc.warnings.is_empty() {
            for w in &view.doc.warnings {
                ui.colored_label(Color32::from_rgb(200, 130, 0), format!("⚠ {w}"));
            }
        }
        if self.show_hex {
            if let Some(h) = &view.hex {
                egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(h).monospace().size(12.0)).wrap_mode(egui::TextWrapMode::Extend));
                });
            }
            return;
        }
        let paper = Vec2::new(
            view.tiles.first().map(|t| t.1.x).unwrap_or(0.0),
            view.tiles.iter().map(|t| t.1.y).sum::<f32>(),
        ) * zoom;
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            let avail = ui.available_width();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(((avail - paper.x) / 2.0).max(4.0));
                let (rect, _) = ui.allocate_exact_size(paper, egui::Sense::hover());
                let p = ui.painter();
                p.rect_filled(rect.translate(Vec2::new(0.0, 2.0)).expand(1.0), 2.0, Color32::from_black_alpha(30));
                p.rect_filled(rect, 0.0, Color32::WHITE);
                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                let mut y = rect.top();
                for (tex, size) in &view.tiles {
                    let r = egui::Rect::from_min_size(egui::pos2(rect.left(), y), *size * zoom);
                    p.image(tex.id(), r, uv, Color32::WHITE);
                    y += size.y * zoom;
                }
                ui.add_space(4.0);
            });
            ui.add_space(12.0);
        });
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.settings.take() else { return };
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        egui::Window::new("Settings").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            egui::Grid::new("settings").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Printer port");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut draft.port).range(1..=65535).speed(1.0));
                    if ui
                        .add_enabled(draft.port != DEFAULT_PORT, egui::Button::new("Default"))
                        .on_hover_text(format!("Back to {DEFAULT_PORT}, the usual RAW/JetDirect port"))
                        .clicked()
                    {
                        draft.port = DEFAULT_PORT;
                    }
                    ui.weak(format!("default {DEFAULT_PORT}"));
                });
                ui.end_row();
                ui.label("Bind address");
                ui.add(egui::TextEdit::singleline(&mut draft.bind).hint_text("all interfaces").desired_width(160.0));
                ui.end_row();
                ui.label("Idle timeout (ms)");
                ui.add(egui::DragValue::new(&mut draft.idle_timeout_ms).range(200..=120000).speed(50));
                ui.end_row();
                ui.label("Paper");
                egui::ComboBox::from_id_salt("cols2").selected_text(format!("{} col", draft.columns)).show_ui(ui, |ui| {
                    ui.selectable_value(&mut draft.columns, 32, "32 col (58 mm)");
                    ui.selectable_value(&mut draft.columns, 42, "42 col");
                    ui.selectable_value(&mut draft.columns, 48, "48 col (80 mm)");
                });
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut draft.advertise, "Announce this printer on the network (mDNS)")
                    .on_hover_text(
                        "Lets a POS or an Add Printer dialog find this simulator\n\
                         without typing an address. Nothing is sent to the internet.",
                    );
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut draft.sound, "Sound on new job");
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut draft.close_to_tray, "Closing the window keeps it running in the tray");
                ui.end_row();
            });
            ui.separator();
            let host = if draft.bind.trim().is_empty() { self.host() } else { draft.bind.trim().to_string() };
            ui.label(RichText::new(format!("The POS prints to {host}:{}", draft.port)).small());
            if let Some(name) = &self.host_name {
                if draft.bind.trim().is_empty() {
                    ui.label(RichText::new(format!("or, by name, {name}.local:{}", draft.port)).small().weak());
                }
            }
            if draft.port < 1024 {
                ui.label(
                    RichText::new("Ports below 1024 need administrator rights on macOS and Linux.")
                        .small()
                        .color(Color32::from_rgb(200, 130, 0)),
                );
            }
            ui.separator();
            ui.horizontal(|ui| {
                apply = ui.button("Apply").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if apply {
            draft.sanitize();
            let restart = draft.port != self.cfg.port || draft.bind != self.cfg.bind || draft.idle_timeout_ms != self.cfg.idle_timeout_ms;
            let advertise_changed = draft.advertise != self.cfg.advertise;
            self.cfg = Config { zoom: self.cfg.zoom, pin_zoom: self.cfg.pin_zoom, pinned: self.cfg.pinned, show_jobs: self.cfg.show_jobs, ..draft };
            self.save_cfg();
            if restart || self.printer.is_none() {
                self.restart_printer();
            }
            if restart || advertise_changed {
                self.restart_advert();
            }
            self.say("settings saved");
        } else if open && !cancel {
            self.settings = Some(draft);
        }
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        if !self.about {
            return;
        }
        let mut open = true;
        let mut copy: Option<String> = None;
        let mut close = false;
        egui::Window::new("About").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(4.0);
                ui.heading("POS Print Simulator");
                ui.label(format!("Version {}", crate::VERSION));
                ui.label(RichText::new(format!("by {}", crate::AUTHOR)).strong());
            });
            ui.add_space(6.0);
            ui.separator();
            ui.label("Network thermal (ESC/POS) printer simulator: it listens like a");
            ui.label("real RAW/JetDirect printer and draws every job as a receipt.");
            ui.add_space(6.0);
            egui::Grid::new("about").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Printer address");
                ui.horizontal(|ui| {
                    let addr = self.address();
                    ui.label(RichText::new(&addr).monospace());
                    if ui.small_button("📋").on_hover_text("Copy").clicked() {
                        copy = Some(addr);
                    }
                });
                ui.end_row();
                if let Some(m) = self.mdns_address() {
                    ui.label("By name");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&m).monospace());
                        if ui.small_button("📋").on_hover_text("Copy").clicked() {
                            copy = Some(m);
                        }
                    });
                    ui.end_row();
                }
                ui.label("Found on the network as");
                match &self.advert {
                    Some(a) => {
                        ui.label(RichText::new(a.fullname().trim_end_matches('.')).monospace().small());
                    }
                    None => {
                        ui.label(RichText::new("not announced").small().weak());
                    }
                }
                ui.end_row();
                ui.label("License");
                ui.horizontal(|ui| {
                    ui.label(RichText::new("public domain (Unlicense)").small());
                    ui.label(RichText::new("- no rights reserved").small().weak());
                });
                ui.end_row();
                ui.label("Settings and log");
                ui.horizontal(|ui| {
                    let dir = self.dir.display().to_string();
                    ui.label(RichText::new(&dir).monospace().small());
                    if ui.small_button("📋").on_hover_text("Copy").clicked() {
                        copy = Some(dir);
                    }
                });
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.separator();
            ui.vertical_centered(|ui| {
                close = ui.button("Close").clicked();
            });
        });
        if let Some(v) = copy {
            ctx.copy_text(v.clone());
            self.say(format!("copied {v}"));
        }
        self.about = open && !close;
    }

    fn update_title(&mut self, ctx: &egui::Context, cur: Option<&Arc<Job>>) {
        let title = match (self.cfg.pinned, cur) {
            (true, Some(j)) => format!("#{} {} · {}", j.id, j.received.format("%H:%M:%S"), human_bytes(j.data.len())),
            _ => format!("POS Print Simulator · {}", self.address()),
        };
        if title != self.last_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
    }
}

impl eframe::App for App {
    /// Runs even while the window is hidden in the tray (on request_repaint).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_cmds(ctx);
        self.apply_pin(ctx);
        self.refresh_net();
        if self.visible {
            // One frame every NET_POLL, so a new DHCP address shows up by itself.
            ctx.request_repaint_after(NET_POLL);
        }

        // Close button: hide to tray unless quitting.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.cfg.close_to_tray && self.tray.is_some() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.set_visible(ctx, false);
            // Free the receipt textures while hidden.
            self.view = None;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Keyboard and Ctrl+scroll zoom.
        if !ctx.egui_wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(Key::ArrowLeft)) {
                self.step(-1);
            }
            if ctx.input(|i| i.key_pressed(Key::ArrowRight)) {
                self.step(1);
            }
        }
        let zd = ctx.input(|i| i.zoom_delta());
        if (zd - 1.0).abs() > 0.001 {
            self.set_zoom(self.zoom() * zd);
        }
        let dropped: Vec<_> = ctx.input(|i| i.raw.dropped_files.clone());
        for f in dropped {
            let p = f.path().to_path_buf();
            self.load_path(&p);
        }

        let jobs = self.jobs();
        let cur = self.current_job(&jobs);
        self.update_title(&ctx, cur.as_ref());

        egui::Panel::top("bar").show(ui, |ui| {
            ui.add_space(3.0);
            self.toolbar(ui, &jobs, cur.as_ref());
            ui.add_space(1.0);
        });
        if let Some((msg, at)) = &self.toast {
            if at.elapsed() < Duration::from_secs(3) {
                let msg = msg.clone();
                egui::Panel::bottom("toast").show(ui, |ui| {
                    ui.label(RichText::new(msg).small());
                });
                ctx.request_repaint_after(Duration::from_secs(3));
            } else {
                self.toast = None;
            }
        }
        if self.cfg.show_jobs && !self.cfg.pinned {
            egui::Panel::left("jobs").resizable(true).default_size(190.0).min_size(140.0).show(ui, |ui| {
                self.job_list(ui, &jobs, cur.as_ref());
            });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(ui.visuals().extreme_bg_color).inner_margin(4.0))
            .show(ui, |ui| self.receipt(ui, cur.as_ref()));
        self.settings_window(&ctx);
        self.about_window(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_cfg();
        if let Some(mut a) = self.advert.take() {
            a.stop();
        }
        if let Some(mut p) = self.printer.take() {
            p.stop();
        }
    }
}

/// Starts the mDNS announcement; a failure only means the printer is not
/// discoverable, so it is logged and otherwise ignored.
fn start_advert(port: u16, host: Option<&str>) -> Option<Advert> {
    match Advert::start(port, host) {
        Ok(a) => Some(a),
        Err(e) => {
            log::warn!("cannot announce the printer on the network: {e}");
            None
        }
    }
}

fn human_bytes(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / 1024.0 / 1024.0)
    }
}

pub fn hex_dump(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    for (i, chunk) in data[..data.len().min(HEX_LIMIT)].chunks(16).enumerate() {
        let _ = write!(s, "{:08x}  ", i * 16);
        for k in 0..16 {
            match chunk.get(k) {
                Some(b) => {
                    let _ = write!(s, "{b:02x} ");
                }
                None => s.push_str("   "),
            }
            if k == 7 {
                s.push(' ');
            }
        }
        s.push(' ');
        s.extend(chunk.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }));
        s.push('\n');
    }
    if data.len() > HEX_LIMIT {
        let _ = write!(s, "… {} more bytes (save raw .bin to see all)", data.len() - HEX_LIMIT);
    }
    s
}

fn write_png(path: &std::path::Path, c: &escpos::Canvas) -> std::io::Result<()> {
    let f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(f, c.width, c.height);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(std::io::Error::other)?;
    w.write_image_data(&c.pixels).map_err(std::io::Error::other)?;
    Ok(())
}
