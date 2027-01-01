//! The window: a list with one line per program. Every line keeps its height and its places,
//! whatever happens in it.
use crate::catalog::{self, newer, Error, Source, Tool};
use crate::local::{self, Installed, Problem};
use crate::palette::{self, Mode};
use crate::settings::{self, t, Settings};
use crate::theme::*;
use crate::work::{Kind, State, Work};
use crate::{fit, motion, theme, Start};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Id, Rect, RichText, Sense, Ui};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

pub const NAME: &str = "WikiHub";
const ROW: f32 = 66.0;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    All,
    Installed,
    Updates,
}

/// A question that has to be answered first, or something to read.
enum Dialog {
    /// These programs are open and will be closed.
    Close(Vec<Tool>, Vec<String>),
    Remove(Tool),
    Notes(Tool),
}

/// What is installed, and what GitHub has.
type Answer = (Vec<Installed>, Option<Result<(Vec<Tool>, Source), (Error, Source)>>);

struct App {
    settings: Settings,
    source: Option<Source>,
    tools: Vec<Tool>,
    installed: Vec<Installed>,
    icons: HashMap<String, Option<egui::TextureHandle>>,
    asking: Option<Receiver<Answer>>,
    error: Option<Error>,
    work: Work,
    tab: Tab,
    dialog: Option<Dialog>,
    guard: fit::Guard,
    start: Start,
    /// Frames since everything was ready, for a picture.
    still: u32,
}

pub fn run(start: Start) {
    let (pos, size) = fit::start();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../packaging/wikihub.png")).unwrap_or_default();
    let viewport = egui::ViewportBuilder::default().with_title(NAME).with_position(pos).with_inner_size(size).with_min_inner_size([560.0, 360.0]).with_icon(icon);
    let opts = eframe::NativeOptions { viewport, ..Default::default() };
    let _ = eframe::run_native(NAME, opts, Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, start)))));
}

fn fonts(ctx: &egui::Context) {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let mut f = egui::FontDefinitions::default();
    let bold = egui::FontFamily::Name("bold".into());
    f.families.insert(bold.clone(), f.families[&egui::FontFamily::Proportional].clone());
    for (file, fam) in [("segoeui.ttf", egui::FontFamily::Proportional), ("seguisb.ttf", bold)] {
        if let Ok(b) = std::fs::read(format!("{dir}\\Fonts\\{file}")) {
            f.font_data.insert(file.into(), Arc::new(egui::FontData::from_owned(b)));
            f.families.entry(fam).or_default().insert(0, file.into());
        }
    }
    ctx.set_fonts(f);
}

fn bold(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("bold".into()))
}

fn mb(bytes: u64) -> String {
    let s = format!("{:.1} MB", bytes as f64 / 1e6);
    if t("d", "e") == "d" { s.replace('.', ",") } else { s }
}

fn day(d: &str) -> String {
    match d.split('-').collect::<Vec<_>>()[..] {
        [y, m, d] if t("d", "e") == "d" => format!("{d}.{m}.{y}"),
        _ => d.to_string(),
    }
}

fn net_text(e: &Error) -> String {
    match e {
        Error::Offline => t("Keine Verbindung zu GitHub. Ist das Internet erreichbar?", "No connection to GitHub. Is the internet reachable?").into(),
        Error::Limit => t("GitHub nimmt gerade keine weiteren Anfragen an. In einer Stunde geht es wieder, mit Anmeldung (gh auth login) sofort.", "GitHub takes no more requests now. It works again in an hour, or at once when signed in (gh auth login).").into(),
        Error::SignIn => t("Die Anmeldung bei GitHub ist abgelaufen. In einem Terminal: gh auth login", "The sign-in to GitHub has expired. In a terminal: gh auth login").into(),
        Error::Missing => t("Auf GitHub nicht gefunden.", "Not found on GitHub.").into(),
        Error::Other(s) => s.clone(),
    }
}

fn problem_text(p: &Problem) -> String {
    match p {
        Problem::Net(e) => net_text(e),
        Problem::NoChecksum => t("GitHub nennt keine Prüfsumme. Nicht installiert.", "GitHub lists no checksum. Not installed.").into(),
        Problem::Damaged => t("Der Download ist beschädigt und wurde verworfen.", "The download is damaged and was discarded.").into(),
        Problem::Broken => t("Der Download brach mehrmals ab. Versuche es später nochmal.", "The download broke off several times. Try again later.").into(),
        Problem::Stopped => String::new(),
        Problem::Open => t("Das Programm ist noch offen. Schließe es, dann nochmal.", "The program is still open. Close it, then try again.").into(),
        Problem::Setup(5 | 8 | 1) => t("Das Setup hat abgebrochen. Ist das Programm noch offen?", "The setup gave up. Is the program still open?").into(),
        Problem::Setup(c) => format!("{} {c}", t("Das Setup endete mit Fehler", "The setup ended with error")),
        Problem::NotThere => t("Das Setup lief, aber Windows zeigt die neue Version nicht.", "The setup ran, but Windows does not show the new version.").into(),
        Problem::Other(s) => s.clone(),
    }
}

impl App {
    fn new(ctx: &egui::Context, start: Start) -> App {
        fonts(ctx);
        let mut s = settings::load();
        if let Some(m) = &start.mode {
            s.mode = m.clone();
        }
        if let Some(l) = &start.look {
            s.colors = l.clone();
        }
        settings::speak(s.german);
        theme::choose(ctx, Mode::from_id(&s.mode), &s.colors);
        let tab = match start.tab.as_deref() {
            Some("installed") => Tab::Installed,
            Some("updates") => Tab::Updates,
            _ => Tab::All,
        };
        let on = s.watch;
        std::thread::spawn(move || crate::watch::set(on));
        let mut app = App {
            settings: s,
            source: None,
            tools: settings::last_list(),
            installed: Vec::new(),
            icons: HashMap::new(),
            asking: None,
            error: None,
            work: Work::default(),
            tab,
            dialog: None,
            guard: fit::Guard::default(),
            start,
            still: 0,
        };
        app.ask(ctx);
        app
    }

    /// Asks GitHub in the background.
    fn ask(&mut self, ctx: &egui::Context) {
        if self.asking.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let installed = local::all();
            // The installed ones are there at once; GitHub takes a moment.
            let _ = tx.send((installed.clone(), None));
            ctx.request_repaint();
            let source = Source::github();
            let _ = tx.send((installed, Some(match catalog::load(&source) {
                Ok(l) => Ok((l, source)),
                Err(e) => Err((e, source)),
            })));
            ctx.request_repaint();
        });
        self.asking = Some(rx);
    }

    fn here(&mut self, installed: Vec<Installed>) {
        if self.installed != installed {
            self.installed = installed;
            self.icons.clear();
        }
    }

    fn version(&self, tool: &Tool) -> Option<String> {
        let listed = local::find(&self.installed, &tool.name).map(|i| i.version.clone());
        // Without a setup, WikiHub itself is there all the same.
        listed.or_else(|| (tool.name == NAME).then(|| env!("CARGO_PKG_VERSION").to_string()))
    }

    fn outdated(&self, tool: &Tool) -> bool {
        self.version(tool).is_some_and(|v| newer(&tool.version, &v))
    }

    fn add(&self, ctx: &egui::Context, tool: &Tool, kind: Kind) {
        if let Some(s) = &self.source {
            let ctx = ctx.clone();
            self.work.add(s, tool.clone(), kind, move || ctx.request_repaint());
        }
    }

    /// Installs these, and asks first when one of them is open. WikiHub itself comes last,
    /// because its setup closes this window.
    fn install(&mut self, ctx: &egui::Context, mut tools: Vec<Tool>) {
        tools.sort_by_key(|t| t.name == NAME);
        let run = local::running();
        let open: Vec<String> = tools.iter().filter(|t| t.name != NAME && local::is_running(&run, &local::file_of(&self.installed, &t.name))).map(|t| t.name.clone()).collect();
        if open.is_empty() {
            tools.iter().for_each(|t| self.add(ctx, t, Kind::Install));
        } else {
            self.dialog = Some(Dialog::Close(tools, open));
        }
    }

    fn take_answers(&mut self, ctx: &egui::Context) {
        while let Some((installed, a)) = self.asking.as_ref().and_then(|r| r.try_recv().ok()) {
            if !self.work.busy() {
                self.here(installed);
            }
            let Some(a) = a else { continue };
            self.asking = None;
            match a {
                Ok((l, s)) => {
                    settings::keep_list(&l);
                    self.tools = l;
                    self.error = None;
                    self.source = Some(s);
                    self.begin(ctx);
                }
                Err((e, s)) => {
                    self.error = Some(e);
                    self.source = Some(s);
                }
            }
        }
        if self.work.leaving() {
            // The setup replaces this program and opens the new one.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if let Some(i) = self.work.take_installed() {
            self.here(i);
        }
    }

    /// Does what the command line asked for.
    fn begin(&mut self, ctx: &egui::Context) {
        let run = local::running();
        for t in self.tools.clone() {
            let asked = self.start.install.iter().any(|n| n.eq_ignore_ascii_case(&t.name));
            let old = self.start.update_all && self.outdated(&t) && t.name != NAME && !local::is_running(&run, &local::file_of(&self.installed, &t.name));
            if asked || old {
                self.add(ctx, &t, Kind::Install);
            } else if self.start.remove.iter().any(|n| n.eq_ignore_ascii_case(&t.name)) {
                self.add(ctx, &t, Kind::Remove);
            }
        }
        self.start.install.clear();
        self.start.remove.clear();
        self.start.update_all = false;
        if let Some(n) = self.start.notes.take() {
            self.dialog = self.tools.iter().find(|t| t.name.eq_ignore_ascii_case(&n)).cloned().map(Dialog::Notes);
        }
    }

    fn header(&mut self, ctx: &egui::Context) {
        let old: Vec<Tool> = self.tools.iter().filter(|t| self.outdated(t)).cloned().collect();
        egui::TopBottomPanel::top("header").frame(egui::Frame::new().fill(panel()).inner_margin(egui::Margin { left: 20, right: 20, top: 14, bottom: 0 })).show_separator_line(true).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.set_height(40.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(NAME).font(bold(19.0)).color(text()));
                    let n = old.len();
                    let line = if self.tools.is_empty() && self.asking.is_some() {
                        t("Programme werden gesucht …", "Looking for programs …").to_string()
                    } else if n == 0 && self.error.is_none() {
                        t("Alles ist aktuell", "Everything is up to date").to_string()
                    } else if n == 1 {
                        t("1 Update ist da", "1 update is there").to_string()
                    } else if n > 1 {
                        format!("{n} {}", t("Updates sind da", "updates are there"))
                    } else {
                        t("Liste vom letzten Mal", "List from last time").to_string()
                    };
                    ui.label(RichText::new(line).color(muted()));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.menu(ui);
                    let asking = self.asking.is_some();
                    let (rect, r) = ui.allocate_exact_size(vec2(112.0, H + 4.0), Sense::hover());
                    let _ = r;
                    let b = ui.put(rect, |ui: &mut Ui| ui.add_enabled(!asking, egui::Button::new(if asking { t("Prüft …", "Checking …") } else { t("Neu prüfen", "Check again") }).min_size(rect.size())));
                    if b.on_hover_text(t("Auf GitHub nach neuen Versionen sehen (F5)", "Look for new versions on GitHub (F5)")).clicked() {
                        self.ask(ctx);
                    }
                    let can = !old.is_empty() && self.source.is_some() && old.iter().any(|t| self.work.state(&t.name).is_none_or(|s| matches!(s, State::Failed(_))));
                    if primary_button(ui, can, t("Alle aktualisieren", "Update all")).on_hover_text(t("Lädt und installiert alle Updates nacheinander", "Loads and installs all updates one after the other")).clicked() {
                        self.install(ctx, old.clone());
                    }
                });
            });
            ui.add_space(6.0);
            self.tabs(ui, old.len());
        });
    }

    fn tabs(&mut self, ui: &mut Ui, updates: usize) {
        let here = self.tools.iter().filter(|t| self.version(t).is_some()).count();
        let all = [(Tab::All, t("Alle", "All"), self.tools.len()), (Tab::Installed, t("Installiert", "Installed"), here), (Tab::Updates, t("Updates", "Updates"), updates)];
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        const W: f32 = 118.0;
        for (i, (tab, name, n)) in all.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(bar.left() + i as f32 * W, bar.top()), vec2(W, 32.0));
            let resp = ui.interact(r, Id::new(("tab", i)), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
            let on = self.tab == tab;
            let c = if on || resp.hovered() || resp.has_focus() { text() } else { muted() };
            ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("{name}  {n}"), if on { bold(13.0) } else { FontId::proportional(13.0) }, c);
            if resp.clicked() {
                self.tab = tab;
            }
        }
        let at = [Tab::All, Tab::Installed, Tab::Updates].iter().position(|t| *t == self.tab).unwrap_or(0) as f32;
        let x = bar.left() + W * motion::glide(ui.ctx(), Id::new("tab-mark"), at, 3.0);
        ui.painter().rect_filled(Rect::from_min_size(pos2(x + 14.0, bar.bottom() - 3.0), vec2(W - 28.0, 3.0)), 1.5, accent());
    }

    fn menu(&mut self, ui: &mut Ui) {
        let before = self.settings.clone();
        let r = ui.menu_button(t("Menü", "Menu"), |ui| {
            ui.set_min_width(250.0);
            ui.label(RichText::new(t("Aussehen", "Appearance")).color(muted()));
            ui.horizontal(|ui| {
                for (m, name) in [("light", t("Hell", "Light")), ("dark", t("Dunkel", "Dark")), ("system", t("Wie Windows", "Like Windows"))] {
                    ui.radio_value(&mut self.settings.mode, m.into(), name);
                }
            });
            ui.add_space(4.0);
            let half = palette::ALL.len().div_ceil(2);
            egui::Grid::new("colours").num_columns(2).spacing([14.0, 5.0]).show(ui, |ui| {
                for i in 0..half {
                    for p in [i, i + half].iter().filter_map(|i| palette::ALL.get(*i)) {
                        ui.radio_value(&mut self.settings.colors, p.id.into(), p.name);
                    }
                    ui.end_row();
                }
            });
            ui.separator();
            ui.label(RichText::new(t("Sprache", "Language")).color(muted()));
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.settings.german, true, "Deutsch");
                ui.radio_value(&mut self.settings.german, false, "English");
            });
            ui.separator();
            ui.checkbox(&mut self.settings.watch, t("Im Hintergrund nach Updates sehen", "Look for updates in the background"))
                .on_hover_text(t("Startet mit Windows und meldet neue Versionen. Installiert nichts von selbst. Die anderen Programme suchen dann nicht mehr einzeln.", "Starts with Windows and tells about new versions. Installs nothing by itself. The other programs then stop looking on their own."));
            ui.separator();
            let signed = self.source.as_ref().is_some_and(Source::signed_in);
            ui.label(RichText::new(if signed { t("Bei GitHub angemeldet (gh)", "Signed in to GitHub (gh)") } else { t("Ohne Anmeldung: nur öffentliche Programme", "Not signed in: public programs only") }).color(muted()));
            ui.label(RichText::new(format!("{NAME} {}", env!("CARGO_PKG_VERSION"))).color(muted()));
        });
        r.response.on_hover_text(t("Aussehen und Sprache", "Appearance and language"));
        if self.settings != before {
            settings::speak(self.settings.german);
            theme::choose(ui.ctx(), Mode::from_id(&self.settings.mode), &self.settings.colors);
            settings::save(&self.settings);
            if self.settings.watch != before.watch {
                let on = self.settings.watch;
                std::thread::spawn(move || crate::watch::set(on));
            }
        }
    }

    fn icon(&mut self, ui: &Ui, tool: &Tool, r: Rect) {
        let tex = self.icons.entry(tool.name.clone()).or_insert_with(|| {
            let px = local::icon(local::find(&self.installed, &tool.name)?.exe.as_ref()?)?;
            Some(ui.ctx().load_texture(&tool.name, egui::ColorImage::from_rgba_unmultiplied([local::ICON; 2], &px), egui::TextureOptions::LINEAR))
        });
        if let Some(tex) = tex {
            ui.painter().image(tex.id(), r.shrink(2.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        } else {
            // Not installed: the first letter in a calm tile.
            ui.painter().rect_filled(r, 8.0, accent().gamma_multiply(0.16));
            let first: String = tool.name.chars().take(1).collect();
            ui.painter().text(r.center(), Align2::CENTER_CENTER, first, bold(18.0), chosen_text());
        }
    }

    fn row(&mut self, ui: &mut Ui, tool: &Tool) {
        let ctx = ui.ctx().clone();
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
        if !ui.is_rect_visible(r) {
            return;
        }
        ui.painter().rect(r, 6.0, card(), egui::Stroke::new(1.0_f32, border()), egui::StrokeKind::Inside);
        self.icon(ui, tool, Rect::from_center_size(pos2(r.left() + 34.0, r.center().y), vec2(38.0, 38.0)));
        let have = self.version(tool);
        let old = self.outdated(tool);
        let state = self.work.state(&tool.name);
        let (left, right) = (r.left() + 66.0, r.right() - 14.0);
        let middle = right - 272.0;

        // Name, versions, and below what it does or what went wrong.
        let p = ui.painter_at(Rect::from_x_y_ranges(left..=middle - 10.0, r.y_range()));
        let name = p.text(pos2(left, r.top() + 23.0), Align2::LEFT_CENTER, &tool.name, bold(15.0), text());
        let (version, color) = match &have {
            Some(v) if old => (format!("{v}  ›  {}", tool.version), chosen_text()),
            Some(v) => (v.clone(), muted()),
            None => (tool.version.clone(), muted()),
        };
        p.text(pos2(name.right() + 12.0, r.top() + 23.5), Align2::LEFT_CENTER, version, FontId::proportional(13.0), color);
        let failed = match &state {
            Some(State::Failed(e)) => Some(problem_text(e)),
            _ => None,
        };
        let (below, color) = failed.as_ref().map_or((tool.about.as_str(), muted()), |f| (f.as_str(), red()));
        let mut job = egui::text::LayoutJob::simple_singleline(below.into(), FontId::proportional(12.5), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(middle - 10.0 - left);
        let g = ui.fonts(|f| f.layout_job(job));
        let cut = g.elided;
        let line = Rect::from_min_size(pos2(left, r.top() + 36.0), g.size());
        p.galley(line.min, g, color);
        if cut {
            ui.interact(line, Id::new(("about", &tool.name)), Sense::hover()).on_hover_text(below);
        }

        let side = Rect::from_min_max(pos2(middle, r.center().y - 15.0), pos2(right, r.center().y + 15.0));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(side).layout(egui::Layout::right_to_left(egui::Align::Center)).id_salt(&tool.name));
        let ui = &mut ui;
        match state {
            Some(s @ (State::Waiting | State::Loading | State::Installing | State::Removing)) => self.progress(ui, tool, &s),
            _ => {
                self.more(ui, tool, have.is_some());
                if (have.is_none() || old) && self.source.is_some() {
                    let what = if old { t("Aktualisieren", "Update") } else { t("Installieren", "Install") };
                    if primary_button(ui, true, what).on_hover_text(format!("{} ({})", tool.setup.file, mb(tool.setup.size))).clicked() {
                        self.work.forget(&tool.name);
                        self.install(&ctx, vec![tool.clone()]);
                    }
                }
                if let Some(i) = local::find(&self.installed, &tool.name).filter(|i| i.exe.is_some() && tool.name != NAME) {
                    if ui.add(egui::Button::new(t("Starten", "Start")).min_size(vec2(84.0, H))).clicked() {
                        if let Err(e) = local::start(i) {
                            self.error = Some(Error::Other(e));
                        }
                    }
                }
            }
        }
    }

    fn progress(&self, ui: &mut Ui, tool: &Tool, s: &State) {
        let stop = matches!(s, State::Waiting | State::Loading);
        if ui.add_enabled(stop, egui::Button::new(t("Abbrechen", "Cancel")).min_size(vec2(84.0, H))).clicked() {
            self.work.cancel(&tool.name);
        }
        let (r, _) = ui.allocate_exact_size(vec2(172.0, 30.0), Sense::hover());
        let (share, what) = match s {
            State::Waiting => (0.0, t("Wartet", "Waiting").to_string()),
            State::Loading => (self.work.loaded() as f32 / tool.setup.size.max(1) as f32, format!("{}  {}", t("Lädt", "Loading"), mb(tool.setup.size))),
            State::Installing => (1.0, t("Wird installiert …", "Installing …").to_string()),
            _ => (1.0, t("Wird entfernt …", "Removing …").to_string()),
        };
        ui.painter().text(pos2(r.left(), r.top() + 8.0), Align2::LEFT_CENTER, what, FontId::proportional(12.5), muted());
        let bar = Rect::from_min_size(pos2(r.left(), r.bottom() - 8.0), vec2(r.width() - 6.0, 5.0));
        ui.painter().rect_filled(bar, 2.5, border());
        ui.painter().rect_filled(bar.with_max_x(bar.left() + bar.width() * share.clamp(0.0, 1.0)), 2.5, accent());
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }

    fn more(&mut self, ui: &mut Ui, tool: &Tool, have: bool) {
        let r = ui.menu_button("       ", |ui| {
            ui.set_min_width(170.0);
            if ui.button(t("Was ist neu", "What is new")).clicked() {
                self.dialog = Some(Dialog::Notes(tool.clone()));
                ui.close_menu();
            }
            if ui.button(t("Seite auf GitHub", "Page on GitHub")).clicked() {
                local::show(&tool.page);
                ui.close_menu();
            }
            let listed = local::find(&self.installed, &tool.name).cloned();
            if ui.add_enabled(listed.is_some(), egui::Button::new(t("Ordner zeigen", "Show folder"))).clicked() {
                if let Some(i) = listed {
                    local::show(&i.dir.to_string_lossy());
                }
                ui.close_menu();
            }
            if tool.name != NAME {
                ui.separator();
                if ui.add_enabled(have, egui::Button::new(t("Entfernen …", "Remove …"))).clicked() {
                    self.dialog = Some(Dialog::Remove(tool.clone()));
                    ui.close_menu();
                }
            }
        });
        let c = r.response.rect.center();
        for x in [-5.0, 0.0, 5.0] {
            ui.painter().circle_filled(c + vec2(x, 0.0), 1.6, text());
        }
        r.response.on_hover_text(t("Mehr", "More"));
    }

    fn list(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(bg()).inner_margin(egui::Margin { left: 20, right: 6, top: 0, bottom: 0 })).show(ctx, |ui| {
            let tools: Vec<Tool> = self
                .tools
                .iter()
                .filter(|t| match self.tab {
                    Tab::All => true,
                    Tab::Installed => self.version(t).is_some(),
                    Tab::Updates => self.outdated(t) || self.work.state(&t.name).is_some(),
                })
                .cloned()
                .collect();
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.set_max_width(ui.available_width() - 6.0);
                ui.add_space(14.0);
                if let Some(e) = &self.error {
                    egui::Frame::new().fill(card()).stroke(egui::Stroke::new(1.0_f32, red())).corner_radius(6).inner_margin(12).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(net_text(e)).color(red()));
                    });
                    ui.add_space(4.0);
                }
                if self.source.as_ref().is_some_and(|s| !s.signed_in()) && self.error.is_none() {
                    ui.label(RichText::new(t("Du siehst nur öffentliche Programme. Für die privaten einmal anmelden: in einem Terminal „gh auth login“, dann „Neu prüfen“.", "You see public programs only. For the private ones sign in once: “gh auth login” in a terminal, then “Check again”.")).color(muted()));
                    ui.add_space(4.0);
                }
                for tool in &tools {
                    self.row(ui, tool);
                    ui.add_space(2.0);
                }
                if tools.is_empty() && self.asking.is_none() && self.error.is_none() {
                    ui.add_space(60.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(if self.tab == Tab::Updates { t("Alles ist aktuell.", "Everything is up to date.") } else { t("Noch nichts da.", "Nothing here yet.") }).size(15.0).color(muted()));
                    });
                }
                ui.add_space(14.0);
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(d) = self.dialog.take() else { return };
        let mut keep = true;
        let mut yes = false;
        let out = egui::Modal::new(Id::new("dialog")).frame(egui::Frame::window(&ctx.style()).fill(panel()).inner_margin(20)).show(ctx, |ui| {
            ui.multiply_opacity(motion::opened(ctx, Id::new("dialog-open")));
            ui.set_width(460.0);
            let (title, main) = match &d {
                Dialog::Close(..) => (t("Programme schließen?", "Close programs?").to_string(), Some(t("Schließen und aktualisieren", "Close and update"))),
                Dialog::Remove(tool) => (format!("{} {}", tool.name, t("entfernen?", "– remove?")), Some(t("Entfernen", "Remove"))),
                Dialog::Notes(tool) => (format!("{} {}", tool.name, tool.version), None),
            };
            ui.label(RichText::new(title).font(bold(16.0)).color(text()));
            ui.add_space(6.0);
            match &d {
                Dialog::Close(_, open) => {
                    ui.label(t("Diese Programme sind offen und werden für das Update geschlossen. Speichere dort vorher deine Arbeit:", "These programs are open and will be closed for the update. Save your work there first:"));
                    ui.add_space(4.0);
                    ui.label(RichText::new(open.join(", ")).font(bold(13.0)));
                    ui.add_space(4.0);
                    ui.label(RichText::new(t("Danach öffnet WikiHub sie wieder.", "WikiHub opens them again afterwards.")).color(muted()));
                }
                Dialog::Remove(_) => {
                    ui.label(t("Das Programm wird geschlossen und von diesem Computer entfernt. Du kannst es hier jederzeit neu installieren.", "The program is closed and removed from this computer. You can install it here again at any time."));
                }
                Dialog::Notes(tool) => {
                    ui.label(RichText::new(day(&tool.date)).color(muted()));
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical().max_height(330.0).auto_shrink([false, true]).show(ui, |ui| notes(ui, &tool.notes));
                }
            }
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                if let Some(m) = main {
                    yes = primary_button(ui, true, m).clicked();
                }
                let no = if main.is_some() { t("Abbrechen", "Cancel") } else { t("Schließen", "Close") };
                if ui.add(egui::Button::new(no).min_size(vec2(96.0, H))).clicked() {
                    keep = false;
                }
            });
        });
        if yes {
            match d {
                Dialog::Close(tools, _) => tools.iter().for_each(|t| self.add(ctx, t, Kind::Install)),
                Dialog::Remove(tool) => self.add(ctx, &tool, Kind::Remove),
                Dialog::Notes(_) => {}
            }
        } else if keep && !out.should_close() {
            self.dialog = Some(d);
        }
    }

    /// A picture of the window once everything is quiet, then the end.
    fn picture(&mut self, ctx: &egui::Context) {
        let quiet = self.asking.is_none() && !self.work.busy();
        if self.start.shot.is_none() {
            if self.start.quit && quiet {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        ctx.request_repaint();
        if quiet {
            self.still += 1;
        }
        if self.still == 40 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        let shot = ctx.input(|i| i.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
        if let Some((img, path)) = shot.and_then(|img| Some((img, self.start.shot.take()?))) {
            // Width, height, then the points; the picture tool makes a PNG of it.
            let mut raw = format!("P6\n{} {}\n255\n", img.width(), img.height()).into_bytes();
            raw.extend(img.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]));
            let _ = std::fs::write(path, raw);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

/// The text of a release: headings, points and the rest, without marks.
fn notes(ui: &mut Ui, s: &str) {
    for line in s.lines() {
        let plain = line.replace("**", "").replace('`', "");
        let l = plain.trim_start();
        if l.starts_with("![") {
            continue; // pictures are on the page of the release
        }
        if l.is_empty() {
            ui.add_space(4.0);
        } else if let Some(h) = l.strip_prefix('#') {
            ui.label(RichText::new(h.trim_start_matches('#').trim()).font(bold(14.0)));
        } else if let Some(p) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
            ui.horizontal_top(|ui| {
                ui.label("•");
                ui.add(egui::Label::new(p.replace('*', "")).wrap());
            });
        } else {
            ui.add(egui::Label::new(l.replace('*', "")).wrap());
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Ok(raw_window_handle::RawWindowHandle::Win32(h)) = raw_window_handle::HasWindowHandle::window_handle(frame).map(|h| h.as_raw()) {
            self.guard.check(h.hwnd.get());
        }
        let size = ctx.input(|i| i.screen_rect.size()) * ctx.zoom_factor();
        let zoom = fit::zoom_for([size.x, size.y]);
        if (ctx.zoom_factor() - zoom).abs() > 0.01 {
            ctx.set_zoom_factor(zoom);
        }
        theme::follow(ctx, Mode::from_id(&self.settings.mode), &self.settings.colors);
        self.take_answers(ctx);
        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.ask(ctx);
        }
        self.header(ctx);
        self.list(ctx);
        self.dialogs(ctx);
        self.picture(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_went_wrong() {
        for p in [Problem::Open, Problem::Broken, Problem::NoChecksum, Problem::Damaged, Problem::Setup(5), Problem::Setup(2), Problem::NotThere, Problem::Net(Error::Offline), Problem::Net(Error::Limit)] {
            for german in [false, true] {
                settings::speak(german);
                assert!(problem_text(&p).len() > 15);
            }
        }
    }
}
