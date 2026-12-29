//! What keys, clicks and touches do.

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use rust_i18n::t;
use wisak::channel::Band;
use wisak::i18n::Lang;
use wisak::scan::Radio;
use wisak::session::{BANDS, Session, SortKey, describe};
use wisak::worker::Command;

use crate::look::Look;

/// What a small screen shows; large ones show all three at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Chart,
    Advice,
    List,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    Scan,
    Pause,
    HideNames,
    Motion,
    Relearn,
    Sort,
    SortBy(SortKey),
    Filter,
    NextAdapter,
    WifiOff,
    WifiOn,
    /// Enable the disabled device with this instance ID.
    Enable(String),
    /// Open the page of the system settings about location.
    #[cfg(windows)]
    LocationSettings,
    Language,
    Menu,
    /// Go to this line of the menu.
    MenuLine(usize),
    Close,
    Confirm,
    Quit,
    Show(View),
    Band(Band),
    Select([u8; 6]),
    /// Touches that must not reach what is below.
    Nothing,
}

/// One line of the menu.
pub struct Entry {
    pub key: &'static str,
    pub label: String,
    /// Current setting; may be empty.
    pub value: String,
    pub help: String,
    pub action: Do,
}

pub struct App {
    pub session: Session,
    pub look: Look,
    pub lang: Lang,
    pub view: View,
    /// Selected line of the menu while it is open.
    pub menu: Option<usize>,
    /// Typing goes into the filter.
    pub typing: bool,
    pub quit: bool,
    /// First list row on the screen.
    pub offset: usize,
    /// Bring the selected row into view at the next drawing.
    pub follow: bool,
    /// What the last drawing put where; the topmost comes last.
    pub hits: Vec<(Rect, Do)>,
    /// The rows of the list on the screen, and all of them in order.
    pub list: Rect,
    pub order: Vec<[u8; 6]>,
    /// Where the mouse button went down, and the row it was last seen on.
    pressed: Option<(Position, u16)>,
    dragged: bool,
}

/// Order in which `s` goes through the columns.
const SORTS: [(SortKey, &str); 8] = [
    (SortKey::Signal, "table.signal"),
    (SortKey::Channel, "table.channel"),
    (SortKey::Name, "table.name"),
    (SortKey::Overlap, "table.overlap"),
    (SortKey::Busy, "table.busy"),
    (SortKey::Width, "table.width"),
    (SortKey::Generation, "table.generation"),
    (SortKey::Security, "table.security"),
];

impl App {
    pub fn new(session: Session, look: Look, lang: Lang) -> App {
        lang.activate();
        App {
            session,
            look,
            lang,
            view: View::Chart,
            menu: None,
            typing: false,
            quit: false,
            offset: 0,
            follow: false,
            hits: Vec::new(),
            list: Rect::ZERO,
            order: Vec::new(),
            pressed: None,
            dragged: false,
        }
    }

    pub fn entries(&self) -> Vec<Entry> {
        let s = &self.session;
        let on = |on: bool| if on { t!("tui.on") } else { t!("tui.off") }.into_owned();
        let entry = |key, label: String, value: String, help: String, action| Entry {
            key,
            label,
            value,
            help,
            action,
        };
        let text = |key: &str| t!(key).into_owned();
        let none = String::new;
        let mut list = Vec::new();
        if s.radio_on() {
            list.push(entry("r", text("header.scan_now"), none(), none(), Do::Scan));
        }
        list.push(entry("p", text("header.pause"), on(s.paused), none(), Do::Pause));
        let hide = text("header.hide_names_help");
        list.push(entry("h", text("header.hide_names"), on(s.hide_names), hide, Do::HideNames));
        let by = SORTS.iter().find(|(k, _)| *k == s.sort.0).map_or("", |(_, l)| l);
        list.push(entry("s", text("tui.sort"), text(by), none(), Do::Sort));
        list.push(entry("/", text("tui.filter"), s.filter.clone(), none(), Do::Filter));
        if !s.paused {
            let (label, help) = (text("motion.toggle"), text("motion.help"));
            list.push(entry("m", label, on(s.motion.is_some()), help, Do::Motion));
        }
        if s.motion.is_some() {
            let help = text("motion.relearn_help");
            list.push(entry("c", text("motion.relearn"), none(), help, Do::Relearn));
        }
        if let Some(source) = s.source() {
            let status = &source.status;
            if s.sources.len() > 1 {
                let help = format!("{}: {}", status.name, describe(status));
                let help = format!("{help}\n{}", t!("adapter.help"));
                let name = status.name.clone();
                list.push(entry("a", text("tui.adapter"), name, help, Do::NextAdapter));
            }
            match status.radio {
                Radio::On => {
                    let help = text("radio.turn_off_help");
                    list.push(entry("w", text("radio.turn_off"), none(), help, Do::WifiOff));
                }
                Radio::Off => {
                    list.push(entry("w", text("radio.turn_on"), none(), none(), Do::WifiOn));
                }
                Radio::HardwareOff => {}
            }
        }
        for d in &s.disabled {
            let action = Do::Enable(d.instance.clone());
            list.push(entry("", text("problem.enable"), d.name.clone(), none(), action));
        }
        if !self.look.console {
            let name = self.lang.native_name().into();
            list.push(entry("l", text("tui.language"), name, none(), Do::Language));
        }
        list.push(entry("q", text("tui.quit"), none(), none(), Do::Quit));
        list
    }

    pub fn input(&mut self, e: Event) {
        match e {
            Event::Key(k) if k.kind != KeyEventKind::Release => self.key(k),
            Event::Mouse(m) => self.mouse(m),
            _ => {}
        }
    }

    fn key(&mut self, k: KeyEvent) {
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            if k.code == KeyCode::Char('c') {
                self.quit = true;
            }
            return;
        }
        if self.session.confirm_off.is_some() {
            match k.code {
                KeyCode::Char('y' | 'Y') => self.run(Do::Confirm),
                KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc => self.run(Do::Close),
                _ => {}
            }
            return;
        }
        if self.typing {
            match k.code {
                KeyCode::Esc => {
                    self.session.filter.clear();
                    self.typing = false;
                }
                KeyCode::Enter => self.typing = false,
                KeyCode::Backspace => drop(self.session.filter.pop()),
                KeyCode::Char(c) if self.session.filter.chars().count() < 32 => {
                    self.session.filter.push(c);
                }
                _ => {}
            }
            self.offset = 0;
            return;
        }
        if let Some(line) = self.menu {
            let count = self.entries().len();
            match k.code {
                KeyCode::Up => self.menu = Some((line + count - 1) % count),
                KeyCode::Down => self.menu = Some((line + 1) % count),
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if let Some(e) = self.entries().into_iter().nth(line) {
                        self.run(e.action);
                    }
                }
                KeyCode::Esc | KeyCode::Char('?') => self.menu = None,
                KeyCode::Char(c) => self.shortcut(c),
                _ => {}
            }
            return;
        }
        match k.code {
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::PageUp => self.step(-10),
            KeyCode::PageDown => self.step(10),
            KeyCode::Home => self.step(isize::MIN / 2),
            KeyCode::End => self.step(isize::MAX / 2),
            KeyCode::Left => self.turn(2),
            KeyCode::Right => self.turn(1),
            KeyCode::Tab => self.view = next(&[View::Chart, View::Advice, View::List], self.view),
            KeyCode::Esc if self.session.selected.is_some() => self.session.selected = None,
            KeyCode::Esc => self.session.filter.clear(),
            KeyCode::Char('?') => self.run(Do::Menu),
            KeyCode::Char(c @ '1'..='3') => {
                self.run(Do::Band(BANDS[c as usize - '1' as usize]));
            }
            KeyCode::Char(c) => self.shortcut(c),
            _ => {}
        }
    }

    /// Keys of the menu also work while it is closed.
    fn shortcut(&mut self, c: char) {
        let key = c.to_lowercase().to_string();
        if let Some(e) = self.entries().into_iter().find(|e| e.key == key) {
            self.run(e.action);
        }
    }

    fn turn(&mut self, by: usize) {
        let at = BANDS.iter().position(|b| *b == self.session.band).unwrap_or(0);
        self.run(Do::Band(BANDS[(at + by) % BANDS.len()]));
    }

    /// Select a network further up or down the list.
    fn step(&mut self, by: isize) {
        let Some(last) = self.order.len().checked_sub(1) else { return };
        let at = self.order.iter().position(|b| Some(*b) == self.session.selected);
        let to = match at {
            Some(at) => (at as isize + by).clamp(0, last as isize) as usize,
            None if by > 0 && by < 2 => 0,
            None => (by.max(0) as usize).min(last),
        };
        self.session.selected = Some(self.order[to]);
        self.follow = true;
    }

    fn mouse(&mut self, m: MouseEvent) {
        let at = Position::new(m.column, m.row);
        match m.kind {
            MouseEventKind::ScrollDown if self.list.contains(at) => self.scroll(3),
            MouseEventKind::ScrollUp if self.list.contains(at) => self.scroll(-3),
            MouseEventKind::Down(MouseButton::Left) => {
                self.pressed = Some((at, m.row));
                self.dragged = false;
            }
            // Finger or mouse moves the list along.
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some((start, row)) = self.pressed
                    && row != m.row
                {
                    self.dragged = true;
                    self.pressed = Some((start, m.row));
                    if self.list.contains(start) && self.menu.is_none() {
                        self.scroll(row as isize - m.row as isize);
                    }
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let start = self.pressed.take().map(|(start, _)| start);
                if !std::mem::take(&mut self.dragged)
                    && let Some(action) =
                        self.hit(at).filter(|a| Some(a) == start.and_then(|s| self.hit(s)).as_ref())
                {
                    self.run(action);
                }
            }
            _ => {}
        }
    }

    fn hit(&self, at: Position) -> Option<Do> {
        self.hits.iter().rev().find(|(r, _)| r.contains(at)).map(|(_, a)| a.clone())
    }

    fn scroll(&mut self, by: isize) {
        // The drawing limits it to the length of the list.
        self.offset = self.offset.saturating_add_signed(by);
    }

    pub fn run(&mut self, action: Do) {
        let s = &mut self.session;
        match action {
            Do::Scan => s.scan_now(),
            Do::Pause => s.set_paused(!s.paused),
            Do::HideNames => s.hide_names = !s.hide_names,
            Do::Motion => s.set_motion(s.motion.is_none()),
            Do::Relearn => s.relearn(),
            Do::Sort => {
                let key = next(&SORTS.map(|(k, _)| k), s.sort.0);
                s.sort = (key, starts_low(key));
            }
            Do::SortBy(key) if s.sort.0 == key => s.sort.1 = !s.sort.1,
            Do::SortBy(key) => s.sort = (key, starts_low(key)),
            Do::Filter => {
                self.typing = true;
                self.menu = None;
                self.view = View::List;
            }
            Do::NextAdapter => {
                let ids: Vec<_> = s.sources.iter().map(|x| x.status.id).collect();
                if let Some(id) = s.source().map(|x| x.status.id) {
                    s.choose_adapter(next(&ids, id));
                }
            }
            Do::WifiOff => {
                self.menu = None;
                s.turn_off();
            }
            Do::WifiOn => {
                self.menu = None;
                if let Some(id) = s.source().map(|x| x.status.id) {
                    s.act(Command::Radio(id, true));
                }
            }
            Do::Enable(instance) => {
                self.menu = None;
                s.act(Command::Enable(instance));
            }
            #[cfg(windows)]
            Do::LocationSettings => {
                let page = "ms-settings:privacy-location";
                let _ = std::process::Command::new("explorer.exe").arg(page).spawn();
            }
            Do::Language => {
                self.lang = next(&Lang::ALL, self.lang);
                self.lang.activate();
            }
            Do::Menu => self.menu = if self.menu.is_none() { Some(0) } else { None },
            Do::MenuLine(line) => self.menu = Some(line),
            Do::Close => {
                self.menu = None;
                s.confirm_off = None;
            }
            Do::Confirm => s.confirm(),
            Do::Quit => self.quit = true,
            Do::Show(view) => {
                self.view = view;
                self.menu = None;
            }
            Do::Band(band) => {
                s.choose_band(band);
                self.offset = 0;
                self.menu = None;
            }
            Do::Select(id) => s.selected = (s.selected != Some(id)).then_some(id),
            Do::Nothing => {}
        }
    }
}

/// Names and channels read best from the start, numbers from the largest.
fn starts_low(key: SortKey) -> bool {
    matches!(key, SortKey::Name | SortKey::Channel)
}

fn next<T: Copy + PartialEq>(list: &[T], now: T) -> T {
    let at = list.iter().position(|x| *x == now).map_or(0, |i| (i + 1) % list.len());
    list[at]
}
