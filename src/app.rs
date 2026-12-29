//! Window state and layout.

use std::sync::Arc;
#[cfg(target_os = "macos")]
use std::time::Duration;

use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use rust_i18n::t;
use wisak::advice::{self, Advice, Rating};
use wisak::i18n::Lang;
use wisak::model::Network;
#[cfg(target_os = "macos")]
use wisak::scan;
use wisak::scan::{Radio, ScanError};
use wisak::session::{
    self, Action, BANDS, Mood, Session, SortKey, channels, confirm_detail, describe, read_aliases,
    write_aliases,
};
use wisak::vendor;
use wisak::worker::Command;

use crate::chart::{self, Item};
use crate::theme::{self, AMBER, CARD, CARD_BORDER, GREEN, MUTED, RED, SERIES};

pub struct App {
    session: Session,
    lang: Lang,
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
        let ctx = cc.egui_ctx.clone();
        let mut session = Session::new(Arc::new(move || ctx.request_repaint()), demo);
        let stored = |key| cc.storage.and_then(|s| s.get_string(key));
        session.preferred = stored("adapter").and_then(|id| u128::from_str_radix(&id, 16).ok());
        session.aliases = stored("aliases").map(|s| read_aliases(&s)).unwrap_or_default();
        App {
            session,
            lang,
            #[cfg(target_os = "macos")]
            location_allowed: false,
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        if self.session.confirm_off.is_none() {
            return;
        }
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("confirm_off")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new(t!("radio.confirm_title")).size(17.0).strong());
            ui.label(confirm_detail());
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
        match answer {
            Some(true) => self.session.confirm(),
            Some(false) => self.session.confirm_off = None,
            None => {}
        }
    }

    /// Name of the adapter in use; a menu when there is a choice.
    fn adapter_menu(&mut self, ui: &mut Ui) {
        let Some(current) = self.session.source().map(|s| s.status.clone()) else {
            return;
        };
        if self.session.sources.len() + self.session.disabled.len() < 2 {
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
                for s in &self.session.sources {
                    let text = format!("{}\n{}", s.status.name, describe(&s.status));
                    ui.selectable_value(&mut chosen, s.status.id, text);
                }
                for d in &self.session.disabled {
                    let text = format!("{}\n{}", d.name, t!("adapter.enable"));
                    let item = egui::Button::selectable(false, RichText::new(text).color(MUTED));
                    if ui.add_enabled(self.session.action != Action::Busy, item).clicked() {
                        enable = Some(d.instance.clone());
                    }
                }
            })
            .response
            .on_hover_text(t!("adapter.help"));
        if chosen != current.id {
            self.session.choose_adapter(chosen);
        }
        if let Some(instance) = enable {
            self.session.act(Command::Enable(instance));
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("WiSAK").size(22.0).strong());
            self.adapter_menu(ui);
            let on = self.session.radio_on();
            if on {
                let button = egui::Button::new(t!("radio.turn_off")).small();
                let button = ui.add_enabled(self.session.action != Action::Busy, button);
                if button.on_hover_text(t!("radio.turn_off_help")).clicked() {
                    self.session.turn_off();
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
                ui.checkbox(&mut self.session.hide_names, t!("header.hide_names"))
                    .on_hover_text(t!("header.hide_names_help"));
                let mut paused = self.session.paused;
                if ui.checkbox(&mut paused, t!("header.pause")).changed() {
                    self.session.set_paused(paused);
                }
                let button = egui::Button::new(t!("header.scan_now"));
                if ui.add_enabled(on && !self.session.scanning, button).clicked() {
                    self.session.scan_now();
                }
                let (color, text) = match self.session.last_scan {
                    _ if self.session.scanning => (GREEN, t!("header.scanning")),
                    Some(at) if on => (MUTED, t!("header.updated", secs = at.elapsed().as_secs())),
                    _ => (MUTED, "".into()),
                };
                ui.colored_label(color, text);
            });
        });
    }

    fn action_result(&self, ui: &mut Ui) {
        if self.session.action == Action::Busy {
            ui.spinner();
        } else if let Some(text) = self.session.action_failure() {
            ui.colored_label(AMBER, text);
        }
    }

    /// Explains why there is nothing to show. Returns false when all is well.
    fn problem(&mut self, ui: &mut Ui) -> bool {
        let Some((title, detail)) = self.session.problem() else { return false };
        let error = self.session.failure();
        let radio = self.session.source().map(|s| (s.status.id, s.status.radio));
        let location =
            radio.is_some_and(|r| r.1 == Radio::On) && error == Some(&ScanError::LocationDenied);
        let mut command = None;
        let idle = self.session.action != Action::Busy;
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
                for d in &self.session.disabled {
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
            self.session.act(c);
        }
        true
    }

    fn band_tabs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for band in BANDS {
                let text = RichText::new(self.session.band_label(band)).size(15.0);
                if ui.selectable_label(self.session.band == band, text).clicked() {
                    self.session.choose_band(band);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut on = self.session.motion.is_some();
                let toggle = egui::Checkbox::new(&mut on, t!("motion.toggle"));
                let toggle = ui.add_enabled(!self.session.paused, toggle);
                if toggle.on_hover_text(t!("motion.help")).changed() {
                    self.session.set_motion(on);
                }
            });
        });
    }

    /// The movement experiment in one line.
    fn motion(&mut self, ui: &mut Ui) {
        let Some(d) = &self.session.motion else { return };
        let Some((mood, text)) = self.session.motion_text() else { return };
        let mut again = false;
        card(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                chart::activity(ui, d.history());
                ui.colored_label(paint(mood), RichText::new(text).strong());
                if let Some(last) = self.session.motion_last() {
                    ui.colored_label(MUTED, last);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let button = ui.small_button(t!("motion.relearn"));
                    again = button.on_hover_text(t!("motion.relearn_help")).clicked();
                });
            });
            ui.colored_label(MUTED, self.session.motion_note());
        });
        if again {
            self.session.relearn();
        }
    }

    fn content(&mut self, ui: &mut Ui) {
        self.band_tabs(ui);
        self.motion(ui);
        let source = &self.session.sources[self.session.current];
        let color = |n: &Network| SERIES[self.session.color(n) % SERIES.len()];
        let groups = advice::groups(&source.networks);
        let mut rows = self.session.in_band(&groups);

        if rows.is_empty() {
            card(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(self.session.band_empty());
            });
            return;
        }

        let items: Vec<Item> = rows
            .iter()
            .map(|(i, _)| (&source.networks[*i], self.session.device(*i, &groups)))
            .map(|(n, device)| Item {
                network: n,
                color: color(n),
                name: self.session.name(n),
                device,
            })
            .collect();
        let target = self.session.target();
        let advice = advice::advise(&source.networks, &groups, self.session.band, target);
        let suggested = advice.better().map(|r| r.span);
        let height = (ui.available_height() * 0.42).max(200.0);
        let clicked = card(ui, |ui| {
            chart::show(ui, height, self.session.band, &items, self.session.selected, suggested)
        });
        card(ui, |ui| self.advice(ui, &advice, target, &groups));

        self.session.arrange(&mut rows, &groups);

        let mut selected = self.session.selected;
        let mut sort = self.session.sort;
        let mut filter = self.session.filter.clone();
        let mut alias = self
            .session
            .selected
            .map(|id| self.session.aliases.get(&id).cloned().unwrap_or_default());
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("table.title")).strong());
                let hint = t!("table.filter");
                ui.add(
                    egui::TextEdit::singleline(&mut filter).hint_text(hint).desired_width(220.0),
                );
                ui.add_space(12.0);
                match &mut alias {
                    _ if self.session.hide_names => {}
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
        self.session.filter = filter;
        if let (Some(id), Some(alias)) = (self.session.selected, alias) {
            if alias.is_empty() {
                self.session.aliases.remove(&id);
            } else {
                self.session.aliases.insert(id, alias);
            }
        }
        self.session.sort = sort;
        self.session.selected = clicked.unwrap_or(selected);
    }

    /// What to do, then the best three channels with the reason for each.
    fn advice(&self, ui: &mut Ui, advice: &Advice, target: Option<usize>, groups: &[usize]) {
        let networks = &self.session.sources[self.session.current].networks;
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
            let name = self.session.name(&networks[i]);
            let place = t!("advice.now", name = name, channel = now.channel);
            ui.label(place);
            crowding(ui, now);
            for (mood, text) in self.session.verdict(advice, i, groups) {
                ui.colored_label(paint(mood), text);
            }
        });
        egui::Grid::new("advice").num_columns(3).spacing([18.0, 4.0]).show(ui, |ui| {
            for r in advice.ranking.iter().take(3) {
                ui.label(t!("advice.channel", channel = channels(r)));
                crowding(ui, r);
                ui.colored_label(MUTED, self.session.reason(r));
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
                    let n = &self.session.sources[self.session.current].networks[i];
                    row.set_selected(*selected == Some(n.bssid));
                    let text = if n.missed > 0 { MUTED } else { theme::TEXT };
                    let plain = |ui: &mut Ui, s: String| {
                        ui.add(egui::Label::new(RichText::new(s).color(text)).selectable(false));
                    };
                    row.col(|ui| {
                        ui.add_space(4.0);
                        chart::swatch(ui, color(n), n.connected);
                        let mut name = self.session.name(n);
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
                    row.col(|ui| plain(ui, n.bssid_label(self.session.hide_names)));
                    row.col(|ui| {
                        let device = self.session.device(i, groups);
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

fn crowding(ui: &mut Ui, r: &Rating) {
    let (mood, text) = session::crowding(r);
    ui.colored_label(paint(mood), text);
}

fn paint(mood: Mood) -> Color32 {
    match mood {
        Mood::Good => GREEN,
        Mood::Warn => AMBER,
        Mood::Bad => RED,
        Mood::Quiet => MUTED,
    }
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
        self.session.receive();
        // Scan as soon as location is allowed instead of at the next interval.
        #[cfg(target_os = "macos")]
        {
            let allowed = scan::permission() == scan::Permission::Allowed;
            if allowed && !self.location_allowed {
                self.session.scan_now();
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
        if let Some(id) = self.session.preferred {
            storage.set_string("adapter", format!("{id:x}"));
        }
        storage.set_string("aliases", write_aliases(&self.session.aliases));
    }
}
