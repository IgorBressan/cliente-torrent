//! Interface gráfica (egui).
use std::{
    collections::{BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Key, Layout, Margin, Modal,
    Modifiers, Panel, Pos2, Rect, Response, RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind,
    TextEdit, Ui, Vec2, vec2,
};
use parking_lot::Mutex;

use crate::{
    magnet, startup, tray,
    engine::{Config, Engine, Imported, Parsed, Phase, Row, parse_magnet, parse_torrent},
    utorrent,
};

pub const APP: &str = "Cliente Torrent";

#[derive(Clone, Copy)]
struct Palette {
    bg: Color32, card: Color32, side: Color32, text: Color32, dim: Color32, line: Color32,
    track: Color32, accent: Color32, hover: Color32, sel: Color32, green: Color32, amber: Color32,
    red: Color32, gray: Color32,
}

const fn c(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
const LIGHT: Palette = Palette {
    bg: c(0xf4f6fa), card: c(0xffffff), side: c(0xffffff), text: c(0x1c2434), dim: c(0x5d6779),
    line: c(0xdfe4ec), track: c(0xe6eaf1), accent: c(0x2563eb), hover: c(0xeef2f9), sel: c(0xe3ecff),
    green: c(0x12804f), amber: c(0xa86200), red: c(0xd03434), gray: c(0x8a94a6),
};
const DARK: Palette = Palette {
    bg: c(0x14171d), card: c(0x1e232c), side: c(0x1a1e26), text: c(0xe8ebf1), dim: c(0x9aa4b5),
    line: c(0x2d3440), track: c(0x303845), accent: c(0x3f78e6), hover: c(0x262d38), sel: c(0x253553),
    green: c(0x3fbf83), amber: c(0xe0a03c), red: c(0xef6b6b), gray: c(0x7c879a),
};

fn pal(ui: &Ui) -> Palette {
    if ui.visuals().dark_mode { DARK } else { LIGHT }
}

pub fn setup(ctx: &egui::Context) {
    // Usa a fonte do Windows quando existir; as do egui ficam de reserva.
    if let Some(root) = std::env::var_os("SystemRoot") {
        let mut fonts = egui::FontDefinitions::default();
        let fonts_dir = PathBuf::from(root).join("Fonts");
        for (name, file, family) in [
            ("segoe", "segoeui.ttf", egui::FontFamily::Proportional),
            ("segoe-bold", "seguisb.ttf", egui::FontFamily::Name("bold".into())),
        ] {
            let mut list = vec![];
            if let Ok(b) = std::fs::read(fonts_dir.join(file)) {
                fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(b)));
                list.push(name.to_owned());
            }
            list.extend(fonts.families[&egui::FontFamily::Proportional].clone());
            fonts.families.insert(family, list);
        }
        ctx.set_fonts(fonts);
    } else {
        let mut fonts = egui::FontDefinitions::default();
        let base = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts.families.insert(egui::FontFamily::Name("bold".into()), base);
        ctx.set_fonts(fonts);
    }
    for (theme, p) in [(egui::Theme::Light, LIGHT), (egui::Theme::Dark, DARK)] {
        let mut v = theme.default_visuals();
        v.override_text_color = Some(p.text);
        v.panel_fill = p.bg;
        v.window_fill = p.bg;
        v.extreme_bg_color = p.card;
        v.faint_bg_color = p.card;
        v.window_stroke = Stroke::new(1.0, p.line);
        v.selection.bg_fill = p.accent;
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.hyperlink_color = p.accent;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
        for (w, fill, line) in [
            (&mut v.widgets.inactive, p.card, p.line),
            (&mut v.widgets.hovered, p.hover, p.gray),
            (&mut v.widgets.active, p.sel, p.accent),
            (&mut v.widgets.open, p.sel, p.accent),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, line);
            w.fg_stroke = Stroke::new(1.5, p.text);
            w.corner_radius = CornerRadius::same(7);
            w.expansion = 0.0;
        }
        ctx.set_visuals_of(theme, v);
    }
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 7.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.icon_width = 18.0;
        for (style, size) in [(egui::TextStyle::Body, 14.0), (egui::TextStyle::Button, 14.0),
                              (egui::TextStyle::Heading, 20.0), (egui::TextStyle::Small, 12.0)] {
            s.text_styles.insert(style, FontId::proportional(size));
        }
        s.interaction.selectable_labels = false;
    });
}

fn bold(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("bold".into()))
}

// ------------------------------------------------------------ formatação
pub fn size(n: u64) -> String {
    let mut v = n as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if v < 1024.0 {
            return if unit == "B" { format!("{n} B") } else { format!("{v:.1} {unit}").replace('.', ",") };
        }
        v /= 1024.0;
    }
    format!("{v:.2} TB").replace('.', ",")
}

fn duration(s: u64) -> String {
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        3600..86400 => format!("{} h {} min", s / 3600, s % 3600 / 60),
        _ => format!("{} d {} h", s / 86400, s % 86400 / 3600),
    }
}

/// Trunca, para 99,99% nunca aparecer como 100%.
pub fn percent(have: u64, total: u64) -> String {
    if have >= total {
        return "100%".into();
    }
    let p = (have as u128 * 1000 / total as u128) as u64;
    format!("{},{}%", p / 10, p % 10)
}

/// Data em UTC-local não exige biblioteca extra: mostra há quanto tempo.
fn ago(t: u64) -> String {
    if t == 0 {
        return "—".into();
    }
    let s = crate::engine::now().saturating_sub(t);
    if s < 60 { "agora há pouco".into() } else { format!("há {}", duration(s)) }
}

// ------------------------------------------------------------ ícones
#[derive(Clone, Copy, PartialEq)]
enum Icon { Add, Play, Pause, Trash, Folder, Gear, Import, Link, Search }

fn draw_icon(ui: &Ui, icon: Icon, r: Rect, color: Color32) {
    let p = ui.painter();
    let at = |x: f32, y: f32| Pos2::new(r.left() + x / 24.0 * r.width(), r.top() + y / 24.0 * r.height());
    let st = Stroke::new(1.8, color);
    let line = |pts: &[(f32, f32)]| {
        p.add(Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), st));
    };
    match icon {
        Icon::Add => { line(&[(12., 4.), (12., 20.)]); line(&[(4., 12.), (20., 12.)]); }
        Icon::Play => { p.add(Shape::convex_polygon(vec![at(7., 4.), at(20., 12.), at(7., 20.)], color, Stroke::NONE)); }
        Icon::Pause => for x in [6., 14.] {
            p.rect_filled(Rect::from_two_pos(at(x, 4.), at(x + 4., 20.)), 1.0, color);
        },
        Icon::Trash => {
            line(&[(4., 7.), (20., 7.)]); line(&[(9., 7.), (9., 4.), (15., 4.), (15., 7.)]);
            line(&[(6., 7.), (7., 20.), (17., 20.), (18., 7.)]);
        }
        Icon::Folder => line(&[(3., 19.), (3., 5.), (9., 5.), (12., 8.), (21., 8.), (21., 19.), (3., 19.)]),
        Icon::Gear => for (y, x) in [(6., 15.), (12., 8.), (18., 15.)] {
            line(&[(3., y), (21., y)]);
            p.circle_filled(at(x, y), 2.4 / 24.0 * r.width(), color);
        },
        Icon::Import => {
            line(&[(12., 3.), (12., 14.)]); line(&[(7.5, 10.), (12., 14.5), (16.5, 10.)]);
            line(&[(4., 15.), (4., 20.), (20., 20.), (20., 15.)]);
        }
        Icon::Link => {
            let arc = (0..=12).map(|i| std::f32::consts::PI * (1.0 + i as f32 / 12.0))
                .map(|a| at(12. + 7. * a.cos(), 11. + 7. * a.sin())).collect();
            p.add(Shape::line(arc, st));
            line(&[(5., 11.), (5., 20.)]); line(&[(19., 11.), (19., 20.)]);
            line(&[(3., 20.), (7., 20.)]); line(&[(17., 20.), (21., 20.)]);
        }
        Icon::Search => { p.circle_stroke(at(10., 10.), r.width() * 0.26, st); line(&[(14.6, 14.6), (20., 20.)]); }
    }
}

fn button(ui: &mut Ui, icon: Option<Icon>, text: &str, primary: bool, enabled: bool, tip: &str) -> Response {
    let p = pal(ui);
    let font = if primary { bold(14.0) } else { FontId::proportional(14.0) };
    let fg = match (enabled, primary) {
        (false, _) => p.gray,
        (_, true) => Color32::WHITE,
        _ => p.text,
    };
    let galley = ui.painter().layout_no_wrap(text.into(), font, fg);
    let iw = if icon.is_some() { 17.0 } else { 0.0 };
    let gap = if icon.is_some() && !text.is_empty() { 7.0 } else { 0.0 };
    let want = vec2(galley.size().x + iw + gap + 26.0, 36.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(want, sense);
    let name = if text.is_empty() { tip } else { text }.to_owned();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &name));
    let hot = enabled && (resp.hovered() || resp.has_focus());
    let (fill, line) = match (primary, enabled) {
        (true, true) => (if hot { p.accent.gamma_multiply(0.88) } else { p.accent }, p.accent),
        (true, false) => (p.track, p.track),
        _ => (if hot { p.hover } else { p.card }, if resp.has_focus() { p.accent } else { p.line }),
    };
    ui.painter().rect(r, 8, fill, Stroke::new(1.0, line), StrokeKind::Inside);
    let x = r.left() + 13.0;
    if let Some(i) = icon {
        draw_icon(ui, i, Rect::from_center_size(Pos2::new(x + iw / 2.0, r.center().y), Vec2::splat(iw)), fg);
    }
    ui.painter().galley(Pos2::new(x + iw + gap, r.center().y - galley.size().y / 2.0), galley, fg);
    let resp = if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp };
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

fn elided(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.replace(['\n', '\r'], " "), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

// ------------------------------------------------------------ estado
#[derive(Clone, Copy, PartialEq)]
enum Group { All, Downloading, Done, Stopped, Problem }

const GROUPS: [(Group, &str); 5] = [
    (Group::All, "Todos"), (Group::Downloading, "Baixando"), (Group::Done, "Concluídos"),
    (Group::Stopped, "Parados"), (Group::Problem, "Com problema"),
];

fn describe(r: &Row, p: &Palette) -> (Group, String, Color32) {
    let g = if r.rec.done { Group::Done } else { Group::Downloading };
    match r.live.phase {
        Phase::Loading => (g, "Abrindo".into(), p.gray),
        Phase::Checking => (g, "Verificando arquivos".into(), p.amber),
        Phase::Missing => (Group::Problem, "Arquivos não encontrados".into(), p.red),
        Phase::Error => (Group::Problem, format!("Erro: {}", r.error.as_deref().unwrap_or("")), p.red),
        Phase::Moving => (g, "Movendo arquivos".into(), p.amber),
        Phase::Queued => (g, "Na fila".into(), if r.rec.done { p.green } else { p.gray }),
        Phase::Metadata => (g, "Buscando informações do magnet".into(), p.amber),
        Phase::Stopped if r.rec.done => (g, "Concluído".into(), p.green),
        Phase::Stopped => (Group::Stopped, "Parado".into(), p.gray),
        Phase::Live if r.rec.done =>
            (g, if r.live.up > 0 { "Enviando" } else { "Concluído, semeando" }.into(), p.green),
        Phase::Live if r.live.peers == 0 => (g, "Procurando fontes".into(), p.accent),
        Phase::Live => (g, "Baixando".into(), p.accent),
    }
}

enum Dialog {
    Add { torrent: Option<Parsed>, magnet: String, name: String, folder: String, wanted: Vec<bool>, start: bool },
    Magnet { text: String },
    Import(ImportState),
    Settings { config: Config, folder: String, startup: bool, links: bool },
    Remove { hashes: Vec<String>, what: String, delete: bool },
    StartOver { hash: String, name: String },
    Info { title: String, text: String },
}

struct ImportState {
    folder: String,
    entries: Vec<(utorrent::Entry, bool)>,
    warning: String,
    blocked: bool,
    all_paused: bool,
    progress: Option<Arc<Mutex<ImportProgress>>>,
}

#[derive(Default)]
struct ImportProgress { done: usize, total: usize, results: Vec<(String, Imported)>, finished: bool }

impl ImportState {
    fn new() -> Self {
        let folder = utorrent::find_dir().map(|d| d.display().to_string()).unwrap_or_default();
        let mut s = Self { folder, entries: vec![], warning: String::new(), blocked: false, all_paused: false, progress: None };
        s.load();
        s
    }

    fn load(&mut self) {
        self.entries.clear();
        self.warning.clear();
        self.blocked = utorrent::is_running();
        if self.folder.trim().is_empty() {
            self.warning = "Não encontrei o uTorrent automaticamente. Escolha a pasta que contém o arquivo resume.dat.".into();
        } else {
            match utorrent::load_entries(Path::new(self.folder.trim())) {
                Ok(e) if e.is_empty() => self.warning = "Nenhum torrent nesta pasta do uTorrent.".into(),
                Ok(e) => self.entries = e.into_iter().map(|e| (e, true)).collect(),
                Err(e) => self.warning = format!("{e:#}"),
            }
        }
        if self.blocked {
            self.warning = "O uTorrent está aberto. Feche-o por completo (inclusive o ícone perto do relógio) e \
                clique em Atualizar. Os dois não podem usar os mesmos arquivos ao mesmo tempo.".into();
        }
    }
}

fn summary(results: &[(String, Imported)]) -> String {
    let count = |f: fn(&Imported) -> bool| results.iter().filter(|r| f(&r.1)).count();
    let mut s = format!("{} importados e em verificação.", count(|r| *r == Imported::Ok));
    let exists = count(|r| *r == Imported::Exists);
    if exists > 0 {
        s += &format!("\n\n{exists} já estavam na lista.");
    }
    let missing = count(|r| *r == Imported::NoData);
    if missing > 0 {
        s += &format!("\n\n{missing} esperando os arquivos, que não foram encontrados. Conecte o disco, ou clique com \
            o botão direito e escolha “Os arquivos estão em outra pasta…”.");
    }
    let failed: Vec<_> = results.iter().filter_map(|(n, r)| match r {
        Imported::Failed(e) => Some(format!("• {n}: {e}")),
        _ => None,
    }).collect();
    if !failed.is_empty() {
        s += &format!("\n\n{} não puderam ser importados:\n{}", failed.len(), failed.join("\n"));
    }
    s
}

pub struct App {
    engine: Option<Arc<Engine>>,
    rows: Vec<Row>,
    selected: BTreeSet<String>,
    anchor: Option<String>,
    group: Group,
    search: String,
    files_tab: bool,
    dialogs: VecDeque<Dialog>,
    message: Option<(String, Instant)>,
    quitting: bool,
    /// Aberto pelo Windows ao ligar: até quando esperar a bandeja antes de mostrar a janela.
    hidden: Option<Instant>,
    status: Vec<String>,
}

impl App {
    pub fn new(engine: Engine, args: Vec<String>, hidden: bool) -> Self {
        let mut app = Self {
            engine: Some(Arc::new(engine)), rows: vec![], selected: BTreeSet::new(), anchor: None,
            group: Group::All, search: String::new(), files_tab: false, dialogs: VecDeque::new(), message: None,
            quitting: false, hidden: hidden.then(|| Instant::now() + Duration::from_secs(60)), status: vec![],
        };
        args.iter().for_each(|a| app.add_source(a));
        app
    }

    fn engine(&self) -> &Arc<Engine> {
        self.engine.as_ref().expect("motor encerrado")
    }

    fn info(&mut self, title: &str, text: String) {
        self.dialogs.push_back(Dialog::Info { title: title.into(), text });
    }

    fn add_source(&mut self, source: &str) {
        let folder = self.engine().config().save_path.display().to_string();
        let source = source.trim();
        let add = if source.to_lowercase().starts_with("magnet:") {
            parse_magnet(source).map(|(hash, name)| (hash, Dialog::Add {
                torrent: None, magnet: source.into(), name, folder, wanted: vec![], start: true }))
        } else {
            std::fs::read(source).map_err(anyhow::Error::from).and_then(|b| parse_torrent(&b)).map(|p| (p.hash.clone(), Dialog::Add {
                magnet: String::new(), name: p.name.clone(), folder, wanted: vec![true; p.files.len()], start: true, torrent: Some(p) }))
        };
        match add {
            Ok((hash, _)) if self.engine().contains(&hash) => self.info(APP, "Este torrent já está na lista.".into()),
            Ok((_, d)) => self.dialogs.push_back(d),
            Err(e) => self.info("Não consegui abrir este torrent", format!("{source}\n\n{e:#}")),
        }
    }

    fn pick_torrents(&mut self) {
        if let Some(files) = rfd::FileDialog::new().add_filter("Torrents", &["torrent"]).pick_files() {
            files.iter().for_each(|f| self.add_source(&f.to_string_lossy()));
        }
    }

    fn paste_magnet(&mut self) {
        self.dialogs.push_back(Dialog::Magnet { text: String::new() });
    }

    fn chosen(&self) -> Vec<&Row> {
        self.rows.iter().filter(|r| self.selected.contains(&r.rec.hash)).collect()
    }

    fn start(&mut self) {
        let mut asks = vec![];
        for r in self.chosen() {
            if r.live.phase == Phase::Missing {
                asks.push(Dialog::StartOver { hash: r.rec.hash.clone(), name: r.rec.name.clone() });
            } else {
                self.engine().start(&r.rec.hash);
            }
        }
        self.dialogs.extend(asks);
    }

    fn ask_remove(&mut self) {
        let rows = self.chosen();
        let what = match rows.as_slice() {
            [] => return,
            [r] => format!("“{}”", r.rec.name),
            many => format!("{} torrents", many.len()),
        };
        let hashes = rows.iter().map(|r| r.rec.hash.clone()).collect();
        self.dialogs.push_back(Dialog::Remove { hashes, what, delete: false });
    }

    fn open_folder(&mut self) {
        let Some(r) = self.chosen().first().map(|r| r.rec.clone()) else { return };
        let dir = r.files.first().and_then(|f| f.path.parent()).filter(|d| d.is_dir()).unwrap_or(&r.save_dir).to_path_buf();
        if !dir.is_dir() {
            self.message = Some((format!("A pasta não existe: {}", dir.display()), Instant::now()));
            return;
        }
        let program = if cfg!(windows) { "explorer" } else { "xdg-open" };
        let _ = std::process::Command::new(program).arg(&dir).spawn();
    }

    // -------------------------------------------------------- telas
    fn sidebar(&mut self, ui: &mut Ui, counts: &[usize; 5]) {
        let p = pal(ui);
        ui.add_space(4.0);
        ui.label(RichText::new(APP).font(bold(20.0)));
        ui.add_space(8.0);
        for (i, (group, text)) in GROUPS.iter().enumerate() {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, self.group == *group, *text));
            let on = self.group == *group;
            if on || resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(r, 8, if on { p.sel } else { p.hover });
            }
            let font = if on { bold(14.0) } else { FontId::proportional(14.0) };
            ui.painter().text(r.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, text, font, p.text);
            if counts[i] > 0 {
                ui.painter().text(r.right_center() - vec2(12.0, 0.0), Align2::RIGHT_CENTER, counts[i], FontId::proportional(13.0), p.dim);
            }
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.group = *group;
            }
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            if button(ui, Some(Icon::Gear), "Configurações", false, true, "").clicked() {
                let config = self.engine().config();
                self.dialogs.push_back(Dialog::Settings { folder: config.save_path.display().to_string(), startup: startup::enabled(), links: magnet::enabled(), config });
            }
            if button(ui, Some(Icon::Import), "Importar do uTorrent", false, true, "").clicked() {
                self.dialogs.push_back(Dialog::Import(ImportState::new()));
            }
            let (down, up) = self.rows.iter().fold((0, 0), |a, r| (a.0 + r.live.down, a.1 + r.live.up));
            ui.label(RichText::new(format!("Enviando {}/s", size(up))).color(p.dim));
            ui.label(RichText::new(format!("Baixando {}/s", size(down))).color(p.dim));
        });
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let rows = self.chosen();
        let any = !rows.is_empty();
        let one = rows.len() == 1;
        let can_start = rows.iter().any(|r| !r.rec.started || matches!(r.live.phase, Phase::Missing | Phase::Error));
        let can_stop = rows.iter().any(|r| r.rec.started);
        ui.horizontal(|ui| {
            if button(ui, Some(Icon::Add), "Adicionar torrent", true, true, "").clicked() { self.pick_torrents(); }
            if button(ui, Some(Icon::Link), "Colar magnet", false, true, "").clicked() { self.paste_magnet(); }
            ui.add_space(8.0);
            if button(ui, Some(Icon::Play), "Continuar", false, can_start, "").clicked() { self.start(); }
            if button(ui, Some(Icon::Pause), "Parar", false, can_stop, "").clicked() {
                self.selected.iter().for_each(|h| self.engine().stop(h));
            }
            if button(ui, Some(Icon::Folder), "", false, one, "Abrir pasta").clicked() { self.open_folder(); }
            if button(ui, Some(Icon::Trash), "", false, any, "Remover").clicked() { self.ask_remove(); }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let w = ui.available_width().clamp(60.0, 220.0);
                let r = ui.add_sized([w, 36.0], TextEdit::singleline(&mut self.search)
                    .hint_text("Buscar na lista").margin(Margin { left: 30, right: 8, top: 9, bottom: 8 }));
                draw_icon(ui, Icon::Search, Rect::from_center_size(r.rect.left_center() + vec2(17.0, 0.0), Vec2::splat(15.0)), pal(ui).dim);
            });
        });
    }

    fn click(&mut self, hash: &str, shown: &[Row], m: Modifiers) {
        let pos = |h: &str| shown.iter().position(|r| r.rec.hash == h);
        if m.shift && let Some((a, b)) = self.anchor.as_deref().and_then(pos).zip(pos(hash)) {
            self.selected = shown[a.min(b)..=a.max(b)].iter().map(|r| r.rec.hash.clone()).collect();
            return;
        }
        if m.command {
            if !self.selected.remove(hash) {
                self.selected.insert(hash.into());
            }
        } else {
            self.selected = [hash.to_owned()].into();
        }
        self.anchor = Some(hash.into());
    }

    fn list(&mut self, ui: &mut Ui, shown: &[Row]) {
        ScrollArea::vertical().auto_shrink(false).show_rows(ui, 86.0, shown.len(), |ui, range| {
            for row in &shown[range] {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 86.0), Sense::click());
                self.card(ui, row, rect, &resp);
                if resp.clicked() {
                    let m = ui.input(|i| i.modifiers);
                    self.click(&row.rec.hash, shown, m);
                }
                if resp.double_clicked() {
                    self.open_folder();
                }
                if resp.secondary_clicked() && !self.selected.contains(&row.rec.hash) {
                    self.click(&row.rec.hash, shown, Modifiers::NONE);
                }
                resp.context_menu(|ui| self.menu(ui));
            }
        });
    }

    fn card(&self, ui: &Ui, row: &Row, rect: Rect, resp: &Response) {
        let p = pal(ui);
        let on = self.selected.contains(&row.rec.hash);
        let fill = if on { p.sel } else if resp.hovered() { p.hover } else { p.card };
        ui.painter().rect(rect, 10, fill, Stroke::new(1.0, if on || resp.has_focus() { p.accent } else { p.line }), StrokeKind::Inside);
        let inner = rect.shrink2(vec2(16.0, 12.0));
        let (_, state, color) = describe(row, &p);
        let l = &row.live;
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}, {state}", row.rec.name)));

        let known = l.total > 0;
        let pct = if known { percent(l.have, l.total) } else { String::new() };
        ui.painter().text(inner.right_top(), Align2::RIGHT_TOP, pct, bold(15.0), p.text);
        let name = elided(ui, &row.rec.name, bold(15.0), p.text, inner.width() - 70.0);
        ui.painter().galley(inner.left_top(), name, p.text);

        let bar = Rect::from_min_size(inner.left_top() + vec2(0.0, 28.0), vec2(inner.width(), 7.0));
        ui.painter().rect_filled(bar, 4, p.track);
        let part = if known { (l.have as f32 / l.total as f32).clamp(0.0, 1.0) } else { 0.0 };
        if part > 0.0 {
            let w = (bar.width() * part).max(7.0);
            ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(w, 7.0)), 4, color);
        }

        let mut right = vec![];
        if l.phase == Phase::Live {
            if l.down > 0 && !row.rec.done {
                right.push(format!("Baixando {}/s", size(l.down)));
                right.push(format!("faltam {}", duration(l.total.saturating_sub(l.have) / l.down)));
            }
            if l.up > 0 {
                right.push(format!("Enviando {}/s", size(l.up)));
            }
            right.push(format!("{} fonte{}", l.peers, if l.peers == 1 { "" } else { "s" }));
        }
        let font = FontId::proportional(13.0);
        let y = inner.bottom();
        let used = ui.painter().text(Pos2::new(inner.right(), y), Align2::RIGHT_BOTTOM, right.join("  ·  "), font.clone(), p.dim).width();
        let mut left = vec![];
        if known {
            left.push(if l.phase == Phase::Checking { size(l.total) } else { format!("{} de {}", size(l.have), size(l.total)) });
        }
        if !row.rec.label.is_empty() {
            left.push(row.rec.label.clone());
        }
        let width = inner.width() - used - 14.0;
        let state = elided(ui, &state, font.clone(), if color == p.gray { p.dim } else { color }, width);
        let (sw, h) = (state.size().x, state.size().y);
        ui.painter().galley(Pos2::new(inner.left(), y - h), state, color);
        if !left.is_empty() {
            let rest = elided(ui, &format!("  ·  {}", left.join("  ·  ")), font, p.dim, width - sw);
            ui.painter().galley(Pos2::new(inner.left() + sw, y - h), rest, p.dim);
        }
    }

    fn menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(230.0);
        let hashes: Vec<String> = self.selected.iter().cloned().collect();
        let one = (hashes.len() == 1).then(|| self.chosen().first().map(|r| r.rec.clone())).flatten();
        if ui.button("Continuar").clicked() { self.start(); ui.close(); }
        if ui.button("Parar").clicked() { hashes.iter().for_each(|h| self.engine().stop(h)); ui.close(); }
        if one.is_some() && ui.button("Abrir pasta").clicked() { self.open_folder(); ui.close(); }
        ui.separator();
        if ui.button("Verificar arquivos").clicked() { hashes.iter().for_each(|h| self.engine().recheck(h)); ui.close(); }
        if let Some(rec) = one {
            for (text, relocate) in [("Mover arquivos para…", false), ("Os arquivos estão em outra pasta…", true)] {
                if rec.magnet.is_none() && ui.button(text).clicked() {
                    ui.close();
                    if let Some(d) = rfd::FileDialog::new().set_title(text).pick_folder() {
                        if relocate { self.engine().relocate(&rec.hash, &d) } else { self.engine().move_to(&rec.hash, &d) }
                    }
                }
            }
            if ui.button("Copiar link magnet").clicked() {
                ui.copy_text(rec.magnet.clone().unwrap_or_else(|| format!("magnet:?xt=urn:btih:{}", rec.hash)));
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Remover…").clicked() { self.ask_remove(); ui.close(); }
    }

    fn details(&mut self, ui: &mut Ui, row: &Row) {
        let p = pal(ui);
        ui.horizontal(|ui| {
            for (files, text) in [(false, "Resumo"), (true, "Arquivos")] {
                let on = self.files_tab == files;
                let t = RichText::new(text).color(if on { p.text } else { p.dim }).font(if on { bold(14.0) } else { FontId::proportional(14.0) });
                let r = ui.add(egui::Button::new(t).frame(false));
                if on {
                    ui.painter().hline(r.rect.x_range(), r.rect.bottom(), Stroke::new(2.0, p.accent));
                }
                if r.clicked() { self.files_tab = files; }
            }
        });
        ui.add_space(2.0);
        let rec = &row.rec;
        if self.files_tab {
            ScrollArea::vertical().auto_shrink(false).show_rows(ui, 26.0, rec.files.len(), |ui, range| {
                for i in range {
                    let f = &rec.files[i];
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
                    if f.pad { continue; }
                    let name = f.path.strip_prefix(&rec.save_dir).unwrap_or(&f.path).display().to_string();
                    let mut on = f.wanted;
                    let mut left = ui.new_child(egui::UiBuilder::new().max_rect(r.with_max_x(r.right() - 210.0)).layout(Layout::left_to_right(Align::Center)));
                    if check(&mut left, &mut on, &name).on_hover_text("Marcado: baixar este arquivo").changed() {
                        self.engine().select_file(&rec.hash, i, on);
                    }
                    ui.painter().text(r.right_center() - vec2(90.0, 0.0), Align2::RIGHT_CENTER, size(f.len), FontId::proportional(13.0), p.dim);
                    let have = row.live.files.get(i).copied();
                    let text = have.map_or("—".into(), |h| percent(h, f.len));
                    ui.painter().text(r.right_center() - vec2(12.0, 0.0), Align2::RIGHT_CENTER, text, FontId::proportional(13.0), p.text);
                }
            });
            return;
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let ratio = if rec.downloaded > 0 { rec.uploaded as f64 / rec.downloaded as f64 } else { 0.0 };
            egui::Grid::new("resumo").num_columns(2).spacing([18.0, 5.0]).min_row_height(18.0).show(ui, |ui| {
                for (k, v) in [
                    ("Pasta", rec.save_dir.display().to_string()),
                    ("Baixado / enviado", format!("{} / {}  (proporção {})", size(rec.downloaded), size(rec.uploaded), format!("{ratio:.2}").replace('.', ","))),
                    ("Adicionado", ago(rec.added)),
                    ("Concluído", ago(rec.completed)),
                    ("Identificador", rec.hash.clone()),
                ] {
                    ui.label(RichText::new(k).color(p.dim));
                    ui.add(egui::Label::new(v).selectable(true).truncate());
                    ui.end_row();
                }
            });
        });
    }

    fn empty(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let nothing = self.rows.is_empty();
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 2.0 - 110.0).max(10.0));
            let (r, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
            ui.painter().rect_filled(r, 14, p.accent);
            draw_icon(ui, Icon::Import, r.shrink(14.0), Color32::WHITE);
            ui.add_space(6.0);
            ui.label(RichText::new(if nothing { "Nenhum torrent por aqui" } else { "Nada para mostrar" }).font(bold(20.0)));
            if nothing {
                ui.label(RichText::new("Continue o que já estava no uTorrent ou arraste um arquivo .torrent para esta janela.").color(p.dim));
                ui.add_space(6.0);
                if button(ui, Some(Icon::Import), "Importar do uTorrent", true, true, "").clicked() {
                    self.dialogs.push_back(Dialog::Import(ImportState::new()));
                }
            }
        });
    }

    // -------------------------------------------------------- diálogos
    fn dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.dialogs.pop_front() else { return };
        let mut close = false;
        let mut busy = false;
        let modal = Modal::new(egui::Id::unique("dialogo")).frame(
            Frame::window(&ctx.global_style()).inner_margin(20).corner_radius(12)
        ).show(ctx, |ui| {
            let room = ctx.content_rect().size() - vec2(80.0, 80.0);
            let w = match &d { Dialog::Import(_) => 760.0, Dialog::Add { .. } => 620.0, _ => 500.0f32 };
            ui.set_width(w.min(room.x));
            ui.set_max_height(room.y);
            match &mut d {
                Dialog::Add { torrent, magnet, name, folder, wanted, start } =>
                    close = self.add_dialog(ui, torrent, magnet, name, folder, wanted, start, room.y),
                Dialog::Magnet { text } => {
                    title(ui, "Colar magnet");
                    ui.label("Cole um ou mais links magnet, um por linha:");
                    let r = ui.add(TextEdit::multiline(text).desired_rows(5).desired_width(f32::INFINITY));
                    if text.is_empty() { r.request_focus(); }
                    let (ok, cancel) = footer(ui, "Continuar", None, !text.trim().is_empty());
                    if ok {
                        for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                            if l.to_lowercase().starts_with("magnet:") { self.add_source(l); }
                            else { self.info("Isto não é um link magnet", l.chars().take(200).collect()); }
                        }
                    }
                    close = ok || cancel;
                }
                Dialog::Import(s) => { busy = s.progress.is_some(); close = self.import_dialog(ui, s, room.y) }
                Dialog::Settings { config, folder, startup, links } => {
                    title(ui, "Configurações");
                    // Em janelas baixas o miolo rola e os botões continuam à vista.
                    ScrollArea::vertical().max_height((room.y - 110.0).max(120.0)).show(ui, |ui| {
                        egui::Grid::new("config").num_columns(2).spacing([16.0, 12.0]).show(ui, |ui| {
                            ui.label("Pasta padrão");
                            folder_field(ui, folder);
                            ui.end_row();
                            for (t, v) in [("Limite de download", &mut config.download_kb), ("Limite de envio", &mut config.upload_kb)] {
                                ui.label(t);
                                ui.add(egui::DragValue::new(v).range(0..=4_000_000).speed(16)
                                    .custom_formatter(|n, _| if n == 0.0 { "Sem limite".into() } else { format!("{n} KB/s") })
                                    .custom_parser(|s| s.trim().trim_end_matches("KB/s").trim().parse().ok()));
                                ui.end_row();
                            }
                            for (t, v, low) in [("Downloads ao mesmo tempo", &mut config.active_downloads, 1), ("Envios ao mesmo tempo", &mut config.active_seeds, 0)] {
                                ui.label(t);
                                ui.add(egui::DragValue::new(v).range(low..=200).speed(0.1));
                                ui.end_row();
                            }
                            ui.label("Porta");
                            ui.add(egui::DragValue::new(&mut config.port).range(1024..=65535).speed(1));
                            ui.end_row();
                        });
                        if cfg!(windows) {
                            ui.checkbox(startup, "Iniciar com o Windows, direto na bandeja");
                            ui.checkbox(&mut config.tray, "Ao fechar a janela, continuar na bandeja do sistema");
                            ui.checkbox(links, "Abrir aqui os links magnet clicados no navegador");
                            ui.checkbox(&mut config.clipboard, "Oferecer os links magnet que eu copiar (Ctrl+C)");
                        }
                        ui.checkbox(&mut config.dht, "Procurar fontes pela rede DHT");
                        ui.checkbox(&mut config.upnp, "Abrir a porta no roteador automaticamente (UPnP)");
                        ui.label(RichText::new("Clique num número para digitar, ou arraste para mudar. Porta, DHT e UPnP valem na próxima vez que o programa abrir.").color(pal(ui).dim));
                    });
                    let (ok, cancel) = footer(ui, "Salvar", None, !folder.trim().is_empty());
                    if ok {
                        config.save_path = folder.trim().into();
                        if let Err(e) = self.engine().set_config(config.clone()) {
                            self.info("Não consegui salvar", format!("{e:#}"));
                        }
                        if *startup != startup::enabled() && let Err(e) = startup::set(*startup) {
                            self.info("Não consegui mudar o início com o Windows", e.to_string());
                        }
                        if *links || magnet::enabled() {
                            match magnet::set(*links) {
                                Err(e) => self.info("Não consegui mudar os links magnet", e.to_string()),
                                Ok(()) if *links && !magnet::is_default() => {
                                    magnet::choose();
                                    self.info("Falta um passo no Windows", "O Windows ainda abre os links magnet em outro programa, e só você pode mudar isso. \
                                        Na tela de aplicativos padrão que abriu, procure por Cliente Torrent (ou por MAGNET) e escolha o Cliente Torrent.".into());
                                }
                                Ok(()) => {}
                            }
                        }
                    }
                    close = ok || cancel;
                }
                Dialog::Remove { hashes, what, delete } => {
                    title(ui, "Remover");
                    ui.label(format!("Remover {what} da lista?"));
                    ui.checkbox(delete, "Apagar também os arquivos baixados (não dá para desfazer)");
                    let (ok, cancel) = footer(ui, if *delete { "Remover e apagar" } else { "Remover" }, Some(Icon::Trash), true);
                    if ok {
                        hashes.iter().for_each(|h| self.engine().remove(h, *delete));
                        self.selected.clear();
                    }
                    close = ok || cancel;
                }
                Dialog::StartOver { hash, name } => {
                    title(ui, "Arquivos não encontrados");
                    ui.label(format!("Os arquivos de “{name}” não estão no lugar esperado. Se estão em um disco desligado, \
                        conecte-o e o download continua sozinho.\n\nBaixar tudo de novo?"));
                    let (ok, cancel) = footer(ui, "Baixar de novo", None, true);
                    if ok { self.engine().start_over(hash); }
                    close = ok || cancel;
                }
                Dialog::Info { title: t, text } => {
                    title(ui, t);
                    ScrollArea::vertical().max_height(room.y - 140.0).show(ui, |ui| ui.add(egui::Label::new(text.as_str()).selectable(true).wrap()));
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| close = button(ui, None, "Fechar", true, true, "").clicked());
                }
            }
        });
        if !close && (busy || !modal.should_close()) {
            self.dialogs.push_front(d);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_dialog(&mut self, ui: &mut Ui, torrent: &Option<Parsed>, magnet: &str, name: &str, folder: &mut String,
                  wanted: &mut [bool], start: &mut bool, room: f32) -> bool {
        let p = pal(ui);
        title(ui, name);
        let mut chosen = true;
        if let Some(t) = torrent {
            let real = || t.files.iter().enumerate().filter(|(_, f)| !f.2);
            let picked: Vec<u64> = real().filter(|(i, _)| wanted[*i]).map(|(_, f)| f.1).collect();
            chosen = !picked.is_empty();
            ui.label(RichText::new(format!("{} de {} arquivos, {}", picked.len(), real().count(), size(picked.iter().sum()))).color(p.dim));
            Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.line)).corner_radius(8).inner_margin(8).show(ui, |ui| {
                ScrollArea::vertical().max_height((room - 330.0).clamp(60.0, 300.0)).auto_shrink([false, true]).show(ui, |ui| {
                    for (i, f) in t.files.iter().enumerate().filter(|(_, f)| !f.2) {
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(size(f.1)).color(p.dim));
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    check(ui, &mut wanted[i], &f.0.display().to_string());
                                });
                            });
                        });
                    }
                });
            });
            ui.horizontal(|ui| {
                if ui.button("Marcar todos").clicked() { wanted.fill(true); }
                if ui.button("Desmarcar todos").clicked() { wanted.fill(false); }
            });
        } else {
            ui.label(RichText::new("Os arquivos aparecem na lista assim que alguma fonte responder.").color(p.dim));
        }
        ui.horizontal(|ui| {
            ui.label("Salvar em");
            folder_field(ui, folder);
        });
        ui.checkbox(start, "Começar a baixar agora");
        let (ok, cancel) = footer(ui, "Adicionar", Some(Icon::Add), chosen && !folder.trim().is_empty());
        if ok {
            let dir = PathBuf::from(folder.trim());
            let result = match torrent {
                Some(t) => self.engine().add_torrent(t, &dir, wanted, *start),
                None => self.engine().add_magnet(magnet, &dir, *start),
            };
            if let Err(e) = result {
                self.info("Não consegui adicionar", format!("{e:#}"));
            }
        }
        ok || cancel
    }

    fn import_dialog(&mut self, ui: &mut Ui, s: &mut ImportState, room: f32) -> bool {
        let p = pal(ui);
        if let Some(progress) = s.progress.clone() {
            let g = progress.lock();
            title(ui, "Importando…");
            ui.add(egui::ProgressBar::new(g.done as f32 / g.total.max(1) as f32).text(format!("{} de {}", g.done, g.total)));
            if g.finished {
                let text = summary(&g.results);
                drop(g);
                self.info("Importação", text);
                return true;
            }
            return false;
        }
        title(ui, "Continuar os torrents do uTorrent");
        ui.label(RichText::new("Os downloads continuam de onde pararam, nas mesmas pastas. A lista do uTorrent é só lida, nunca \
            alterada. Antes de continuar, cada arquivo é verificado no disco, o que pode demorar em torrents grandes.").color(p.dim));
        if !s.warning.is_empty() {
            Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.amber)).corner_radius(8).inner_margin(10).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(&s.warning);
            });
        }
        ui.horizontal(|ui| {
            ui.label("Pasta do uTorrent");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Atualizar").clicked() { s.load(); }
                if ui.button("Escolher…").clicked() && let Some(d) = rfd::FileDialog::new().pick_folder() {
                    s.folder = d.display().to_string();
                    s.load();
                }
                ui.add(TextEdit::singleline(&mut s.folder).desired_width(f32::INFINITY));
            });
        });
        ui.add_enabled_ui(!s.blocked, |ui| {
            Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.line)).corner_radius(8).inner_margin(8).show(ui, |ui| {
                let h = (room - 360.0).clamp(80.0, 320.0);
                ScrollArea::vertical().max_height(h).min_scrolled_height(h).auto_shrink(false).show_rows(ui, 42.0, s.entries.len(), |ui, range| {
                    for (e, on) in &mut s.entries[range] {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
                        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(r.min, Pos2::new(r.right() - 80.0, r.top() + 24.0))).layout(Layout::left_to_right(Align::Center)));
                        check(&mut c, on, &e.name());
                        let path = elided(ui, &e.path.display().to_string(), FontId::proportional(12.0), p.dim, r.width() - 110.0);
                        ui.painter().galley(r.min + vec2(27.0, 23.0), path, p.dim);
                        ui.painter().text(r.right_top() + vec2(-8.0, 5.0), Align2::RIGHT_TOP, if e.started { "Ativo" } else { "Parado" }, FontId::proportional(13.0), p.dim);
                    }
                });
            });
        });
        ui.checkbox(&mut s.all_paused, "Importar tudo parado (só verifica; você inicia depois)");
        let n = s.entries.iter().filter(|e| e.1).count();
        let text = match n { 0 => "Importar".into(), 1 => "Importar 1 torrent".into(), n => format!("Importar {n} torrents") };
        let (ok, cancel) = footer(ui, &text, Some(Icon::Import), n > 0 && !s.blocked);
        if ok {
            if utorrent::is_running() {
                s.load();
                return false;
            }
            let chosen: Vec<_> = s.entries.iter().filter(|e| e.1).map(|e| e.0.clone()).collect();
            let progress = Arc::new(Mutex::new(ImportProgress { total: chosen.len(), ..Default::default() }));
            s.progress = Some(progress.clone());
            let (engine, paused, ctx) = (self.engine().clone(), s.all_paused, ui.ctx().clone());
            std::thread::spawn(move || {
                for e in chosen {
                    let r = engine.import(&e, paused);
                    let mut g = progress.lock();
                    g.results.push((e.name(), r));
                    g.done += 1;
                    ctx.request_repaint();
                }
                drop(engine);
                progress.lock().finished = true;
                ctx.request_repaint();
            });
        }
        cancel
    }

    /// Fechar a janela, ícone da bandeja e saída. Devolve se o programa está encerrando.
    fn closing(&mut self, ctx: &egui::Context) -> bool {
        if tray::take_quit() {
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false)); // ao sair, salvar leva uns segundos
            let mut config = self.engine().config();
            self.quitting |= !config.tray || !tray::active();
            if !self.quitting {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if !config.tray_told {
                    tray::notice("Os downloads continuam. Clique neste ícone para abrir a janela; para encerrar, clique com o botão direito e escolha Sair.");
                    config.tray_told = true;
                    if let Err(e) = self.engine().set_config(config) {
                        crate::log(&format!("ao salvar as configurações: {e:#}"));
                    }
                }
            }
        }
        if let Some(limit) = self.hidden {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            if tray::active() {
                self.hidden = None;
            } else if Instant::now() > limit {
                self.hidden = None;
                show(ctx); // sem ícone na bandeja, a janela é o único acesso
            }
        }
        if !self.quitting && tray::take_show() {
            self.hidden = None;
            show(ctx);
        }
        self.quitting
    }

    /// Links magnet copiados em outros programas, se o usuário pediu para vigiar.
    fn copied(&mut self, ctx: &egui::Context) {
        tray::watch(self.engine().config().clipboard);
        let mut new = false;
        for text in tray::take_copied() {
            for link in magnet_lines(&text) {
                let Ok((hash, _)) = parse_magnet(link) else { continue };
                let waiting = self.dialogs.iter().any(|d| matches!(d, Dialog::Add { magnet, .. }
                    if parse_magnet(magnet).is_ok_and(|m| m.0 == hash)));
                if !waiting && !self.engine().contains(&hash) {
                    self.add_source(link);
                    new = true;
                }
            }
        }
        if new {
            self.hidden = None;
            show(ctx);
        }
    }

    /// Pedidos deixados por uma segunda abertura do programa.
    fn inbox(&mut self, ctx: &egui::Context) {
        let path = self.engine().dir.join(crate::INBOX);
        let taken = path.with_extension("lendo"); // tira da frente antes de ler, para não perder um pedido que chegue agora
        if std::fs::rename(&path, &taken).is_err() { return; }
        let Ok(text) = std::fs::read_to_string(&taken) else { return };
        let _ = std::fs::remove_file(&taken);
        self.hidden = None;
        show(ctx);
        text.lines().filter(|l| !l.trim().is_empty()).for_each(|l| self.add_source(l));
    }
}

/// Linhas de estado do menu da bandeja; as três primeiras aparecem também ao passar o mouse.
pub fn tray_status(rows: &[Row]) -> Vec<String> {
    let active = |done| rows.iter().filter(move |r| r.live.phase == Phase::Live && r.rec.done == done);
    let (down, up) = rows.iter().fold((0, 0), |s, r| (s.0 + r.live.down, s.1 + r.live.up));
    let mut lines = vec![
        format!("{} baixando, {} enviando", active(false).count(), active(true).count()),
        format!("Download: {}/s", size(down)),
        format!("Envio: {}/s", size(up)),
    ];
    for r in active(false).take(5) {
        let mut name: String = r.rec.name.chars().take(40).collect();
        if name.len() < r.rec.name.len() { name.push('…'); }
        lines.push(format!("{}  {name}", percent(r.live.have, r.live.total)));
    }
    let more = active(false).count().saturating_sub(5);
    if more > 0 { lines.push(format!("e mais {more}")); }
    lines
}

/// Só quando o texto copiado é formado por links magnet; um texto qualquer que cite um link não conta.
pub fn magnet_lines(text: &str) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.len() <= 50 && lines.iter().all(|l| l.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("magnet:?"))) { lines } else { vec![] }
}

fn show(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

/// Caixa de seleção cujo texto encurta em vez de quebrar a linha.
fn check(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
    ui.checkbox(on, text)
}

fn title(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(bold(19.0))).truncate());
    ui.add_space(2.0);
}

/// Campo de pasta com o botão de escolher.
fn folder_field(ui: &mut Ui, folder: &mut String) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui.button("Escolher…").clicked() && let Some(d) = rfd::FileDialog::new().set_directory(folder.as_str()).pick_folder() {
            *folder = d.display().to_string();
        }
        ui.add(TextEdit::singleline(folder).desired_width(f32::INFINITY));
    });
}

/// Devolve (confirmou, cancelou).
fn footer(ui: &mut Ui, ok: &str, icon: Option<Icon>, enabled: bool) -> (bool, bool) {
    ui.add_space(8.0);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 36.0), Layout::right_to_left(Align::Center), |ui| {
        let a = button(ui, icon, ok, true, enabled, "").clicked();
        let b = button(ui, None, "Cancelar", false, true, "").clicked();
        (a, b)
    }).inner
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.engine.is_none() {
            return;
        }
        if self.closing(ctx) {
            return;
        }
        self.inbox(ctx);
        self.copied(ctx);
        self.rows = self.engine().rows();
        self.rows.sort_by(|a, b| b.rec.added.cmp(&a.rec.added).then_with(|| a.rec.name.cmp(&b.rec.name)));
        let status = tray_status(&self.rows);
        if status != self.status {
            tray::status(&status);
            self.status = status;
        }
        for e in self.engine().take_events() {
            self.message = Some((e, Instant::now()));
        }
        if self.message.as_ref().is_some_and(|m| m.1.elapsed().as_secs() > 12) {
            self.message = None;
        }
        self.selected.retain(|h| self.rows.iter().any(|r| r.rec.hash == *h));
        ctx.request_repaint_after(Duration::from_millis(700));
        if ctx.input(|i| i.viewport().visible() == Some(false)) {
            return; // com a janela escondida, teclas e arquivos soltos são os do último quadro mostrado
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for path in dropped.iter().map(|f| f.path()) {
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent")) {
                self.add_source(&path.to_string_lossy());
            }
        }
        if self.dialogs.is_empty() {
            let key = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
            if key(Modifiers::COMMAND, Key::O) { self.pick_torrents(); }
            if key(Modifiers::COMMAND, Key::U) { self.paste_magnet(); }
            if !ctx.egui_wants_keyboard_input() {
                if key(Modifiers::NONE, Key::Delete) { self.ask_remove(); }
                // Ctrl+V com um magnet copiado
                let pasted = ctx.input(|i| i.events.iter().find_map(|e| match e {
                    egui::Event::Paste(t) if t.trim().to_lowercase().starts_with("magnet:") => Some(t.clone()),
                    _ => None,
                }));
                if let Some(t) = pasted { self.add_source(&t); }
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        if self.engine.is_none() {
            return;
        }
        let p = pal(ui);
        let mut counts = [0; 5];
        let query = self.search.trim().to_lowercase();
        let mut shown = vec![];
        for r in &self.rows {
            let g = describe(r, &p).0;
            counts[0] += 1;
            counts[GROUPS.iter().position(|x| x.0 == g).unwrap()] += 1;
            if (self.group == Group::All || self.group == g) && r.rec.name.to_lowercase().contains(&query) {
                shown.push(r.clone());
            }
        }
        Panel::left("lado").exact_size(224.0).resizable(false).frame(Frame::new().fill(p.side).inner_margin(14))
            .show(ui, |ui| self.sidebar(ui, &counts));
        Panel::top("acoes").show_separator_line(false).frame(Frame::new().fill(p.bg).inner_margin(Margin { left: 14, right: 14, top: 12, bottom: 6 }))
            .show(ui, |ui| self.toolbar(ui));
        if let Some((text, _)) = &self.message {
            let text = text.clone();
            Panel::bottom("aviso").frame(Frame::new().fill(p.card).inner_margin(Margin::symmetric(14, 8)))
                .show(ui, |ui| ui.add(egui::Label::new(text).truncate()));
        }
        let one = match self.chosen().as_slice() {
            [r] => Some((*r).clone()),
            _ => None,
        };
        if let Some(row) = one {
            Panel::bottom("detalhes").resizable(true).default_size(200.0).min_size(120.0)
                .frame(Frame::new().fill(p.bg).inner_margin(Margin::symmetric(14, 8)))
                .show(ui, |ui| self.details(ui, &row));
        }
        egui::CentralPanel::default().frame(Frame::new().fill(p.bg).inner_margin(Margin::symmetric(14, 6)))
            .show(ui, |ui| if shown.is_empty() { self.empty(ui) } else { self.list(ui, &shown) });
        self.dialog(&ui.ctx().clone());
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        let Some(mut engine) = self.engine.take() else { return };
        tray::remove();
        // Uma importação em andamento ainda pode estar usando o motor.
        let start = Instant::now();
        loop {
            match Arc::try_unwrap(engine) {
                Ok(e) => {
                    if let Err(e) = e.close() {
                        crate::log(&format!("ao fechar: {e:#}"));
                    }
                    tray::finished();
                    return;
                }
                Err(e) if start.elapsed().as_secs() < 60 => {
                    engine = e;
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(_) => return,
            }
        }
    }
}
