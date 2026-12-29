//! Channel graph made of characters: frequency across, signal strength up.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use rust_i18n::t;
use wisak::channel::{Band, Span};
use wisak::model::Network;

use crate::look::{self, AMBER, BORDER, CARD, GREEN, MUTED, TEXT};

const FLOOR: f32 = -95.0;
const TOP: f32 = -20.0;
/// Columns between the two parts of the 5 GHz band.
const GAP: u16 = 2;
/// Columns for the dBm scale.
const SCALE: u16 = 4;
const LONGEST_LABEL: usize = 24;

pub struct Item<'a> {
    pub network: &'a Network,
    pub color: Color,
    pub name: String,
}

pub struct Chart<'a> {
    pub band: Band,
    pub items: &'a [Item<'a>],
    pub selected: Option<[u8; 6]>,
    pub suggested: Option<Span>,
    /// How strongly to fill the shapes; at zero primary channels are hatched.
    pub shades: f32,
}

/// Frequency ranges drawn next to each other; the unused gap in 5 GHz is cut.
fn segments(band: Band, items: &[Item]) -> Vec<(f32, f32)> {
    match band {
        Band::Ghz2 => {
            let japan = items.iter().any(|i| i.network.primary == 2484);
            vec![(2397.0, if japan { 2499.0 } else { 2488.0 })]
        }
        Band::Ghz5 => vec![(5165.0, 5335.0), (5485.0, 5900.0)],
        Band::Ghz6 => {
            let upper = items.iter().any(|i| i.network.span.high() > 6430);
            vec![(5940.0, if upper { 7130.0 } else { 6430.0 })]
        }
    }
}

/// Channels to label, the ones to read first at the front.
fn ticks(band: Band) -> Vec<(u8, bool)> {
    let mut list: Vec<(u8, bool)> = match band {
        Band::Ghz2 => (1..=14).map(|c| (c, matches!(c, 1 | 6 | 11))).collect(),
        Band::Ghz5 => (36..=64)
            .step_by(4)
            .chain((100..=144).step_by(4))
            .chain((149..=177).step_by(4))
            .map(|c| (c, matches!(c, 36 | 52 | 100 | 116 | 132 | 149 | 165)))
            .collect(),
        Band::Ghz6 => (1..=233).step_by(4).map(|c| (c, c % 16 == 5)).collect(),
    };
    list.sort_by_key(|(_, first)| !first);
    list
}

struct Axis {
    plot: Rect,
    /// (low MHz, high MHz, left column, columns per MHz)
    parts: Vec<(f32, f32, f32, f32)>,
}

impl Axis {
    fn new(plot: Rect, segments: &[(f32, f32)]) -> Axis {
        let total: f32 = segments.iter().map(|(a, b)| b - a).sum();
        let gaps = GAP * (segments.len() as u16 - 1);
        let scale = f32::from(plot.width.saturating_sub(gaps)) / total;
        let mut left = f32::from(plot.x);
        let mut parts = Vec::new();
        for (a, b) in segments {
            parts.push((*a, *b, left, scale));
            left += (b - a) * scale + f32::from(GAP);
        }
        Axis { plot, parts }
    }

    /// Position on the screen, in columns.
    fn x(&self, mhz: u32) -> Option<f32> {
        let mhz = mhz as f32;
        let part = self.parts.iter().find(|p| (p.0..=p.1).contains(&mhz))?;
        Some(part.2 + (mhz - part.0) * part.3)
    }

    /// First and last column of a frequency range, at least one wide.
    fn columns(&self, low: u32, high: u32) -> Option<(u16, u16)> {
        let a = self.x(low)?.round() as u16;
        let b = self.x(high)?.round() as u16;
        let end = self.plot.right().saturating_sub(1);
        Some((a.min(end), b.saturating_sub(1).clamp(a, end.max(a))))
    }

    fn y(&self, dbm: f32) -> u16 {
        let t = (TOP - dbm.clamp(FLOOR, TOP)) / (TOP - FLOOR);
        let row = (t * f32::from(self.plot.height)) as u16;
        self.plot.y + row.min(self.plot.height - 1)
    }
}

impl Chart<'_> {
    /// Draws the graph and returns what can be clicked, topmost last.
    pub fn draw(&self, area: Rect, buf: &mut Buffer) -> Vec<(Rect, [u8; 6])> {
        let dfs = u16::from(self.band == Band::Ghz5);
        if area.width < 30 || area.height < 6 + dfs {
            return Vec::new();
        }
        let plot = Rect {
            x: area.x + SCALE,
            y: area.y,
            width: area.width - SCALE,
            height: area.height - 1 - dfs,
        };
        let axis = Axis::new(plot, &segments(self.band, self.items));
        self.scale(&axis, buf);
        self.channels(&axis, buf);

        // Where the advice points, behind everything else.
        let mut placed = Vec::new();
        if let Some(s) = self.suggested
            && let Some((a, b)) = axis.columns(s.low(), s.high())
        {
            for y in plot.y..plot.bottom() {
                for x in a..=b {
                    let cell = &mut buf[(x, y)];
                    cell.bg = look::mix(cell.bg, GREEN, 0.14 * self.shades);
                }
            }
            let text = t!("chart.suggested");
            let at = centered(plot, (a + b).div_ceil(2), plot.y, look::width(&text) as u16);
            buf.set_string(at.x, at.y, &text, Style::new().fg(GREEN));
            placed.push(at);
        }

        // Strong networks first, so weaker ones stay visible; the selection on top.
        let mut order: Vec<&Item> = self.items.iter().collect();
        order.sort_by_key(|i| (self.selected == Some(i.network.bssid), -i.network.rssi));
        let mut areas = Vec::new();
        for item in &order {
            self.shape(&axis, item, buf, &mut areas);
        }
        // The selected name must not lose its place to others.
        for item in order.iter().rev().take(1).chain(order.iter().rev().skip(1).rev()) {
            self.label(&axis, item, buf, &mut placed);
        }
        areas
    }

    fn scale(&self, axis: &Axis, buf: &mut Buffer) {
        let plot = axis.plot;
        let step = if plot.height >= 14 { 10 } else { 20 };
        for dbm in (-90..=-30).rev().step_by(step) {
            let y = axis.y(dbm as f32);
            buf.set_string(plot.x - SCALE, y, dbm.to_string(), Style::new().fg(MUTED));
            for x in plot.x..plot.right() {
                buf[(x, y)].set_char('┈').set_fg(BORDER);
            }
        }
        buf.set_string(plot.x - SCALE, plot.y, "dBm", Style::new().fg(MUTED));
        // The cut in the 5 GHz band.
        for p in axis.parts.iter().skip(1) {
            for y in plot.y..plot.bottom() {
                for x in (p.2 as u16).saturating_sub(GAP)..p.2 as u16 {
                    buf[(x, y)].set_char(' ');
                }
            }
        }
    }

    fn channels(&self, axis: &Axis, buf: &mut Buffer) {
        let y = axis.plot.bottom();
        let mut used: Vec<(u16, u16)> = Vec::new();
        for (channel, strong) in ticks(self.band) {
            let Some(x) = axis.x(self.band.mhz(channel)) else { continue };
            let text = channel.to_string();
            let size = text.len() as u16;
            let left = (x - f32::from(size) / 2.0).round() as u16;
            let right = left + size;
            if right > axis.plot.right() || used.iter().any(|(a, b)| left <= *b && *a <= right) {
                continue;
            }
            used.push((left, right));
            let color = if strong { TEXT } else { MUTED };
            buf.set_string(left, y, text, Style::new().fg(color));
        }
        // Channels shared with radar, where an AP may have to leave suddenly.
        if self.band == Band::Ghz5 {
            for (low, high) in [(5250, 5330), (5490, 5730)] {
                let Some((a, b)) = axis.columns(low, high) else { continue };
                for x in a..=b {
                    buf[(x, y + 1)].set_char('─').set_fg(look::mix(CARD, AMBER, 0.6));
                }
                let long = t!("chart.dfs");
                let room = usize::from(b - a + 1);
                let text = if look::width(&long) + 4 <= room { &*long } else { "DFS" };
                if text.len() <= room || text != "DFS" {
                    let x = a + (room - look::width(text)) as u16 / 2;
                    buf.set_string(x, y + 1, text, Style::new().fg(AMBER));
                }
            }
        }
    }

    fn strength(&self, n: &Network) -> f32 {
        let other = self.selected.is_some() && self.selected != Some(n.bssid);
        match (self.shades > 0.0, other, n.missed > 0) {
            (false, ..) => 1.0,
            (_, true, true) => 0.3,
            (_, true, false) => 0.5,
            (_, false, true) => 0.6,
            _ => 1.0,
        }
    }

    fn shape(&self, axis: &Axis, item: &Item, buf: &mut Buffer, areas: &mut Vec<(Rect, [u8; 6])>) {
        let n = item.network;
        let selected = self.selected == Some(n.bssid);
        let strength = self.strength(n);
        let line = look::mix(CARD, item.color, strength);
        let top = axis.y(n.rssi as f32);
        let bottom = axis.plot.bottom();
        let primary = axis.columns(n.primary.saturating_sub(10), n.primary + 10);
        for (low, high) in n.span.blocks() {
            let Some((a, b)) = axis.columns(low, high) else { continue };
            let inside = |x: u16| {
                (low..high).contains(&n.primary) && primary.is_some_and(|(p, q)| p <= x && x <= q)
            };
            for x in a..=b {
                // The primary channel is always in use; the rest only while the
                // access point sends at full width, so it is drawn fainter.
                let share = match (inside(x), selected) {
                    (true, true) => 0.5,
                    (true, false) => 0.26,
                    (false, true) => 0.28,
                    (false, false) => 0.11,
                };
                for y in top + 1..bottom {
                    let cell = &mut buf[(x, y)];
                    cell.bg = look::mix(cell.bg, item.color, share * strength * self.shades);
                    if self.shades == 0.0 && inside(x) && matches!(cell.symbol(), " " | "┈") {
                        cell.set_char('░').set_fg(item.color);
                    }
                }
                let edge = match x {
                    _ if a == b => '│',
                    _ if x == a => '╭',
                    _ if x == b => '╮',
                    _ if inside(x) => '━',
                    _ => '─',
                };
                buf[(x, top)].set_char(edge).set_fg(line);
            }
            for y in top + 1..bottom {
                for x in [a, b] {
                    buf[(x, y)].set_char('│').set_fg(line);
                }
            }
            areas.push((Rect::new(a, top, b - a + 1, bottom - top), n.bssid));
        }
    }

    /// Name above the shape, moved up while it would cover another name.
    fn label(&self, axis: &Axis, item: &Item, buf: &mut Buffer, placed: &mut Vec<Rect>) {
        let n = item.network;
        let Some((a, b)) = axis.columns(n.span.low(), n.span.high()) else { return };
        let text = look::cut(&item.name, LONGEST_LABEL);
        let size = look::width(&text) as u16;
        let top = axis.y(n.rssi as f32);
        let mut at = centered(axis.plot, (a + b).div_ceil(2), top, size);
        // With no room above, as for a very strong signal, just below the top
        // edge; with none there either, the name is still in the list.
        let above = (axis.plot.y..top).rev();
        let below = top + 1..(top + 3).min(axis.plot.bottom());
        let free = |y: &u16| !placed.iter().any(|p| p.intersects(Rect { y: *y, ..at }));
        let Some(y) = above.chain(below).find(free) else { return };
        at.y = y;
        let style = Style::new().fg(look::mix(CARD, item.color, self.strength(n)));
        let bold = self.selected == Some(n.bssid) || n.connected;
        // A little room on both sides, where there is any.
        for x in [at.x.wrapping_sub(1), at.right()] {
            if axis.plot.contains((x, at.y).into()) {
                buf[(x, at.y)].set_char(' ');
            }
        }
        buf.set_string(at.x, at.y, text, if bold { style.bold() } else { style });
        placed.push(at);
    }
}

/// A one-line area of this size around a column, kept inside the plot.
fn centered(plot: Rect, column: u16, y: u16, size: u16) -> Rect {
    let size = size.min(plot.width);
    let left = column.saturating_sub(size / 2).clamp(plot.x, plot.right() - size);
    Rect::new(left, y, size, 1)
}
