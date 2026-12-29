//! Lays out the screen for its size: everything at once where there is room,
//! otherwise one part at a time with buttons big enough for a finger.

use std::borrow::Cow;

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Widget};
use rust_i18n::t;
use wisak::advice::{self, Advice, Rating};
use wisak::model::Network;
use wisak::scan::{Radio, ScanError};
use wisak::session::{Action, BANDS, Mood, SortKey, channels, confirm_detail, crowding};

use crate::app::{App, Do, View};
use crate::chart::{Chart, Item};
use crate::look::{
    self, AMBER, BG, BLUE, BORDER, BUTTON, CARD, GREEN, MUTED, RED, SELECTED, TEXT, cut, mood,
    tidy, width, wrap,
};

const SMALLEST: (u16, u16) = (56, 16);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Size {
    /// 1080p: graph and advice side by side above the list.
    Wide,
    /// An upright screen: all three on top of each other.
    Tall,
    /// A 7 inch screen or a small window: one at a time.
    Small,
}

impl Size {
    fn of(area: Rect) -> Size {
        match (area.width, area.height) {
            (118.., 34..) => Size::Wide,
            (_, 46..) => Size::Tall,
            _ => Size::Small,
        }
    }
}

/// Cuts `rows` lines off the top.
fn top(area: &mut Rect, rows: u16) -> Rect {
    let rows = rows.min(area.height);
    let cut = Rect { height: rows, ..*area };
    area.y += rows;
    area.height -= rows;
    cut
}

fn bottom(area: &mut Rect, rows: u16) -> Rect {
    let rows = rows.min(area.height);
    area.height -= rows;
    Rect { y: area.bottom(), height: rows, ..*area }
}

/// A framed box; returns the space inside.
fn card(buf: &mut Buffer, area: Rect, title: &str, right: Line) -> Rect {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(BORDER).bg(CARD))
        .style(Style::new().fg(TEXT).bg(CARD));
    let room = usize::from(area.width).saturating_sub(4);
    let title = cut(title, room);
    let left = width(&title) + 3;
    let mut block = block;
    if !title.is_empty() {
        block = block.title(Line::from(format!(" {title} ").fg(TEXT).bold()));
    }
    if right.width() > 0 && left + right.width() < room {
        block = block.title(right.alignment(Alignment::Right));
    }
    let inner = block.inner(area);
    block.render(area, buf);
    Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner }
}

fn put(buf: &mut Buffer, area: Rect, line: Line) {
    buf.set_line(area.x, area.y, &line, area.width);
}

/// Text in the middle of a filled area.
fn button(buf: &mut Buffer, area: Rect, text: &str, active: bool) {
    let style = if active {
        Style::new().fg(TEXT).bg(SELECTED).bold()
    } else {
        Style::new().fg(TEXT).bg(BUTTON)
    };
    buf.set_style(area, style);
    let text = cut(text, area.width.into());
    let x = area.x + (area.width - width(&text) as u16) / 2;
    buf.set_string(x, area.y + (area.height - 1) / 2, text, style);
}

/// Where each of `count` equal buttons goes, one column apart.
fn split(area: Rect, count: u16) -> impl Iterator<Item = Rect> {
    let share = (area.width + 1) / count;
    (0..count).map(move |i| {
        let x = area.x + i * share;
        let end = if i + 1 == count { area.right() } else { x + share - 1 };
        Rect { x, width: end - x, ..area }
    })
}

/// A line filled up to a share of its length, in steps of half a column.
fn meter(share: f32, columns: usize, color: Color) -> Vec<Span<'static>> {
    let halves = (share.clamp(0.0, 1.0) * columns as f32 * 2.0).round() as usize;
    let mut full = "━".repeat(halves / 2);
    if !halves.is_multiple_of(2) {
        full.push('╸');
    }
    let rest = "─".repeat(columns - width(&full));
    vec![full.fg(color), rest.fg(BORDER)]
}

struct Column {
    label: String,
    sort: Option<SortKey>,
    right: bool,
    width: usize,
    cells: Vec<Line<'static>>,
}

impl App {
    pub fn draw(&mut self, area: Rect, buf: &mut Buffer) {
        self.hits.clear();
        self.list = Rect::ZERO;
        buf.set_style(area, Style::new().fg(TEXT).bg(BG));
        if area.width < SMALLEST.0 || area.height < SMALLEST.1 {
            let text = t!(
                "tui.too_small",
                w = area.width,
                h = area.height,
                need_w = SMALLEST.0,
                need_h = SMALLEST.1
            );
            for (y, line) in (area.y..area.bottom()).zip(wrap(&text, area.width.into())) {
                buf.set_string(area.x, y, line, Style::new().fg(TEXT));
            }
        } else {
            self.screen(area, buf);
        }
        self.look.finish(buf);
    }

    fn screen(&mut self, area: Rect, buf: &mut Buffer) {
        let size = Size::of(area);
        // Without shades there are no filled buttons, so spare the space.
        let shades = self.look.shades() > 0.0;
        let tall = if size != Size::Wide && area.height >= 28 && shades { 3 } else { 1 };
        let mut rest = Rect { x: area.x + 1, width: area.width - 2, ..area };
        self.header(top(&mut rest, 1), buf);
        let foot = bottom(&mut rest, tall);
        if size == Size::Wide {
            self.hints(foot, buf);
        } else {
            self.buttons(foot, size, buf);
        }
        if self.problem(rest, buf) {
            // Nothing else to show.
        } else {
            self.bands(top(&mut rest, tall), size, buf);
            if self.session.motion.is_some() {
                self.motion(top(&mut rest, 2), buf);
            }
            self.body(rest, size, buf);
        }
        if self.menu.is_some() {
            let whole = Rect { y: area.y + 1, height: area.height - 1 - tall, ..area };
            self.menu(whole, size, buf);
        }
        if self.session.confirm_off.is_some() {
            self.confirm(area, buf);
        }
    }

    fn header(&mut self, area: Rect, buf: &mut Buffer) {
        let s = &self.session;
        let state = match s.last_scan {
            _ if s.scanning => Some((GREEN, t!("header.scanning"))),
            _ if s.paused => Some((AMBER, t!("tui.paused"))),
            Some(at) if s.radio_on() => {
                Some((MUTED, t!("header.updated", secs = at.elapsed().as_secs())))
            }
            _ => None,
        };
        let mut room = area.width;
        if let Some((color, text)) = state {
            let w = width(&text) as u16;
            buf.set_string(area.right() - w, area.y, &text, Style::new().fg(color));
            room = room.saturating_sub(w + 2);
        }
        let mut line = Line::from(vec!["WiSAK".fg(BLUE).bold(), "  ".into()]);
        if let Some(failure) = s.action_failure() {
            line.push_span(failure.into_owned().fg(AMBER));
        } else if s.action == Action::Busy {
            line.push_span("…".fg(AMBER));
        } else if let Some(source) = s.source() {
            line.push_span(tidy(&source.status.name).fg(MUTED));
            if s.sources.len() > 1 {
                line.push_span(format!("  {}/{}", s.current + 1, s.sources.len()).fg(MUTED));
            }
        }
        put(buf, Rect { width: room, ..area }, line);
    }

    /// Shows why there is nothing to see. Returns false when all is well.
    fn problem(&mut self, area: Rect, buf: &mut Buffer) -> bool {
        let Some((title, detail)) = self.session.problem() else { return false };
        let mut actions: Vec<(String, Do)> = Vec::new();
        let radio = self.session.source().map(|s| s.status.radio);
        let failure = self.session.failure();
        if radio == Some(Radio::Off) {
            actions.push((t!("radio.turn_on").into_owned(), Do::WifiOn));
        }
        if radio.is_none() && failure.is_none() {
            for d in &self.session.disabled {
                let text = format!("{}: {}", t!("problem.enable"), tidy(&d.name));
                actions.push((text, Do::Enable(d.instance.clone())));
            }
        }
        #[cfg(windows)]
        if failure == Some(&ScanError::LocationDenied) {
            actions.push((t!("problem.open_settings").into_owned(), Do::LocationSettings));
        }
        if radio == Some(Radio::On) && failure.is_some_and(|f| *f != ScanError::RadioOff) {
            actions.push((t!("header.scan_now").into_owned(), Do::Scan));
        }
        let columns = area.width.min(84);
        let lines = wrap(&detail, usize::from(columns) - 6);
        let mut height = 4 + lines.len() as u16;
        if !actions.is_empty() {
            height += 4 * actions.len() as u16;
        }
        let height = height.min(area.height);
        let place = Rect {
            x: area.x + (area.width - columns) / 2,
            y: area.y + (area.height - height) / 3,
            width: columns,
            height,
        };
        let inner = card(buf, place, "", Line::default());
        let mut inner = Rect { x: inner.x + 1, width: inner.width - 2, ..inner };
        put(buf, top(&mut inner, 2), Line::from(title.bold()));
        for line in lines {
            put(buf, top(&mut inner, 1), Line::from(line.fg(MUTED)));
        }
        for (text, action) in actions {
            top(&mut inner, 1);
            let at = top(&mut inner, 3);
            let at = Rect { width: (width(&text) as u16 + 6).min(at.width), ..at };
            if at.height > 0 {
                button(buf, at, &text, true);
                self.hits.push((at, action));
            }
        }
        true
    }

    fn bands(&mut self, area: Rect, size: Size, buf: &mut Buffer) {
        let labels = BANDS.map(|b| self.session.band_label(b).into_owned());
        let mut x = area.x;
        let equal: Vec<Rect> = split(area, 3).collect();
        for (i, band) in BANDS.into_iter().enumerate() {
            let at = if size == Size::Wide {
                Rect { x, width: width(&labels[i]) as u16 + 4, ..area }
            } else {
                equal[i]
            };
            x = at.right() + 1;
            button(buf, at, &labels[i], band == self.session.band);
            self.hits.push((at, Do::Band(band)));
        }
    }

    /// The movement experiment and what it cannot do.
    fn motion(&self, area: Rect, buf: &mut Buffer) {
        const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        let s = &self.session;
        let (Some(d), Some((feel, text))) = (&s.motion, s.motion_text()) else { return };
        let columns = usize::from(area.width / 4).min(60);
        let mut line = Line::default();
        let history = d.history();
        let skip = history.len().saturating_sub(columns);
        for level in history.skip(skip) {
            // Half height is where movement starts.
            let bar = LEVELS[((level * 4.0) as usize).min(7)];
            line.push_span(bar.to_string().fg(if level > 1.0 { AMBER } else { GREEN }));
        }
        if line.width() > 0 {
            line.push_span("  ");
        }
        line.push_span(text.into_owned().fg(mood(feel)).bold());
        if let Some(last) = s.motion_last() {
            line.push_span(format!("  {last}").fg(MUTED));
        }
        put(buf, area, line);
        let note = cut(&s.motion_note(), area.width.into());
        buf.set_string(area.x, area.y + 1, note, Style::new().fg(MUTED));
    }

    fn body(&mut self, area: Rect, size: Size, buf: &mut Buffer) {
        let networks = match self.session.source() {
            Some(s) => s.networks.clone(),
            None => return,
        };
        let groups = advice::groups(&networks);
        let rows = self.session.in_band(&groups);
        if rows.is_empty() {
            let lines = wrap(&self.session.band_empty(), usize::from(area.width) - 4);
            let height = (lines.len() as u16 + 2).min(area.height);
            let mut inner = card(buf, Rect { height, ..area }, "", Line::default());
            for line in lines {
                put(buf, top(&mut inner, 1), Line::from(line));
            }
            self.order.clear();
            return;
        }
        let target = self.session.target();
        let advice = advice::advise(&networks, &groups, self.session.band, target);
        let mut rest = area;
        match size {
            Size::Wide => {
                // As long as the longest list needs, so that bands do not differ.
                let count = |b| networks.iter().filter(|n| n.band == b).count() as u16;
                let longest = BANDS.into_iter().map(count).max().unwrap_or(0) + 3;
                let list = longest.clamp(area.height * 3 / 10, area.height * 9 / 20);
                let mut upper = top(&mut rest, area.height - list);
                let side = (area.width * 34 / 100).clamp(42, 72);
                let right = Rect { x: upper.right() - side, width: side, ..upper };
                upper.width -= side + 1;
                self.chart(upper, &networks, &rows, &advice, buf);
                self.advice(right, &networks, &groups, target, &advice, buf);
                self.table(rest, &networks, &groups, rows, buf);
            }
            Size::Tall => {
                self.chart(top(&mut rest, area.height * 2 / 5), &networks, &rows, &advice, buf);
                let part = top(&mut rest, 14);
                self.advice(part, &networks, &groups, target, &advice, buf);
                self.table(rest, &networks, &groups, rows, buf);
            }
            Size::Small => match self.view {
                View::Chart => self.chart(area, &networks, &rows, &advice, buf),
                View::Advice => self.advice(area, &networks, &groups, target, &advice, buf),
                View::List => self.table(area, &networks, &groups, rows, buf),
            },
        }
    }

    fn chart(
        &mut self,
        area: Rect,
        networks: &[Network],
        rows: &[(usize, usize)],
        advice: &Advice,
        buf: &mut Buffer,
    ) {
        let legend = if rows.iter().any(|(i, _)| networks[*i].span.width > 20) {
            Line::from(format!(" {} ", t!("chart.legend")).fg(MUTED))
        } else {
            Line::default()
        };
        let inner = card(buf, area, &t!("tui.chart"), legend);
        let items: Vec<Item> = rows
            .iter()
            .map(|(i, _)| &networks[*i])
            .map(|n| Item {
                network: n,
                color: look::series(self.session.color(n)),
                name: tidy(&self.session.name(n)),
            })
            .collect();
        let chart = Chart {
            band: self.session.band,
            items: &items,
            selected: self.session.selected,
            suggested: advice.better().map(|r| r.span),
            shades: self.look.shades(),
        };
        let areas = chart.draw(inner, buf);
        self.hits.extend(areas.into_iter().map(|(r, id)| (r, Do::Select(id))));
    }

    /// What to do, then the best channels with the reason for each.
    fn advice(
        &self,
        area: Rect,
        networks: &[Network],
        groups: &[usize],
        target: Option<usize>,
        advice: &Advice,
        buf: &mut Buffer,
    ) {
        let mut inner = card(buf, area, &t!("advice.title"), Line::default());
        let columns = usize::from(inner.width);
        let mut say = |text: &str, color: Color, rest: &mut Rect| {
            for line in wrap(text, columns) {
                let at = top(rest, 1);
                if at.height > 0 {
                    buf.set_string(at.x, at.y, line, Style::new().fg(color));
                }
            }
        };
        match (target, &advice.current) {
            (Some(i), Some(now)) => {
                let name = tidy(&self.session.name(&networks[i]));
                let (feel, crowded) = crowding(now);
                say(&t!("advice.now", name = name, channel = now.channel), TEXT, &mut inner);
                let gauge = top(&mut inner, 1);
                for (feel, text) in self.session.verdict(advice, i, groups) {
                    say(&text, mood(feel), &mut inner);
                }
                self.gauge(gauge, now, feel, &crowded, buf);
            }
            _ => {
                if let Some(best) = advice.better() {
                    say(&t!("advice.best", channel = channels(best)), GREEN, &mut inner);
                }
                say(&t!("advice.pick", width = advice.width), MUTED, &mut inner);
            }
        }
        let label = |r: &Rating| t!("advice.channel", channel = channels(r)).into_owned();
        let best = advice.ranking.iter().take(5);
        let widest = best.clone().map(|r| width(&label(r))).max().unwrap_or(0);
        for r in best {
            let reason = wrap(&tidy(&self.session.reason(r)), columns.saturating_sub(2));
            // Each with its reason, or not at all.
            if usize::from(inner.height) < reason.len() + 2 {
                break;
            }
            top(&mut inner, 1);
            let at = top(&mut inner, 1);
            buf.set_string(at.x, at.y, label(r), Style::new().fg(TEXT).bold());
            let (feel, crowded) = crowding(r);
            let skip = (widest as u16 + 2).min(at.width);
            let at = Rect { x: at.x + skip, width: at.width - skip, ..at };
            self.gauge(at, r, feel, &crowded, buf);
            for line in reason {
                let at = top(&mut inner, 1);
                buf.set_string(at.x + 2, at.y, line, Style::new().fg(MUTED));
            }
        }
        // What the estimate leaves out, where there is room for it.
        let help = wrap(&t!("advice.help"), columns);
        if usize::from(inner.height) > help.len() {
            let mut at = bottom(&mut inner, help.len() as u16);
            for line in help {
                put(buf, top(&mut at, 1), Line::from(line.fg(MUTED)));
            }
        }
    }

    /// How crowded a channel is, as a bar and in words.
    fn gauge(&self, area: Rect, r: &Rating, feel: Mood, text: &str, buf: &mut Buffer) {
        const COLUMNS: usize = 12;
        let color = mood(feel);
        let room = usize::from(area.width);
        if room < width(text) {
            return;
        }
        let mut line = Line::default();
        if room > COLUMNS + 2 + width(text) {
            // From 1.5 on it is crowded, so 2 fills the bar.
            line.spans = meter(r.score / 2.0, COLUMNS, color);
            line.push_span("  ");
        }
        line.push_span(text.to_string().fg(color));
        put(buf, area, line);
    }

    fn table(
        &mut self,
        area: Rect,
        networks: &[Network],
        groups: &[usize],
        mut rows: Vec<(usize, usize)>,
        buf: &mut Buffer,
    ) {
        self.session.arrange(&mut rows, groups);
        self.order = rows.iter().map(|(i, _)| networks[*i].bssid).collect();
        let mut title = t!("table.title").into_owned();
        if self.typing || !self.session.filter.is_empty() {
            let caret = if self.typing { "_" } else { "" };
            title = format!("{title} · {}: {}{caret}", t!("tui.filter"), self.session.filter);
        }
        let selected = self.order.iter().position(|b| Some(*b) == self.session.selected);
        let mut inner = card(buf, area, &title, Line::default());
        let (columns, complete) = self.columns(networks, groups, &rows, inner.width.into());

        // What the columns leave out, for the selected network.
        if let Some(at) = selected.filter(|_| !complete && inner.height >= 9) {
            let (i, _) = rows[at];
            let n = &networks[i];
            let mut parts = vec![format!("{}–{} MHz", n.span.low(), n.span.high())];
            parts.push(n.bssid_label(self.session.hide_names));
            parts.push(n.generation_label().into());
            parts.push(n.security.into());
            if let Some(b) = n.busy() {
                parts.push(format!("{} {b}%", t!("table.busy")));
            }
            parts.push(tidy(&self.session.device(i, groups)));
            parts.retain(|p| !p.is_empty());
            let mut detail = bottom(&mut inner, 3);
            let rule = top(&mut detail, 1);
            buf.set_string(rule.x, rule.y, "─".repeat(rule.width.into()), Style::new().fg(BORDER));
            for line in wrap(&parts.join(" · "), detail.width.into()).into_iter().take(2) {
                put(buf, top(&mut detail, 1), Line::from(line.fg(MUTED)));
            }
        }

        let head = top(&mut inner, 1);
        let used: usize = columns.iter().map(|c| c.width).sum();
        let spare = usize::from(inner.width).saturating_sub(used);
        let gap = (spare / columns.len().max(1)).clamp(2, 6);
        let visible = usize::from(inner.height);
        let most = rows.len().saturating_sub(visible);
        if let Some(at) = selected.filter(|_| std::mem::take(&mut self.follow)) {
            self.offset = self.offset.clamp((at + 1).saturating_sub(visible), at);
        }
        self.offset = self.offset.min(most);
        self.list = inner;

        let shown = rows.iter().enumerate().skip(self.offset).take(visible);
        for ((at, (i, _)), y) in shown.zip(inner.y..) {
            let line = Rect { y, height: 1, ..inner };
            if Some(at) == selected {
                buf.set_style(line, Style::new().bg(SELECTED));
            }
            self.hits.push((line, Do::Select(networks[*i].bssid)));
        }
        let mut x = inner.x;
        for c in &columns {
            let room = (c.width as u16).min(inner.right().saturating_sub(x));
            let place = |w: usize| x + if c.right { room.saturating_sub(w as u16) } else { 0 };
            buf.set_stringn(
                place(width(&c.label)),
                head.y,
                &c.label,
                room.into(),
                Style::new().fg(MUTED),
            );
            if let Some(key) = c.sort {
                self.hits.push((Rect { x, width: room, ..head }, Do::SortBy(key)));
            }
            for (line, y) in c.cells.iter().skip(self.offset).take(visible).zip(inner.y..) {
                buf.set_line(place(line.width()), y, line, room);
            }
            x += c.width as u16 + gap as u16;
        }
        if most > 0 {
            let last = (self.offset + visible).min(rows.len());
            let text = format!(" {}–{last} / {} ", self.offset + 1, rows.len());
            let x = area.right().saturating_sub(width(&text) as u16 + 2);
            buf.set_string(x, area.bottom() - 1, text, Style::new().fg(MUTED).bg(CARD));
        }
    }

    /// The columns that fit, most useful first to stay, and whether all did.
    fn columns(
        &self,
        networks: &[Network],
        groups: &[usize],
        rows: &[(usize, usize)],
        room: usize,
    ) -> (Vec<Column>, bool) {
        const METER: usize = 8;
        let s = &self.session;
        let text = |n: &Network| if n.missed > 0 { MUTED } else { TEXT };
        let column = |label: Cow<str>, sort: Option<SortKey>, right: bool| {
            let arrow = match s.sort {
                (key, true) if Some(key) == sort => " ↑",
                (key, false) if Some(key) == sort => " ↓",
                _ => "",
            };
            let label = format!("{label}{arrow}");
            move |cell: &dyn Fn(&Network, usize, usize) -> Line<'static>| {
                let cells: Vec<_> =
                    rows.iter().map(|(i, overlap)| cell(&networks[*i], *i, *overlap)).collect();
                let widest = cells.iter().map(Line::width).max().unwrap_or(0);
                Column { width: widest.max(width(&label)), label, sort, right, cells }
            }
        };
        let plain = |s: String, n: &Network| Line::from(s.fg(text(n)));
        let mut list = vec![
            column(t!("table.name"), Some(SortKey::Name), false)(&|n, _, _| {
                let mut name = tidy(&s.name(n));
                if n.connected {
                    name = t!("network.connected", name = name).into_owned();
                }
                let dot = "● ".fg(look::series(s.color(n)));
                let name = name.fg(text(n));
                Line::from(vec![dot, if n.connected { name.bold() } else { name }])
            }),
            column(t!("table.channel"), Some(SortKey::Channel), true)(&|n, _, _| {
                plain(n.channel.map_or("?".into(), |c| c.to_string()), n)
            }),
            column(t!("table.signal"), Some(SortKey::Signal), true)(&|n, _, _| {
                let color = match n.rssi {
                    -60.. => GREEN,
                    -75.. => AMBER,
                    _ => RED,
                };
                let mut spans = meter((n.rssi as f32 + 95.0) / 60.0, METER, color);
                spans.push(format!(" {} dBm", n.rssi).fg(text(n)));
                Line::from(spans)
            }),
            column(t!("table.width"), Some(SortKey::Width), true)(&|n, _, _| {
                let odd = if n.odd { "!" } else { "" };
                Line::from(vec![odd.fg(AMBER), format!("{} MHz", n.width_label()).fg(text(n))])
            }),
            column(t!("table.overlap"), Some(SortKey::Overlap), true)(&|n, _, overlap| {
                plain(overlap.to_string(), n)
            }),
            column(t!("table.busy"), Some(SortKey::Busy), true)(&|n, _, _| {
                plain(n.busy().map_or("–".into(), |b| format!("{b}%")), n)
            }),
            column(t!("table.security"), Some(SortKey::Security), false)(&|n, _, _| {
                let weak = matches!(n.security, "Open" | "WEP");
                Line::from(n.security.fg(if weak { RED } else { text(n) }))
            }),
            column(t!("table.generation"), Some(SortKey::Generation), false)(&|n, _, _| {
                plain(n.generation_label().into(), n)
            }),
            column(t!("table.device"), None, false)(&|n, i, _| {
                let device = tidy(&s.device(i, groups));
                plain(if device.is_empty() { "–".into() } else { device }, n)
            }),
            column("BSSID".into(), None, false)(&|n, _, _| plain(n.bssid_label(s.hide_names), n)),
        ];
        // Long names and devices are cut before a whole column is dropped.
        let all = list.len();
        let least = |i: usize, c: &Column| match i {
            0 => c.width.min(26),
            8 => c.width.min(24),
            _ => c.width,
        };
        let needed = |list: &[Column]| {
            list.iter().enumerate().map(|(i, c)| least(i, c) + 2).sum::<usize>() - 2
        };
        while list.len() > 3 && needed(&list) > room {
            list.pop();
        }
        let mut spare = room.saturating_sub(needed(&list));
        let mut sized: Vec<usize> = list.iter().enumerate().map(|(i, c)| least(i, c)).collect();
        for (c, w) in list.iter().zip(&mut sized) {
            let more = (c.width - *w).min(spare);
            *w += more;
            spare -= more;
        }
        for (c, w) in list.iter_mut().zip(sized) {
            if c.width > w {
                c.width = w;
                for line in &mut c.cells {
                    shorten(line, w);
                }
            }
        }
        let complete = list.len() == all;
        (list, complete)
    }

    /// Keys at the bottom of a large screen; they can be clicked, too.
    fn hints(&mut self, area: Rect, buf: &mut Buffer) {
        let mut list: Vec<(String, String, Do)> =
            vec![("?".into(), t!("tui.menu").into_owned(), Do::Menu)];
        list.push(("↑↓".into(), t!("tui.pick").into_owned(), Do::Nothing));
        list.push(("←→".into(), t!("tui.band").into_owned(), Do::Nothing));
        for e in self.entries().into_iter().filter(|e| "rs/hmpq".contains(e.key)) {
            if !e.key.is_empty() {
                list.push((e.key.into(), e.label, e.action));
            }
        }
        let mut x = area.x;
        for (key, label, action) in list {
            let line = Line::from(vec![key.fg(BLUE).bold(), format!(" {label}").fg(MUTED)]);
            let w = line.width() as u16;
            if x + w > area.right() {
                break;
            }
            let at = Rect { x, width: w, ..area };
            put(buf, at, line);
            self.hits.push((at, action));
            x += w + 3;
        }
    }

    /// Buttons at the bottom of a small screen.
    fn buttons(&mut self, area: Rect, size: Size, buf: &mut Buffer) {
        let open = self.menu.is_some();
        let view = |v| self.view == v && !open;
        let menu = (t!("tui.menu"), Do::Menu, open);
        let list = if size == Size::Small {
            vec![
                (t!("tui.chart"), Do::Show(View::Chart), view(View::Chart)),
                (t!("tui.advice"), Do::Show(View::Advice), view(View::Advice)),
                (t!("table.title"), Do::Show(View::List), view(View::List)),
                menu,
            ]
        } else {
            vec![
                (t!("header.scan_now"), Do::Scan, false),
                (t!("tui.sort"), Do::Sort, false),
                (t!("header.hide_names"), Do::HideNames, self.session.hide_names),
                menu,
            ]
        };
        for (at, (text, action, active)) in split(area, list.len() as u16).zip(list) {
            button(buf, at, &text, active);
            self.hits.push((at, action));
        }
    }

    fn menu(&mut self, area: Rect, size: Size, buf: &mut Buffer) {
        let entries = self.entries();
        let count = entries.len() as u16;
        let line = self.menu.unwrap_or(0).min(entries.len() - 1);
        self.menu = Some(line);
        // A touch beside it closes it.
        self.hits.push((area, Do::Close));
        let small = size == Size::Small;
        let columns = if small { area.width } else { area.width.min(76) };
        let help = usize::from(columns) - 4;
        let longest = entries.iter().map(|e| wrap(&e.help, help).len()).max().unwrap_or(0) as u16;
        // Lines two rows high are easier to hit with a finger.
        let rows = if area.height >= 2 * count + 2 && size != Size::Wide { 2 } else { 1 };
        let height = if small { u16::MAX } else { rows * count + longest + 3 }.min(area.height);
        let place = Rect {
            x: area.x + (area.width - columns) / 2,
            y: area.y + (area.height - height) / 2,
            width: columns,
            height,
        };
        Clear.render(place, buf);
        let mut inner = card(buf, place, &t!("tui.menu"), Line::default());
        self.hits.push((place, Do::Nothing));
        // What does not fit goes on further pages; the last line turns them.
        let fit = usize::from(inner.height / rows).max(1);
        let page = if entries.len() > fit { (fit - 1).max(1) } else { fit };
        let first = line / page * page;
        for (i, e) in entries.iter().enumerate().skip(first).take(page) {
            let at = top(&mut inner, rows);
            if i == line {
                buf.set_style(at, Style::new().bg(SELECTED));
            }
            put(
                buf,
                at,
                Line::from(vec![format!(" {:<3}", e.key).fg(BLUE).bold(), e.label.as_str().into()]),
            );
            let value = tidy(&e.value);
            let value = cut(&value, usize::from(at.width).saturating_sub(width(&e.label) + 8));
            let x = at.right().saturating_sub(width(&value) as u16 + 1);
            buf.set_string(x, at.y, value, Style::new().fg(MUTED));
            self.hits.push((at, e.action.clone()));
        }
        if entries.len() > page {
            let at = top(&mut inner, rows);
            let pages = entries.len().div_ceil(page);
            let text = t!("tui.more", page = first / page + 1, pages = pages);
            put(buf, at, Line::from(vec![" ↓  ".fg(BLUE).bold(), text.into()]));
            let next = first + page;
            self.hits.push((at, Do::MenuLine(if next < entries.len() { next } else { 0 })));
        }
        top(&mut inner, 1);
        for text in entries[line].help.lines().flat_map(|l| wrap(l, help)) {
            let at = top(&mut inner, 1);
            if at.height > 0 {
                buf.set_string(at.x, at.y, text, Style::new().fg(MUTED));
            }
        }
    }

    /// Turning WiFi off drops its connection, so ask first.
    fn confirm(&mut self, area: Rect, buf: &mut Buffer) {
        self.hits.push((area, Do::Close));
        let columns = area.width.min(56);
        let lines = wrap(&confirm_detail(), usize::from(columns) - 4);
        let height = lines.len() as u16 + 8;
        let place = Rect {
            x: area.x + (area.width - columns) / 2,
            y: area.y + area.height.saturating_sub(height) / 2,
            width: columns,
            height: height.min(area.height),
        };
        Clear.render(place, buf);
        let mut inner = card(buf, place, &t!("radio.confirm_title"), Line::default());
        self.hits.push((place, Do::Nothing));
        top(&mut inner, 1);
        for line in lines {
            put(buf, top(&mut inner, 1), Line::from(line));
        }
        top(&mut inner, 1);
        let answers = [
            (format!("y  {}", t!("radio.turn_off")), Do::Confirm),
            (format!("n  {}", t!("radio.cancel")), Do::Close),
        ];
        for (at, (text, action)) in split(top(&mut inner, 3), 2).zip(answers) {
            button(buf, at, &text, action == Do::Close);
            self.hits.push((at, action));
        }
    }
}

/// Cut a line of several colors to `max` columns.
fn shorten(line: &mut Line, max: usize) {
    let mut room = max;
    for span in &mut line.spans {
        if width(&span.content) > room {
            span.content = cut(&span.content, room).into();
        }
        room -= width(&span.content);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use ratatui::crossterm::event::{
        Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use wisak::channel::Band;
    use wisak::i18n::Lang;
    use wisak::session::Session;

    use super::*;
    use crate::look::{Depth, Look};

    const FULL: Look = Look { depth: Depth::Full, plain: false, console: false };

    /// The program with the networks of `--demo`.
    fn demo(kind: &str) -> App {
        let session = Session::new(Arc::new(|| {}), Some(kind.into()));
        let mut app = App::new(session, FULL, Lang::ZhTw);
        let end = Instant::now() + Duration::from_secs(10);
        let ready = |s: &Session| s.last_scan.is_some() || s.detected && !s.radio_on();
        while !ready(&app.session) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
            app.session.receive();
        }
        assert!(ready(&app.session));
        app
    }

    fn draw(app: &mut App, w: u16, h: u16) -> Buffer {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        app.draw(area, &mut buf);
        buf
    }

    fn press(app: &mut App, code: KeyCode) {
        app.input(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    fn click(app: &mut App, action: &Do) {
        let at = app.hits.iter().rev().find(|(_, a)| a == action).expect("on the screen").0;
        for kind in [MouseEventKind::Down(MouseButton::Left), MouseEventKind::Up(MouseButton::Left)]
        {
            let (column, row) = (at.x + at.width / 2, at.y);
            app.input(Event::Mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            }));
        }
    }

    #[test]
    fn draws_at_every_size() {
        let mut app = demo("");
        app.session.set_motion(true);
        let looks = [
            FULL,
            Look { depth: Depth::Indexed, ..FULL },
            Look { depth: Depth::Basic, plain: true, console: true },
        ];
        let sizes = [1, 20, 56, 57, 80, 100, 117, 118, 160, 240];
        let heights = [1, 5, 16, 17, 24, 28, 30, 33, 34, 45, 46, 67, 85];
        for (i, w) in sizes.into_iter().enumerate() {
            for (j, h) in heights.into_iter().enumerate() {
                app.look = looks[(i + j) % looks.len()];
                for band in BANDS {
                    app.run(Do::Band(band));
                    for view in [View::Chart, View::Advice, View::List] {
                        app.view = view;
                        draw(&mut app, w, h);
                        press(&mut app, KeyCode::Down);
                        draw(&mut app, w, h);
                    }
                }
                app.run(Do::Menu);
                draw(&mut app, w, h);
                app.run(Do::WifiOff);
                draw(&mut app, w, h);
                app.run(Do::Close);
            }
        }
    }

    #[test]
    fn explains_problems_at_every_size() {
        for kind in ["off", "switch", "disabled", "none", "mixed"] {
            let mut app = demo(kind);
            for (w, h) in [(56, 16), (100, 30), (240, 67)] {
                draw(&mut app, w, h);
            }
        }
    }

    #[test]
    fn clicks_and_keys_agree() {
        let mut app = demo("");
        // The band in use comes first, here 5 GHz.
        assert_eq!(app.session.band, Band::Ghz5);
        draw(&mut app, 100, 30);
        click(&mut app, &Do::Band(Band::Ghz2));
        assert_eq!(app.session.band, Band::Ghz2);
        draw(&mut app, 100, 30);
        click(&mut app, &Do::Show(View::List));
        draw(&mut app, 100, 30);
        let first = app.order[0];
        click(&mut app, &Do::Select(first));
        assert_eq!(app.session.selected, Some(first));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.session.selected, Some(app.order[1]));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.session.selected, None);
        // The menu lies above the list and takes its clicks.
        press(&mut app, KeyCode::Char('?'));
        draw(&mut app, 100, 30);
        click(&mut app, &Do::HideNames);
        assert!(app.session.hide_names && app.session.selected.is_none());
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('/'));
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.quit && app.session.filter == "q");
    }

    #[test]
    fn a_very_strong_network_keeps_its_name() {
        let mut app = demo("");
        app.run(Do::Band(Band::Ghz5));
        let shown = |app: &mut App| {
            let buf = draw(app, 100, 28);
            let text: String = buf.content().iter().map(|c| c.symbol()).collect();
            text.contains("Studio")
        };
        assert!(shown(&mut app));
        let studio = |n: &&mut Network| n.ssid == "Studio";
        app.session.sources.iter_mut().flat_map(|s| &mut s.networks).find(studio).unwrap().rssi =
            -10;
        assert!(shown(&mut app));
    }

    #[test]
    fn touch_reaches_the_whole_menu_on_the_smallest_screen() {
        for kind in ["two", "mixed"] {
            let mut app = demo(kind);
            app.session.set_motion(true);
            app.run(Do::Menu);
            let actions: Vec<Do> = app.entries().into_iter().map(|e| e.action).collect();
            let mut found = Vec::new();
            for _ in 0..actions.len() {
                draw(&mut app, 56, 16);
                found.extend(app.hits.iter().map(|(_, a)| a.clone()));
                let more = app.hits.iter().find(|(_, a)| matches!(a, Do::MenuLine(_))).cloned();
                let Some((_, more)) = more else { break };
                click(&mut app, &more);
            }
            assert!(actions.iter().all(|a| found.contains(a)), "{kind}");
        }
    }

    #[test]
    fn turning_off_a_connected_adapter_asks_first() {
        let mut app = demo("");
        press(&mut app, KeyCode::Char('w'));
        assert!(app.session.confirm_off.is_some());
        draw(&mut app, 100, 30);
        click(&mut app, &Do::Close);
        assert!(app.session.confirm_off.is_none() && app.session.radio_on());
    }

    #[test]
    fn a_long_list_scrolls_to_the_selection() {
        let mut app = demo("");
        app.run(Do::Band(Band::Ghz2));
        app.view = View::List;
        draw(&mut app, 56, 16);
        let last = *app.order.last().unwrap();
        for _ in 0..app.order.len() {
            press(&mut app, KeyCode::Down);
            draw(&mut app, 56, 16);
        }
        assert_eq!(app.session.selected, Some(last));
        assert!(app.hits.iter().any(|(_, a)| *a == Do::Select(last)));
    }
}
