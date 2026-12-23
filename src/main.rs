#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod clean;
mod finder;
mod system;

use clean::{Category, Risk, Tally};
use eframe::egui::*;
use finder::Found;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed}, mpsc},
};
use system::{Disk, Sample, Startup};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default().with_title("Sweep").with_inner_size([1060.0, 720.0]).with_min_inner_size([820.0, 520.0]).with_icon(icon()),
        ..Default::default()
    };
    eframe::run_native("Sweep", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))))
}

/// A white check on a green disc, drawn here so there is no image file to ship.
fn icon() -> IconData {
    const N: usize = 64;
    let seg = |p: Vec2, a: Vec2, b: Vec2| {
        let t = ((p - a).dot(b - a) / (b - a).length_sq()).clamp(0.0, 1.0);
        (p - a - (b - a) * t).length()
    };
    let mut rgba = Vec::with_capacity(N * N * 4);
    for y in 0..N {
        for x in 0..N {
            let p = vec2(x as f32 + 0.5, y as f32 + 0.5);
            let disc = (31.0 - (p - vec2(32.0, 32.0)).length()).clamp(0.0, 1.0);
            let d = seg(p, vec2(19.0, 33.0), vec2(28.0, 42.0)).min(seg(p, vec2(28.0, 42.0), vec2(45.0, 23.0)));
            let w = (4.5 - d).clamp(0.0, 1.0);
            let mix = |c: f32| (c + (255.0 - c) * w) as u8;
            rgba.extend([mix(18.0), mix(130.0), mix(92.0), (disc * 255.0) as u8]);
        }
    }
    IconData { rgba, width: N as u32, height: N as u32 }
}

// ---- Look ----

struct Palette { bg: Color32, side: Color32, card: Color32, line: Color32, text: Color32, dim: Color32, accent: Color32, on_accent: Color32, warn: Color32, track: Color32 }

const fn rgb(v: u32) -> Color32 { Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8) }
const DARK: Palette = Palette { bg: rgb(0x17191C), side: rgb(0x121416), card: rgb(0x1F2226), line: rgb(0x2E3238), text: rgb(0xE8EAED), dim: rgb(0xA0A6AE), accent: rgb(0x4CC38A), on_accent: rgb(0x06240F), warn: rgb(0xF0B357), track: rgb(0x33383F) };
const LIGHT: Palette = Palette { bg: rgb(0xF6F7F8), side: rgb(0xECEEF0), card: rgb(0xFFFFFF), line: rgb(0xDDE1E5), text: rgb(0x1B1E22), dim: rgb(0x596068), accent: rgb(0x12805A), on_accent: rgb(0xFFFFFF), warn: rgb(0x9A5B00), track: rgb(0xDFE3E7) };

fn pal(ui: &Ui) -> &'static Palette { if ui.visuals().dark_mode { &DARK } else { &LIGHT } }
fn semibold() -> FontFamily { FontFamily::Name("semibold".into()) }
fn icons() -> FontFamily { FontFamily::Name("icons".into()) }

fn setup_look(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let dir = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or(r"C:\Windows".into())).join("Fonts");
    // Uses the fonts Windows already has, so none are shipped.
    for (family, files) in [(FontFamily::Proportional, &["segoeui.ttf"][..]), (semibold(), &["seguisb.ttf", "segoeui.ttf"]),
        (icons(), &["SegoeIcons.ttf", "segmdl2.ttf", "segoeui.ttf"]), (FontFamily::Monospace, &["consola.ttf", "segoeui.ttf"])] {
        let mut list = vec![];
        if let Some((name, data)) = files.iter().find_map(|f| Some((*f, std::fs::read(dir.join(f)).ok()?))) {
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(data)));
            list.push(name.into());
        }
        fonts.families.insert(family, list);
    }
    ctx.set_fonts(fonts);

    for (theme, p) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
        ctx.style_mut_of(theme, |s| {
            s.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
            s.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
            s.text_styles.insert(TextStyle::Small, FontId::proportional(12.5));
            s.spacing.item_spacing = vec2(8.0, 6.0);
            s.spacing.button_padding = vec2(14.0, 7.0);
            s.spacing.icon_width = 18.0;
            s.interaction.selectable_labels = false;
            let v = &mut s.visuals;
            v.panel_fill = p.bg;
            v.window_fill = p.card;
            v.extreme_bg_color = p.track;
            v.weak_text_color = Some(p.dim);
            v.hyperlink_color = p.accent;
            v.selection.bg_fill = p.accent.gamma_multiply(0.35);
            for (w, fill) in [(&mut v.widgets.noninteractive, p.card), (&mut v.widgets.inactive, p.track), (&mut v.widgets.hovered, p.line), (&mut v.widgets.active, p.line)] {
                w.corner_radius = CornerRadius::same(6);
                w.fg_stroke.color = p.text;
                w.bg_fill = fill;
                w.weak_bg_fill = fill;
                w.bg_stroke = Stroke::new(1.0, p.line);
                w.expansion = 0.0;
            }
            v.widgets.hovered.bg_stroke.color = p.dim;
        });
    }
}

fn size(b: u64) -> String {
    let b = b as f64;
    match b {
        _ if b >= 1e12 / 0.95 => format!("{:.2} TB", b / 1024f64.powi(4)),
        _ if b >= 1024f64.powi(3) => format!("{:.1} GB", b / 1024f64.powi(3)),
        _ if b >= 1024f64.powi(2) => format!("{:.0} MB", b / 1024f64.powi(2)),
        _ if b > 0.0 => format!("{:.0} KB", (b / 1024.0).max(1.0)),
        _ => "0 KB".into(),
    }
}

fn count(n: u64, one: &str) -> String {
    let digits = n.to_string();
    let mut s = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { s.push(',') }
        s.push(c);
    }
    if n == 1 { format!("1 {one}") } else { format!("{s} {one}s") }
}

fn bold(s: impl Into<String>, px: f32) -> RichText { RichText::new(s).font(FontId::new(px, semibold())) }
fn dim(ui: &Ui, s: impl Into<String>) -> RichText { RichText::new(s).small().color(pal(ui).dim) }

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.line)).corner_radius(10).inner_margin(16)
        .show(ui, |ui| { ui.set_width(ui.available_width()); add(ui) }).inner
}

fn title(ui: &mut Ui, head: &str, sub: &str) {
    ui.label(bold(head, 24.0));
    ui.label(RichText::new(sub).color(pal(ui).dim));
    ui.add_space(10.0);
}

fn bar(ui: &mut Ui, frac: f32, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
    ui.painter().rect_filled(r, 4.0, pal(ui).track);
    let mut f = r;
    f.set_width((r.width() * frac.clamp(0.0, 1.0)).max(8.0));
    ui.painter().rect_filled(f, 4.0, color);
}

fn primary(ui: &mut Ui, on: bool, text: &str) -> bool {
    let p = pal(ui);
    ui.add_enabled(on, Button::new(RichText::new(text).family(semibold()).color(p.on_accent)).fill(p.accent).stroke(Stroke::NONE)).clicked()
}

fn sparkline(ui: &mut Ui, data: &VecDeque<f32>, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, pal(ui).line));
    let n = data.len();
    let pts: Vec<Pos2> = data.iter().enumerate()
        .map(|(i, v)| pos2(r.right() - (n - 1 - i) as f32 * r.width() / (HISTORY - 1) as f32, r.bottom() - 1.0 - v / 100.0 * (r.height() - 3.0))).collect();
    ui.painter().add(Shape::line(pts, Stroke::new(2.0, color)));
}

/// A row with wrapping text on the left and `right_w` points reserved on the right.
fn row<R>(ui: &mut Ui, right_w: f32, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let w = (ui.available_width() - right_w).max(100.0);
        ui.vertical(|ui| { ui.set_width(w); ui.spacing_mut().item_spacing.y = 2.0; left(ui) });
        ui.with_layout(Layout::right_to_left(Align::Center), right).inner
    }).inner
}

// ---- App ----

const HISTORY: usize = 60;

#[derive(Clone, Copy, PartialEq)]
enum Page { Overview, Cleanup, Space, Startup, Memory, Tools, OffLimits }

const PAGES: &[(Page, &str, &str)] = &[
    (Page::Overview, "\u{E80F}", "Overview"),
    (Page::Cleanup, "\u{E74D}", "Cleanup"),
    (Page::Space, "\u{E721}", "Projects and big files"),
    (Page::Startup, "\u{E7E8}", "Startup apps"),
    (Page::Memory, "\u{E9D9}", "Memory use"),
    (Page::Tools, "\u{E90F}", "Tools"),
    (Page::OffLimits, "\u{E72E}", "Off limits"),
];

enum Msg {
    Scanned(usize, Tally),
    ScanDone,
    Cleaned(usize, Result<Tally, String>),
    CleanDone,
    Found(Found),
    FindDone,
    Removed(PathBuf, Tally),
    RemoveDone,
    Sample(Sample),
}

/// Sends to the UI thread and wakes it: the window does not redraw otherwise.
#[derive(Clone)]
struct Tx(mpsc::Sender<Msg>, Context);
impl Tx {
    fn send(&self, m: Msg) -> bool {
        let ok = self.0.send(m).is_ok();
        self.1.request_repaint();
        ok
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Job { Idle, Scanning, Cleaning }

#[derive(Clone, Copy, PartialEq)]
enum Ask { Clean, Remove }

struct Artifact { path: PathBuf, kind: &'static str, bytes: u64, idle_days: u64, on: bool }

struct App {
    page: Page,
    tx: Tx,
    rx: mpsc::Receiver<Msg>,
    stop: Arc<AtomicBool>,
    admin: bool,
    reboot: bool,

    cats: Arc<Vec<Category>>,
    sizes: Vec<Option<Tally>>,
    on: Vec<bool>,
    notes: Vec<Option<String>>,
    job: Job,
    ask: Option<Ask>,
    freed: Tally,
    result: Option<String>,

    drives: Vec<(PathBuf, bool)>,
    finding: bool,
    removing: bool,
    seen: Arc<AtomicU64>,
    artifacts: Vec<Artifact>,
    big: Vec<(PathBuf, u64)>,
    find_result: Option<String>,

    startup: Vec<Startup>,
    startup_error: Option<String>,

    watching: Arc<AtomicBool>,
    sample: Option<Sample>,
    cpu: VecDeque<f32>,
    mem: VecDeque<f32>,
    hiberfil: u64,
    history: Vec<(u64, u64)>,
}

impl App {
    fn new(ctx: &Context) -> Self {
        setup_look(ctx);
        let (s, rx) = mpsc::channel();
        let tx = Tx(s, ctx.clone());
        let cats = Arc::new(clean::catalog());
        let admin = system::is_admin();
        let watching = Arc::new(AtomicBool::new(true));
        let (t, w) = (tx.clone(), watching.clone());
        std::thread::spawn(move || system::sampler(&w, |s| t.send(Msg::Sample(s))));
        // "sweep.exe tools" opens on that page; add "light" or "dark" to override the Windows theme
        match std::env::args().nth(2).as_deref() { Some("light") => ctx.set_theme(Theme::Light), Some("dark") => ctx.set_theme(Theme::Dark), _ => {} }
        let arg = std::env::args().nth(1).unwrap_or_default().to_lowercase();
        let page = PAGES.iter().find(|p| !arg.is_empty() && p.2.to_lowercase().starts_with(&arg)).map_or(Page::Overview, |p| p.0);
        let mut app = Self {
            page, tx, rx, admin, watching,
            stop: Default::default(),
            reboot: system::reboot_pending(),
            sizes: vec![None; cats.len()],
            on: cats.iter().map(|c| c.risk == Risk::Safe && (admin || !c.admin)).collect(),
            notes: vec![None; cats.len()],
            cats,
            job: Job::Idle, ask: None, freed: Tally::default(), result: None,
            drives: system::disks().into_iter().map(|d| (d.mount, true)).collect(),
            finding: false, removing: false, seen: Default::default(), artifacts: vec![], big: vec![], find_result: None,
            startup: system::startup_apps(), startup_error: None,
            sample: None, cpu: VecDeque::new(), mem: VecDeque::new(),
            hiberfil: std::fs::metadata(r"C:\hiberfil.sys").map_or(0, |m| m.len()),
            history: system::history(),
        };
        app.scan();
        app
    }

    fn busy(&self) -> bool { self.job != Job::Idle || self.finding || self.removing }

    fn scan(&mut self) {
        self.job = Job::Scanning;
        self.stop.store(false, Relaxed);
        self.sizes.fill(None);
        let (cats, tx, stop) = (self.cats.clone(), self.tx.clone(), self.stop.clone());
        std::thread::spawn(move || {
            let next = AtomicUsize::new(0);
            std::thread::scope(|s| for _ in 0..4 {
                s.spawn(|| while let Some((i, c)) = { let i = next.fetch_add(1, Relaxed); cats.get(i).map(|c| (i, c)) } {
                    tx.send(Msg::Scanned(i, c.scan(&stop)));
                });
            });
            tx.send(Msg::ScanDone);
        });
    }

    fn clean(&mut self) {
        self.job = Job::Cleaning;
        self.stop.store(false, Relaxed);
        self.freed = Tally::default();
        self.result = None;
        self.notes.fill(None);
        let (cats, on, tx, stop) = (self.cats.clone(), self.on.clone(), self.tx.clone(), self.stop.clone());
        std::thread::spawn(move || {
            for (i, c) in cats.iter().enumerate().filter(|(i, _)| on[*i]) {
                if stop.load(Relaxed) { break }
                tx.send(Msg::Cleaned(i, c.clean(&stop)));
            }
            tx.send(Msg::CleanDone);
        });
    }

    fn find(&mut self) {
        self.finding = true;
        self.stop.store(false, Relaxed);
        self.seen.store(0, Relaxed);
        self.artifacts.clear();
        self.big.clear();
        self.find_result = None;
        let roots = self.drives.iter().filter(|d| d.1).map(|d| d.0.clone()).collect();
        let (tx, stop, seen) = (self.tx.clone(), self.stop.clone(), self.seen.clone());
        std::thread::spawn(move || {
            finder::find(roots, &stop, &seen, &|f| { tx.send(Msg::Found(f)); });
            tx.send(Msg::FindDone);
        });
    }

    fn remove(&mut self) {
        self.removing = true;
        self.stop.store(false, Relaxed);
        self.freed = Tally::default();
        let paths: Vec<_> = self.artifacts.iter().filter(|a| a.on).map(|a| a.path.clone()).collect();
        let (tx, stop) = (self.tx.clone(), self.stop.clone());
        std::thread::spawn(move || {
            for p in paths {
                if stop.load(Relaxed) { break }
                let t = clean::delete_artifact(&p, &stop);
                tx.send(Msg::Removed(p, t));
            }
            tx.send(Msg::RemoveDone);
        });
    }

    fn finish(&mut self) -> String {
        if self.freed.bytes > 0 {
            system::record(self.freed.bytes);
            self.history = system::history();
        }
        let mut s = format!("Removed {} in {}.", size(self.freed.bytes), count(self.freed.files, "file"));
        if self.freed.skipped > 0 { s += &format!(" {} in use or protected, left alone.", count(self.freed.skipped, "item")) }
        s
    }

    fn receive(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Scanned(i, t) => self.sizes[i] = Some(t),
                Msg::ScanDone => self.job = Job::Idle,
                Msg::Cleaned(i, Ok(t)) => { self.freed += t; self.notes[i] = Some(format!("Removed {}", size(t.bytes))) }
                Msg::Cleaned(i, Err(e)) => self.notes[i] = Some(e),
                Msg::CleanDone => { self.result = Some(self.finish()); self.scan() }
                Msg::Found(Found::Artifact { path, kind, bytes, idle_days }) => {
                    self.artifacts.push(Artifact { path, kind, bytes, idle_days, on: false });
                    self.artifacts.sort_by_key(|a| std::cmp::Reverse(a.bytes));
                }
                Msg::Found(Found::BigFile { path, bytes }) => {
                    self.big.push((path, bytes));
                    self.big.sort_by_key(|b| std::cmp::Reverse(b.1));
                    self.big.truncate(50);
                }
                Msg::FindDone => self.finding = false,
                Msg::Removed(p, t) => {
                    self.freed += t;
                    if !p.exists() { self.artifacts.retain(|a| a.path != p) }
                }
                Msg::RemoveDone => { self.removing = false; self.find_result = Some(self.finish()) }
                Msg::Sample(s) => {
                    for (q, v) in [(&mut self.cpu, s.cpu), (&mut self.mem, 100.0 * s.mem_used as f32 / s.mem_total.max(1) as f32)] {
                        q.push_back(v);
                        if q.len() > HISTORY { q.pop_front(); }
                    }
                    self.sample = Some(s);
                }
            }
        }
    }

    fn total(&self, f: impl Fn(usize, &Category) -> bool) -> u64 {
        self.cats.iter().enumerate().filter(|(i, c)| f(*i, c)).filter_map(|(i, _)| self.sizes[i]).map(|t| t.bytes).sum()
    }

    // ---- Pages ----

    fn sidebar(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        ui.add_space(6.0);
        ui.label(bold("Sweep", 20.0));
        ui.add_space(12.0);
        for &(page, icon, name) in PAGES {
            let sel = self.page == page;
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
            resp.widget_info(|| WidgetInfo::selected(Role::Tab, true, sel, name));
            if resp.clicked() { self.page = page }
            if sel || resp.hovered() { ui.painter().rect_filled(r, 6.0, if sel { p.track } else { p.card }); }
            if resp.has_focus() { ui.painter().rect_stroke(r, 6.0, Stroke::new(2.0, p.accent), StrokeKind::Inside); }
            let color = if sel { p.accent } else { p.dim };
            ui.painter().text(r.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, icon, FontId::new(16.0, icons()), color);
            let font = if sel { FontId::new(14.0, semibold()) } else { FontId::proportional(14.0) };
            ui.painter().text(r.left_center() + vec2(40.0, 0.0), Align2::LEFT_CENTER, name, font, p.text);
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.add_space(6.0);
            if self.admin {
                ui.label(dim(ui, "Running as administrator"));
            } else {
                if ui.add_enabled(!self.busy(), Button::new("Restart as admin")).clicked() && system::restart_as_admin() {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
                ui.label(dim(ui, "Some Windows items need administrator rights."));
            }
        });
    }

    fn overview(&mut self, ui: &mut Ui) {
        title(ui, "Overview", "How this PC is doing right now.");
        let p = pal(ui);
        let ready = self.total(|i, _| self.on[i]);
        let review = self.total(|_, c| c.risk == Risk::Review);
        card(ui, |ui| row(ui, 170.0, |ui| {
            if self.job == Job::Scanning {
                ui.label(bold(format!("{} so far", size(ready)), 30.0));
            } else {
                ui.label(bold(size(ready), 30.0));
            }
            ui.label("selected and ready to clean");
            ui.label(dim(ui, format!("Plus {} worth reviewing yourself.", size(review))));
        }, |ui| {
            if primary(ui, true, "Review and clean") { self.page = Page::Cleanup }
        }));
        ui.add_space(6.0);

        ui.columns(2, |c| {
            for (ui, name, data, detail) in [
                (0, "Processor", &self.cpu, String::new()),
                (1, "Memory", &self.mem, self.sample.as_ref().map_or(String::new(), |s| format!("{} of {}", size(s.mem_used), size(s.mem_total)))),
            ].map(|(i, n, d, t)| (i, n, d, t)) {
                let ui = &mut c[ui];
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(bold(name, 14.0));
                        ui.label(dim(ui, detail));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(bold(data.back().map_or("...".into(), |v| format!("{v:.0}%")), 18.0)));
                    });
                    sparkline(ui, data, p.accent);
                    ui.label(dim(ui, "Last 2 minutes"));
                });
            }
        });
        ui.add_space(6.0);

        if let Some(s) = &self.sample {
            card(ui, |ui| {
                ui.label(bold("Drives", 14.0));
                for d in &s.disks {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(format!("{}  {}", d.mount.display(), d.kind));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(dim(ui, format!("{} free of {}", size(d.free), size(d.total)))));
                    });
                    bar(ui, 1.0 - d.free as f32 / d.total as f32, if low(d) { p.warn } else { p.accent });
                }
            });
            ui.add_space(6.0);
        }

        card(ui, |ui| {
            ui.label(bold("What would help", 14.0));
            let tips = self.tips();
            if tips.is_empty() { ui.label("Nothing stands out. This PC is in good shape."); }
            for (text, page) in tips {
                row(ui, 90.0, |ui| { ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("\u{E7BA}").family(icons()).color(p.warn));
                    ui.label(text);
                }); }, |ui| if let Some(page) = page && ui.button("Show").clicked() { self.page = page });
            }
        });
        if let Some((_, last)) = self.history.last() {
            let all: u64 = self.history.iter().map(|h| h.1).sum();
            ui.add_space(4.0);
            ui.label(dim(ui, format!("Sweep has removed {} in {}. Last time: {}.", size(all), count(self.history.len() as u64, "cleanup"), size(*last))));
        }
    }

    fn tips(&self) -> Vec<(String, Option<Page>)> {
        let mut v = Vec::new();
        if self.reboot { v.push(("Windows is waiting for a restart to finish installing updates.".into(), None)) }
        let Some(s) = &self.sample else { return v };
        for d in s.disks.iter().filter(|d| low(d)) {
            v.push((format!("{} has only {} free. Windows needs room for updates and virtual memory, and slows down without it.", d.mount.display(), size(d.free)), Some(Page::Space)));
        }
        if self.hiberfil > 0 && s.disks.iter().any(|d| low(d) && d.mount.starts_with(r"C:\")) {
            v.push((format!("Hibernation reserves {} on C:. If you never hibernate, you can turn it off.", size(self.hiberfil)), Some(Page::Tools)));
        }
        if s.mem_used * 100 / s.mem_total.max(1) >= 85 { v.push(("Memory is nearly full. Closing a heavy app will help most.".into(), Some(Page::Memory))) }
        let n = self.startup.iter().filter(|s| s.enabled).count();
        if n > 6 { v.push((format!("{n} apps start with Windows. Turning off the ones you don't need makes sign-in faster."), Some(Page::Startup))) }
        let days = s.uptime / 86_400;
        if days >= 7 { v.push((format!("Windows has run for {days} days. Choose Restart, not Shut down: Fast Startup keeps the old session when you shut down."), None)) }
        v
    }

    fn cleanup(&mut self, ui: &mut Ui) {
        title(ui, "Cleanup", "Safe items come back by themselves when needed. Review items are never ticked for you.");
        let picked = self.total(|i, _| self.on[i]);
        let (go, rescan) = card(ui, |ui| row(ui, 230.0, |ui| {
            match self.job {
                Job::Cleaning => { ui.label(bold(format!("Cleaning... {}", size(self.freed.bytes)), 22.0)); }
                Job::Scanning => { ui.label(bold(format!("Scanning... {}", size(picked)), 22.0)); }
                Job::Idle => { ui.label(bold(format!("{} selected", size(picked)), 22.0)); }
            }
            if let Some(r) = &self.result { ui.label(RichText::new(r).color(pal(ui).accent)); }
        }, |ui| {
            if self.job == Job::Cleaning {
                if ui.button("Stop").clicked() { self.stop.store(true, Relaxed) }
                (false, false)
            } else {
                (primary(ui, !self.busy() && picked > 0, "Clean selected"),
                 ui.add_enabled(!self.busy(), Button::new("Scan again")).clicked())
            }
        }));
        if go { self.ask = Some(Ask::Clean) }
        if rescan { self.result = None; self.notes.fill(None); self.scan() }

        let idle = self.job != Job::Cleaning;
        let mut group = "";
        for (i, c) in self.cats.iter().enumerate() {
            if c.group != group {
                group = c.group;
                ui.add_space(12.0);
                ui.label(bold(group, 15.0));
            }
            let allowed = self.admin || !c.admin;
            let p = pal(ui);
            Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.line)).corner_radius(8).inner_margin(Margin::symmetric(14, 9)).show(ui, |ui| {
                row(ui, 110.0, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_enabled(allowed && idle, Checkbox::new(&mut self.on[i], RichText::new(c.name).family(semibold())));
                        if c.risk == Risk::Review { ui.label(RichText::new("Review").small().color(p.warn)); }
                        if !allowed { ui.label(dim(ui, "Needs administrator")); }
                    });
                    ui.horizontal(|ui| { ui.add_space(18.0); ui.add(Label::new(dim(ui, c.what)).wrap()); });
                    if let Some(n) = &self.notes[i] {
                        ui.horizontal(|ui| { ui.add_space(18.0); ui.label(RichText::new(n).small().color(p.accent)); });
                    }
                }, |ui| match self.sizes[i] {
                    None => { ui.label(dim(ui, "...")); }
                    // A folder we could not even list must not be reported as empty.
                    Some(t) if t.files == 0 && t.skipped > 0 && !allowed => { ui.label(dim(ui, "Unknown")); }
                    Some(t) => { ui.vertical(|ui| ui.with_layout(Layout::top_down(Align::Max), |ui| {
                        ui.label(bold(size(t.bytes), 15.0));
                        ui.label(dim(ui, count(t.files, "file")));
                    })); }
                });
            });
        }
    }

    fn space(&mut self, ui: &mut Ui) {
        title(ui, "Projects and big files", "Old node_modules and build folders you can rebuild, and the largest files on your drives.");
        let busy = self.busy();
        let any_drive = self.drives.iter().any(|d| d.1);
        let go = card(ui, |ui| row(ui, 130.0, |ui| {
            ui.horizontal_wrapped(|ui| for (d, on) in &mut self.drives {
                ui.add_enabled(!self.finding, Checkbox::new(on, format!("Drive {}", d.display())));
            });
            if self.finding {
                ui.label(dim(ui, format!("Searching... {} checked", count(self.seen.load(Relaxed), "file"))));
                ui.ctx().request_repaint_after_secs(0.25);
            }
        }, |ui| {
            if self.finding || self.removing {
                if ui.button("Stop").clicked() { self.stop.store(true, Relaxed) }
                false
            } else { primary(ui, !busy && any_drive, "Search") }
        }));
        if go { self.find() }

        if !self.artifacts.is_empty() || self.find_result.is_some() {
            ui.add_space(12.0);
            let picked: u64 = self.artifacts.iter().filter(|a| a.on).map(|a| a.bytes).sum();
            let (go, idle) = row(ui, 330.0, |ui| {
                ui.label(bold("Rebuildable project folders", 15.0));
                ui.label(dim(ui, self.find_result.as_deref().unwrap_or("Get them back with your usual install or build command.")));
            }, |ui| {
                let label = if picked > 0 { format!("Delete {}", size(picked)) } else { "Delete".into() };
                (primary(ui, !busy && picked > 0, &label), ui.add_enabled(!busy, Button::new("Select idle 90+ days")).clicked())
            });
            if go { self.ask = Some(Ask::Remove) }
            if idle { for a in &mut self.artifacts { a.on = a.idle_days >= 90 } }
            card(ui, |ui| for a in &mut self.artifacts {
                row(ui, 90.0, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_enabled(!self.removing, Checkbox::new(&mut a.on, ""));
                        ui.vertical(|ui| {
                            ui.add(Label::new(a.path.parent().unwrap_or(&a.path).display().to_string()).truncate());
                            ui.label(dim(ui, format!("{}, project last changed {}", a.kind, ago(a.idle_days))));
                        });
                    });
                }, |ui| { ui.label(bold(size(a.bytes), 15.0)); });
            });
        }
        if !self.big.is_empty() {
            ui.add_space(12.0);
            ui.label(bold("Largest files", 15.0));
            ui.label(dim(ui, format!("Over {}. Sweep only shows these. Some belong to apps, so check before deleting.", size(finder::BIG))));
            card(ui, |ui| for (path, bytes) in &self.big {
                row(ui, 190.0, |ui| {
                    ui.add(Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate());
                    ui.add(Label::new(dim(ui, path.parent().map_or(String::new(), |p| p.display().to_string()))).truncate());
                }, |ui| {
                    if ui.button("Show in folder").clicked() { system::show_in_explorer(path) }
                    ui.label(bold(size(*bytes), 15.0));
                });
            });
        }
    }

    fn startup_page(&mut self, ui: &mut Ui) {
        title(ui, "Startup apps", "Turning one off only stops it opening at sign-in. You can still open it yourself, and turn it back on here.");
        if let Some(e) = &self.startup_error { ui.label(RichText::new(e).color(pal(ui).warn)); }
        let mut change = None;
        card(ui, |ui| {
            if self.startup.is_empty() { ui.label("No apps start with Windows from the registry or Startup folders."); }
            for (i, s) in self.startup.iter().enumerate() {
                let blocked = s.locked || (s.all_users && !self.admin);
                row(ui, 200.0, |ui| {
                    ui.label(RichText::new(&s.name).family(semibold()));
                    ui.add(Label::new(dim(ui, &s.command)).truncate());
                }, |ui| {
                    let mut on = s.enabled;
                    if ui.add_enabled(!blocked, Checkbox::new(&mut on, if s.enabled { "On" } else { "Off" })).changed() { change = Some((i, on)) }
                    if s.locked { ui.label(dim(ui, "Windows Security")); } else if blocked { ui.label(dim(ui, "Needs administrator")); }
                });
            }
        });
        if let Some((i, on)) = change {
            self.startup_error = system::set_startup(&self.startup[i], on).err().map(|e| format!("Could not change {}: {e}", self.startup[i].name));
            self.startup = system::startup_apps();
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(dim(ui, "Store apps are listed in Windows Settings."));
            if ui.button("Open startup settings").clicked() { system::open("ms-settings:startupapps", "", false); }
        });
    }

    fn memory(&mut self, ui: &mut Ui) {
        title(ui, "Memory use", "The apps using the most memory. Close the ones you don't need from the app itself.");
        let p = pal(ui);
        let Some(s) = &self.sample else { ui.label("Measuring..."); return };
        card(ui, |ui| {
            let top = s.apps.first().map_or(1, |a| a.2).max(1);
            for (name, n, bytes) in &s.apps {
                ui.horizontal(|ui| {
                    ui.label(name);
                    if *n > 1 { ui.label(dim(ui, count(*n as u64, "process").replace("processs", "processes"))); }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(bold(size(*bytes), 14.0)));
                });
                bar(ui, *bytes as f32 / top as f32, p.accent);
                ui.add_space(2.0);
            }
        });
        ui.label(dim(ui, "Totals are approximate: processes of one app share some memory, which is counted more than once."));
    }

    fn tools(&mut self, ui: &mut Ui) {
        title(ui, "Tools", "Windows' own maintenance tools. Each opens in its own window, and Windows asks for permission when needed.");
        let hib = if self.hiberfil > 0 { format!("Frees {} on C:. You lose Hibernate and Fast Startup, so starting up can take a little longer. Sleep still works.", size(self.hiberfil)) }
            else { "Hibernation is off. Turn it back on to get Hibernate and Fast Startup.".into() };
        let old = if std::path::Path::new(r"C:\Windows.old").exists() { "You have a Windows.old folder. Pick \"Previous Windows installation(s)\" to remove it; you can't go back to that version afterwards." }
            else { "Windows' own list, including upgrade leftovers. No Windows.old folder was found." };
        let cmd = |c: &str| format!("/k title Sweep & {c}");
        // (heading, detail, button, program, arguments, elevate)
        let tools: [(&str, String, &str, &str, String, bool); 10] = [
            ("Clean up old Windows updates", "Removes update files that newer updates have replaced. This is the supported way to shrink WinSxS. Takes several minutes; let it finish.".into(), "Run", "cmd.exe", cmd("dism /online /cleanup-image /startcomponentcleanup"), true),
            ("Previous Windows versions", old.into(), "Open", "cleanmgr.exe", "/d C:".into(), true),
            ("Hibernation file", hib, if self.hiberfil > 0 { "Turn off" } else { "Turn on" }, "cmd.exe", cmd(if self.hiberfil > 0 { "powercfg /hibernate off && echo Hibernation is off." } else { "powercfg /hibernate on && echo Hibernation is on." }), true),
            ("Prune pnpm store", "Removes packages no project uses. Safer than deleting the store, which projects can link to.".into(), "Run", "cmd.exe", cmd("pnpm store prune"), false),
            ("Optimize drives", "Trims SSDs and defragments hard drives. Windows already does this weekly; check that it is on.".into(), "Open", "dfrgui.exe", String::new(), false),
            ("Check and repair Windows files", "Use this if Windows is crashing or behaving oddly. Takes 10 minutes or more.".into(), "Run", "cmd.exe", cmd("dism /online /cleanup-image /restorehealth && sfc /scannow"), true),
            ("Storage Sense", "Lets Windows clear temporary files automatically.".into(), "Open", "", "ms-settings:storagepolicies".into(), false),
            ("Power mode", "\"Best performance\" is faster but uses more battery.".into(), "Open", "", "ms-settings:powersleep".into(), false),
            ("Visual effects", "Turning off animations helps on older PCs.".into(), "Open", "SystemPropertiesPerformance.exe", String::new(), false),
            ("Uninstall apps", "Removing programs you don't use frees space and stops their background services.".into(), "Open", "", "ms-settings:appsfeatures".into(), false),
        ];
        for (name, what, button, exe, args, elevate) in tools {
            card(ui, |ui| row(ui, 100.0, |ui| {
                ui.label(RichText::new(name).family(semibold()));
                ui.label(dim(ui, what));
            }, |ui| if ui.button(button).on_hover_text(name).clicked() {
                if exe.is_empty() { system::open(&args, "", false); } else { system::open_system(exe, &args, elevate); }
            }));
        }
    }

    fn off_limits(&mut self, ui: &mut Ui) {
        title(ui, "Off limits", "What Sweep will not touch, and why. Be wary of any cleaner that does.");
        for (name, why) in clean::OFF_LIMITS {
            card(ui, |ui| {
                ui.label(RichText::new(*name).family(semibold()));
                ui.label(dim(ui, *why));
            });
        }
    }

    fn confirm(&mut self, ui: &mut Ui, ask: Ask) {
        let r = Modal::new(Id::unique("confirm")).frame(Frame::popup(ui.style()).inner_margin(20).corner_radius(10)).show(ui.ctx(), |ui| {
            ui.set_width(440.0);
            let (head, items, note): (String, Vec<String>, &str) = match ask {
                Ask::Clean => (
                    format!("Permanently delete {}?", size(self.total(|i, _| self.on[i]))),
                    self.cats.iter().enumerate().filter(|(i, _)| self.on[*i])
                        .filter_map(|(i, c)| { let b = self.sizes[i]?.bytes; (b > 0).then(|| format!("{}, {}", c.name, size(b))) }).collect(),
                    "These do not go to the Recycle Bin. Files in use are skipped.",
                ),
                Ask::Remove => (
                    format!("Permanently delete {}?", size(self.artifacts.iter().filter(|a| a.on).map(|a| a.bytes).sum())),
                    self.artifacts.iter().filter(|a| a.on).map(|a| format!("{}, {}", a.path.display(), size(a.bytes))).collect(),
                    "Stop any dev servers in these projects first. Your source code is not touched.",
                ),
            };
            ui.label(bold(head, 18.0));
            ScrollArea::vertical().max_height(260.0).show(ui, |ui| for i in items { ui.label(i); });
            ui.add_space(4.0);
            ui.label(dim(ui, note));
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, true, "Delete") {
                    self.ask = None;
                    match ask { Ask::Clean => self.clean(), Ask::Remove => self.remove() }
                }
                if ui.button("Cancel").clicked() { self.ask = None }
            });
        });
        if r.should_close() { self.ask = None }
    }
}

fn low(d: &Disk) -> bool { d.free < d.total / 10 }

fn ago(days: u64) -> String {
    match days { 0 => "today".into(), 1 => "yesterday".into(), d => format!("{d} days ago") }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.receive();
        let hidden = ctx.input(|i| i.viewport().minimized == Some(true));
        self.watching.store(!hidden && matches!(self.page, Page::Overview | Page::Memory), Relaxed);
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let p = pal(ui);
        Panel::left("nav").resizable(false).exact_size(210.0).show_separator_line(false)
            .frame(Frame::new().fill(p.side).inner_margin(12)).show(ui, |ui| self.sidebar(ui));
        CentralPanel::default().frame(Frame::new().fill(p.bg)).show(ui, |ui| {
            ScrollArea::vertical().id_salt(self.page as u8).auto_shrink(false).show(ui, |ui| {
                Frame::new().inner_margin(24).show(ui, |ui| match self.page {
                    Page::Overview => self.overview(ui),
                    Page::Cleanup => self.cleanup(ui),
                    Page::Space => self.space(ui),
                    Page::Startup => self.startup_page(ui),
                    Page::Memory => self.memory(ui),
                    Page::Tools => self.tools(ui),
                    Page::OffLimits => self.off_limits(ui),
                });
            });
        });
        if let Some(ask) = self.ask { self.confirm(ui, ask) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!([size(0), size(10), size(5 << 20), size(3 << 30)], ["0 KB", "1 KB", "5 MB", "3.0 GB"]);
        assert_eq!([count(1, "file"), count(999, "file"), count(1234567, "file")], ["1 file", "999 files", "1,234,567 files"]);
    }
}
