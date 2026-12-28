//! Window state and layout.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use rust_i18n::t;
use wisak::advice::{self, Advice, Crowding, Rating};
use wisak::channel::Band;
use wisak::model::{self, Network};
use wisak::motion::{self, Detector};
#[cfg(target_os = "macos")]
use wisak::scan;
use wisak::scan::{
    Adapter, AdapterId, AdapterStatus, DisabledAdapter, EnableError, Presence, Radio, ScanError,
};
use wisak::vendor;

use crate::chart::{self, Item};
use crate::i18n::Lang;
use crate::theme::{self, AMBER, CARD, CARD_BORDER, GREEN, MUTED, RED, SERIES};
use crate::worker::{ActionError, Command, Update, Worker};

/// Show movement at least this long, so that a short one is not missed.
const MOVING_SHOWN: Duration = Duration::from_secs(4);

const BANDS: [Band; 3] = [Band::Ghz2, Band::Ghz5, Band::Ghz6];

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Name,
    Channel,
    Width,
    Signal,
    Overlap,
    Busy,
    Generation,
    Security,
}

/// One adapter's networks, carried over between scans.
struct Source {
    status: AdapterStatus,
    error: Option<ScanError>,
    networks: Vec<Network>,
    /// Networks in the order first seen; the position in a band picks the color.
    seen: Vec<(Band, [u8; 6])>,
}

/// The adapter to use: the user's choice while it is plugged in, otherwise the
/// one in use, otherwise the newest one that is on.
fn pick(
    adapters: &[AdapterStatus],
    preferred: Option<AdapterId>,
    current: Option<AdapterId>,
) -> Option<AdapterId> {
    let present = |id: &AdapterId| adapters.iter().any(|a| a.id == *id);
    let best = || adapters.iter().rev().max_by_key(|a| (a.radio == Radio::On, a.generation));
    preferred.filter(present).or(current.filter(present)).or_else(|| best().map(|a| a.id))
}

/// Generation, 6 GHz and state of an adapter, for the menu.
fn describe(a: &AdapterStatus) -> String {
    let mut parts = Vec::new();
    if let Some(g) = a.generation {
        parts.push(g.label().into());
    }
    if a.cannot_see_6ghz() {
        parts.push(t!("adapter.no_6"));
    } else if a.six == Some(true) {
        parts.push(t!("adapter.yes_6"));
    } else if a.generation.is_some() {
        parts.push(t!("adapter.maybe_6"));
    }
    if a.radio != Radio::On {
        parts.push(t!("adapter.off"));
    }
    parts.join(" · ")
}

/// A switch the user pressed in WiSAK.
#[derive(PartialEq)]
enum Action {
    None,
    Busy,
    Failed(ActionError),
}

pub struct App {
    worker: Worker,
    lang: Lang,
    sources: Vec<Source>,
    current: usize,
    /// Adapter the user picked, kept while it is unplugged.
    preferred: Option<AdapterId>,
    disabled: Vec<DisabledAdapter>,
    /// The hardware state has been read at least once.
    detected: bool,
    action: Action,
    /// Adapter to turn off once the user confirms losing its connection.
    confirm_off: Option<AdapterId>,
    /// Failure that concerns no single adapter.
    error: Option<ScanError>,
    band: Band,
    /// Open on the band with networks, until the user picks one.
    band_chosen: bool,
    selected: Option<[u8; 6]>,
    /// Names the user gave to access points, by BSSID.
    aliases: BTreeMap<[u8; 6], String>,
    filter: String,
    sort: (SortKey, bool),
    hide_names: bool,
    paused: bool,
    /// The movement experiment, while it is switched on.
    motion: Option<Detector>,
    last_motion: Option<Instant>,
    scanning: bool,
    last_scan: Option<Instant>,
    #[cfg(target_os = "macos")]
    location_allowed: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext, demo: Option<String>) -> App {
        let lang = std::env::var("WISAK_LANG")
            .ok()
            .or_else(|| cc.storage?.get_string("lang"))
            .and_then(|c| Lang::from_code(&c))
            .unwrap_or_else(Lang::detect);
        lang.activate();
        theme::apply(&cc.egui_ctx);
        theme::set_fonts(&cc.egui_ctx, lang);
        App {
            worker: Worker::start(cc.egui_ctx.clone(), demo),
            lang,
            sources: Vec::new(),
            current: 0,
            preferred: cc
                .storage
                .and_then(|s| s.get_string("adapter"))
                .and_then(|id| u128::from_str_radix(&id, 16).ok()),
            disabled: Vec::new(),
            detected: false,
            action: Action::None,
            confirm_off: None,
            error: None,
            band: Band::Ghz2,
            band_chosen: false,
            selected: None,
            aliases: cc
                .storage
                .and_then(|s| s.get_string("aliases"))
                .map(|s| read_aliases(&s))
                .unwrap_or_default(),
            filter: String::new(),
            sort: (SortKey::Signal, false),
            hide_names: false,
            paused: false,
            motion: None,
            last_motion: None,
            scanning: false,
            last_scan: None,
            #[cfg(target_os = "macos")]
            location_allowed: false,
        }
    }

    fn receive(&mut self) {
        while let Ok(update) = self.worker.updates.try_recv() {
            match update {
                Update::Presence(result) => {
                    self.detected = true;
                    self.scanning = false;
                    match result {
                        Ok(p) => {
                            self.error = None;
                            self.hardware(p);
                        }
                        Err(e) => {
                            self.sources.clear();
                            self.disabled.clear();
                            self.error = Some(e);
                        }
                    }
                }
                Update::ScanStarted => self.scanning = true,
                Update::ScanDone(result) => {
                    // A scan with the adapter used before the last switch.
                    let current = self.sources.get(self.current).map(|s| s.status.id);
                    if let Ok(list) = &result
                        && !list.iter().any(|a| Some(a.id) == current)
                    {
                        continue;
                    }
                    self.scanning = false;
                    self.last_scan = Some(Instant::now());
                    match result {
                        Ok(adapters) => {
                            self.error = None;
                            self.adopt(adapters);
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Update::Readings(source, list) => {
                    if let Some(d) = &mut self.motion {
                        d.feed(source, &list);
                        if d.state() == motion::State::Moving {
                            self.last_motion = Some(Instant::now());
                        }
                    }
                }
                Update::Action(Ok(())) => self.action = Action::None,
                Update::Action(Err(e)) => self.action = Action::Failed(e),
            }
        }
    }

    /// Follow adapters that appeared, vanished or were switched on or off.
    fn hardware(&mut self, p: Presence) {
        let current = self.sources.get(self.current).map(|s| s.status.id);
        let mut old = std::mem::take(&mut self.sources);
        for status in p.adapters {
            let known = old.iter().position(|s| s.status.id == status.id);
            let mut s = known.map(|i| old.remove(i)).unwrap_or(Source {
                status: status.clone(),
                error: None,
                networks: Vec::new(),
                seen: Vec::new(),
            });
            if status.radio != s.status.radio {
                // Old results would look current, so start over.
                s.networks.clear();
                s.error = None;
                self.last_scan = None;
                self.relearn();
            }
            s.status = status;
            self.sources.push(s);
        }
        self.disabled = p.disabled;
        let statuses: Vec<_> = self.sources.iter().map(|s| s.status.clone()).collect();
        self.use_adapter(pick(&statuses, self.preferred, current), current);
        self.confirm_off = None;
        self.action = Action::None;
    }

    fn use_adapter(&mut self, id: Option<AdapterId>, before: Option<AdapterId>) {
        self.current = self.sources.iter().position(|s| Some(s.status.id) == id).unwrap_or(0);
        if id != before {
            self.selected = None;
            self.relearn();
            self.last_scan = None;
            self.scanning = false;
            let _ = self.worker.commands.send(Command::Select(id));
        }
    }

    fn adopt(&mut self, adapters: Vec<Adapter>) {
        for a in adapters {
            let Some(s) = self.sources.iter_mut().find(|s| s.status.id == a.id) else {
                continue;
            };
            s.error = None;
            match a.result {
                Ok(list) => model::merge(&mut s.networks, &list),
                Err(e) => s.error = Some(e),
            }
            for n in &s.networks {
                if !s.seen.contains(&(n.band, n.bssid)) {
                    s.seen.push((n.band, n.bssid));
                }
            }
        }
        if !self.band_chosen
            && let Some(s) = self.sources.get(self.current)
        {
            let connected = s.networks.iter().find(|n| n.connected).map(|n| n.band);
            let any = BANDS.into_iter().find(|b| s.networks.iter().any(|n| n.band == *b));
            if let Some(band) = connected.or(any) {
                self.band = band;
                self.band_chosen = true;
            }
        }
    }

    /// Start the movement experiment over, if it is on.
    fn relearn(&mut self) {
        self.last_motion = None;
        if let Some(d) = &mut self.motion {
            *d = Detector::default();
        }
    }

    fn set_motion(&mut self, on: bool) {
        self.motion = on.then(Detector::default);
        self.last_motion = None;
        let _ = self.worker.commands.send(Command::Motion(on));
    }

    fn act(&mut self, command: Command) {
        self.action = Action::Busy;
        let _ = self.worker.commands.send(command);
    }

    /// Turning WiFi off drops its connection, so ask first if there is one.
    fn turn_off(&mut self) {
        let status = &self.sources[self.current].status;
        if status.connected {
            self.confirm_off = Some(status.id);
        } else {
            self.act(Command::Radio(status.id, false));
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.confirm_off else { return };
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("confirm_off")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new(t!("radio.confirm_title")).size(17.0).strong());
            ui.label(t!("radio.confirm_detail"));
            ui.horizontal(|ui| {
                if ui.button(t!("radio.turn_off")).clicked() {
                    answer = Some(true);
                }
                if ui.button(t!("radio.cancel")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if modal.should_close() {
            answer = Some(false);
        }
        if let Some(yes) = answer {
            self.confirm_off = None;
            if yes {
                self.act(Command::Radio(id, false));
            }
        }
    }

    fn name(&self, n: &Network) -> String {
        let hidden = n.ssid.is_empty();
        if self.hide_names {
            let id = self.sources[self.current].seen.iter().position(|(_, b)| *b == n.bssid);
            let id = id.unwrap_or(0) + 1;
            return if hidden {
                t!("network.hidden", id = id).into_owned()
            } else {
                t!("network.masked", n = id).into_owned()
            };
        }
        match self.aliases.get(&n.bssid).map(|a| a.trim()).filter(|a| !a.is_empty()) {
            Some(alias) if hidden => alias.into(),
            Some(alias) => format!("{} · {alias}", n.ssid),
            None if hidden => {
                let id = format!("{:02x}:{:02x}", n.bssid[4], n.bssid[5]);
                t!("network.hidden", id = id).into_owned()
            }
            None => n.ssid.clone(),
        }
    }

    /// What is known about the access point: for hidden networks the network it
    /// probably belongs to, then maker and model.
    fn device(&self, i: usize, groups: &[usize]) -> String {
        let networks = &self.sources[self.current].networks;
        let n = &networks[i];
        let kin = advice::kin(networks, groups, i).map(|k| &networks[k]);
        let mut parts = Vec::new();
        if n.ssid.is_empty()
            && let Some(k) = kin
        {
            parts.push(t!("device.kin", name = self.name(k)).into_owned());
        }
        // Extra networks often have a made-up address and no details of their own.
        let maker = n.maker.as_ref().or(kin.and_then(|k| k.maker.as_ref()));
        parts.extend(maker.cloned());
        if !self.hide_names {
            parts.extend(n.model.as_ref().or(kin.and_then(|k| k.model.as_ref())).cloned());
        }
        parts.join(" · ")
    }

    /// Name of the adapter in use; a menu when there is a choice.
    fn adapter_menu(&mut self, ui: &mut Ui) {
        let Some(current) = self.sources.get(self.current).map(|s| s.status.clone()) else {
            return;
        };
        if self.sources.len() + self.disabled.len() < 2 {
            ui.colored_label(MUTED, &current.name).on_hover_text(describe(&current));
            return;
        }
        let mut chosen = current.id;
        let mut enable = None;
        egui::ComboBox::from_id_salt("adapter")
            .width(300.0)
            .truncate()
            .selected_text(&current.name)
            .show_ui(ui, |ui| {
                for s in &self.sources {
                    let text = format!("{}\n{}", s.status.name, describe(&s.status));
                    ui.selectable_value(&mut chosen, s.status.id, text);
                }
                for d in &self.disabled {
                    let text = format!("{}\n{}", d.name, t!("adapter.enable"));
                    let item = egui::Button::selectable(false, RichText::new(text).color(MUTED));
                    if ui.add_enabled(self.action != Action::Busy, item).clicked() {
                        enable = Some(d.instance.clone());
                    }
                }
            })
            .response
            .on_hover_text(t!("adapter.help"));
        if chosen != current.id {
            self.preferred = Some(chosen);
            self.action = Action::None;
            self.use_adapter(Some(chosen), Some(current.id));
        }
        if let Some(instance) = enable {
            self.act(Command::Enable(instance));
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("WiSAK").size(22.0).strong());
            self.adapter_menu(ui);
            let on = self.sources.get(self.current).is_some_and(|s| s.status.radio == Radio::On);
            if on {
                let button = egui::Button::new(t!("radio.turn_off")).small();
                let button = ui.add_enabled(self.action != Action::Busy, button);
                if button.on_hover_text(t!("radio.turn_off_help")).clicked() {
                    self.turn_off();
                }
                self.action_result(ui);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut lang = self.lang;
                egui::ComboBox::from_id_salt("lang")
                    .width(90.0)
                    .selected_text(lang.native_name())
                    .show_ui(ui, |ui| {
                        for l in Lang::ALL {
                            ui.selectable_value(&mut lang, l, l.native_name());
                        }
                    });
                if lang != self.lang {
                    self.lang = lang;
                    lang.activate();
                    theme::set_fonts(ui.ctx(), lang);
                }
                ui.checkbox(&mut self.hide_names, t!("header.hide_names"))
                    .on_hover_text(t!("header.hide_names_help"));
                if ui.checkbox(&mut self.paused, t!("header.pause")).changed() {
                    let _ = self.worker.commands.send(Command::Pause(self.paused));
                    if self.paused && self.motion.is_some() {
                        self.set_motion(false);
                    }
                }
                let button = egui::Button::new(t!("header.scan_now"));
                if ui.add_enabled(on && !self.scanning, button).clicked() {
                    let _ = self.worker.commands.send(Command::ScanNow);
                }
                let (color, text) = match self.last_scan {
                    _ if self.scanning => (GREEN, t!("header.scanning")),
                    Some(at) if on => (MUTED, t!("header.updated", secs = at.elapsed().as_secs())),
                    _ => (MUTED, "".into()),
                };
                ui.colored_label(color, text);
            });
        });
    }

    fn action_result(&self, ui: &mut Ui) {
        let text = match &self.action {
            Action::None => return,
            Action::Busy => return drop(ui.spinner()),
            Action::Failed(ActionError::Enable(EnableError::Cancelled)) => t!("action.cancelled"),
            Action::Failed(ActionError::Enable(EnableError::Failed(code))) => {
                t!("action.failed", code = code)
            }
            Action::Failed(ActionError::Radio(ScanError::Os(code))) => {
                t!("action.failed", code = code)
            }
            Action::Failed(ActionError::Radio(_)) => t!("action.failed_plain"),
        };
        ui.colored_label(AMBER, text);
    }

    /// Explains why there is nothing to show. Returns false when all is well.
    fn problem(&mut self, ui: &mut Ui) -> bool {
        let source = self.sources.get(self.current);
        let error = self.error.as_ref().or(source.and_then(|s| s.error.as_ref()));
        let radio = source.map(|s| (s.status.id, s.status.radio));
        let (title, detail) = match (error, radio) {
            (_, Some((_, Radio::Off))) => (t!("problem.radio"), t!("problem.radio_detail")),
            (_, Some((_, Radio::HardwareOff))) => {
                (t!("problem.radio"), t!("problem.switch_detail"))
            }
            // The state is about to follow; the scan just noticed it first.
            (Some(ScanError::RadioOff), _) => (t!("problem.radio"), "".into()),
            (Some(ScanError::LocationDenied), _) => (t!("problem.location"), location_detail()),
            (Some(ScanError::ServiceStopped), _) => {
                (t!("problem.service"), t!("problem.service_detail"))
            }
            (Some(ScanError::Unsupported), _) => (t!("problem.platform"), "".into()),
            (Some(ScanError::Os(code)), _) => (t!("problem.other", code = code), "".into()),
            (None, None) if !self.detected => (t!("problem.detecting"), "".into()),
            (None, None) if !self.disabled.is_empty() => {
                (t!("problem.disabled"), t!("problem.disabled_detail"))
            }
            (None, None) => (t!("problem.no_adapter"), t!("problem.no_adapter_detail")),
            (None, Some(_)) if self.last_scan.is_none() => (t!("problem.first_scan"), "".into()),
            (None, Some(_)) => return false,
        };
        let location =
            radio.is_some_and(|r| r.1 == Radio::On) && error == Some(&ScanError::LocationDenied);
        let mut command = None;
        let idle = self.action != Action::Busy;
        card(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(title).size(17.0).strong());
            if !detail.is_empty() {
                ui.label(detail);
            }
            if location {
                location_button(ui);
            }
            if let Some((id, Radio::Off)) = radio {
                let button = egui::Button::new(t!("radio.turn_on"));
                if ui.add_enabled(idle, button).clicked() {
                    command = Some(Command::Radio(id, true));
                }
            }
            if radio.is_none() && error.is_none() {
                for d in &self.disabled {
                    ui.horizontal(|ui| {
                        let button = egui::Button::new(t!("problem.enable"));
                        if ui.add_enabled(idle, button).clicked() {
                            command = Some(Command::Enable(d.instance.clone()));
                        }
                        ui.colored_label(MUTED, &d.name);
                    });
                }
            }
            if radio.is_none_or(|r| r.1 != Radio::On) {
                self.action_result(ui);
            }
        });
        if let Some(c) = command {
            self.act(c);
        }
        true
    }

    fn band_tabs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let source = &self.sources[self.current];
            for band in BANDS {
                let count = source.networks.iter().filter(|n| n.band == band).count();
                let blind = band == Band::Ghz6 && source.status.cannot_see_6ghz() && count == 0;
                let text = if blind {
                    t!("band.tab_blind", band = band.label())
                } else {
                    t!("band.tab", band = band.label(), n = count)
                };
                if ui.selectable_label(self.band == band, RichText::new(text).size(15.0)).clicked()
                {
                    self.band = band;
                    self.band_chosen = true;
                    self.selected = None;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut on = self.motion.is_some();
                let toggle = egui::Checkbox::new(&mut on, t!("motion.toggle"));
                let toggle = ui.add_enabled(!self.paused, toggle);
                if toggle.on_hover_text(t!("motion.help")).changed() {
                    self.set_motion(on);
                }
            });
        });
    }

    /// The movement experiment in one line.
    fn motion(&mut self, ui: &mut Ui) {
        let Some(d) = &self.motion else { return };
        let shown = self.last_motion.is_some_and(|t| t.elapsed() < MOVING_SHOWN);
        let (color, text) = match d.state() {
            _ if shown => (AMBER, t!("motion.moving")),
            motion::State::Moving => (AMBER, t!("motion.moving")),
            motion::State::Still => (GREEN, t!("motion.still")),
            motion::State::Learning(done) => {
                let percent = (done * 100.0) as u32;
                (MUTED, t!("motion.learning", percent = percent))
            }
            motion::State::Waiting => (MUTED, t!("motion.waiting")),
        };
        let mut again = false;
        card(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                chart::activity(ui, d.history());
                ui.colored_label(color, RichText::new(text).strong());
                if let Some(at) = self.last_motion.filter(|_| !shown) {
                    let secs = at.elapsed().as_secs();
                    ui.colored_label(
                        MUTED,
                        if secs < 60 {
                            t!("motion.last_secs", n = secs)
                        } else {
                            t!("motion.last_mins", n = secs / 60)
                        },
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let button = ui.small_button(t!("motion.relearn"));
                    again = button.on_hover_text(t!("motion.relearn_help")).clicked();
                });
            });
            let mut note = t!("motion.warning").into_owned();
            if d.source() == Some(motion::Source::Scan) {
                note = format!("{note} {}", t!("motion.slow"));
            }
            ui.colored_label(MUTED, note);
        });
        if again {
            self.relearn();
        }
    }

    fn content(&mut self, ui: &mut Ui) {
        self.band_tabs(ui);
        self.motion(ui);
        let source = &self.sources[self.current];
        let color = |n: &Network| {
            let i = {
                let mut band = source.seen.iter().filter(|(b, _)| *b == n.band);
                band.position(|(_, b)| *b == n.bssid).unwrap_or(0)
            };
            SERIES[i % SERIES.len()]
        };
        let groups = advice::groups(&source.networks);
        // (index, others overlapping it) of the networks in this band.
        let mut rows: Vec<(usize, usize)> = (0..source.networks.len())
            .filter(|i| source.networks[*i].band == self.band)
            .map(|i| (i, advice::overlaps(&source.networks, &groups, i)))
            .collect();

        if rows.is_empty() {
            card(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(match self.band {
                    Band::Ghz6 if source.status.cannot_see_6ghz() => {
                        t!("band.blind_6")
                    }
                    Band::Ghz6 => t!("band.empty_6"),
                    _ => t!("band.empty"),
                });
            });
            return;
        }

        let items: Vec<Item> = rows
            .iter()
            .map(|(i, _)| (&source.networks[*i], self.device(*i, &groups)))
            .map(|(n, device)| Item { network: n, color: color(n), name: self.name(n), device })
            .collect();
        let wanted = |n: &Network| match self.selected {
            Some(id) => n.bssid == id,
            None => n.connected,
        };
        let target = source.networks.iter().position(|n| n.band == self.band && wanted(n));
        let advice = advice::advise(&source.networks, &groups, self.band, target);
        let suggested = advice.better().map(|r| r.span);
        let height = (ui.available_height() * 0.42).max(200.0);
        let clicked =
            card(ui, |ui| chart::show(ui, height, self.band, &items, self.selected, suggested));
        card(ui, |ui| self.advice(ui, &advice, target, &groups));

        let needle = self.filter.trim().to_lowercase();
        rows.retain(|(i, _)| {
            let n = &source.networks[*i];
            needle.is_empty()
                || self.name(n).to_lowercase().contains(&needle)
                || n.bssid_label(self.hide_names).contains(&needle)
                || self.device(*i, &groups).to_lowercase().contains(&needle)
        });
        let (key, ascending) = self.sort;
        rows.sort_by(|a, b| {
            let (x, y) = (&source.networks[a.0], &source.networks[b.0]);
            let order = match key {
                SortKey::Name => self.name(x).to_lowercase().cmp(&self.name(y).to_lowercase()),
                SortKey::Channel => x.primary.cmp(&y.primary),
                SortKey::Width => x.span.width.cmp(&y.span.width),
                SortKey::Signal => x.rssi.cmp(&y.rssi),
                SortKey::Overlap => a.1.cmp(&b.1),
                SortKey::Busy => x.busy().cmp(&y.busy()),
                SortKey::Generation => x.generation.cmp(&y.generation),
                SortKey::Security => x.security.cmp(y.security),
            };
            let order = if ascending { order } else { order.reverse() };
            // A fixed second key keeps equal rows from swapping between scans.
            if order == Ordering::Equal { x.bssid.cmp(&y.bssid) } else { order }
        });

        let mut selected = self.selected;
        let mut sort = self.sort;
        let mut filter = std::mem::take(&mut self.filter);
        let mut alias = self.selected.map(|id| self.aliases.get(&id).cloned().unwrap_or_default());
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("table.title")).strong());
                let hint = t!("table.filter");
                ui.add(
                    egui::TextEdit::singleline(&mut filter).hint_text(hint).desired_width(220.0),
                );
                ui.add_space(12.0);
                match &mut alias {
                    _ if self.hide_names => {}
                    Some(alias) => {
                        ui.label(t!("alias.label")).on_hover_text(t!("alias.help"));
                        ui.add(
                            egui::TextEdit::singleline(alias)
                                .hint_text(t!("alias.hint"))
                                .char_limit(32)
                                .desired_width(220.0),
                        );
                    }
                    None => drop(ui.colored_label(MUTED, t!("alias.pick"))),
                }
            });
            self.table(ui, &rows, &groups, &color, &mut selected, &mut sort);
        });
        self.filter = filter;
        if let (Some(id), Some(alias)) = (self.selected, alias) {
            if alias.is_empty() {
                self.aliases.remove(&id);
            } else {
                self.aliases.insert(id, alias);
            }
        }
        self.sort = sort;
        self.selected = clicked.unwrap_or(selected);
    }

    /// What to do, then the best three channels with the reason for each.
    fn advice(&self, ui: &mut Ui, advice: &Advice, target: Option<usize>, groups: &[usize]) {
        let networks = &self.sources[self.current].networks;
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 5.0;
        ui.horizontal_wrapped(|ui| {
            let title = RichText::new(t!("advice.title")).strong();
            ui.label(title).on_hover_text(t!("advice.help"));
            let (Some(i), Some(now)) = (target, &advice.current) else {
                if let Some(best) = advice.better() {
                    ui.colored_label(GREEN, t!("advice.best", channel = channels(best)));
                }
                ui.colored_label(MUTED, t!("advice.pick", width = advice.width));
                return;
            };
            let name = self.name(&networks[i]);
            let place = t!("advice.now", name = name, channel = now.channel);
            ui.label(place);
            crowding(ui, now);
            match advice.better() {
                Some(best) => {
                    ui.colored_label(GREEN, t!("advice.switch", channel = channels(best)))
                }
                None => ui.colored_label(GREEN, t!("advice.stay")),
            };
            let siblings = groups.iter().filter(|g| **g == groups[i]).count() - 1;
            if siblings > 0 {
                ui.colored_label(MUTED, t!("advice.siblings", n = siblings));
            }
            if self.band == Band::Ghz2 && networks[i].span.width > 20 {
                ui.colored_label(AMBER, t!("advice.narrow"));
            }
        });
        egui::Grid::new("advice").num_columns(3).spacing([18.0, 4.0]).show(ui, |ui| {
            for r in advice.ranking.iter().take(3) {
                ui.label(t!("advice.channel", channel = channels(r)));
                crowding(ui, r);
                let mut why = match r.strongest {
                    None => t!("advice.nobody").into_owned(),
                    Some(s) => t!(
                        "advice.neighbors",
                        n = r.neighbors,
                        name = self.name(&networks[s]),
                        rssi = networks[s].rssi
                    )
                    .into_owned(),
                };
                if r.dfs {
                    why = format!("{why} · {}", t!("advice.dfs"));
                }
                ui.colored_label(MUTED, why);
                ui.end_row();
            }
        });
    }

    fn table(
        &self,
        ui: &mut Ui,
        rows: &[(usize, usize)],
        groups: &[usize],
        color: &dyn Fn(&Network) -> Color32,
        selected: &mut Option<[u8; 6]>,
        sort: &mut (SortKey, bool),
    ) {
        let columns = [
            ("table.name", None, SortKey::Name),
            ("table.channel", None, SortKey::Channel),
            ("table.width", None, SortKey::Width),
            ("table.signal", Some("table.signal_help"), SortKey::Signal),
            ("table.overlap", Some("table.overlap_help"), SortKey::Overlap),
            ("table.busy", Some("table.busy_help"), SortKey::Busy),
            ("table.generation", None, SortKey::Generation),
            ("table.security", None, SortKey::Security),
        ];
        TableBuilder::new(ui)
            .striped(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(200.0).at_least(140.0).clip(true))
            .columns(Column::auto().at_least(58.0), 7)
            .column(Column::auto().at_least(130.0))
            .column(Column::remainder().at_least(120.0).clip(true))
            .header(24.0, |mut header| {
                for (label, help, key) in columns {
                    header.col(|ui| {
                        let arrow = match *sort {
                            (k, up) if k == key => {
                                if up {
                                    " ↑"
                                } else {
                                    " ↓"
                                }
                            }
                            _ => "",
                        };
                        let text = RichText::new(format!("{}{arrow}", t!(label))).color(MUTED);
                        let mut r = ui.add(egui::Label::new(text).sense(Sense::click()));
                        if let Some(help) = help {
                            r = r.on_hover_text(t!(help));
                        }
                        if r.clicked() {
                            *sort = (key, sort.0 == key && !sort.1);
                        }
                    });
                }
                header.col(|ui| {
                    ui.colored_label(MUTED, "BSSID");
                });
                header.col(|ui| {
                    let label = ui.colored_label(MUTED, t!("table.device"));
                    label.on_hover_text(t!("table.device_help"));
                });
            })
            .body(|body| {
                body.rows(26.0, rows.len(), |mut row| {
                    let (i, overlap) = rows[row.index()];
                    let n = &self.sources[self.current].networks[i];
                    row.set_selected(*selected == Some(n.bssid));
                    let text = if n.missed > 0 { MUTED } else { theme::TEXT };
                    let plain = |ui: &mut Ui, s: String| {
                        ui.add(egui::Label::new(RichText::new(s).color(text)).selectable(false));
                    };
                    row.col(|ui| {
                        ui.add_space(4.0);
                        chart::swatch(ui, color(n), n.connected);
                        let mut name = self.name(n);
                        if n.connected {
                            name = t!("network.connected", name = name).into_owned();
                        }
                        plain(ui, name);
                    });
                    row.col(|ui| plain(ui, n.channel.map_or("?".into(), |c| c.to_string())));
                    row.col(|ui| {
                        plain(ui, format!("{} MHz", n.width_label()));
                        if n.odd {
                            ui.colored_label(AMBER, "!").on_hover_text(t!("table.odd_help"));
                        }
                    });
                    row.col(|ui| plain(ui, format!("{} dBm", n.rssi)));
                    row.col(|ui| plain(ui, overlap.to_string()));
                    row.col(|ui| plain(ui, n.busy().map_or("–".into(), |b| format!("{b}%"))));
                    row.col(|ui| plain(ui, n.generation_label().into()));
                    row.col(|ui| {
                        let weak = matches!(n.security, "Open" | "WEP");
                        let color = if weak { RED } else { text };
                        let label = RichText::new(n.security).color(color);
                        ui.add(egui::Label::new(label).selectable(false));
                    });
                    row.col(|ui| plain(ui, n.bssid_label(self.hide_names)));
                    row.col(|ui| {
                        let device = self.device(i, groups);
                        let (shown, tip) = if !device.is_empty() {
                            (device.clone(), device)
                        } else if vendor::is_local(n.bssid) {
                            ("–".into(), t!("device.local").into_owned())
                        } else {
                            ("–".into(), t!("device.unknown").into_owned())
                        };
                        let label = RichText::new(shown).color(text);
                        ui.add(egui::Label::new(label).selectable(false)).on_hover_text(tip);
                    });
                    if row.response().clicked() {
                        *selected = (*selected != Some(n.bssid)).then_some(n.bssid);
                    }
                });
            });
    }
}

#[cfg(not(target_os = "macos"))]
fn location_detail() -> std::borrow::Cow<'static, str> {
    t!("problem.location_detail")
}

#[cfg(target_os = "macos")]
fn location_detail() -> std::borrow::Cow<'static, str> {
    match scan::permission() {
        scan::Permission::NotAnApp => t!("problem.location_app"),
        _ => t!("problem.location_mac"),
    }
}

/// Opens the Settings page only; WiSAK never changes the setting itself.
#[cfg(not(target_os = "macos"))]
fn location_button(ui: &mut Ui) {
    if ui.button(t!("problem.open_settings")).clicked() {
        let _ =
            std::process::Command::new("explorer.exe").arg("ms-settings:privacy-location").spawn();
    }
}

/// macOS lets an app ask once; after that only the user can change it.
#[cfg(target_os = "macos")]
fn location_button(ui: &mut Ui) {
    // Notice the answer soon; nothing else redraws the window here.
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    match scan::permission() {
        scan::Permission::NotAsked => {
            if ui.button(t!("problem.location_ask")).clicked() {
                scan::request_location();
            }
        }
        scan::Permission::Denied => {
            if ui.button(t!("problem.location_settings")).clicked() {
                let page = "x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices";
                let _ = std::process::Command::new("open").arg(page).spawn();
            }
        }
        scan::Permission::NotAnApp | scan::Permission::Allowed => {}
    }
}

/// One "BSSID in hex, tab, name" per line.
fn write_aliases(aliases: &BTreeMap<[u8; 6], String>) -> String {
    let line = |(id, name): (&[u8; 6], &String)| {
        let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        format!("{id}\t{}\n", name.trim())
    };
    aliases.iter().map(line).collect()
}

fn read_aliases(text: &str) -> BTreeMap<[u8; 6], String> {
    let line = |l: &str| {
        let (id, name) = l.split_once('\t')?;
        let id = u64::from_str_radix(id, 16).ok()?.to_be_bytes();
        let bssid = id.last_chunk::<6>()?;
        (!name.is_empty()).then(|| (*bssid, name.to_string()))
    };
    text.lines().filter_map(line).collect()
}

/// "36", or "36 (36–48)" for a block of several channels.
fn channels(r: &Rating) -> String {
    if r.first == r.last {
        r.channel.to_string()
    } else {
        format!("{} ({}–{})", r.channel, r.first, r.last)
    }
}

fn crowding(ui: &mut Ui, r: &Rating) {
    let (color, text) = match r.crowding() {
        Crowding::Free => (GREEN, t!("crowding.free")),
        Crowding::Low => (GREEN, t!("crowding.low")),
        Crowding::Medium => (AMBER, t!("crowding.medium")),
        Crowding::High => (RED, t!("crowding.high")),
    };
    ui.colored_label(color, text);
}

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .stroke(egui::Stroke::new(1.0, CARD_BORDER))
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, add)
        .inner
}

impl eframe::App for App {
    /// Also runs while the window is minimized, when `ui` does not.
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive();
        // Scan as soon as location is allowed instead of at the next interval.
        #[cfg(target_os = "macos")]
        {
            let allowed = scan::permission() == scan::Permission::Allowed;
            if allowed && !self.location_allowed {
                let _ = self.worker.commands.send(Command::ScanNow);
            }
            self.location_allowed = allowed;
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        // Keeps "updated N s ago" counting.
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        let frame = egui::Frame::new().fill(theme::BG).inner_margin(14);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            self.header(ui);
            if !self.problem(ui) {
                self.content(ui);
            }
        });
        self.confirm_dialog(ui.ctx());
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string("lang", self.lang.code().into());
        if let Some(id) = self.preferred {
            storage.set_string("adapter", format!("{id:x}"));
        }
        storage.set_string("aliases", write_aliases(&self.aliases));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisak::ie::Generation;

    fn adapter(id: AdapterId, generation: Generation, radio: Radio) -> AdapterStatus {
        let name = String::new();
        AdapterStatus { id, name, generation: Some(generation), six: None, radio, connected: false }
    }

    #[test]
    fn aliases_survive_a_restart() {
        let aliases = BTreeMap::from([
            ([2, 0, 0, 0, 0, 1], "客廳路由器".to_string()),
            ([0xfe, 0, 0, 0, 0, 2], "Camera 2".to_string()),
        ]);
        assert_eq!(read_aliases(&write_aliases(&aliases)), aliases);
        assert!(read_aliases("nonsense\nzz\tname\n020000000001\t").is_empty());
    }

    #[test]
    fn picks_an_adapter() {
        let old = adapter(1, Generation::Wifi5, Radio::On);
        let new = adapter(2, Generation::Wifi7, Radio::On);
        let both = [old.clone(), new];
        assert_eq!(pick(&both, None, None), Some(2));
        // Plugging in a newer one does not switch away from the one in use.
        assert_eq!(pick(&both, None, Some(1)), Some(1));
        // The user's choice wins, also when it comes back after unplugging.
        assert_eq!(pick(&both, Some(2), Some(1)), Some(2));
        assert_eq!(pick(&both[..1], Some(2), Some(2)), Some(1));
        // One that is on beats a newer one that is off.
        assert_eq!(pick(&[old, adapter(2, Generation::Wifi7, Radio::Off)], None, None), Some(1));
        assert_eq!(pick(&[], Some(2), Some(1)), None);
    }
}
