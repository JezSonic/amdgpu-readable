//! Native window (egui): dashboard with live charts plus a card-style page for every section.

use crate::collect::{self, Options, SECTIONS};
use crate::model::{Block, ChartSpec, Item, Out, Section, Snapshot, Tile, Tone, Value};
use crate::{Opts, amdsmi, rgp, text};
use eframe::egui::{self, Color32, RichText};
use egui_plot::{Legend, Line, Plot, PlotPoints};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

mod control_pages;

const HISTORY_SECS: f64 = 120.0;

// ───────────────────────────── worker thread ─────────────────────────────

enum Msg {
    Snapshot(Box<Snapshot>),
    Extra(Section),
    Error(String),
}

enum Cmd {
    Interval(f32),
    Pause(bool),
    /// Collect a slow/on-demand section ("amdsmi", "rgp").
    Extra(&'static str),
}

fn worker(index: usize, ctx: egui::Context, tx: Sender<Msg>, rx: Receiver<Cmd>) {
    let mut app = match crate::open_app(index) {
        Ok(a) => a,
        Err(e) => {
            let _ = tx.send(Msg::Error(e));
            ctx.request_repaint();
            return;
        }
    };
    app.update(Duration::ZERO);
    let bdf = app.device_info.pci_bus.to_string();
    let start = Instant::now();
    let mut interval = Duration::from_secs(1);
    let mut paused = false;
    let want = |id: &str| id != "amdsmi" && id != "rgp";

    loop {
        let t0 = Instant::now();
        if !paused {
            app.update(interval);
            let snap = collect::collect(
                &mut app,
                &Options { want: &want, fast: false, time: start.elapsed().as_secs_f64(), mode: "live".into() },
            );
            if tx.send(Msg::Snapshot(Box::new(snap))).is_err() {
                return;
            }
            ctx.request_repaint();
        }
        loop {
            match rx.recv_timeout(interval.saturating_sub(t0.elapsed())) {
                Ok(Cmd::Interval(s)) => interval = Duration::from_secs_f32(s),
                Ok(Cmd::Pause(p)) => paused = p,
                Ok(Cmd::Extra("amdsmi")) => {
                    let (tx, ctx, bdf) = (tx.clone(), ctx.clone(), bdf.clone());
                    std::thread::spawn(move || {
                        let mut o = Out::new();
                        o.section("amdsmi", "AMD SMI (amd-smi)");
                        amdsmi::section(&mut o, &bdf);
                        if let Some(sec) = o.into_sections().pop() {
                            let _ = tx.send(Msg::Extra(sec));
                            ctx.request_repaint();
                        }
                    });
                }
                Ok(Cmd::Extra(id)) => {
                    if let Some(sec) = collect::collect_one(&mut app, id) {
                        let _ = tx.send(Msg::Extra(sec));
                        ctx.request_repaint();
                    }
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

// ───────────────────────────── theme ─────────────────────────────

#[derive(Clone, Copy)]
struct Palette {
    bg: Color32,
    panel: Color32,
    card: Color32,
    card_border: Color32,
    text: Color32,
    dim: Color32,
    accent: Color32,
    gauge: Color32,
    ok: Color32,
    warn: Color32,
    bad: Color32,
    track: Color32,
}

impl Palette {
    fn dark() -> Self {
        Self {
            bg: Color32::from_rgb(14, 16, 21),
            panel: Color32::from_rgb(20, 23, 30),
            card: Color32::from_rgb(27, 31, 41),
            card_border: Color32::from_rgb(42, 48, 62),
            text: Color32::from_rgb(226, 230, 238),
            dim: Color32::from_rgb(132, 140, 158),
            accent: Color32::from_rgb(237, 68, 60),
            gauge: Color32::from_rgb(56, 189, 248),
            ok: Color32::from_rgb(74, 222, 128),
            warn: Color32::from_rgb(251, 191, 36),
            bad: Color32::from_rgb(248, 113, 113),
            track: Color32::from_rgb(45, 51, 66),
        }
    }

    fn light() -> Self {
        Self {
            bg: Color32::from_rgb(241, 243, 247),
            panel: Color32::from_rgb(250, 251, 253),
            card: Color32::from_rgb(255, 255, 255),
            card_border: Color32::from_rgb(218, 222, 232),
            text: Color32::from_rgb(28, 32, 42),
            dim: Color32::from_rgb(106, 114, 132),
            accent: Color32::from_rgb(214, 40, 40),
            gauge: Color32::from_rgb(2, 132, 199),
            ok: Color32::from_rgb(22, 163, 74),
            warn: Color32::from_rgb(217, 119, 6),
            bad: Color32::from_rgb(220, 38, 38),
            track: Color32::from_rgb(226, 230, 239),
        }
    }

    fn tone(&self, t: Tone) -> Color32 {
        match t {
            Tone::Normal => self.text,
            Tone::Dim => self.dim,
            Tone::Ok => self.ok,
            Tone::Warn => self.warn,
            Tone::Bad => self.bad,
        }
    }

    fn by_pct(&self, pct: f32) -> Color32 {
        if pct >= 90.0 {
            self.bad
        } else if pct >= 70.0 {
            self.warn
        } else {
            self.gauge
        }
    }
}

fn apply_theme(ctx: &egui::Context, p: &Palette, dark: bool) {
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.panel;
    v.extreme_bg_color = p.panel;
    v.faint_bg_color = p.card;
    v.override_text_color = Some(p.text);
    v.selection.bg_fill = p.accent.linear_multiply(0.35);
    v.selection.stroke = egui::Stroke::new(1.0, p.accent);
    v.hyperlink_color = p.accent;
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, p.card_border);
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(10.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 26.0;
    });
}

const SERIES_COLORS: [Color32; 10] = [
    Color32::from_rgb(237, 68, 60),
    Color32::from_rgb(59, 130, 246),
    Color32::from_rgb(34, 197, 94),
    Color32::from_rgb(234, 179, 8),
    Color32::from_rgb(168, 85, 247),
    Color32::from_rgb(20, 184, 166),
    Color32::from_rgb(249, 115, 22),
    Color32::from_rgb(236, 72, 153),
    Color32::from_rgb(132, 204, 22),
    Color32::from_rgb(148, 163, 184),
];

// ───────────────────────────── app state ─────────────────────────────

#[derive(Clone, PartialEq, Eq)]
enum Page {
    Dashboard,
    Section(String),
    Control(control_pages::ControlPage),
}

struct GuiApp {
    rx: Receiver<Msg>,
    cmd: Sender<Cmd>,
    snapshot: Option<Snapshot>,
    extras: HashMap<String, Section>,
    requested: HashSet<&'static str>,
    history: HashMap<String, VecDeque<[f64; 2]>>,
    first_time: Option<f64>,
    samples: u32,
    page: Page,
    search: String,
    paused: bool,
    interval: f32,
    dark: bool,
    palette: Palette,
    error: Option<String>,
    rgp: RgpUi,
    control: control_pages::ControlUi,
    // screenshot mode (developer option)
    shot: Option<String>,
    shot_page: Option<Page>,
    frames: u32,
    shot_requested: bool,
}

impl GuiApp {
    fn pump(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Snapshot(s) => {
                    self.samples += 1;
                    // The very first sample contains start-up garbage (e.g. bogus clocks): skip it.
                    let record = self.samples > 1;
                    if record && self.first_time.is_none() {
                        self.first_time = Some(s.time);
                    }
                    for (k, v) in s.series.iter().filter(|_| record) {
                        let h = self.history.entry(k.clone()).or_default();
                        h.push_back([s.time, *v]);
                        while h.front().is_some_and(|f| s.time - f[0] > HISTORY_SECS) {
                            h.pop_front();
                        }
                    }
                    self.snapshot = Some(*s);
                }
                Msg::Extra(sec) => {
                    self.extras.insert(sec.id.clone(), sec);
                }
                Msg::Error(e) => self.error = Some(e),
            }
        }
    }

    /// Width of the visible time axis: grows with the data up to `HISTORY_SECS`.
    fn window(&self, now: f64) -> f64 {
        match self.first_time {
            Some(t0) => (now - t0).clamp(20.0, HISTORY_SECS),
            None => 20.0,
        }
    }

    fn request_extra(&mut self, id: &'static str) {
        if self.requested.insert(id) {
            let _ = self.cmd.send(Cmd::Extra(id));
        }
    }

    fn all_sections(&self) -> Vec<&Section> {
        let Some(s) = &self.snapshot else { return Vec::new() };
        SECTIONS
            .iter()
            .filter_map(|(id, _, _)| s.sections.iter().find(|x| x.id == *id).or_else(|| self.extras.get(*id)))
            .collect()
    }

    fn plain_text(&self) -> String {
        let mut snap = self.snapshot.clone().unwrap_or_default();
        snap.sections = self.all_sections().into_iter().cloned().collect();
        text::render_plain(&snap)
    }
}

// ───────────────────────────── widgets ─────────────────────────────

fn card<R>(ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(p.card)
        .stroke(egui::Stroke::new(1.0, p.card_border))
        .corner_radius(10)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn gauge(ui: &mut egui::Ui, p: &Palette, pct: f32, width: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let r = height / 2.0;
    ui.painter().rect_filled(rect, r, p.track);
    if pct > 0.0 {
        let w = (rect.width() * pct.clamp(0.0, 100.0) / 100.0).max(height);
        let fill = egui::Rect::from_min_size(rect.min, egui::vec2(w, rect.height()));
        ui.painter().rect_filled(fill, r, p.by_pct(pct));
    }
}

fn rich_job(p: &Palette, spans: &[crate::model::Span], size: Option<f32>) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for s in spans {
        let mut fmt = egui::TextFormat { color: p.tone(s.tone), ..Default::default() };
        if let Some(sz) = size {
            fmt.font_id = egui::FontId::proportional(sz);
        }
        job.append(&s.text, 0.0, fmt);
    }
    job
}

fn show_value(ui: &mut egui::Ui, p: &Palette, v: &Value, bar_w: f32, wrap: bool) {
    match v {
        Value::Text(spans) => {
            let label = egui::Label::new(rich_job(p, spans, None));
            ui.add(if wrap { label.wrap() } else { label.extend() });
        }
        Value::Bar { pct, text } => {
            ui.horizontal(|ui| {
                gauge(ui, p, *pct, bar_w, 14.0);
                match text {
                    Some(t) => ui.label(RichText::new(t).color(p.text)),
                    None => ui.label(RichText::new(format!("{pct:.0}%")).monospace().color(p.dim)),
                };
            });
        }
        Value::Chips(chips) => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for (s, hi) in chips {
                    let (fill, fg) = if *hi { (p.accent, Color32::WHITE) } else { (p.track, p.text) };
                    egui::Frame::new()
                        .fill(fill)
                        .corner_radius(6)
                        .inner_margin(egui::Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.label(RichText::new(s).color(fg).monospace());
                        });
                }
            });
        }
    }
}

fn matches(q: &str, s: &str) -> bool {
    q.is_empty() || s.to_lowercase().contains(q)
}

fn item_matches(q: &str, it: &Item) -> bool {
    matches(q, &it.label) || matches(q, &it.value.plain())
}

// ───────────────────────────── pages ─────────────────────────────

fn block_card(ui: &mut egui::Ui, p: &Palette, id: &str, b: &Block, q: &str) {
    match b {
        Block::Items { title, items } => {
            let shown: Vec<&Item> = items.iter().filter(|it| item_matches(q, it) || title.as_deref().is_some_and(|t| matches(q, t))).collect();
            if shown.is_empty() {
                return;
            }
            card(ui, p, |ui| {
                if let Some(t) = title {
                    ui.label(RichText::new(t).strong().size(15.0));
                    ui.add_space(2.0);
                }
                egui::Grid::new(id).num_columns(2).spacing([28.0, 7.0]).striped(true).show(ui, |ui| {
                    for it in shown {
                        ui.label(RichText::new(&it.label).color(p.dim));
                        show_value(ui, p, &it.value, 190.0, true);
                        ui.end_row();
                    }
                });
            });
        }
        Block::Table { title, header, rows, .. } => {
            let shown: Vec<&Vec<Value>> = rows.iter().filter(|r| q.is_empty() || r.iter().any(|c| matches(q, &c.plain()))).collect();
            if shown.is_empty() {
                return;
            }
            card(ui, p, |ui| {
                if let Some(t) = title {
                    ui.label(RichText::new(t).strong().size(15.0));
                    ui.add_space(2.0);
                }
                egui::ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
                    egui::Grid::new(id).num_columns(header.len()).spacing([26.0, 7.0]).striped(true).show(ui, |ui| {
                        for h in header {
                            ui.label(RichText::new(h).small().strong().color(p.dim));
                        }
                        ui.end_row();
                        for r in shown {
                            for c in r {
                                show_value(ui, p, c, 110.0, false);
                            }
                            ui.end_row();
                        }
                    });
                });
            });
        }
        Block::Lines { title, lines } => {
            if !q.is_empty() && !lines.iter().any(|(l, _)| matches(q, l)) {
                return;
            }
            card(ui, p, |ui| {
                if let Some(t) = title {
                    ui.label(RichText::new(t).strong().size(15.0));
                }
                for (l, tone) in lines {
                    ui.label(RichText::new(l).monospace().color(p.tone(*tone)));
                }
            });
        }
        Block::Note(n) => {
            if q.is_empty() {
                ui.label(RichText::new(n).italics().color(p.dim));
            }
        }
    }
}

fn section_page(ui: &mut egui::Ui, p: &Palette, s: &Section, q: &str, with_title: bool) {
    if with_title {
        ui.add_space(6.0);
        ui.heading(&s.title);
    }
    for (i, b) in s.blocks.iter().enumerate() {
        block_card(ui, p, &format!("{}-{i}", s.id), b, q);
    }
}

fn tile_card(ui: &mut egui::Ui, p: &Palette, t: &Tile, width: f32) {
    egui::Frame::new()
        .fill(p.card)
        .stroke(egui::Stroke::new(1.0, p.card_border))
        .corner_radius(10)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(width - 28.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(&t.label).color(p.dim).small().strong());
                ui.label(RichText::new(&t.value).size(28.0).strong());
                match t.pct {
                    Some(pct) => gauge(ui, p, pct, width - 28.0, 8.0),
                    None => {
                        ui.add_space(8.0);
                    }
                }
                ui.label(RichText::new(&t.detail).color(p.dim).small());
            });
        });
}

fn chart(ui: &mut egui::Ui, _p: &Palette, spec: &ChartSpec, history: &HashMap<String, VecDeque<[f64; 2]>>, now: f64, window: f64, force_open: bool) {
    let mut header = egui::CollapsingHeader::new(RichText::new(format!("{}  ({})", spec.title, spec.unit)).strong().size(15.0))
        .id_salt(&spec.id)
        .default_open(spec.open_by_default || force_open);
    if force_open {
        header = header.open(Some(true));
    }
    header.show(ui, |ui| {
        let mut plot = Plot::new(format!("plot-{}", spec.id))
            .height(190.0 + 14.0 * spec.series.len().saturating_sub(6) as f32)
            .legend(Legend::default().position(egui_plot::Corner::LeftTop))
            .allow_zoom(false)
            .allow_drag(false)
            .allow_scroll(false)
            .include_x(-window)
            .include_x(0.0)
            .include_y(0.0)
            .x_axis_label("seconds ago");
        if let Some(m) = spec.y_max {
            plot = plot.include_y(m);
        }
        plot.show(ui, |pui| {
            for (i, (key, label)) in spec.series.iter().enumerate() {
                let Some(h) = history.get(key) else { continue };
                let pts: PlotPoints = h.iter().map(|[t, v]| [t - now, *v]).collect();
                pui.line(Line::new(label.clone(), pts).color(SERIES_COLORS[i % SERIES_COLORS.len()]).width(1.8));
            }
        });
    });
    ui.add_space(4.0);
}

fn dashboard(ui: &mut egui::Ui, app: &GuiApp) {
    let p = &app.palette;
    let Some(snap) = &app.snapshot else { return };
    ui.heading("Dashboard");
    ui.label(RichText::new("Live overview of the card. Use the sections on the left for every detail.").color(p.dim));
    ui.add_space(8.0);

    let avail = ui.available_width();
    let cols = ((avail / 250.0).floor() as usize).clamp(1, 6);
    let tile_w = (avail - (cols as f32 - 1.0) * 12.0) / cols as f32;
    egui::Grid::new("tiles").spacing([12.0, 12.0]).show(ui, |ui| {
        for (i, t) in snap.tiles.iter().enumerate() {
            tile_card(ui, p, t, tile_w);
            if (i + 1) % cols == 0 {
                ui.end_row();
            }
        }
    });
    ui.add_space(14.0);
    for spec in snap.charts.iter().filter(|c| DASH_CHARTS.contains(&c.id.as_str())) {
        chart(ui, p, spec, &app.history, snap.time, app.window(snap.time), false);
    }
}

const DASH_CHARTS: [&str; 5] = ["activity", "clocks", "temps", "power", "memory"];
/// Charts shown on the gpu_metrics page, in this order.
const METRIC_CHARTS: [&str; 7] = ["core_power", "core_temp", "core_clock", "vcn_clock", "soc_clocks", "voltage", "fan"];

fn page_content(ui: &mut egui::Ui, app: &GuiApp, rgp_ui: &mut RgpUi, control_ui: &mut control_pages::ControlUi) {
    let p = &app.palette;
    let q = app.search.trim().to_lowercase();

    if let Some(e) = &app.error {
        ui.label(RichText::new(e).color(p.bad).strong());
        return;
    }
    let Some(snap) = &app.snapshot else {
        ui.add_space(40.0);
        ui.label(RichText::new("Reading the card…").color(p.dim).size(18.0));
        return;
    };

    if !q.is_empty() {
        ui.heading(format!("Search results for “{}”", app.search.trim()));
        let mut any = false;
        for s in app.all_sections() {
            let before = ui.cursor().min.y;
            let mut probe_any = false;
            for b in &s.blocks {
                probe_any |= match b {
                    Block::Items { title, items } => items.iter().any(|i| item_matches(&q, i)) || title.as_deref().is_some_and(|t| matches(&q, t)),
                    Block::Table { rows, .. } => rows.iter().any(|r| r.iter().any(|c| matches(&q, &c.plain()))),
                    Block::Lines { lines, .. } => lines.iter().any(|(l, _)| matches(&q, l)),
                    Block::Note(_) => false,
                };
            }
            if probe_any {
                any = true;
                section_page(ui, p, s, &q, true);
            }
            let _ = before;
        }
        if !any {
            ui.label(RichText::new("Nothing matches.").color(p.dim));
        }
        return;
    }

    match &app.page {
        Page::Dashboard => dashboard(ui, app),
        Page::Control(pg) => {
            let bdf = snap.subtitle.split_whitespace().next().unwrap_or("").to_string();
            control_pages::show(ui, p, control_ui, *pg, &bdf);
        }
        Page::Section(id) => {
            let sec = snap.sections.iter().find(|s| &s.id == id).or_else(|| app.extras.get(id));
            let title = SECTIONS.iter().find(|(i, _, _)| i == id).map(|(_, t, _)| *t).unwrap_or("");
            ui.horizontal(|ui| {
                ui.heading(title);
                let refresh_id: Option<&'static str> = match id.as_str() {
                    "amdsmi" => Some("amdsmi"),
                    "rgp" => Some("rgp"),
                    _ => None,
                };
                if let Some(rid) = refresh_id {
                    if ui.button("Refresh").clicked() {
                        let _ = app.cmd.send(Cmd::Extra(rid));
                    }
                }
            });
            if let Some((_, _, d)) = SECTIONS.iter().find(|(i, _, _)| i == id) {
                ui.label(RichText::new(*d).color(p.dim));
            }
            ui.add_space(6.0);
            if id == "rgp" {
                rgp_panel(ui, p, rgp_ui, snap);
                ui.add_space(8.0);
                ui.label(RichText::new("Environment").strong().size(15.0));
            }
            if id == "metrics" {
                for spec in METRIC_CHARTS.iter().filter_map(|id| snap.charts.iter().find(|c| c.id == *id)) {
                    chart(ui, p, spec, &app.history, snap.time, app.window(snap.time), true);
                }
                ui.add_space(8.0);
            }
            match sec {
                Some(s) => section_page(ui, p, s, "", false),
                None => {
                    ui.label(RichText::new("Collecting… (this can take a few seconds)").color(p.dim));
                }
            }
        }
    }
}

// ───────────────────────────── Radeon GPU Profiler panel ─────────────────────────────

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum RgpMode {
    #[default]
    Frame,
    Manual,
    PerSubmit,
}

struct RgpUi {
    cmd: String,
    mode: RgpMode,
    frame: String,
    trigger: String,
    child: Option<std::process::Child>,
    status: Option<(String, Tone)>,
    captures: Vec<rgp::Capture>,
    scanned: Option<Instant>,
}

impl Default for RgpUi {
    fn default() -> Self {
        Self {
            cmd: "vkcube".into(),
            mode: RgpMode::Frame,
            frame: "100".into(),
            trigger: "/tmp/amdgpu-readable-trigger".into(),
            child: None,
            status: None,
            captures: Vec::new(),
            scanned: None,
        }
    }
}

fn tone_label(ui: &mut egui::Ui, p: &Palette, text: &str, tone: Tone) {
    ui.label(RichText::new(text).color(p.tone(tone)));
}

fn rgp_panel(ui: &mut egui::Ui, p: &Palette, st: &mut RgpUi, snap: &Snapshot) {
    // Poll the running program and keep the capture list fresh.
    if let Some(ch) = &mut st.child {
        match ch.try_wait() {
            Ok(Some(code)) => {
                let tone = if code.success() { Tone::Ok } else { Tone::Warn };
                st.status = Some((format!("Program exited: {code}"), tone));
                st.child = None;
                st.scanned = None;
            }
            Ok(None) => ui.ctx().request_repaint_after(Duration::from_millis(500)),
            Err(e) => {
                st.status = Some((format!("Cannot query the program: {e}"), Tone::Bad));
                st.child = None;
            }
        }
    }
    if st.scanned.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
        st.captures = rgp::captures();
        st.scanned = Some(Instant::now());
    }
    ui.ctx().request_repaint_after(Duration::from_secs(2));

    let bdf = snap.subtitle.split_whitespace().next().unwrap_or("").to_string();
    let level_path = format!("/sys/bus/pci/devices/{bdf}/power_dpm_force_performance_level");
    let level = std::fs::read_to_string(&level_path).unwrap_or_default().trim().to_string();
    let have_rgp = rgp::tool_path(rgp::Tool::Profiler).is_some();

    // ── Tools ──
    card(ui, p, |ui| {
        ui.label(RichText::new("Tools").strong().size(15.0));
        ui.add_space(2.0);
        egui::Grid::new("rgp-tools").num_columns(3).spacing([28.0, 8.0]).show(ui, |ui| {
            for (tool, name, verb) in [
                (rgp::Tool::Profiler, "Radeon GPU Profiler", "Open"),
                (rgp::Tool::Panel, "Radeon Developer Panel", "Launch"),
                (rgp::Tool::Service, "Radeon Developer Service", "Launch"),
            ] {
                ui.label(RichText::new(name).color(p.dim));
                match rgp::tool_path(tool) {
                    Some(path) => {
                        tone_label(ui, p, "installed", Tone::Ok);
                        if ui.button(verb).on_hover_text(path.display().to_string()).clicked() {
                            st.status = Some(match rgp::spawn_tool(tool, None) {
                                Ok(()) => (format!("Started {name}"), Tone::Ok),
                                Err(e) => (format!("Could not start {name}: {e}"), Tone::Bad),
                            });
                        }
                    }
                    None => {
                        tone_label(ui, p, "not installed", Tone::Dim);
                        ui.label(RichText::new("run with: nix run github:JezSonic/amdgpu-readable#with-rgp").color(p.dim).small());
                    }
                }
                ui.end_row();
            }
        });
    });
    ui.add_space(8.0);

    // ── Capture ──
    card(ui, p, |ui| {
        ui.label(RichText::new("Capture a Vulkan program").strong().size(15.0));
        ui.label(RichText::new("Runs the program with RADV tracing (MESA_VK_TRACE=rgp). A capture only happens when triggered.").color(p.dim).small());
        ui.add_space(6.0);
        let running = st.child.is_some();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Program").color(p.dim));
            ui.add_enabled(
                !running,
                egui::TextEdit::singleline(&mut st.cmd).hint_text("vkcube   or   /path/to/game --arg").desired_width(f32::INFINITY),
            );
        });
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut st.mode, RgpMode::Frame, "Capture frame");
                ui.add_enabled(st.mode == RgpMode::Frame, egui::TextEdit::singleline(&mut st.frame).desired_width(60.0));
                ui.add_space(12.0);
                ui.radio_value(&mut st.mode, RgpMode::Manual, "Manual trigger");
                ui.add_space(12.0);
                ui.radio_value(&mut st.mode, RgpMode::PerSubmit, "Per submit (compute)");
            });
            if st.mode == RgpMode::Manual {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Trigger file").color(p.dim));
                    ui.add(egui::TextEdit::singleline(&mut st.trigger).desired_width(320.0));
                });
            }
        });

        let args = rgp::split_args(&st.cmd);
        let opts = rgp::CaptureOpts {
            frame: if st.mode == RgpMode::Frame { st.frame.trim().parse().ok() } else { None },
            per_submit: st.mode == RgpMode::PerSubmit,
            trigger: (st.mode == RgpMode::Manual).then(|| st.trigger.clone()),
        };
        if !args.is_empty() {
            let (_, desc) = rgp::capture_command(&opts, &args);
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{desc} {}", st.cmd.trim())).monospace().color(p.dim).small());
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let frame_ok = st.mode != RgpMode::Frame || st.frame.trim().parse::<u32>().is_ok();
            if ui.add_enabled(!running && !args.is_empty() && frame_ok, egui::Button::new("Start")).clicked() {
                if st.mode == RgpMode::Manual {
                    let _ = std::fs::remove_file(&st.trigger);
                }
                let (mut c, _) = rgp::capture_command(&opts, &args);
                c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
                st.status = Some(match c.spawn() {
                    Ok(ch) => {
                        st.child = Some(ch);
                        let hint = match st.mode {
                            RgpMode::Frame => format!("Running - a capture is taken at frame {}", st.frame.trim()),
                            RgpMode::Manual => "Running - press \"Take capture now\"".to_string(),
                            RgpMode::PerSubmit => "Running - captures are taken per submit".to_string(),
                        };
                        (hint, Tone::Ok)
                    }
                    Err(e) => (format!("Could not start {}: {e}", args[0]), Tone::Bad),
                });
            }
            if ui.add_enabled(running && st.mode == RgpMode::Manual, egui::Button::new("Take capture now")).clicked() {
                st.status = Some(match std::fs::write(&st.trigger, b"") {
                    Ok(()) => ("Trigger file created - capturing…".to_string(), Tone::Ok),
                    Err(e) => (format!("Cannot create {}: {e}", st.trigger), Tone::Bad),
                });
            }
            if ui.add_enabled(running, egui::Button::new("Stop")).clicked() {
                if let Some(ch) = &mut st.child {
                    let _ = ch.kill();
                }
            }
        });
        if let Some((msg, tone)) = &st.status {
            ui.add_space(4.0);
            tone_label(ui, p, msg, *tone);
        }
    });
    ui.add_space(8.0);

    // ── Clocks ──
    card(ui, p, |ui| {
        ui.label(RichText::new("Clocks for profiling").strong().size(15.0));
        ui.horizontal(|ui| {
            ui.label(RichText::new("Performance level").color(p.dim));
            if level == "profile_peak" {
                tone_label(ui, p, "profile_peak (fixed clocks)", Tone::Ok);
            } else if level.is_empty() {
                tone_label(ui, p, "unknown", Tone::Dim);
            } else {
                tone_label(ui, p, &format!("{level} - clocks vary, timings are less reliable"), Tone::Warn);
            }
        });
        ui.label(RichText::new("Changing it needs root, so the commands are copied for you to run in a terminal.").color(p.dim).small());
        ui.horizontal(|ui| {
            if ui.button("Copy: pin clocks").clicked() {
                ui.ctx().copy_text(format!("echo profile_peak | sudo tee {level_path}"));
            }
            if ui.button("Copy: restore auto").clicked() {
                ui.ctx().copy_text(format!("echo auto | sudo tee {level_path}"));
            }
        });
    });
    ui.add_space(8.0);

    // ── Captures ──
    card(ui, p, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Captures ({})", st.captures.len())).strong().size(15.0));
            if ui.button("Refresh").clicked() {
                st.scanned = None;
            }
        });
        ui.label(RichText::new("Mesa writes traces to /tmp; files in your home directory and the current directory are listed too.").color(p.dim).small());
        if st.captures.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new("No .rgp captures yet.").color(p.dim));
            return;
        }
        ui.add_space(4.0);
        let mut open: Option<PathBuf> = None;
        egui::Grid::new("rgp-captures").num_columns(4).spacing([22.0, 7.0]).striped(true).show(ui, |ui| {
            for c in st.captures.iter().take(30) {
                ui.label(RichText::new(c.path.display().to_string()).monospace());
                ui.label(RichText::new(crate::ui::bytes(c.size)).color(p.dim));
                ui.label(RichText::new(rgp::age(c.modified)).color(p.dim));
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(have_rgp, egui::Button::new("Open in RGP"))
                        .on_disabled_hover_text("Radeon GPU Profiler is not installed")
                        .clicked()
                    {
                        open = Some(c.path.clone());
                    }
                    if ui.button("Copy path").clicked() {
                        ui.ctx().copy_text(c.path.display().to_string());
                    }
                });
                ui.end_row();
            }
        });
        if let Some(path) = open {
            st.status = Some(match rgp::spawn_tool(rgp::Tool::Profiler, Some(&path)) {
                Ok(()) => (format!("Opening {} in RGP", path.display()), Tone::Ok),
                Err(e) => (format!("Could not open RGP: {e}"), Tone::Bad),
            });
        }
    });
}

// ───────────────────────────── the eframe app ─────────────────────────────

impl eframe::App for GuiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.pump();
        let ctx = ui.ctx().clone();
        // Screenshot mode must be deterministic: ignore stray clicks and keep the requested page.
        if let Some(page) = &self.shot_page {
            self.page = page.clone();
            self.search.clear();
        }
        let p = self.palette;

        // Slow sections are collected on demand.
        if let Page::Section(id) = &self.page {
            match id.as_str() {
                "amdsmi" => self.request_extra("amdsmi"),
                "rgp" => self.request_extra("rgp"),
                _ => {}
            }
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let (title, sub) = match &self.snapshot {
                    Some(s) => (s.title.clone(), s.subtitle.clone()),
                    None => ("AMDGPU Readable".to_string(), String::new()),
                };
                ui.label(RichText::new(title).size(22.0).strong());
                ui.label(RichText::new(sub).color(p.dim));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(if self.dark { "Light" } else { "Dark" }).clicked() {
                        self.dark = !self.dark;
                        self.palette = if self.dark { Palette::dark() } else { Palette::light() };
                        apply_theme(&ctx, &self.palette, self.dark);
                    }
                    if ui.button("Copy as text").on_hover_text("Copy every section as plain text").clicked() {
                        ui.ctx().copy_text(self.plain_text());
                    }
                    let mut iv = self.interval;
                    egui::ComboBox::from_id_salt("interval")
                        .selected_text(format!("{iv:.1} s"))
                        .show_ui(ui, |ui| {
                            for v in [0.5f32, 1.0, 2.0, 5.0] {
                                ui.selectable_value(&mut iv, v, format!("{v:.1} s"));
                            }
                        });
                    if iv != self.interval {
                        self.interval = iv;
                        let _ = self.cmd.send(Cmd::Interval(iv));
                    }
                    ui.label(RichText::new("Refresh").color(p.dim));
                    let label = if self.paused { "Resume" } else { "Pause" };
                    if ui.button(label).clicked() {
                        self.paused = !self.paused;
                        let _ = self.cmd.send(Cmd::Pause(self.paused));
                    }
                    ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search all data…").desired_width(220.0));
                });
            });
            ui.add_space(8.0);
        });

        egui::Panel::left("nav").exact_size(230.0).resizable(false).show(ui, |ui| {
            ui.add_space(10.0);
            ui.label(RichText::new("OVERVIEW").small().strong().color(p.dim));
            ui.selectable_value(&mut self.page, Page::Dashboard, "Dashboard");
            ui.add_space(8.0);
            ui.label(RichText::new("CONTROL").small().strong().color(p.dim));
            for (pg, _, title) in control_pages::ControlPage::ALL {
                ui.selectable_value(&mut self.page, Page::Control(pg), title);
            }
            ui.add_space(8.0);
            ui.label(RichText::new("DETAILS").small().strong().color(p.dim));
            egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                for (id, title, _) in SECTIONS {
                    let available = self.snapshot.as_ref().is_some_and(|s| s.sections.iter().any(|x| x.id == *id))
                        || *id == "amdsmi"
                        || *id == "rgp";
                    if !available {
                        continue;
                    }
                    let target = Page::Section(id.to_string());
                    ui.selectable_value(&mut self.page, target, *title);
                }
            });
        });

        let mut rgp_ui = std::mem::take(&mut self.rgp);
        let mut control_ui = std::mem::take(&mut self.control);
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                ui.add_space(8.0);
                page_content(ui, self, &mut rgp_ui, &mut control_ui);
                ui.add_space(24.0);
            });
        });
        self.rgp = rgp_ui;
        self.control = control_ui;

        // Developer option: --screenshot FILE
        self.frames += 1;
        if let Some(path) = self.shot.clone() {
            if self.snapshot.as_ref().is_some_and(|s| s.time >= 10.0) && !self.shot_requested {
                self.shot_requested = true;
                ctx.request_screenshot(move |img| {
                    let (w, h) = (img.resolution()[0] as u32, img.resolution()[1] as u32);
                    let bytes: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                    if let Some(buf) = image::RgbaImage::from_raw(w, h, bytes) {
                        let _ = buf.save(&path);
                    }
                    std::process::exit(0);
                });
            }
            ctx.request_repaint();
        }
    }
}

pub fn run(opts: Opts) -> Result<(), String> {
    let ctx = egui::Context::default();
    let (tx, rx) = mpsc::channel();
    let (cmd_tx, cmd_rx) = mpsc::channel();
    {
        let ctx = ctx.clone();
        let index = opts.index;
        std::thread::spawn(move || worker(index, ctx, tx, cmd_rx));
    }
    let _ = cmd_tx.send(Cmd::Extra("rgp"));

    let page = match std::env::var("AMDGPU_READABLE_PAGE") {
        Ok(id) if control_pages::ControlPage::from_id(&id).is_some() => {
            Page::Control(control_pages::ControlPage::from_id(&id).unwrap_or(control_pages::ControlPage::Fan))
        }
        Ok(id) if SECTIONS.iter().any(|(s, _, _)| *s == id) => Page::Section(id),
        _ => Page::Dashboard,
    };
    let dark = std::env::var("AMDGPU_READABLE_THEME").map(|t| t != "light").unwrap_or(true);
    let palette = if dark { Palette::dark() } else { Palette::light() };
    let app = GuiApp {
        rx,
        cmd: cmd_tx,
        snapshot: None,
        extras: HashMap::new(),
        requested: HashSet::from(["rgp"]),
        history: HashMap::new(),
        first_time: None,
        samples: 0,
        page: page.clone(),
        search: String::new(),
        paused: false,
        interval: 1.0,
        dark,
        palette,
        error: None,
        rgp: RgpUi::default(),
        control: control_pages::ControlUi::default(),
        shot: opts.screenshot.clone(),
        shot_page: opts.screenshot.as_ref().map(|_| page.clone()),
        frames: 0,
        shot_requested: false,
    };

    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1320.0, 860.0])
            .with_min_inner_size([900.0, 560.0])
            .with_title("AMDGPU Readable")
            .with_app_id("amdgpu-readable"),
        ..Default::default()
    };
    let theme_ctx = ctx.clone();
    eframe::run_native_ext(
        "AMDGPU Readable",
        native,
        Some(ctx),
        Box::new(move |_cc| {
            apply_theme(&theme_ctx, &palette, dark);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())
}
